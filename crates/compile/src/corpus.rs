//! Input corpora for backend parity and regression fixtures (CL-NFR-09, CL-FR-24, CL-T-23,
//! CL-T-27).
//!
//! * [`edges`]: boundary inputs derived from the schema and approved domain rules (the IR's
//!   source type): integer and decimal bounds and ±1 unit, decimal scale edges, every enum case,
//!   missing vs null vs empty for each optional/nullable field, string and list lengths at and
//!   beyond their limits counted in characters (with multibyte text). Both legal and illegal
//!   inputs are produced; the interpreter decides what each one does.
//! * [`mutations`]: [`edges`] plus invalid shapes: wrong JSON types, null for non-nullable
//!   fields, missing required fields, extra keys, i64 bounds ±1, permuted and duplicated list
//!   items, non-ASCII and combining text.
//! * [`raw_inputs`]: byte-level inputs that cannot be built as a `serde_json::Value` (invalid
//!   UTF-8, lone surrogate escapes, duplicate keys, oversized numbers, trailing garbage); they
//!   go through `host::Artifact::forward_bytes` and are compared with [`interp_bytes`].
//!
//! Everything is deterministic: the same type and base input always give the same corpus.
use contractlens_core::decimal::{I64_MAX, I64_MIN, fmt_decimal, pow10};
use contractlens_core::interp::{RtError, forward_json};
use contractlens_core::ir::TransformIr;
use contractlens_core::schema::Ty;
use serde_json::{Value as J, json};

/// One generated input with a label describing which rule or mutation produced it.
#[derive(Clone, Debug, PartialEq)]
pub struct Case {
    pub label: String,
    pub input: J,
}

/// Upper bound on generated cases per call (keeps wide schemas tractable).
pub const MAX_CASES: usize = 400;

#[derive(Clone, Debug)]
enum Step {
    Key(String),
    Index(usize),
}

fn path_label(path: &[Step]) -> String {
    let mut s = String::new();
    for p in path {
        match p {
            Step::Key(k) => {
                if !s.is_empty() {
                    s.push('.');
                }
                s.push_str(k);
            }
            Step::Index(i) => s.push_str(&format!("[{i}]")),
        }
    }
    if s.is_empty() { "/".into() } else { s }
}

/// `root` with the value at `path` replaced (`Some`) or removed (`None`).
fn set_at(root: &J, path: &[Step], new: Option<J>) -> J {
    let Some((head, rest)) = path.split_first() else {
        return new.unwrap_or(J::Null);
    };
    let mut out = root.clone();
    match (head, &mut out) {
        (Step::Key(k), J::Object(m)) => {
            if rest.is_empty() {
                match new {
                    Some(v) => {
                        m.insert(k.clone(), v);
                    }
                    None => {
                        m.remove(k);
                    }
                }
            } else {
                let child = m.get(k).cloned().unwrap_or_else(|| json!({}));
                m.insert(k.clone(), set_at(&child, rest, new));
            }
        }
        (Step::Index(i), J::Array(a)) if *i < a.len() => {
            if rest.is_empty() {
                match new {
                    Some(v) => a[*i] = v,
                    None => {
                        a.remove(*i);
                    }
                }
            } else {
                a[*i] = set_at(&a[*i], rest, new);
            }
        }
        _ => {}
    }
    out
}

fn get_at<'a>(root: &'a J, path: &[Step]) -> Option<&'a J> {
    let mut cur = root;
    for p in path {
        cur = match (p, cur) {
            (Step::Key(k), J::Object(m)) => m.get(k)?,
            (Step::Index(i), J::Array(a)) => a.get(*i)?,
            _ => return None,
        };
    }
    Some(cur)
}

/// An exact JSON number from its decimal text (arbitrary precision is enabled workspace-wide).
pub fn number(text: &str) -> J {
    serde_json::from_str::<J>(text)
        .ok()
        .filter(J::is_number)
        .unwrap_or_else(|| J::String(text.to_string()))
}

/// Multibyte strings of exactly `n` characters: 2-byte, 4-byte (emoji) and combining marks.
fn multibyte(n: usize) -> Vec<(&'static str, String)> {
    vec![
        ("2-byte chars", "é".repeat(n)),
        ("emoji", "😀".repeat(n)),
        (
            "combining marks",
            "e\u{301}".repeat(n / 2) + &"a".repeat(n % 2),
        ),
    ]
}

/// A value of `ty` that is usually legal (used where the base input has nothing to mutate).
pub fn plausible(ty: &Ty) -> J {
    match ty {
        Ty::Bool => json!(true),
        Ty::Int { min, max } => {
            let v = 0i64
                .max(min.unwrap_or(i64::MIN))
                .min(max.unwrap_or(i64::MAX));
            json!(v)
        }
        t @ Ty::Decimal { scale, .. } => {
            let (lo, hi) = t.decimal_unit_bounds().unwrap_or((0, 0));
            number(&fmt_decimal(0i128.max(lo).min(hi), *scale))
        }
        Ty::Enum { values } => json!(values.first().cloned().unwrap_or_default()),
        Ty::String { min_len, .. } => json!("a".repeat((*min_len).max(1) as usize)),
        Ty::Identifier { .. } => json!("id1"),
        Ty::Date => json!("2024-02-29"),
        Ty::Timestamp { .. } => json!("2024-02-29T12:00:00Z"),
        Ty::Record { fields, .. } => {
            let mut m = serde_json::Map::new();
            for f in fields {
                if f.required && !matches!(f.ty, Ty::Opaque { .. }) {
                    m.insert(f.name.clone(), plausible(&f.ty));
                }
            }
            J::Object(m)
        }
        Ty::Vector { item, min_len, .. } => {
            J::Array((0..(*min_len).max(1)).map(|_| plausible(item)).collect())
        }
        Ty::Nullable { of } => plausible(of),
        Ty::TaggedUnion {
            discriminator,
            cases,
        } => cases
            .first()
            .and_then(|c| Ty::union_case_record(discriminator, c))
            .map_or(J::Null, |t| plausible(&t)),
        _ => J::Null,
    }
}

struct Out {
    cases: Vec<Case>,
    seen: std::collections::BTreeSet<String>,
}

impl Out {
    fn push(&mut self, label: String, input: J) {
        if self.cases.len() >= MAX_CASES {
            return;
        }
        let key = contractlens_core::value::canonical_json(&input);
        if self.seen.insert(key) {
            self.cases.push(Case { label, input });
        }
    }
}

/// Boundary values of a scalar type: (label, value, expected legal?). The legality flag is only
/// a description; expectations always come from the interpreter.
fn scalar_edges(ty: &Ty) -> Vec<(String, J)> {
    let mut v = vec![];
    match ty {
        Ty::Int { min, max } => {
            let lo = min.map(i128::from).unwrap_or(I64_MIN);
            let hi = max.map(i128::from).unwrap_or(I64_MAX);
            for (l, x) in [
                ("min", lo),
                ("min-1", lo - 1),
                ("min+1", lo + 1),
                ("max", hi),
                ("max-1", hi - 1),
                ("max+1", hi + 1),
                ("zero", 0),
                ("i64 min-1", I64_MIN - 1),
                ("i64 max+1", I64_MAX + 1),
            ] {
                v.push((l.to_string(), number(&x.to_string())));
            }
            v.push(("fraction".into(), number(&format!("{}.5", lo.max(0)))));
        }
        t @ Ty::Decimal {
            scale,
            max_fraction_digits,
            ..
        } => {
            let (lo, hi) = t.decimal_unit_bounds().unwrap_or((I64_MIN, I64_MAX));
            for (l, u) in [
                ("min", lo),
                ("min-1unit", lo - 1),
                ("max", hi),
                ("max+1unit", hi + 1),
                ("zero", 0),
            ] {
                v.push((l.to_string(), number(&fmt_decimal(u, *scale))));
            }
            // Scale edges: exactly the allowed fraction digits, and one more.
            let fd = max_fraction_digits.unwrap_or(*scale).min(*scale);
            let one = pow10(fd).unwrap_or(1);
            let legal = (hi.min(I64_MAX) / pow10(scale - fd).unwrap_or(1)).min(one + 1);
            v.push((
                format!("{fd} fraction digits"),
                number(&fmt_decimal(legal.max(0), fd)),
            ));
            let extra = if fd == 0 {
                "0.1".to_string()
            } else {
                format!("{}1", fmt_decimal(0, fd))
            };
            v.push((format!("{} fraction digits", fd + 1), number(&extra)));
            v.push((
                "decimal as string".into(),
                json!(fmt_decimal(0i128.max(lo).min(hi), *scale)),
            ));
            v.push(("exponent form".into(), number("1e2")));
        }
        Ty::Enum { values } => {
            for x in values {
                v.push((format!("enum {x}"), json!(x)));
            }
            if let Some(first) = values.first() {
                v.push(("enum case changed".into(), json!(flip_case(first))));
                v.push((
                    "enum with trailing space".into(),
                    json!(format!("{first} ")),
                ));
            }
            v.push(("enum unknown".into(), json!("__not_a_case__")));
        }
        Ty::String {
            min_len, max_len, ..
        } => {
            let n = max_len.unwrap_or((*min_len).max(8)) as usize;
            v.push(("empty".into(), json!("")));
            if *min_len > 0 {
                v.push(("min_len-1".into(), json!("a".repeat(*min_len as usize - 1))));
            }
            for (l, s) in multibyte(n) {
                v.push((format!("{n} chars ({l})"), json!(s)));
            }
            if max_len.is_some() {
                for (l, s) in multibyte(n + 1) {
                    v.push((format!("{} chars ({l})", n + 1), json!(s)));
                }
            }
            v.push(("NUL character".into(), json!("a\u{0}b")));
        }
        Ty::Identifier { max_len, .. } => {
            v.push(("empty".into(), json!("")));
            if let Some(m) = max_len {
                let m = *m as usize;
                v.push((format!("{m} chars (2-byte)"), json!("é".repeat(m))));
                v.push((
                    format!("{} chars (emoji)", m + 1),
                    json!("😀".repeat(m + 1)),
                ));
            }
        }
        Ty::Date => {
            for (l, s) in [
                ("leap day", "2024-02-29"),
                ("invalid day", "2023-02-29"),
                ("not a date", "2024-13-01"),
            ] {
                v.push((l.into(), json!(s)));
            }
        }
        Ty::Timestamp { .. } => {
            for (l, s) in [
                ("utc", "2024-02-29T23:59:59Z"),
                ("offset", "2024-03-01T01:59:59+02:00"),
                ("fraction", "2024-02-29T23:59:59.123456789Z"),
                ("no zone", "2024-02-29T23:59:59"),
            ] {
                v.push((l.into(), json!(s)));
            }
        }
        _ => {}
    }
    v
}

fn flip_case(s: &str) -> String {
    let up = s.to_uppercase();
    if up != s { up } else { s.to_lowercase() }
}

/// A JSON value of a kind incompatible with `ty`.
fn wrong_type(ty: &Ty) -> Vec<(&'static str, J)> {
    match ty {
        Ty::Bool => vec![
            ("string for bool", json!("true")),
            ("number for bool", json!(1)),
        ],
        Ty::Int { .. } | Ty::Decimal { .. } => vec![
            ("string for number", json!("12a")),
            ("bool for number", json!(false)),
            ("array for number", json!([1])),
        ],
        Ty::Enum { .. }
        | Ty::String { .. }
        | Ty::Identifier { .. }
        | Ty::Date
        | Ty::Timestamp { .. } => {
            vec![
                ("number for string", json!(42)),
                ("object for string", json!({})),
            ]
        }
        Ty::Record { .. } => vec![
            ("array for record", json!([])),
            ("string for record", json!("x")),
        ],
        Ty::TaggedUnion { .. } => vec![
            ("array for union", json!([])),
            ("string for union", json!("x")),
            ("union without a tag", json!({})),
        ],
        Ty::Nullable { of } => wrong_type(of),
        Ty::Vector { .. } => vec![
            ("object for list", json!({})),
            ("string for list", json!("x")),
        ],
        _ => vec![],
    }
}

fn walk(ty: &Ty, path: &mut Vec<Step>, base: &J, out: &mut Out, invalid: bool, depth: usize) {
    if depth > 6 {
        return;
    }
    let here = path_label(path);
    for (l, x) in scalar_edges(ty) {
        out.push(format!("{here}: {l}"), set_at(base, path, Some(x)));
    }
    if invalid {
        for (l, x) in wrong_type(ty) {
            out.push(format!("{here}: {l}"), set_at(base, path, Some(x)));
        }
    }
    match ty {
        Ty::Record { fields, closed } => {
            for f in fields {
                if matches!(f.ty, Ty::Opaque { .. }) {
                    continue;
                }
                path.push(Step::Key(f.name.clone()));
                let fl = path_label(path);
                // Presence and nullability edges (null vs missing vs empty are distinct).
                if !f.required || invalid {
                    out.push(format!("{fl}: missing"), set_at(base, path, None));
                }
                if f.nullable || invalid {
                    out.push(format!("{fl}: null"), set_at(base, path, Some(J::Null)));
                }
                // Mutate inside the field's current value, or a plausible one if it is absent.
                let cur = match get_at(base, path) {
                    Some(J::Null) | None => {
                        let b = set_at(base, path, Some(plausible(&f.ty)));
                        walk(&f.ty, path, &b, out, invalid, depth + 1);
                        path.pop();
                        continue;
                    }
                    Some(_) => base,
                };
                walk(&f.ty, path, cur, out, invalid, depth + 1);
                path.pop();
            }
            if invalid {
                let mut extra = get_at(base, path).cloned().unwrap_or_else(|| json!({}));
                if let J::Object(m) = &mut extra {
                    m.insert("__extra__".into(), json!(1));
                    out.push(
                        format!(
                            "{here}: extra key ({})",
                            if *closed { "closed" } else { "open" }
                        ),
                        set_at(base, path, Some(extra)),
                    );
                }
            }
        }
        Ty::Vector {
            item,
            min_len,
            max_len,
            unique,
        } => {
            let cur: Vec<J> = get_at(base, path)
                .and_then(J::as_array)
                .cloned()
                .unwrap_or_default();
            let filler = cur.first().cloned().unwrap_or_else(|| plausible(item));
            let sized = |n: usize| -> J {
                J::Array(
                    (0..n)
                        .map(|i| cur.get(i).cloned().unwrap_or_else(|| filler.clone()))
                        .collect(),
                )
            };
            let mut lens = vec![("min_len".to_string(), *min_len as usize)];
            if *min_len > 0 {
                lens.push(("min_len-1".into(), *min_len as usize - 1));
            }
            if let Some(m) = max_len {
                lens.push(("max_len".into(), *m as usize));
                lens.push(("max_len+1".into(), *m as usize + 1));
            }
            for (l, n) in lens {
                if n <= 64 {
                    out.push(
                        format!("{here}: {l} ({n} items)"),
                        set_at(base, path, Some(sized(n))),
                    );
                }
            }
            if cur.len() >= 2 {
                let mut rev = cur.clone();
                rev.reverse();
                out.push(
                    format!("{here}: permuted"),
                    set_at(base, path, Some(J::Array(rev))),
                );
            }
            if invalid {
                if !cur.is_empty() || *unique {
                    let mut dup = cur.clone();
                    dup.push(filler.clone());
                    dup.push(filler.clone());
                    out.push(
                        format!("{here}: duplicate items"),
                        set_at(base, path, Some(J::Array(dup))),
                    );
                }
                let mut withnull = cur.clone();
                withnull.push(J::Null);
                out.push(
                    format!("{here}: null item"),
                    set_at(base, path, Some(J::Array(withnull))),
                );
            }
            // Mutate the first item in place.
            let b = if cur.is_empty() {
                set_at(base, path, Some(J::Array(vec![filler])))
            } else {
                base.clone()
            };
            path.push(Step::Index(0));
            walk(item, path, &b, out, invalid, depth + 1);
            path.pop();
        }
        Ty::Nullable { of } => {
            out.push(format!("{here}: null"), set_at(base, path, Some(J::Null)));
            walk(of, path, base, out, invalid, depth + 1);
        }
        // Every case in turn, each with its own field edges, and a tag outside the closed set.
        Ty::TaggedUnion {
            discriminator,
            cases,
        } => {
            for t in cases
                .iter()
                .filter_map(|c| Ty::union_case_record(discriminator, c))
            {
                let b = set_at(base, path, Some(plausible(&t)));
                walk(&t, path, &b, out, invalid, depth + 1);
            }
            if invalid && let Some(c) = cases.first() {
                let mut v = Ty::union_case_record(discriminator, c)
                    .map_or_else(|| json!({}), |t| plausible(&t));
                v[discriminator.as_str()] = json!("__undeclared_tag__");
                out.push(
                    format!("{here}: undeclared tag"),
                    set_at(base, path, Some(v)),
                );
            }
        }
        _ => {}
    }
}

/// Rule-derived boundary inputs of `ty`, each obtained from the legal `base` by changing one
/// field (CL-FR-24 synthetic edge fixtures).
pub fn edges(ty: &Ty, base: &J) -> Vec<Case> {
    let mut out = Out {
        cases: vec![],
        seen: Default::default(),
    };
    walk(ty, &mut vec![], base, &mut out, false, 0);
    out.cases
}

/// [`edges`] plus invalid shapes and type confusion (CL-NFR-09 invalid payloads).
pub fn mutations(ty: &Ty, base: &J) -> Vec<Case> {
    let mut out = Out {
        cases: vec![],
        seen: Default::default(),
    };
    walk(ty, &mut vec![], base, &mut out, true, 0);
    for (l, x) in [
        ("top level: array", json!([base.clone()])),
        ("top level: null", J::Null),
        ("top level: string", json!("x")),
        ("top level: empty object", json!({})),
    ] {
        out.push(l.to_string(), x);
    }
    out.cases
}

/// Byte-level inputs that are not representable as a `serde_json::Value`, plus a few valid
/// encodings that a host could mangle (BOM, escapes).
pub fn raw_inputs(base: &J) -> Vec<(String, Vec<u8>)> {
    let b = serde_json::to_vec(base).unwrap_or_default();
    let mut v: Vec<(String, Vec<u8>)> = vec![
        ("empty input".into(), vec![]),
        ("invalid UTF-8".into(), b"{\"a\":\"\xff\xfe\"}".to_vec()),
        (
            "lone surrogate escape".into(),
            br#"{"a":"\ud800"}"#.to_vec(),
        ),
        (
            "escaped surrogate pair".into(),
            br#"{"a":"\ud83d\ude00"}"#.to_vec(),
        ),
        (
            "oversized number".into(),
            format!("{{\"a\":1{}}}", "0".repeat(400)).into_bytes(),
        ),
        ("huge exponent".into(), br#"{"a":1e999999}"#.to_vec()),
        (
            "deep nesting".into(),
            ("[".repeat(200) + &"]".repeat(200)).into_bytes(),
        ),
        ("truncated".into(), b[..b.len() / 2].to_vec()),
    ];
    let mut bom = vec![0xef, 0xbb, 0xbf];
    bom.extend_from_slice(&b);
    v.push(("UTF-8 BOM".into(), bom));
    let mut trailing = b.clone();
    trailing.extend_from_slice(b" x");
    v.push(("trailing garbage".into(), trailing));
    if let J::Object(m) = base
        && let Some((k, x)) = m.iter().next()
    {
        // Duplicate key: the last occurrence wins in both paths (same serde_json).
        let dup = format!(
            "{{{}:{},{}}}",
            serde_json::to_string(k).unwrap_or_default(),
            serde_json::to_string(x).unwrap_or_default(),
            String::from_utf8_lossy(&b[1..b.len() - 1])
        );
        v.push(("duplicate key".into(), dup.into_bytes()));
    }
    v
}

/// Typed envelope of the reference interpreter: `{"ok": ...}` or `{"error": {code, at, message}}`.
pub fn envelope(r: Result<J, RtError>) -> J {
    match r {
        Ok(y) => json!({"ok": y}),
        Err(e) => json!({"error": {"code": e.code, "at": e.at, "message": e.message}}),
    }
}

/// What the interpreter path gives for raw input bytes: the same serde_json configuration as the
/// runtime module parses them, and a parse failure is the typed `E_INPUT` error.
pub fn interp_bytes(ir: &TransformIr, bytes: &[u8]) -> J {
    match serde_json::from_slice::<J>(bytes) {
        Ok(x) => envelope(forward_json(ir, &x)),
        Err(e) => json!({"error": {"code": "E_INPUT", "at": "", "message": e.to_string()}}),
    }
}

/// One call of an artifact export with the interpreter's envelope for it.
#[derive(Clone, Debug, PartialEq)]
pub struct BackendCase {
    /// `forward`, `backward`, `lens_get` or `lens_put`.
    pub func: &'static str,
    pub label: String,
    /// The JSON the export receives (for lens calls: the ABI payload object).
    pub input: J,
    /// Interpreter envelope (`{"ok": ...}` or `{"error": {...}}`).
    pub expect: J,
    /// Whether the case can be issued through the generated wrappers' public API (lens calls
    /// without `now` cannot: the wrappers always fill in the current time).
    pub wrapper: bool,
}

/// Fixed creation time of generated lens snapshots (Unix seconds).
pub const LENS_T0: i64 = 1_700_000_000;
/// Version of generated lens snapshots.
pub const LENS_VERSION: u64 = 3;

fn case(func: &'static str, label: String, input: J, expect: J, wrapper: bool) -> BackendCase {
    BackendCase {
        func,
        label,
        input,
        expect,
        wrapper,
    }
}

/// Differential cases for `ir`: every `inputs` value and its [`mutations`] through forward;
/// for bijective mappings the inverse on every legal output and on mutated targets; for lenses
/// get/put on legal samples plus tampered, stale, wrong-version, expired, missing, malformed and
/// other-entity snapshots. `inputs` should contain legal samples (and witness inputs). At most
/// `max` cases are returned (inputs first, then mutations), deterministically.
pub fn backend_cases(ir: &TransformIr, inputs: &[J], max: usize) -> Vec<BackendCase> {
    use contractlens_core::interp::{backward_json, lens_get_json, lens_put_json};
    let lens = ir.complement.is_some();
    let mut out: Vec<BackendCase> = vec![];
    let mut seen = std::collections::BTreeSet::new();
    let mut push = |out: &mut Vec<BackendCase>, c: BackendCase| {
        if out.len() < max
            && seen.insert(format!(
                "{}:{}",
                c.func,
                contractlens_core::value::canonical_json(&c.input)
            ))
        {
            out.push(c);
        }
    };
    let legal: Vec<J> = inputs
        .iter()
        .filter(|x| forward_json(ir, x).is_ok())
        .cloned()
        .collect();
    // Forward: given inputs, then mutations of the first few legal ones.
    for (i, x) in inputs.iter().enumerate() {
        let e = envelope(forward_json(ir, x));
        push(
            &mut out,
            case("forward", format!("input {i}"), x.clone(), e, true),
        );
    }
    let bases: Vec<J> = if legal.is_empty() {
        vec![plausible(&ir.source)]
    } else {
        legal.iter().take(3).cloned().collect()
    };
    // Leave room for inverse and lens cases.
    let fwd_cap = if ir.inverse.is_some() {
        max * 6 / 10
    } else {
        max
    };
    for (bi, b) in bases.iter().enumerate() {
        for m in mutations(&ir.source, b) {
            if out.len() >= fwd_cap {
                break;
            }
            let e = envelope(forward_json(ir, &m.input));
            push(
                &mut out,
                case(
                    "forward",
                    format!("base {bi}: {}", m.label),
                    m.input,
                    e,
                    true,
                ),
            );
        }
    }
    if ir.inverse.is_some() && !lens {
        let mut targets = vec![];
        for c in out.clone() {
            if c.func == "forward"
                && let Some(y) = c.expect.get("ok")
            {
                targets.push(y.clone());
            }
        }
        for (i, y) in targets.iter().enumerate() {
            let input = json!({"target": y});
            let e = envelope(backward_json(ir, y, None));
            push(
                &mut out,
                case("backward", format!("target {i}"), input, e, true),
            );
        }
        if let Some(y) = targets.first() {
            for m in mutations(&ir.target, y) {
                let e = envelope(backward_json(ir, &m.input, None));
                push(
                    &mut out,
                    case(
                        "backward",
                        format!("target: {}", m.label),
                        json!({"target": m.input}),
                        e,
                        true,
                    ),
                );
            }
        }
    }
    if lens {
        let ttl = ir.complement.as_ref().and_then(|c| c.ttl_seconds);
        let get = |src: &J, version: J, created: J| json!({"source": src, "version": version, "createdAt": created});
        let mut snaps: Vec<(J, J)> = vec![]; // (view, token) per legal sample
        for (i, x) in legal.iter().enumerate() {
            let p = get(x, json!(LENS_VERSION), json!(LENS_T0));
            let r = lens_get_json(ir, &p);
            if let Ok(v) = &r {
                snaps.push((v["view"].clone(), v["snapshot"].clone()));
            }
            push(
                &mut out,
                case("lens_get", format!("sample {i}"), p, envelope(r), true),
            );
        }
        if let Some(x) = legal.first() {
            for (l, p) in [
                (
                    "version missing",
                    json!({"source": x, "createdAt": LENS_T0}),
                ),
                ("version negative", get(x, json!(-1), json!(LENS_T0))),
                ("version string", get(x, json!("3"), json!(LENS_T0))),
                (
                    "createdAt fraction",
                    get(x, json!(LENS_VERSION), number("1.5")),
                ),
                (
                    "source missing",
                    json!({"version": LENS_VERSION, "createdAt": LENS_T0}),
                ),
            ] {
                let e = envelope(lens_get_json(ir, &p));
                push(&mut out, case("lens_get", l.to_string(), p, e, false));
            }
            for m in mutations(&ir.source, x).into_iter().take(60) {
                let p = get(&m.input, json!(LENS_VERSION), json!(LENS_T0));
                let e = envelope(lens_get_json(ir, &p));
                push(
                    &mut out,
                    case("lens_get", format!("source: {}", m.label), p, e, true),
                );
            }
        }
        let put = |view: &J, snap: J, ev: J, now: J| json!({"view": view, "snapshot": snap, "expectedVersion": ev, "now": now});
        let now_ok = json!(LENS_T0 + 1);
        for (i, (view, token)) in snaps.iter().enumerate() {
            let p = put(view, token.clone(), json!(LENS_VERSION), now_ok.clone());
            let e = envelope(lens_put_json(ir, &p));
            push(
                &mut out,
                case("lens_put", format!("get-put {i}"), p, e, true),
            );
        }
        if let Some((view, token)) = snaps.first() {
            let tok = token.as_str().unwrap_or("").to_string();
            let tampered = {
                // Flip the last hex digit of the integrity hash.
                let mut t = tok.clone();
                if let Some(pos) = t.rfind("\"}") {
                    let c = t.as_bytes()[pos - 1];
                    let r = if c == b'0' { '1' } else { '0' };
                    t.replace_range(pos - 1..pos, &r.to_string());
                }
                t
            };
            let other_ir = tok.replacen("\"irDigest\":\"sha256:", "\"irDigest\":\"sha256:0", 1);
            let mut cases = vec![
                (
                    "no expectedVersion",
                    put(view, token.clone(), J::Null, now_ok.clone()),
                    true,
                ),
                (
                    "wrong expectedVersion",
                    put(view, token.clone(), json!(LENS_VERSION + 1), now_ok.clone()),
                    true,
                ),
                (
                    "missing snapshot",
                    put(view, J::Null, json!(LENS_VERSION), now_ok.clone()),
                    true,
                ),
                (
                    "tampered snapshot",
                    put(view, json!(tampered), json!(LENS_VERSION), now_ok.clone()),
                    true,
                ),
                (
                    "snapshot of another mapping revision",
                    put(view, json!(other_ir), json!(LENS_VERSION), now_ok.clone()),
                    true,
                ),
                (
                    "malformed snapshot",
                    put(
                        view,
                        json!("{not json"),
                        json!(LENS_VERSION),
                        now_ok.clone(),
                    ),
                    true,
                ),
                (
                    "snapshot object instead of token",
                    put(
                        view,
                        serde_json::from_str::<J>(&tok).unwrap_or(J::Null),
                        json!(LENS_VERSION),
                        now_ok.clone(),
                    ),
                    false,
                ),
                (
                    "missing now",
                    put(view, token.clone(), json!(LENS_VERSION), J::Null),
                    false,
                ),
                (
                    "view missing",
                    json!({"snapshot": token, "expectedVersion": LENS_VERSION, "now": LENS_T0 + 1}),
                    false,
                ),
            ];
            if let Some(ttl) = ttl {
                cases.push((
                    "expired snapshot",
                    put(
                        view,
                        token.clone(),
                        json!(LENS_VERSION),
                        json!(LENS_T0 + ttl as i64 + 1),
                    ),
                    true,
                ));
                cases.push((
                    "snapshot at its TTL",
                    put(
                        view,
                        token.clone(),
                        json!(LENS_VERSION),
                        json!(LENS_T0 + ttl as i64),
                    ),
                    true,
                ));
            }
            if let Some((_, other)) = snaps.iter().find(|(_, t)| t != token) {
                cases.push((
                    "snapshot of another entity",
                    put(view, other.clone(), json!(LENS_VERSION), now_ok.clone()),
                    true,
                ));
            }
            for (l, p, w) in cases {
                let e = envelope(lens_put_json(ir, &p));
                push(&mut out, case("lens_put", l.to_string(), p, e, w));
            }
            for m in mutations(&ir.target, view).into_iter().take(80) {
                let p = put(&m.input, token.clone(), json!(LENS_VERSION), now_ok.clone());
                let e = envelope(lens_put_json(ir, &p));
                push(
                    &mut out,
                    case("lens_put", format!("view: {}", m.label), p, e, true),
                );
            }
        }
    }
    out
}

/// Every JSON number literal in `v` (their exact text).
fn numbers(v: &J, out: &mut Vec<String>) {
    match v {
        J::Number(n) => out.push(n.to_string()),
        J::Array(a) => a.iter().for_each(|x| numbers(x, out)),
        J::Object(m) => m.values().for_each(|x| numbers(x, out)),
        _ => {}
    }
}

/// Whether the generated Python wrapper sends `input` as the same JSON value: integers are exact
/// `int`s and fractions are `Decimal`s re-emitted in plain notation, so only exponent notation
/// changes the text.
pub fn python_representable(input: &J) -> bool {
    let mut n = vec![];
    numbers(input, &mut n);
    n.iter().all(|t| !t.contains(['e', 'E']))
}

/// Type shape of the JS wrapper's exact encoder for a value of `ty` (see `wrappers::js_shape`).
#[derive(Clone, Copy, PartialEq)]
enum Shape {
    Int,
    Dec,
    Other,
}

fn safe_int(text: &str) -> bool {
    text.parse::<i64>()
        .is_ok_and(|v| v.unsigned_abs() < (1u64 << 53))
}

/// The value the generated JS wrapper must be given so that it sends exactly `v` (integers beyond
/// 2^53 at integer-typed positions become decimal strings, decimals at decimal-typed positions
/// become exact strings), or `None` when no JS value encodes to `v`.
fn js_in(v: &J, ty: Option<&Ty>) -> Option<J> {
    let shape = match ty {
        Some(Ty::Int { .. }) => Shape::Int,
        Some(Ty::Decimal { .. }) => Shape::Dec,
        _ => Shape::Other,
    };
    match v {
        J::Number(n) => {
            let t = n.to_string();
            if safe_int(&t) {
                Some(v.clone())
            } else if shape == Shape::Int && t.parse::<i128>().is_ok() {
                Some(J::String(t))
            } else if shape == Shape::Dec {
                // Sent as a JSON string; the runtime parses decimal strings and numbers alike.
                Some(J::String(t))
            } else {
                None
            }
        }
        // A digit string at an integer position would be re-encoded as a number.
        J::String(s)
            if shape == Shape::Int
                && !s.is_empty()
                && s.trim_start_matches('-')
                    .chars()
                    .all(|c| c.is_ascii_digit()) =>
        {
            None
        }
        J::Array(a) => {
            let item = match ty {
                Some(Ty::Vector { item, .. }) => Some(item.as_ref()),
                _ => None,
            };
            a.iter()
                .map(|x| js_in(x, item))
                .collect::<Option<Vec<_>>>()
                .map(J::Array)
        }
        J::Object(m) => {
            let fields = match ty {
                Some(Ty::Record { fields, .. }) => Some(fields),
                _ => None,
            };
            let mut o = serde_json::Map::new();
            for (k, x) in m {
                let fty = fields
                    .and_then(|f| f.iter().find(|f| &f.name == k))
                    .map(|f| &f.ty);
                o.insert(k.clone(), js_in(x, fty)?);
            }
            Some(J::Object(o))
        }
        other => Some(other.clone()),
    }
}

/// The JS wrapper's rendering of a result value of `ty`: decimals as exact strings, integers
/// beyond 2^53 as decimal strings.
fn js_out(v: &J, ty: Option<&Ty>) -> J {
    match (v, ty) {
        (J::Number(n), Some(Ty::Decimal { .. })) => J::String(n.to_string()),
        (J::Number(n), _) => {
            let t = n.to_string();
            if safe_int(&t) {
                v.clone()
            } else {
                J::String(t)
            }
        }
        (J::Array(a), _) => {
            let item = match ty {
                Some(Ty::Vector { item, .. }) => Some(item.as_ref()),
                _ => None,
            };
            J::Array(a.iter().map(|x| js_out(x, item)).collect())
        }
        (J::Object(m), _) => {
            let fields = match ty {
                Some(Ty::Record { fields, .. }) => Some(fields),
                _ => None,
            };
            J::Object(
                m.iter()
                    .map(|(k, x)| {
                        let fty = fields
                            .and_then(|f| f.iter().find(|f| &f.name == k))
                            .map(|f| &f.ty);
                        (k.clone(), js_out(x, fty))
                    })
                    .collect(),
            )
        }
        _ => v.clone(),
    }
}

/// A backend case as the JS wrapper sees it: `(input, expected envelope)` in JS form, or `None`
/// when the input has no exact JS representation.
pub fn js_case(ir: &TransformIr, c: &BackendCase) -> Option<(J, J)> {
    let (src, tgt) = (Some(&ir.source), Some(&ir.target));
    let member = |k: &str, ty: Option<&Ty>, o: &mut serde_json::Map<String, J>| -> Option<()> {
        if let Some(x) = c.input.get(k) {
            o.insert(k.to_string(), js_in(x, ty)?);
        }
        Some(())
    };
    let mut o = serde_json::Map::new();
    let input = match c.func {
        "forward" => js_in(&c.input, src)?,
        "backward" => {
            member("target", tgt, &mut o)?;
            J::Object(o)
        }
        "lens_get" => {
            member("source", src, &mut o)?;
            member("version", None, &mut o)?;
            member("createdAt", None, &mut o)?;
            J::Object(o)
        }
        "lens_put" => {
            member("view", tgt, &mut o)?;
            member("snapshot", None, &mut o)?;
            member("expectedVersion", None, &mut o)?;
            member("now", None, &mut o)?;
            J::Object(o)
        }
        _ => return None,
    };
    let expect = match c.expect.get("ok") {
        Some(y) => {
            let ok = match c.func {
                "forward" => js_out(y, tgt),
                "lens_get" => json!({"view": js_out(&y["view"], tgt), "snapshot": y["snapshot"]}),
                _ => js_out(y, src),
            };
            json!({ "ok": ok })
        }
        None => c.expect.clone(),
    };
    Some((input, expect))
}

#[cfg(test)]
mod tests {
    use super::*;
    use contractlens_core::schema::Field;

    fn ty() -> Ty {
        Ty::Record {
            closed: true,
            fields: vec![
                Field::new(
                    "n",
                    Ty::Int {
                        min: Some(0),
                        max: Some(10),
                    },
                    true,
                    false,
                ),
                Field::new(
                    "s",
                    Ty::String {
                        min_len: 0,
                        max_len: Some(3),
                        pattern: None,
                        format: None,
                        charset: None,
                    },
                    false,
                    true,
                ),
                Field::new(
                    "e",
                    Ty::Enum {
                        values: vec!["a".into(), "b".into()],
                    },
                    true,
                    false,
                ),
            ],
        }
    }

    #[test]
    fn edges_cover_bounds_enums_presence_and_multibyte_lengths() {
        let base = json!({"n": 5, "s": "x", "e": "a"});
        let c = edges(&ty(), &base);
        let has = |label: &str, v: J| {
            assert!(
                c.iter().any(|x| x.label == label && x.input == v),
                "missing {label}: {v}"
            );
        };
        has("n: max+1", json!({"n": 11, "s": "x", "e": "a"}));
        has("n: min-1", json!({"n": -1, "s": "x", "e": "a"}));
        has("e: enum b", json!({"n": 5, "s": "x", "e": "b"}));
        has("s: missing", json!({"n": 5, "e": "a"}));
        has("s: null", json!({"n": 5, "s": null, "e": "a"}));
        has(
            "s: 4 chars (emoji)",
            json!({"n": 5, "s": "😀😀😀😀", "e": "a"}),
        );
        has(
            "s: 3 chars (2-byte chars)",
            json!({"n": 5, "s": "ééé", "e": "a"}),
        );
        // Required fields are not removed by the legal-edge generator.
        assert!(!c.iter().any(|x| x.label == "n: missing"));
        // Deterministic.
        assert_eq!(c, edges(&ty(), &base));
    }

    #[test]
    fn mutations_add_invalid_shapes() {
        let base = json!({"n": 5, "s": "x", "e": "a"});
        let m = mutations(&ty(), &base);
        for l in [
            "n: missing",
            "n: null",
            "n: string for number",
            "/: extra key (closed)",
            "n: i64 max+1",
            "top level: array",
        ] {
            assert!(m.iter().any(|x| x.label == l), "missing {l}");
        }
        assert!(m.len() <= MAX_CASES);
        let i64p1 = m.iter().find(|x| x.label == "n: i64 max+1").unwrap();
        assert_eq!(i64p1.input["n"].to_string(), "9223372036854775808");
    }

    #[test]
    fn raw_inputs_are_not_all_json() {
        let r = raw_inputs(&json!({"a": 1, "b": "x"}));
        let bad = r
            .iter()
            .filter(|(_, b)| serde_json::from_slice::<J>(b).is_err())
            .count();
        assert!(bad >= 6, "{bad}");
        let dup = &r.iter().find(|(l, _)| l == "duplicate key").unwrap().1;
        assert!(serde_json::from_slice::<J>(dup).is_ok());
    }
}
