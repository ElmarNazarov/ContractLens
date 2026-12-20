//! Supervision of the solver process (CL-NFR-01, CL-NFR-06, CL-NFR-13, CL-T-21, CL-T-22): a
//! timeout, crash, cancellation, oversized, malformed or spurious answer is UNKNOWN.
#![cfg(unix)]
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use contractlens_verify::solver::{Answer, Backend};
use contractlens_verify::{Solver, Status, Verifier};
use std::os::unix::fs::PermissionsExt;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

struct Fake {
    dir: PathBuf,
    solver: Solver,
}

impl Drop for Fake {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A solver executable that consumes the query and then runs `answer`.
fn fake(name: &str, answer: &str) -> Fake {
    let dir = std::env::temp_dir().join(format!("cl-supervision-{}-{name}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("z3");
    std::fs::write(
        &path,
        format!(
            "#!/bin/sh\nif [ \"$1\" = \"--version\" ]; then echo 'Z3 version 4.13.3 - 64 bit'; exit 0; fi\ncat >/dev/null\n{answer}\n"
        ),
    )
    .unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
    // A process forked by another test thread may briefly hold the script open for writing
    // (ETXTBSY): retry the start, never the query.
    let start = || Solver::new(Backend::Binary(path.to_string_lossy().into_owned()));
    let deadline = Instant::now() + Duration::from_secs(5);
    let mut solver = start();
    while solver.is_err() && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
        solver = start();
    }
    Fake {
        dir,
        solver: solver.unwrap(),
    }
}

fn ask(answer: &str, name: &str) -> Answer {
    let f = fake(name, answer);
    f.solver.check(
        "(declare-const v0 Int)\n",
        &["v0".to_string()],
        1_000,
        256,
        None,
    )
}

fn reason(a: Answer) -> String {
    match a {
        Answer::Unknown(r) => r,
        other => panic!("expected UNKNOWN, got {other:?}"),
    }
}

/// `y = x` with the relation declared: everything is provable, nothing is violated.
fn identity() -> TransformIr {
    let schema = |name: &str, field: &str| {
        let mut s = SchemaIr::new(name, "test", "1", format!("sha256:{name}"));
        s.entities.insert(
            "Order".into(),
            Ty::Record {
                fields: vec![Field::new(field, Ty::int(), true, false)],
                closed: true,
            },
        );
        s
    };
    let (spec, _) = parse_mapping(
        "apiVersion: contractlens.io/v1\nsource: a#Order\ntarget: b#Order\nmode: preserve_selected\npreserve: [{path: x, to: y}]\nmapping:\n  y: {op: field, path: x}\n",
        &Limits::for_mappings(),
    )
    .expect("parse");
    let (ir, d) = compile(&CompileInput {
        spec: &spec,
        source: &schema("a", "x"),
        target: &schema("b", "y"),
    });
    ir.unwrap_or_else(|| panic!("{d:#?}"))
}

#[test]
fn crashed_solver_answers_are_discarded() {
    // Even a complete-looking answer printed before a crash is not trusted.
    for (name, answer) in [
        ("segv", "kill -SEGV $$"),
        ("unsat-segv", "echo unsat; kill -SEGV $$"),
        ("sat-abort", "echo sat; echo '((v0 1))'; kill -ABRT $$"),
    ] {
        let r = reason(ask(answer, name));
        assert!(r.contains("terminated by signal"), "{name}: {r}");
    }
}

#[test]
fn malformed_answers_are_unknown() {
    for (name, answer) in [
        ("empty", "true"),
        ("truncated", "printf uns"),
        ("two-answers", "echo unsat; echo sat"),
        ("no-model", "echo sat"),
        ("open-model", "echo sat; echo '((v0 1)'"),
        ("other-term", "echo sat; echo '((v9 1))'"),
        ("extra-term", "echo sat; echo '((v0 1) (v1 2))'"),
        ("trailing", "echo sat; echo '((v0 1))'; echo '((v0 2))'"),
        ("not-utf8", "printf '\\377\\376unsat\\n'"),
        ("late-error", "echo '(error \"line 3\")'; echo unsat"),
    ] {
        reason(ask(answer, name));
    }
    assert!(matches!(
        ask("echo sat; echo '((v0 1))'", "good-model"),
        Answer::Sat(_)
    ));
    assert_eq!(
        ask(
            "echo unsat; echo '(error \"model is not available\")'; exit 1",
            "good-unsat"
        ),
        Answer::Unsat
    );
}

#[test]
fn oversized_output_is_cut_off() {
    let r = reason(ask(
        "echo unsat; while :; do echo xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxx; done",
        "flood",
    ));
    assert!(r.contains("exceeds cap"), "{r}");
}

#[test]
fn a_hanging_solver_is_killed_at_the_wall_clock_limit() {
    let f = fake("hang", "echo unsat; exec sleep 600");
    let t0 = Instant::now();
    let r = reason(f.solver.check("", &[], 100, 256, None));
    assert!(r.contains("timeout"), "{r}");
    assert!(t0.elapsed() < Duration::from_secs(60));
}

#[test]
fn cancellation_kills_the_running_solver() {
    let f = fake("cancel", "exec sleep 600");
    let cancel = Arc::new(AtomicBool::new(false));
    let mut v = Verifier::new(Some(&f.solver));
    v.cancel = Some(cancel.clone());
    let ir = identity();
    let t0 = Instant::now();
    let r = std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(300));
            cancel.store(true, Ordering::SeqCst);
        });
        v.verify(&ir)
    });
    assert!(t0.elapsed() < Duration::from_secs(30), "{:?}", t0.elapsed());
    for o in &r.results {
        assert_eq!(o.status, Status::Unknown, "{o:#?}");
        assert!(o.reason.as_ref().unwrap().contains("cancelled"), "{o:#?}");
        assert!(o.empirical.is_none(), "{o:#?}");
    }
}

/// A solver that claims a violation the interpreter does not reproduce, or a model that does
/// not decode, yields UNKNOWN with the reason; the candidate is marked unconfirmed.
#[test]
fn spurious_and_undecodable_models_are_unknown() {
    let ir = identity();
    for (name, value, want, candidate) in [
        ("spurious", "5", "not confirmed", true),
        ("rational", "(/ 1 2)", "could not be decoded", false),
        (
            "huge",
            "999999999999999999999999999999999999999999",
            "could not be decoded",
            false,
        ),
    ] {
        let f = fake(name, &format!("echo sat; echo '((v0 {value}))'"));
        let mut v = Verifier::new(Some(&f.solver));
        v.samples = 50;
        let r = v.verify(&ir);
        for id in ["totality", "target_validity", "relation:x"] {
            let o = r.result(id).unwrap();
            assert_eq!(o.status, Status::Unknown, "{name}: {o:#?}");
            assert!(o.reason.as_ref().unwrap().contains(want), "{name}: {o:#?}");
            assert_eq!(
                o.witness.as_ref().map(|w| w.validated),
                candidate.then_some(false),
                "{name}: {o:#?}"
            );
        }
        assert_ne!(r.verdict, "verified", "{name}");
    }
}

/// The OS limits leave the real solver enough room to work under its own memory cap.
#[test]
fn the_real_solver_works_under_the_os_limits() {
    let s = Solver::from_env().expect("a z3 solver is required for verifier tests");
    let r = Verifier::new(Some(&s)).verify(&identity());
    assert_eq!(r.verdict, "verified", "{r:#?}");
}

/// Z3 reaching the memory cap is UNKNOWN, not an answer.
#[test]
fn memory_cap_is_unknown() {
    let s = Solver::from_env().expect("a z3 solver is required for verifier tests");
    let mut q = String::new();
    for i in 0..60_000 {
        q.push_str(&format!("(declare-const a{i} Int)\n"));
        q.push_str(&format!("(assert (> (* a{i} a{i}) (+ {i} a{})))\n", i / 2));
    }
    reason(s.check(&q, &[], 20_000, 8, None));
}
