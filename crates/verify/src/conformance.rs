//! Encoder/interpreter conformance (CL-T-18): for a concrete input, the SMT encoding must
//! predict exactly the interpreter's outcome (error vs. value, and the value itself).
use crate::obligations::{encode_invariant, run_chain};
use crate::smt::{Env, Profile, Slot, Smt, StrTable, Sv, and, int, not};
use crate::solver::{Answer, Solver};
use contractlens_core::interp::{RtError, run_outputs};
use contractlens_core::ir::{InvariantIr, TransformIr};
use contractlens_core::value::Value;
use std::collections::BTreeMap;

fn collect(v: &Value, t: &mut StrTable) {
    match v {
        Value::Str(s) => {
            if t.id(s).is_none() {
                t.lits.push(s.clone());
            }
        }
        Value::List(a) => a.iter().for_each(|x| collect(x, t)),
        Value::Rec(m) => m.values().for_each(|x| collect(x, t)),
        _ => {}
    }
}

/// Constant slot for a concrete value (strings must be in the table).
pub fn const_slot(v: &Value, t: &StrTable) -> Slot {
    let p = |v: Sv| Slot {
        pres: "true".into(),
        null: "false".into(),
        v,
    };
    match v {
        Value::Missing => Slot {
            pres: "false".into(),
            null: "false".into(),
            v: Sv::B("false".into()),
        },
        Value::Null => Slot {
            pres: "true".into(),
            null: "true".into(),
            v: Sv::B("false".into()),
        },
        Value::Bool(b) => p(Sv::B(b.to_string())),
        Value::Int(i) => p(Sv::N {
            t: int(*i),
            scale: 0,
        }),
        Value::Dec { units, scale } => p(Sv::N {
            t: int(*units),
            scale: *scale,
        }),
        Value::Str(s) => p(Sv::S {
            id: t.id(s).expect("collected").to_string(),
            len: s.chars().count().to_string(),
        }),
        Value::List(a) => p(Sv::Vec {
            len: a.len().to_string(),
            items: a.iter().map(|x| const_slot(x, t)).collect(),
        }),
        Value::Rec(m) => p(Sv::Rec(
            m.iter()
                .map(|(k, x)| (k.clone(), const_slot(x, t)))
                .collect::<BTreeMap<_, _>>(),
        )),
    }
}

/// Ok(true) when the encoding agrees with the interpreter on `x`, Ok(false) on a mismatch,
/// Err when the encoding does not cover the mapping or the solver gave no answer.
pub fn agrees(stages: &[TransformIr], x: &Value, solver: &Solver) -> Result<bool, String> {
    let mut strings = StrTable::new();
    for st in stages {
        strings.collect_ty(&st.source);
        strings.collect_ty(&st.target);
        for o in &st.outputs {
            strings.collect_node(&o.node);
        }
    }
    collect(x, &mut strings);
    let expected = run_chain(stages, x);
    if let Ok(y) = &expected {
        collect(y, &mut strings);
    }
    let mut smt = Smt::new(strings.clone(), Profile::default());
    let (xs, dom) = smt
        .declare(&stages[0].source, true, false, "")
        .map_err(|u| u.reason)?;
    smt.assert(dom);
    let pin = smt.eq_slot(&xs, &const_slot(x, &strings));
    smt.assert(pin);
    let mut cur = xs;
    let mut errs = vec![];
    for (i, st) in stages.iter().enumerate() {
        if i > 0 {
            let d = smt
                .valid(&cur, true, false, &st.source, "")
                .map_err(|u| u.reason)?;
            errs.push(not(&d));
        }
        let mut env = Env {
            input: &cur,
            complement: None,
            items: vec![],
        };
        let r = smt.outputs(&st.outputs, &mut env).map_err(|u| u.reason)?;
        errs.push(r.err);
        if i + 1 < stages.len() {
            let v = smt
                .valid(&r.slot, true, false, &st.target, "")
                .map_err(|u| u.reason)?;
            errs.push(not(&v));
        }
        cur = r.slot;
    }
    let err = crate::smt::or(&errs);
    decide(smt, &cur, err, &expected, &strings, solver)
}

/// As `agrees`, for the declared invariants and relations of `ir`: on the legal input `x` the
/// encoding says that an invariant holds exactly when the interpreter does. Returns the ids of
/// the invariants they disagree on.
pub fn invariant_disagreements(
    ir: &TransformIr,
    x: &Value,
    solver: &Solver,
) -> Result<Vec<String>, String> {
    let y = run_chain(std::slice::from_ref(ir), x).map_err(|e| e.message)?;
    let mut strings = StrTable::new();
    strings.collect_ty(&ir.source);
    strings.collect_ty(&ir.target);
    for o in &ir.outputs {
        strings.collect_node(&o.node);
    }
    for inv in &ir.invariants {
        strings.collect_node(&inv.node);
    }
    collect(x, &mut strings);
    let mut out = vec![];
    for inv in &ir.invariants {
        let mut smt = Smt::new(strings.clone(), Profile::default());
        let (xs, dom) = smt
            .declare(&ir.source, true, false, "")
            .map_err(|u| u.reason)?;
        smt.assert(dom);
        let pin = smt.eq_slot(&xs, &const_slot(x, &strings));
        smt.assert(pin);
        let mut env = Env {
            input: &xs,
            complement: None,
            items: vec![],
        };
        let r = smt.outputs(&ir.outputs, &mut env).map_err(|u| u.reason)?;
        let operands = Slot {
            pres: "true".into(),
            null: "false".into(),
            v: Sv::Rec(BTreeMap::from([
                (InvariantIr::SRC.to_string(), xs),
                (InvariantIr::OUT.to_string(), r.slot),
            ])),
        };
        let holds = encode_invariant(&mut smt, inv, &operands).map_err(|u| u.reason)?;
        let expected = inv.holds(x, &y).unwrap_or(false);
        let agree = and(&[not(&r.err), crate::smt::eq(&holds, &expected.to_string())]);
        smt.assert(not(&agree));
        match solver.check(&smt.text(), &[], 20_000, 512, None) {
            Answer::Unsat => {}
            Answer::Sat(_) => out.push(inv.id.clone()),
            Answer::Unknown(w) => return Err(w),
        }
    }
    Ok(out)
}

/// The encoding predicts the interpreter: an error exactly when it fails, else the same value.
fn decide(
    mut smt: Smt,
    out: &Slot,
    err: String,
    expected: &Result<Value, RtError>,
    strings: &StrTable,
    solver: &Solver,
) -> Result<bool, String> {
    let agree = match expected {
        Err(_) => err,
        Ok(y) => {
            let e = smt.eq_slot(out, &const_slot(y, strings));
            and(&[not(&err), e])
        }
    };
    smt.assert(not(&agree));
    match solver.check(&smt.text(), &[], 20_000, 512, None) {
        Answer::Unsat => Ok(true),
        Answer::Sat(_) => Ok(false),
        Answer::Unknown(w) => Err(w),
    }
}

/// As `agrees`, for the inverse (bijective) or put (lens) outputs of `ir` on the target value
/// `y` with the retained `complement` (the lens' `complement` and `get` reads).
pub fn agrees_inverse(
    ir: &TransformIr,
    y: &Value,
    complement: Option<&Value>,
    solver: &Solver,
) -> Result<bool, String> {
    let inv = ir.inverse.as_ref().ok_or("the mapping has no inverse")?;
    let mut strings = StrTable::new();
    strings.collect_ty(&ir.source);
    strings.collect_ty(&ir.target);
    if let Some(c) = &ir.complement {
        strings.collect_ty(&c.ty);
    }
    for o in inv {
        strings.collect_node(&o.node);
    }
    collect(y, &mut strings);
    if let Some(c) = complement {
        collect(c, &mut strings);
    }
    let expected = run_outputs(inv, y, complement);
    if let Ok(x) = &expected {
        collect(x, &mut strings);
    }
    let mut smt = Smt::new(strings.clone(), Profile::default());
    let (ys, dom) = smt
        .declare(&ir.target, true, false, "")
        .map_err(|u| u.reason)?;
    smt.assert(dom);
    let pin = smt.eq_slot(&ys, &const_slot(y, &strings));
    smt.assert(pin);
    let cs = complement.map(|c| const_slot(c, &strings));
    let mut env = Env {
        input: &ys,
        complement: cs.as_ref(),
        items: vec![],
    };
    let r = smt.outputs(inv, &mut env).map_err(|u| u.reason)?;
    decide(smt, &r.slot, r.err, &expected, &strings, solver)
}
