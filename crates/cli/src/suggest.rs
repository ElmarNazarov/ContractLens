//! Deterministic mapping draft (no model). Field names and types propose candidate
//! expressions; every suggestion is a draft that the type checker and the verifier judge,
//! and that a reviewer must approve. Model-backed suggestions are opt-in via the AI worker.
use contractlens_core::schema::{Field, Ty};

fn norm(s: &str) -> String {
    s.chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect::<String>()
        .to_ascii_lowercase()
}

fn tokens(s: &str) -> Vec<String> {
    let mut out = vec![];
    let mut cur = String::new();
    let mut prev_lower = false;
    for c in s.chars() {
        if (!c.is_ascii_alphanumeric() || (c.is_ascii_uppercase() && prev_lower)) && !cur.is_empty()
        {
            out.push(std::mem::take(&mut cur).to_ascii_lowercase());
        }
        if c.is_ascii_alphanumeric() {
            cur.push(c);
        }
        prev_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
    }
    if !cur.is_empty() {
        out.push(cur.to_ascii_lowercase());
    }
    out
}

const SYNONYMS: &[(&str, &str)] = &[
    ("id", "key"),
    ("id", "ref"),
    ("amount", "total"),
    ("state", "status"),
    ("qty", "quantity"),
    ("price", "cost"),
];

fn similarity(a: &str, b: &str) -> u32 {
    if norm(a) == norm(b) {
        return 100;
    }
    let ta = tokens(a);
    let tb = tokens(b);
    let mut score = 0;
    for x in &ta {
        for y in &tb {
            if x == y {
                score += 30;
            } else if SYNONYMS
                .iter()
                .any(|(p, q)| (p == x && q == y) || (p == y && q == x))
            {
                score += 20;
            }
        }
    }
    score.min(90)
}

fn yaml_str(s: &str) -> String {
    serde_json::to_string(s).expect("string")
}

fn expr_for(src: &Field, tgt: &Field) -> Option<(String, String)> {
    let f = format!("{{op: field, path: {}}}", yaml_str(&src.name));
    let e = match (&src.ty, &tgt.ty) {
        (a, b) if a == b => (f, "same type".to_string()),
        (Ty::Int { .. }, Ty::Int { .. }) | (Ty::Bool, Ty::Bool) => {
            (f, "same kind; ranges are checked by target validity".into())
        }
        (Ty::Decimal { scale: s, .. }, Ty::Decimal { scale: t, .. }) if t >= s => {
            (f, "decimal widened to target scale".into())
        }
        (Ty::Decimal { scale: s, .. }, Ty::Decimal { scale: t, .. }) => (
            format!("{{op: rescale, value: {f}, scale: {t}, rounding: exact}}"),
            format!(
                "scale {s} -> {t}: 'exact' fails on inexact values; choose a rounding only with an approved loss policy"
            ),
        ),
        (Ty::Decimal { scale, .. }, Ty::Int { .. }) => {
            let minor = ["cents", "minor", "mg", "units"]
                .iter()
                .any(|k| tgt.name.to_ascii_lowercase().contains(k));
            let k = if minor { 2.max(*scale.min(&2)) } else { 0 };
            (
                format!("{{op: exact_minor_units, value: {f}, scale: {k}}}"),
                format!("decimal to integer minor units (scale {k}); confirm the unit"),
            )
        }
        (Ty::Int { .. }, Ty::Decimal { scale, .. }) => {
            let minor = ["cents", "minor"]
                .iter()
                .any(|k| src.name.to_ascii_lowercase().contains(k));
            if minor {
                (
                    format!("{{op: from_minor_units, value: {f}, scale: {scale}}}"),
                    "integer minor units to decimal; confirm the unit".into(),
                )
            } else {
                (f, "integer widened to decimal".into())
            }
        }
        (Ty::Enum { values: a }, Ty::Enum { values: b }) => {
            let mut cases = vec![];
            for v in a {
                let hit = b.iter().find(|w| norm(w) == norm(v));
                match hit {
                    Some(w) => cases.push(format!("{}: {}", yaml_str(v), yaml_str(w))),
                    None => cases.push(format!(
                        "{}: {}  # TODO: no target value matches",
                        yaml_str(v),
                        yaml_str(&b[0])
                    )),
                }
            }
            (
                format!("\n    op: map_enum\n    value: {f}\n    cases:\n      {}", cases.join("\n      ")),
                "enum mapping by name; unmatched cases need a decision (collision check will flag merges)".into(),
            )
        }
        (s, t) if s.is_stringy() && t.is_stringy() => {
            (f, "string-like copy; target constraints are checked".into())
        }
        (s, t) if t.is_stringy() && s.is_numeric() => (
            format!("{{op: to_string, value: {f}}}"),
            "number rendered as text (runtime-only, proofs become UNKNOWN)".into(),
        ),
        _ => return None,
    };
    Some(e)
}

/// Draft YAML for mapping `src` (entity type) to `tgt`.
pub fn draft(source_ref: &str, target_ref: &str, src: &Ty, tgt: &Ty) -> String {
    let (Ty::Record { fields: sf, .. }, Ty::Record { fields: tf, .. }) = (src, tgt) else {
        return format!(
            "# source and target entities must be records\napiVersion: contractlens.io/v1\nsource: {source_ref}\ntarget: {target_ref}\nmode: preserve_selected\nmapping: {{}}\n"
        );
    };
    let mut lines = vec![
        "# Draft generated deterministically (no model). Every line is a suggestion: run"
            .to_string(),
        "# `contractlens check` and `contractlens verify`, then review before approval."
            .to_string(),
        "apiVersion: contractlens.io/v1".to_string(),
        format!("source: {source_ref}"),
        format!("target: {target_ref}"),
        "mode: preserve_selected".to_string(),
    ];
    let ids: Vec<String> = sf
        .iter()
        .filter(|f| f.annotations.identity || matches!(f.ty, Ty::Identifier { .. }))
        .map(|f| yaml_str(&f.name))
        .collect();
    lines.push(format!("preserve: [{}]", ids.join(", ")));
    lines.push("mapping:".into());
    for t in tf {
        let best = sf
            .iter()
            .map(|s| (similarity(&s.name, &t.name), s))
            .filter(|(sc, _)| *sc >= 30)
            .max_by_key(|(sc, s)| (*sc, std::cmp::Reverse(s.name.clone())));
        match best.and_then(|(sc, s)| expr_for(s, t).map(|e| (sc, s, e))) {
            Some((sc, s, (expr, why))) => {
                lines.push(format!(
                    "  # {} <- {} (name score {sc}): {why}",
                    t.name, s.name
                ));
                lines.push(format!("  {}: {expr}", yaml_str(&t.name)));
            }
            None => {
                let req = if t.required { "required" } else { "optional" };
                lines.push(format!(
                    "  # TODO {} ({req}, {}): no compatible source field found",
                    t.name,
                    t.ty.kind_name()
                ));
            }
        }
    }
    lines.join("\n") + "\n"
}
