//! Patching and pinning of the WASM runtime module (CL-FR-28, CL-NFR-13, CL-NFR-18): a module
//! of any other shape is refused with a typed reason and the IR is embedded byte for byte.
use contractlens_compile::runtime::{
    CAPACITY, MAGIC, MAX_MEMORY_PAGES, PatchError, cap_memory, ir_blob, load, locate, patch,
    pin_status,
};
use contractlens_core::digest::sha256;
use contractlens_core::dsl::parse_mapping;
use contractlens_core::ir::TransformIr;
use contractlens_core::limits::Limits;
use contractlens_core::schema::{Field, SchemaIr, Ty};
use contractlens_core::typecheck::{CompileInput, compile};
use std::process::Command;

const HEADER: [u8; 8] = [0, b'a', b's', b'm', 1, 0, 0, 0];

fn module(sections: &[&[u8]]) -> Vec<u8> {
    let mut m = HEADER.to_vec();
    for s in sections {
        m.extend_from_slice(s);
    }
    m
}

fn ir() -> TransformIr {
    let s = |n: &str| {
        let mut s = SchemaIr::new(n, "test", "1", format!("sha256:{n}"));
        s.entities.insert(
            "E".into(),
            Ty::Record {
                fields: vec![Field::new("x", Ty::int(), true, false)],
                closed: true,
            },
        );
        s
    };
    let (spec, _) = parse_mapping(
        "apiVersion: contractlens.io/v1\nsource: a#E\ntarget: b#E\nmode: preserve_selected\npreserve: [x]\nmapping: {x: {op: field, path: x}}\n",
        &Limits::for_mappings(),
    )
    .unwrap();
    compile(&CompileInput {
        spec: &spec,
        source: &s("a"),
        target: &s("b"),
    })
    .0
    .unwrap()
}

#[test]
fn malformed_memory_sections_are_refused() {
    let cases: &[(&str, &[u8], &str)] = &[
        ("no memory", &[0, 1, 0], "defines no memory"),
        ("size missing", &[5], "truncated module"),
        (
            "section longer than the module",
            &[5, 9, 1],
            "truncated module section",
        ),
        (
            "length of six bytes",
            &[5, 0x80, 0x80, 0x80, 0x80, 0x80, 1],
            "malformed LEB128",
        ),
        (
            "length beyond 32 bits",
            &[5, 0xff, 0xff, 0xff, 0xff, 0x7f],
            "too large to fit",
        ),
        ("no limits", &[5, 1, 1], "truncated memory section"),
        ("no minimum", &[5, 2, 1, 0], "truncated module"),
        (
            "two memories",
            &[5, 5, 2, 0, 1, 0, 1],
            "exactly one unshared",
        ),
        ("shared memory", &[5, 4, 1, 3, 1, 2], "exactly one unshared"),
        (
            "trailing bytes",
            &[5, 4, 1, 0, 1, 7],
            "malformed or needs more than",
        ),
        (
            "minimum above the cap",
            &[5, 3, 1, 0, 20],
            "needs more than 16 pages",
        ),
    ];
    for (name, section, want) in cases {
        let e = cap_memory(&module(&[section]), 16).expect_err(name);
        assert!(e.contains(want), "{name}: {e}");
    }
    // A maximum above the cap is lowered to it; the other sections are copied unchanged.
    let m = cap_memory(
        &module(&[&[0, 1, 9], &[5, 4, 1, 1, 2, 100], &[3, 1, 0]]),
        16,
    )
    .unwrap();
    assert_eq!(m, module(&[&[0, 1, 9], &[5, 4, 1, 1, 2, 16], &[3, 1, 0]]));
}

/// A module with one memory and a custom section holding `markers` IR blobs of `room` bytes.
fn blob_module(markers: usize, room: usize) -> Vec<u8> {
    let mut m = module(&[&[5, 3, 1, 0, 1]]);
    let mut body = vec![];
    for _ in 0..markers {
        body.extend_from_slice(MAGIC);
        body.extend(vec![0xaa; 4 + room]);
    }
    let mut n = body.len() as u32;
    m.push(0);
    while n >= 0x80 {
        m.push(n as u8 | 0x80);
        n >>= 7;
    }
    m.push(n as u8);
    m.extend(body);
    m
}

#[test]
fn the_ir_is_embedded_exactly_once_and_padded() {
    let ir = ir();
    let json = ir.to_canonical_json().into_bytes();
    assert_eq!(ir_blob(&ir).unwrap(), json);
    let out = patch(&blob_module(1, CAPACITY), &ir).unwrap();
    let at = out.windows(MAGIC.len()).position(|w| w == MAGIC).unwrap() + MAGIC.len();
    assert_eq!(out[at..at + 4], (json.len() as u32).to_le_bytes());
    let data = &out[at + 4..];
    assert_eq!(data.len(), CAPACITY);
    assert_eq!(data[..json.len()], json[..]);
    assert!(
        data[json.len()..].iter().all(|b| *b == b' '),
        "old blob bytes survive"
    );
    assert!(out.starts_with(&module(&[&[5, 5, 1, 1, 1, 0x80, 0x08]])));
    assert_eq!(MAX_MEMORY_PAGES, 1024);
}

#[test]
fn runtimes_that_cannot_hold_the_ir_are_refused() {
    let ir = ir();
    for m in [&b""[..], b"\0as", b"MZ\x90\0\0\0\0\0"] {
        assert_eq!(patch(m, &ir), Err(PatchError::NotWasm));
    }
    for (m, want) in [
        (HEADER.to_vec(), "defines no memory"),
        (blob_module(0, 0), "found 0"),
        (blob_module(2, 8), "found 2"),
        (blob_module(1, CAPACITY - 1), "truncated"),
    ] {
        let e = patch(&m, &ir).expect_err(want);
        assert!(matches!(e, PatchError::Malformed(_)), "{e:?}");
        assert!(e.to_string().contains(want), "{e}");
    }
    let mut big = ir.clone();
    big.assumptions = vec!["a".repeat(CAPACITY)];
    let e = patch(&blob_module(1, CAPACITY), &big).unwrap_err();
    assert!(
        matches!(e, PatchError::TooLarge { bytes, capacity: CAPACITY } if bytes > CAPACITY),
        "{e:?}"
    );
    assert!(String::from(e).contains("holds at most 262144"));
    assert!(
        PatchError::NotWasm
            .to_string()
            .contains("not a WebAssembly module")
    );
}

/// The assertions of the test below, run in a child process that has its own environment;
/// without that environment there is nothing to check.
#[test]
fn runtime_selection_child() {
    let Ok(want) = std::env::var("CL_TEST_RUNTIME_EXPECT") else {
        return;
    };
    let got = match std::env::var("CL_TEST_RUNTIME_CALL").as_deref() {
        Ok("locate") => locate().map(|p| p.display().to_string()),
        Ok("load") => load().map(|b| format!("{} bytes", b.len())),
        _ => {
            let (ok, detail) = pin_status(&HEADER);
            if ok { Ok(detail) } else { Err(detail) }
        }
    };
    let got = match got {
        Ok(v) => format!("ok: {v}"),
        Err(e) => format!("error: {e}"),
    };
    assert!(got.contains(&want), "wanted {want:?}, got {got:?}");
}

#[test]
fn runtime_location_and_pin_come_from_the_environment() {
    let dir = std::env::temp_dir().join(format!("cl-runtime-env-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("rt.wasm");
    std::fs::write(&file, HEADER).unwrap();
    let (file, digest) = (file.display().to_string(), sha256(&HEADER));
    let wrong = "0".repeat(64);
    for (call, runtime, pin, want) in [
        ("locate", "off", "", "error: WASM backend disabled"),
        ("locate", file.as_str(), "", "rt.wasm"),
        ("load", "off", "", "error: WASM backend disabled"),
        ("load", file.as_str(), digest.as_str(), "ok: 8 bytes"),
        ("load", file.as_str(), "", "ok: 8 bytes"),
        (
            "load",
            file.as_str(),
            wrong.as_str(),
            "does not match the pinned runtime digest",
        ),
        ("status", "off", digest.as_str(), "(pinned at run time)"),
        ("status", "off", "", "NOT pinned"),
        (
            "status",
            "off",
            wrong.as_str(),
            "error: WASM runtime digest",
        ),
    ] {
        let out = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "runtime_selection_child", "--nocapture"])
            .env("CL_TEST_RUNTIME_EXPECT", want)
            .env("CL_TEST_RUNTIME_CALL", call)
            .env("CONTRACTLENS_RUNTIME_WASM", runtime)
            .env("CONTRACTLENS_RUNTIME_SHA256", pin)
            .output()
            .unwrap();
        let text = String::from_utf8_lossy(&out.stdout);
        assert!(
            out.status.success() && text.contains("1 passed"),
            "{call} {want}: {text}{}",
            String::from_utf8_lossy(&out.stderr)
        );
    }
    std::fs::remove_dir_all(&dir).ok();
}
