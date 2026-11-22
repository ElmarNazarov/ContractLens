//! Encoder/interpreter conformance (CL-T-18): for a concrete input, the SMT encoding must
//! predict exactly the interpreter's outcome (error vs. value, and the value itself).
use crate::obligations::run_chain;
use crate::smt::{Env, Profile, Slot, Smt, StrTable, Sv, and, int, not};
use crate::solver::{Answer, Solver};
use contractlens_core::ir::TransformIr;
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
    let agree = match &expected {
        Err(_) => err,
        Ok(y) => {
            let e = smt.eq_slot(&cur, &const_slot(y, &strings));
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
