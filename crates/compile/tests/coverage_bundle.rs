//! Bundle and archive verification fails closed (CL-FR-25, CL-T-24, CL-NFR-18): every
//! malformed, truncated, oversized, hidden or re-signed content is refused with its reason.
use contractlens_compile::{bundle, zipfile};
use contractlens_core::value::canonical_json;
use serde_json::{Value as J, json};
use std::collections::BTreeMap;

type Entries = Vec<(String, Vec<u8>)>;

fn entries(v: &[(&str, &str)]) -> Entries {
    v.iter()
        .map(|(n, d)| (n.to_string(), d.as_bytes().to_vec()))
        .collect()
}

fn rd32(b: &[u8], i: usize) -> usize {
    u32::from_le_bytes(b[i..i + 4].try_into().unwrap()) as usize
}

fn put(b: &mut [u8], i: usize, v: &[u8]) {
    b[i..i + v.len()].copy_from_slice(v);
}

/// A valid archive with the entries `a.txt` and `b.txt`, the offset of its central directory,
/// of the second central entry and of the end record.
fn archive() -> (Vec<u8>, usize, usize, usize) {
    let z = zipfile::write(&entries(&[("a.txt", "hello"), ("b.txt", "world!")])).unwrap();
    let e = z.len() - 22;
    let cd = rd32(&z, e + 16);
    (z, cd, cd + 46 + 5, e)
}

#[test]
fn malformed_archives_are_refused_with_the_reason() {
    let (z, cd, cd2, e) = archive();
    let loc2 = rd32(&z, cd2 + 42);
    let ff = [0xffu8; 4];
    type Edit = Vec<(usize, Vec<u8>)>;
    let cases: Vec<(&str, Edit, &str)> = vec![
        ("end record", vec![(e, vec![0])], "trailing comment"),
        ("disk number", vec![(e + 4, vec![1])], "multi-disk"),
        ("central disk", vec![(e + 6, vec![1])], "multi-disk"),
        (
            "entry counts",
            vec![(e + 8, vec![1])],
            "inconsistent entry count",
        ),
        (
            "too many entries",
            vec![(e + 8, vec![1, 2]), (e + 10, vec![1, 2])],
            "513 entries (limit 512)",
        ),
        ("central length", vec![(e + 12, vec![0])], "does not end"),
        ("central offset", vec![(e + 16, vec![0])], "does not end"),
        (
            "central signature",
            vec![(cd, vec![0])],
            "bad central directory",
        ),
        (
            "more entries than records",
            vec![(e + 8, vec![3]), (e + 10, vec![3])],
            "bad central directory",
        ),
        (
            "fewer entries than records",
            vec![(e + 8, vec![1]), (e + 10, vec![1])],
            "unexpected data",
        ),
        ("encrypted", vec![(cd + 8, vec![1])], "encrypted"),
        (
            "data descriptor",
            vec![(cd + 8, vec![8])],
            "data descriptors",
        ),
        ("compressed", vec![(cd + 10, vec![8])], "only stored"),
        ("sizes differ", vec![(cd + 24, vec![9])], "only stored"),
        (
            "zip64 size",
            vec![(cd + 20, ff.to_vec()), (cd + 24, ff.to_vec())],
            "ZIP64",
        ),
        ("zip64 offset", vec![(cd + 42, ff.to_vec())], "ZIP64"),
        (
            "central name length",
            vec![(cd + 28, vec![0xff, 0xff])],
            "truncated",
        ),
        (
            "name is not UTF-8",
            vec![(cd + 46, vec![0xff])],
            "not UTF-8",
        ),
        (
            "overlapping entries",
            vec![(cd2 + 42, vec![0])],
            "overlapping or hidden",
        ),
        (
            "local signature",
            vec![(0, vec![0])],
            "bad local header for 'a.txt'",
        ),
        (
            "local name length",
            vec![(26, vec![0xff, 0xff])],
            "truncated",
        ),
        (
            "local name",
            vec![(30, vec![b'x'])],
            "headers disagree for 'a.txt'",
        ),
        (
            "local checksum",
            vec![(14, vec![0, 0, 0, 0])],
            "headers disagree",
        ),
        ("local size", vec![(18, vec![4])], "headers disagree"),
        ("local method", vec![(8, vec![8])], "headers disagree"),
        (
            "local extra length",
            vec![(28, vec![0xff, 0xff])],
            "truncated",
        ),
        (
            "payload of the second entry",
            vec![(loc2 + 35, vec![b'W'])],
            "CRC mismatch for 'b.txt'",
        ),
    ];
    for (name, edits, want) in cases {
        let mut b = z.clone();
        for (at, v) in edits {
            put(&mut b, at, &v);
        }
        let err = zipfile::read(&b).expect_err(name);
        assert!(err.contains(want), "{name}: {err}");
    }
    for small in [&z[..0], &z[..21]] {
        assert!(zipfile::read(small).unwrap_err().contains("not a ZIP"));
    }
    // Bytes between the last entry and the central directory belong to no entry.
    let mut hidden = z.clone();
    hidden.insert(cd, b'!');
    put(&mut hidden, e + 1 + 16, &((cd + 1) as u32).to_le_bytes());
    let err = zipfile::read(&hidden).unwrap_err();
    assert!(err.contains("unexpected data"), "{err}");
}

/// Exhaustive over a small archive: no truncation is accepted, and a changed byte is either
/// refused or (metadata that is not used) leaves every name and content unchanged.
#[test]
fn truncations_and_byte_changes_never_alter_accepted_content() {
    let (z, _, _, _) = archive();
    let want = zipfile::read(&z).unwrap();
    for n in 0..z.len() {
        assert!(zipfile::read(&z[..n]).is_err(), "prefix of {n} bytes");
    }
    for i in 0..z.len() {
        for flip in [0x01u8, 0x80, 0xff] {
            let mut b = z.clone();
            b[i] ^= flip;
            if let Ok(got) = zipfile::read(&b) {
                assert_eq!(got, want, "byte {i} ^ {flip:#x}");
            }
        }
    }
}

#[test]
fn archive_size_limits_are_inclusive() {
    let empty = zipfile::write(&[]).unwrap();
    assert_eq!(zipfile::read(&empty).unwrap(), vec![]);
    let many: Entries = (0..=zipfile::MAX_ENTRIES)
        .map(|i| (format!("f{i:04}"), vec![]))
        .collect();
    let at = zipfile::write(&many[..zipfile::MAX_ENTRIES]).unwrap();
    assert_eq!(zipfile::read(&at).unwrap().len(), zipfile::MAX_ENTRIES);
    let over = zipfile::write(&many).unwrap();
    assert!(zipfile::read(&over).unwrap_err().contains("limit 512"));
    let big = vec![(
        "big".to_string(),
        vec![0u8; zipfile::MAX_TOTAL as usize + 1],
    )];
    let e = zipfile::read(&zipfile::write(&big).unwrap()).unwrap_err();
    assert!(e.contains("exceeds 67108864 bytes"), "{e}");
}

#[test]
fn manifest_schema_keywords_are_enforced() {
    let ok = |s: J, v: J| bundle::validate_schema(&s, &v, "").unwrap_or_else(|e| panic!("{e}"));
    let bad = |s: J, v: J, want: &str| {
        let e = bundle::validate_schema(&s, &v, "").expect_err(&format!("{s} accepted {v}"));
        assert!(e.contains(want), "{s} {v}: {e}");
    };
    // A non-object schema states nothing; a malformed or unknown `type` admits nothing.
    ok(json!(true), json!(1));
    bad(json!({"type": 5}), json!(1), "expected");
    bad(
        json!({"type": "date"}),
        json!("2024-01-01"),
        "expected date",
    );
    for (ty, yes, no) in [
        ("object", json!({}), json!([])),
        ("array", json!([]), json!({})),
        ("string", json!("x"), json!(1)),
        ("boolean", json!(false), json!(0)),
        ("null", json!(null), json!(false)),
        ("integer", json!(-3), json!(1.5)),
        ("integer", json!(u64::MAX), json!("1")),
        ("number", json!(1.5), json!("1.5")),
    ] {
        ok(json!({"type": ty}), yes);
        bad(json!({"type": ty}), no, &format!("expected {ty}"));
    }
    bad(
        json!({"type": ["string", "null"]}),
        json!(1),
        "expected string or null",
    );
    ok(json!({"const": "a"}), json!("a"));
    bad(json!({"const": "a"}), json!("b"), "expected \"a\"");
    ok(json!({"enum": ["a", 1]}), json!(1));
    bad(json!({"enum": ["a", 1]}), json!(2), "is not one of");
    // Characters, not bytes.
    bad(json!({"minLength": 2}), json!("\u{e9}"), "shorter than 2");
    ok(json!({"minLength": 2}), json!("\u{e9}\u{e9}"));
    ok(json!({"minLength": 2}), json!(7));
    bad(json!({"minimum": 1}), json!(0), "below 1");
    ok(json!({"minimum": 1}), json!(1));
    ok(json!({"minimum": 1}), json!("not a number"));
    bad(
        json!({"required": ["a"]}),
        json!({"b": 1}),
        "missing required member 'a'",
    );
    ok(json!({"required": ["a"]}), json!([1]));
    let closed = json!({"properties": {"a": {"type": "string"}}, "additionalProperties": false});
    bad(closed.clone(), json!({"b": 1}), "unexpected member 'b'");
    bad(closed, json!({"a": 1}), "manifest /a: expected string");
    ok(json!({"additionalProperties": true}), json!({"b": 1}));
    let typed = json!({"additionalProperties": {"type": "integer"}});
    ok(typed.clone(), json!({"b": 1}));
    bad(typed, json!({"b": "1"}), "manifest /b: expected integer");
    let items = json!({"items": {"type": "integer"}});
    ok(items.clone(), json!([1, 2]));
    bad(items, json!([1, "2"]), "manifest /1: expected integer");
}

#[test]
fn unsafe_paths_are_refused() {
    let long = "a".repeat(256);
    for (p, want) in [
        ("", "empty or too long"),
        (long.as_str(), "empty or too long"),
        ("/etc/passwd", "absolute"),
        ("a\\b", "backslash"),
        ("C:evil", "drive"),
        ("a\u{7}", "control character"),
        ("a//b", "segment"),
        ("./a", "segment"),
        ("a/../../b", "segment"),
        ("dir/", "segment"),
        ("a.", "ends with '.'"),
        ("dir /f", "ends with '.' or space"),
        ("nul", "reserved device name"),
        ("x/Com1.txt", "reserved device name"),
    ] {
        let e = bundle::safe_path(p).expect_err(p);
        assert!(
            e.starts_with("unsafe path") && e.contains(want),
            "{p:?}: {e}"
        );
    }
    let max = "a".repeat(255);
    for p in ["a", "dir/f.json", "..a/b", "console.txt", max.as_str()] {
        bundle::safe_path(p).unwrap_or_else(|e| panic!("{e}"));
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn keys_are_decoded_strictly() {
    let hex64 = "07".repeat(32);
    let k = bundle::signing_key_from_hex(&format!(" {hex64}\n")).unwrap();
    let pk = hex(&k.verifying_key().to_bytes());
    assert_eq!(
        bundle::verifying_key_from_hex(&pk).unwrap(),
        k.verifying_key()
    );
    for (text, want) in [("zz", "not hex"), ("0707", "must be 32 bytes")] {
        let e = bundle::signing_key_from_hex(text).expect_err(text);
        assert!(e.contains(want), "{e}");
        let e = bundle::verifying_key_from_hex(text).expect_err(text);
        assert!(e.contains(want), "{e}");
    }
    // About half of all 32-byte strings are not the encoding of a curve point.
    let bad = (0u8..=255)
        .find_map(|b| bundle::verifying_key_from_hex(&hex(&[b; 32])).err())
        .expect("some encoding is not a point");
    assert!(bad.contains("invalid public key"), "{bad}");
    let (a, b) = (
        bundle::generate_key().unwrap(),
        bundle::generate_key().unwrap(),
    );
    assert_ne!(a.to_bytes(), b.to_bytes());
    assert_eq!(bundle::key_id(&k.verifying_key()).len(), 16);
}

fn input(name: &str, files: Entries) -> bundle::BundleInput<'_> {
    bundle::BundleInput {
        name,
        ir_digest: "sha256:ir",
        verdict: Some("verified"),
        provenance: BTreeMap::from([("solver".to_string(), "z3".to_string())]),
        sections: bundle::Sections {
            versions: json!({"product": "1", "compiler": "1", "semantics": "1", "ir": "1",
                "abi": 1, "runtime": null, "solver": null}),
            schemas: json!([]),
            policy_refs: json!([]),
            approvals: json!([]),
            tests: json!({"witnessFixtures": 0, "userFixtures": null, "differential": null}),
            backend_checks: json!([]),
            stale: false,
            stale_reason: None,
            unverified: false,
        },
        files,
    }
}

fn key(b: u8) -> bundle::SigningKey {
    bundle::SigningKey::from_bytes(&[b; 32])
}

fn export(k: Option<&bundle::SigningKey>) -> Vec<u8> {
    bundle::export(
        input("t", entries(&[("b.json", "{}"), ("a/x.json", "[1]")])),
        k,
    )
    .unwrap()
}

/// Re-pack `zip` after `edit` changed its entries (checksums and layout are valid again).
fn repack(zip: &[u8], edit: impl FnOnce(&mut Entries)) -> Vec<u8> {
    let mut e = zipfile::read(zip).unwrap();
    edit(&mut e);
    zipfile::write(&e).unwrap()
}

fn with_manifest(zip: &[u8], edit: impl FnOnce(&mut J)) -> Vec<u8> {
    repack(zip, |e| {
        let m = e.iter_mut().find(|(n, _)| n == bundle::MANIFEST).unwrap();
        let mut v: J = serde_json::from_slice(&m.1).unwrap();
        edit(&mut v);
        m.1 = canonical_json(&v).into_bytes();
    })
}

fn set(e: &mut Entries, name: &str, b: &[u8]) {
    e.iter_mut().find(|(n, _)| n == name).unwrap().1 = b.to_vec();
}

#[test]
fn export_refuses_reserved_duplicate_and_unsafe_files() {
    for (files, want) in [
        (entries(&[("manifest.json", "{}")]), "reserved"),
        (entries(&[("manifest.sig", "")]), "reserved"),
        (entries(&[("A.txt", ""), ("a.txt", "")]), "duplicate path"),
        (entries(&[("../up", "")]), "unsafe path"),
    ] {
        let e = bundle::export(input("t", files), None).unwrap_err();
        assert!(e.contains(want), "{want}: {e}");
    }
    let e = bundle::export(input("", vec![]), None).unwrap_err();
    assert!(e.contains("manifest /name: shorter than 1"), "{e}");
}

#[test]
fn unsigned_bundles_are_accepted_only_when_no_signature_is_required() {
    let z = export(None);
    let v = bundle::verify(&z, &[], false).unwrap();
    assert_eq!(
        (v.signed_by.clone(), v.untrusted_signer.clone()),
        (None, None)
    );
    assert_eq!(v.file("a/x.json"), Some(&b"[1]"[..]));
    assert_eq!(v.file("missing"), None);
    assert_eq!(v.manifest.files.len(), 2);
    let e = bundle::verify(&z, &[key(1).verifying_key()], true).unwrap_err();
    assert_eq!(e, "bundle is not signed");
}

#[test]
fn signer_trust_is_reported_exactly() {
    let k = key(1);
    let (pk, other) = (k.verifying_key(), key(2).verifying_key());
    let z = export(Some(&k));
    let id = bundle::key_id(&pk);
    for required in [false, true] {
        let v = bundle::verify(&z, &[other, pk], required).unwrap();
        assert_eq!((v.signed_by, v.untrusted_signer), (Some(id.clone()), None));
    }
    let v = bundle::verify(&z, &[other], false).unwrap();
    assert_eq!((v.signed_by, v.untrusted_signer), (None, Some(id.clone())));
    let e = bundle::verify(&z, &[other], true).unwrap_err();
    assert!(e.contains(&format!("untrusted key {id}")), "{e}");
    let e = bundle::verify(&z, &[], true).unwrap_err();
    assert!(e.contains("no trusted keys configured"), "{e}");
}

#[test]
fn tampered_bundles_are_refused_with_the_reason() {
    let plain = export(None);
    let signed = export(Some(&key(1)));
    let sig = |b: &[u8]| repack(&signed, |e| set(e, bundle::SIGNATURE, b));
    let cases: Vec<(&str, Vec<u8>, &str)> = vec![
        (
            "no manifest",
            repack(&plain, |e| e.retain(|(n, _)| n != bundle::MANIFEST)),
            "no manifest.json",
        ),
        (
            "manifest text",
            repack(&plain, |e| set(e, bundle::MANIFEST, b"{")),
            "manifest is not JSON",
        ),
        (
            "kind",
            with_manifest(&plain, |m| m["kind"] = json!("x/v2")),
            "manifest /kind",
        ),
        (
            "unknown member",
            with_manifest(&plain, |m| m["extra"] = json!(1)),
            "unexpected member 'extra'",
        ),
        (
            "whitespace",
            repack(&plain, |e| {
                let m = e.iter_mut().find(|(n, _)| n == bundle::MANIFEST);
                m.unwrap().1.push(b' ');
            }),
            "not in canonical form",
        ),
        (
            "case-insensitive duplicate",
            repack(&plain, |e| e.push(("B.JSON".into(), vec![]))),
            "duplicate entry 'B.JSON'",
        ),
        (
            "path traversal",
            repack(&plain, |e| e.push(("../evil".into(), vec![]))),
            "unsafe path",
        ),
        (
            "unlisted file",
            repack(&plain, |e| e.push(("extra.txt".into(), vec![]))),
            "'extra.txt' is not listed",
        ),
        (
            "missing file",
            repack(&plain, |e| e.retain(|(n, _)| n != "b.json")),
            "'b.json' listed in the manifest is missing",
        ),
        (
            "changed file",
            repack(&plain, |e| set(e, "b.json", b"[]")),
            "digest mismatch for 'b.json'",
        ),
        (
            "wrong size",
            with_manifest(&plain, |m| m["files"][1]["size"] = json!(3)),
            "digest mismatch for 'b.json'",
        ),
        (
            "unsafe listed path",
            with_manifest(&plain, |m| m["files"][1]["path"] = json!("../b.json")),
            "unsafe path",
        ),
        (
            "signature without a declared signer",
            repack(&plain, |e| e.push((bundle::SIGNATURE.into(), vec![]))),
            "do not match",
        ),
        (
            "signature removed",
            repack(&signed, |e| e.retain(|(n, _)| n != bundle::SIGNATURE)),
            "do not match",
        ),
        ("signature text", sig(b"xyz"), "signature is not hex"),
        ("signature length", sig(b"00ff"), "must be 64 bytes"),
        (
            "signature value",
            sig("00".repeat(64).as_bytes()),
            "does not match the manifest",
        ),
        (
            "manifest changed after signing",
            with_manifest(&signed, |m| m["name"] = json!("other")),
            "does not match the manifest",
        ),
        (
            "signer key",
            with_manifest(&signed, |m| m["signer"]["publicKey"] = json!("zz")),
            "public key is not hex",
        ),
        (
            "signer swapped",
            with_manifest(&signed, |m| {
                m["signer"]["publicKey"] = json!(hex(&key(2).verifying_key().to_bytes()))
            }),
            "does not match the manifest",
        ),
    ];
    let trusted = [key(1).verifying_key(), key(2).verifying_key()];
    for (name, z, want) in cases {
        let e = bundle::verify(&z, &trusted, false).expect_err(name);
        assert!(e.contains(want), "{name}: {e}");
    }
}
