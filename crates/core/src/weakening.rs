//! Contract-weakening diff between two mapping revisions (CL-FR-27, CL-T-26; §8.3 "no silent
//! contract relaxation").
//!
//! A mapping's contract is what its proofs promise: the legal source domain, the target
//! validity domain, the preserved projection (with its approved equivalences and tolerances),
//! the declared invariants and preserved relations R(x, f(x)),
//! the declared loss and the retained complement. [`diff`] lists every change of a revision
//! that makes that promise weaker than the previously approved one, so an approval can require
//! a domain reviewer for it. Changes to the transformation itself are not listed: they are
//! re-proved against the contract. The exception is `join`: its declared loss and match bound
//! are promises of the author that no proof covers (the operation is runtime-only), so a new or
//! looser one is listed.
//!
//! The comparison is deliberately conservative: a change whose direction cannot be decided
//! (an unparsable bound, a domain rule that is both widened and narrowed, any change of mode)
//! counts as a weakening. Over-reporting asks for one more review; under-reporting would let a
//! relaxation pass silently.
use crate::decimal::parse_decimal;
use crate::dsl::{ComplementMode, DomainRule, Expr, MappingSpec, Mode, Relation};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

/// What kind of weakening a revision introduces.
#[derive(Clone, Copy, Debug, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[serde(rename_all = "snake_case")]
pub enum WeakeningKind {
    /// The mapping mode changed (any change: modes are not totally ordered by strength).
    ModeChanged,
    /// A path is no longer in the preserved projection.
    PreserveRemoved,
    /// An equivalence now treats values as equal that were distinguished before.
    EquivalenceWidened,
    /// A numeric tolerance was added or raised.
    ToleranceWidened,
    /// A preserved path is no longer related to a target path (`to`).
    RelationRemoved,
    /// A preserved path is related to another target path, or in another way.
    RelationChanged,
    /// A declared semantic invariant was removed.
    InvariantRemoved,
    /// The expression of a declared invariant changed (whether it got weaker is not decided).
    InvariantChanged,
    /// A source domain rule was added or narrowed (less input is covered by the proof).
    DomainNarrowed,
    /// A target domain rule was added or narrowed.
    TargetDomainNarrowed,
    /// The loss of a path was declared allowed.
    LossAllowed,
    /// A path whose loss was prohibited is no longer prohibited.
    ProhibitionRemoved,
    /// Complement storage was enabled by the loss policy.
    ComplementEnabled,
    /// A source path is newly retained in the complement.
    ComplementFieldAdded,
    /// Retaining sensitive (PII) fields in the complement was allowed.
    ComplementSensitiveAllowed,
    /// The complement is kept longer than before (or without expiry).
    ComplementRetentionExtended,
    /// A `join` declares a loss that was not approved before, or a stricter match bound (more
    /// inputs fail with `E_JOIN_BOUND`).
    JoinLossDeclared,
}

impl WeakeningKind {
    pub fn as_str(&self) -> &'static str {
        match self {
            WeakeningKind::ModeChanged => "mode_changed",
            WeakeningKind::PreserveRemoved => "preserve_removed",
            WeakeningKind::EquivalenceWidened => "equivalence_widened",
            WeakeningKind::ToleranceWidened => "tolerance_widened",
            WeakeningKind::RelationRemoved => "relation_removed",
            WeakeningKind::RelationChanged => "relation_changed",
            WeakeningKind::InvariantRemoved => "invariant_removed",
            WeakeningKind::InvariantChanged => "invariant_changed",
            WeakeningKind::DomainNarrowed => "domain_narrowed",
            WeakeningKind::TargetDomainNarrowed => "target_domain_narrowed",
            WeakeningKind::LossAllowed => "loss_allowed",
            WeakeningKind::ProhibitionRemoved => "prohibition_removed",
            WeakeningKind::ComplementEnabled => "complement_enabled",
            WeakeningKind::ComplementFieldAdded => "complement_field_added",
            WeakeningKind::ComplementSensitiveAllowed => "complement_sensitive_allowed",
            WeakeningKind::ComplementRetentionExtended => "complement_retention_extended",
            WeakeningKind::JoinLossDeclared => "join_loss_declared",
        }
    }
}

/// One weakening: its kind, the JSON pointer of the DSL element and a human description.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct Weakening {
    pub kind: WeakeningKind,
    /// JSON pointer into the mapping document (`/preserve/status`, `/domain/amount`, ...).
    pub at: String,
    pub detail: String,
}

fn esc(p: &str) -> String {
    p.replace('~', "~0").replace('/', "~1")
}

fn mode_name(m: Mode) -> &'static str {
    match m {
        Mode::PreserveSelected => "preserve_selected",
        Mode::Bijective => "bijective",
        Mode::Lens => "lens",
        Mode::ExplicitLoss => "explicit_loss",
    }
}

/// Compare two exact decimal strings; None when either does not parse.
fn cmp_decimal(a: &str, b: &str) -> Option<std::cmp::Ordering> {
    let (ua, sa) = parse_decimal(a).ok()?;
    let (ub, sb) = parse_decimal(b).ok()?;
    let s = sa.max(sb);
    let ua = crate::decimal::rescale_exact(ua, sa, s)?;
    let ub = crate::decimal::rescale_exact(ub, sb, s)?;
    Some(ua.cmp(&ub))
}

/// Keys of `new` that restrict the domain more than `old` does (all set keys when `old` is
/// absent). A bound that cannot be compared counts as narrowed.
fn narrowed_keys(old: Option<&DomainRule>, new: &DomainRule) -> Vec<&'static str> {
    let none = DomainRule::default();
    let old = old.unwrap_or(&none);
    let mut out = vec![];
    let lower = |n: &Option<String>, o: &Option<String>| match (n, o) {
        (None, _) => false,
        (Some(_), None) => true,
        // A higher lower bound narrows; an incomparable one is taken to narrow.
        (Some(n), Some(o)) => cmp_decimal(n, o).is_none_or(|c| c == std::cmp::Ordering::Greater),
    };
    let upper = |n: &Option<String>, o: &Option<String>| match (n, o) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(n), Some(o)) => cmp_decimal(n, o).is_none_or(|c| c == std::cmp::Ordering::Less),
    };
    if lower(&new.min, &old.min) {
        out.push("min");
    }
    if upper(&new.max, &old.max) {
        out.push("max");
    }
    let smaller = |n: Option<u32>, o: Option<u32>| match (n, o) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(n), Some(o)) => n < o,
    };
    let larger = |n: Option<u32>, o: Option<u32>| match (n, o) {
        (None, _) => false,
        (Some(_), None) => true,
        (Some(n), Some(o)) => n > o,
    };
    if smaller(new.max_fraction_digits, old.max_fraction_digits) {
        out.push("maxFractionDigits");
    }
    match (&new.values, &old.values) {
        (Some(_), None) => out.push("values"),
        (Some(n), Some(o)) if o.iter().any(|v| !n.contains(v)) => out.push("values"),
        _ => {}
    }
    if larger(new.min_items, old.min_items) {
        out.push("minItems");
    }
    if smaller(new.max_items, old.max_items) {
        out.push("maxItems");
    }
    if smaller(new.max_len, old.max_len) {
        out.push("maxLen");
    }
    if new.closed && !old.closed {
        out.push("closed");
    }
    if smaller(new.decimal_scale, old.decimal_scale) {
        out.push("decimalScale");
    }
    // Minor-unit bounds are compared as exact amounts; without a usable scale they cannot be
    // compared, which counts as narrowed.
    let minor = |v: Option<i64>, scale: Option<u32>| {
        v.map(|v| match scale.and_then(|s| i32::try_from(s).ok()) {
            Some(s) if (0..=38).contains(&s) => {
                crate::decimal::fmt_decimal(i128::from(v), s as u32)
            }
            _ => "incomparable".to_string(),
        })
    };
    if lower(
        &minor(new.min_minor, new.decimal_scale),
        &minor(old.min_minor, old.decimal_scale),
    ) {
        out.push("minMinor");
    }
    if upper(
        &minor(new.max_minor, new.decimal_scale),
        &minor(old.max_minor, old.decimal_scale),
    ) {
        out.push("maxMinor");
    }
    if new.not_null && !old.not_null {
        out.push("notNull");
    }
    if new.required && !old.required {
        out.push("required");
    }
    out
}

/// Preserved paths with their equivalence classes and tolerance.
fn preserve_map(s: &MappingSpec) -> BTreeMap<String, (Option<Vec<Vec<String>>>, Option<String>)> {
    s.preserve
        .iter()
        .map(|i| {
            let p = i.spec();
            (p.path, (p.equiv, p.tolerance))
        })
        .collect()
}

/// Declared relations: source path -> (target path, relation), with the default spelled out.
fn relation_map(s: &MappingSpec) -> BTreeMap<String, (String, Relation)> {
    s.preserve
        .iter()
        .filter_map(|i| {
            let p = i.spec();
            let to = p.to?;
            Some((p.path, (to, p.relation.unwrap_or(Relation::Exact))))
        })
        .collect()
}

/// Value pairs (a < b) that the classes treat as equal.
fn merged_pairs(classes: &Option<Vec<Vec<String>>>) -> BTreeSet<(String, String)> {
    let mut out = BTreeSet::new();
    for c in classes.iter().flatten() {
        for (i, a) in c.iter().enumerate() {
            for b in &c[i + 1..] {
                if a != b {
                    let (x, y) = if a < b { (a, b) } else { (b, a) };
                    out.insert((x.clone(), y.clone()));
                }
            }
        }
    }
    out
}

/// The joins of a mapping by location: declared loss, match bound, whether unmatched left
/// items are kept.
fn joins(s: &MappingSpec) -> BTreeMap<String, (String, u32, bool)> {
    fn go(e: &Expr, at: &str, out: &mut BTreeMap<String, (String, u32, bool)>) {
        if let Expr::Join {
            loss,
            max_matches,
            keep_unmatched,
            ..
        } = e
        {
            out.insert(
                at.to_string(),
                (loss.clone(), *max_matches, *keep_unmatched),
            );
        }
        for (k, c) in e.children() {
            go(c, &format!("{at}{k}"), out);
        }
    }
    let mut out = BTreeMap::new();
    for (base, m) in [
        ("/mapping", Some(&s.mapping)),
        ("/inverse", s.inverse.as_ref()),
    ] {
        for (k, e) in m.into_iter().flatten() {
            go(e, &format!("{base}/{}", esc(k)), &mut out);
        }
    }
    out
}

/// Everything `next` weakens compared with `prev`, the last approved revision of the same
/// mapping. With no previous approval every approved assumption of `next` (equivalence,
/// tolerance, domain rule, allowed loss, complement) is listed.
pub fn diff(prev: Option<&MappingSpec>, next: &MappingSpec) -> Vec<Weakening> {
    let mut out = vec![];
    let mut push = |kind: WeakeningKind, at: String, detail: String| {
        out.push(Weakening { kind, at, detail });
    };
    if let Some(p) = prev
        && p.mode != next.mode
    {
        push(
            WeakeningKind::ModeChanged,
            "/mode".into(),
            format!(
                "mode changed from {} to {}",
                mode_name(p.mode),
                mode_name(next.mode)
            ),
        );
    }

    // Preserved projection.
    let before = prev.map(preserve_map).unwrap_or_default();
    let after = preserve_map(next);
    if let Some(p) = prev
        && matches!(next.mode, Mode::PreserveSelected | Mode::Lens)
    {
        for path in before.keys().chain(p.loss_policy.prohibited.iter()) {
            if !after.contains_key(path) && !next.loss_policy.prohibited.contains(path) {
                push(
                    WeakeningKind::PreserveRemoved,
                    format!("/preserve/{}", esc(path)),
                    format!("'{path}' is no longer preserved"),
                );
            }
        }
    }
    for (path, (equiv, tol)) in &after {
        let (old_equiv, old_tol) = before.get(path).cloned().unwrap_or((None, None));
        let old_pairs = merged_pairs(&old_equiv);
        let widened: Vec<String> = merged_pairs(equiv)
            .into_iter()
            .filter(|pair| !old_pairs.contains(pair))
            .map(|(a, b)| format!("{a} = {b}"))
            .collect();
        if !widened.is_empty() {
            push(
                WeakeningKind::EquivalenceWidened,
                format!("/preserve/{}", esc(path)),
                format!("'{path}' treats as equal: {}", widened.join(", ")),
            );
        }
        if let Some(t) = tol {
            let raised = match &old_tol {
                None => true,
                Some(o) => cmp_decimal(t, o).is_none_or(|c| c == std::cmp::Ordering::Greater),
            };
            if raised {
                push(
                    WeakeningKind::ToleranceWidened,
                    format!("/preserve/{}", esc(path)),
                    match &old_tol {
                        None => format!("'{path}' accepts a tolerance of {t}"),
                        Some(o) => format!("'{path}' tolerance raised from {o} to {t}"),
                    },
                );
            }
        }
    }

    // Declared relations and invariants. Adding one strengthens the contract. Whether a changed
    // one is weaker is not decidable in general, so every change is listed.
    if let Some(p) = prev {
        let new = relation_map(next);
        for (path, old) in relation_map(p) {
            let at = format!("/preserve/{}", esc(&path));
            match new.get(&path) {
                None => push(
                    WeakeningKind::RelationRemoved,
                    at,
                    format!("'{path}' is no longer related to '{}'", old.0),
                ),
                Some(n) if *n != old => push(
                    WeakeningKind::RelationChanged,
                    at,
                    format!("the relation of '{path}' to '{}' changed", old.0),
                ),
                Some(_) => {}
            }
        }
        let find = |name: &str| -> Option<&Expr> {
            let inv = next.invariants.iter().find(|i| i.name.trim() == name)?;
            Some(&inv.expr)
        };
        for inv in &p.invariants {
            let name = inv.name.trim();
            // The same statement under another name promises the same.
            if next.invariants.iter().any(|i| i.expr == inv.expr) {
                continue;
            }
            let at = format!("/invariants/{}", esc(name));
            if find(name).is_some() {
                push(
                    WeakeningKind::InvariantChanged,
                    at,
                    format!("invariant '{name}' changed"),
                );
            } else {
                push(
                    WeakeningKind::InvariantRemoved,
                    at,
                    format!("invariant '{name}' is no longer declared"),
                );
            }
        }
    }

    // Source and target domains.
    for (rules, old_rules, base, kind) in [
        (
            &next.domain,
            prev.map(|p| &p.domain),
            "/domain",
            WeakeningKind::DomainNarrowed,
        ),
        (
            &next.target_domain,
            prev.map(|p| &p.target_domain),
            "/targetDomain",
            WeakeningKind::TargetDomainNarrowed,
        ),
    ] {
        for (path, rule) in rules {
            let keys = narrowed_keys(old_rules.and_then(|o| o.get(path)), rule);
            if !keys.is_empty() {
                push(
                    kind,
                    format!("{base}/{}", esc(path)),
                    format!("'{path}' restricted by {}", keys.join(", ")),
                );
            }
        }
    }

    // Loss policy.
    let none = Vec::new();
    let old_allow = prev.map_or(&none, |p| &p.loss_policy.allow);
    for a in &next.loss_policy.allow {
        if !old_allow.contains(a) {
            push(
                WeakeningKind::LossAllowed,
                format!("/lossPolicy/allow/{}", esc(a)),
                format!("losing '{a}' is allowed"),
            );
        }
    }
    if let Some(p) = prev {
        for a in &p.loss_policy.prohibited {
            if !next.loss_policy.prohibited.contains(a) {
                push(
                    WeakeningKind::ProhibitionRemoved,
                    format!("/lossPolicy/prohibited/{}", esc(a)),
                    format!("losing '{a}' is no longer prohibited"),
                );
            }
        }
    }

    // Complement.
    let was_enabled = prev.is_some_and(|p| p.loss_policy.complement == ComplementMode::Enabled);
    if next.loss_policy.complement == ComplementMode::Enabled && !was_enabled {
        push(
            WeakeningKind::ComplementEnabled,
            "/lossPolicy/complement".into(),
            "complement storage is enabled".into(),
        );
    }
    if let Some(c) = &next.complement {
        let old = prev.and_then(|p| p.complement.as_ref());
        for f in &c.fields {
            if !old.is_some_and(|o| o.fields.contains(f)) {
                push(
                    WeakeningKind::ComplementFieldAdded,
                    format!("/complement/fields/{}", esc(f)),
                    format!("'{f}' is retained in the complement"),
                );
            }
        }
        if c.allow_sensitive && !old.is_some_and(|o| o.allow_sensitive) {
            push(
                WeakeningKind::ComplementSensitiveAllowed,
                "/complement/allowSensitive".into(),
                "sensitive fields may be retained in the complement".into(),
            );
        }
        if let Some(o) = old {
            let extended = match (o.ttl_seconds, c.ttl_seconds) {
                (Some(_), None) => true,
                (Some(a), Some(b)) => b > a,
                (None, _) => false,
            };
            if extended {
                push(
                    WeakeningKind::ComplementRetentionExtended,
                    "/complement/ttlSeconds".into(),
                    match c.ttl_seconds {
                        Some(b) => format!("complement retention extended to {b} s"),
                        None => "complement retention no longer expires".into(),
                    },
                );
            }
        }
    }

    // Joins: a declared loss is an approved assumption, not a proved property.
    let before = prev.map(joins).unwrap_or_default();
    for (at, (loss, max, keep)) in joins(next) {
        let detail = match before.get(&at) {
            None => format!("a join drops items: {loss}"),
            Some((l, _, _)) if *l != loss => format!("the declared loss changed to: {loss}"),
            Some((_, _, true)) if !keep => "unmatched left items are no longer kept".into(),
            Some((_, m, _)) if *m > max => {
                format!("the bound on matches per item is lowered from {m} to {max}")
            }
            _ => continue,
        };
        push(WeakeningKind::JoinLossDeclared, at, detail);
    }
    out.sort_by(|a, b| (a.at.as_str(), a.kind).cmp(&(b.at.as_str(), b.kind)));
    out.dedup();
    out
}

#[cfg(all(test, feature = "yaml"))]
mod tests {
    use super::*;
    use crate::limits::Limits;

    fn spec(extra: &str) -> MappingSpec {
        let text = format!(
            "apiVersion: contractlens.io/v1\nname: m\nsource: a#A\ntarget: b#B\n{extra}\nmapping:\n  x: {{op: field, path: x}}\n"
        );
        crate::dsl::parse_mapping(&text, &Limits::for_mappings())
            .unwrap_or_else(|d| panic!("{text}: {d:?}"))
            .0
    }

    fn kinds(w: &[Weakening]) -> Vec<WeakeningKind> {
        w.iter().map(|x| x.kind).collect()
    }

    #[test]
    fn identical_contracts_weaken_nothing() {
        let a = spec("mode: preserve_selected\npreserve: [x, {path: s, equiv: [[a, b]]}]");
        assert!(diff(Some(&a), &a).is_empty());
    }

    #[test]
    fn a_first_version_lists_every_approved_assumption() {
        let n = spec(
            "mode: explicit_loss\npreserve: [{path: s, equiv: [[a, b]]}, {path: n, tolerance: '0.01'}]\ndomain: {n: {min: '0'}}\ntargetDomain: {y: {maxLen: 3}}\nlossPolicy: {allow: [z], complement: enabled}\ncomplement: {fields: [z], allowSensitive: true}",
        );
        let k = kinds(&diff(None, &n));
        for want in [
            WeakeningKind::EquivalenceWidened,
            WeakeningKind::ToleranceWidened,
            WeakeningKind::DomainNarrowed,
            WeakeningKind::TargetDomainNarrowed,
            WeakeningKind::LossAllowed,
            WeakeningKind::ComplementEnabled,
            WeakeningKind::ComplementFieldAdded,
            WeakeningKind::ComplementSensitiveAllowed,
        ] {
            assert!(k.contains(&want), "{want:?} missing from {k:?}");
        }
        assert!(!k.contains(&WeakeningKind::ModeChanged), "{k:?}");
        // A plain first version without assumptions weakens nothing.
        assert!(diff(None, &spec("mode: preserve_selected\npreserve: [x]")).is_empty());
    }

    #[test]
    fn adding_or_merging_an_equivalence_is_a_weakening() {
        let a = spec("mode: preserve_selected\npreserve: [x, s]");
        let b = spec("mode: preserve_selected\npreserve: [x, {path: s, equiv: [[paid, void]]}]");
        let w = diff(Some(&a), &b);
        assert_eq!(kinds(&w), vec![WeakeningKind::EquivalenceWidened], "{w:?}");
        assert_eq!(w[0].at, "/preserve/s");
        assert!(w[0].detail.contains("paid = void"), "{w:?}");
        let c = spec(
            "mode: preserve_selected\npreserve: [x, {path: s, equiv: [[paid, void, refunded]]}]",
        );
        let w = diff(Some(&b), &c);
        assert_eq!(kinds(&w), vec![WeakeningKind::EquivalenceWidened]);
        assert!(
            !w[0].detail.contains("paid = void"),
            "only new pairs: {w:?}"
        );
        // Splitting a class is a strengthening.
        assert!(diff(Some(&c), &b).is_empty());
        assert!(diff(Some(&b), &a).is_empty());
    }

    #[test]
    fn closing_a_record_and_minor_unit_bounds_are_narrowings() {
        let d = |r: &str| {
            spec(&format!(
                "mode: preserve_selected\npreserve: [x]\ndomain: {{n: {r}}}"
            ))
        };
        let narrowed = |old: &str, new: &str| {
            let w = diff(Some(&d(old)), &d(new));
            assert!(
                w.iter().all(|w| w.kind == WeakeningKind::DomainNarrowed),
                "{w:?}"
            );
            !w.is_empty()
        };
        assert!(narrowed(
            "{required: true}",
            "{required: true, closed: true}"
        ));
        assert!(!narrowed("{closed: true}", "{closed: true}"));
        assert!(!narrowed(
            "{required: true, closed: true}",
            "{required: true}"
        ));
        let base = "{decimalScale: 2, minMinor: 0, maxMinor: 10000}";
        assert!(!narrowed(base, base));
        assert!(!narrowed(
            base,
            "{decimalScale: 2, minMinor: -5, maxMinor: 10001}"
        ));
        // The same amounts written at a finer scale are not narrower.
        assert!(!narrowed(
            base,
            "{decimalScale: 3, minMinor: 0, maxMinor: 100000}"
        ));
        for tighter in [
            "{decimalScale: 1, minMinor: 0, maxMinor: 1000}",
            "{decimalScale: 2, minMinor: 1, maxMinor: 10000}",
            "{decimalScale: 2, minMinor: 0, maxMinor: 9999}",
            // 10000 thousandths are only 10.000, not 100.00.
            "{decimalScale: 3, minMinor: 0, maxMinor: 10000}",
        ] {
            assert!(narrowed(base, tighter), "{tighter}");
        }
        assert!(narrowed(
            "{required: true}",
            "{required: true, decimalScale: 2, minMinor: 0}"
        ));
    }

    #[test]
    fn removing_or_changing_invariants_and_relations_is_a_weakening() {
        let inv = |list: &str, preserve: &str| {
            spec(&format!(
                "mode: preserve_selected\npreserve: [{preserve}]\ninvariants: [{list}]"
            ))
        };
        const STRICT: &str = "{name: same, expr: {op: eq, a: {op: field, path: out.x}, b: {op: field, path: src.x}}}";
        const LOOSE: &str = "{name: same, expr: {op: or, args: [{op: lit, value: true}, {op: eq, a: {op: field, path: out.x}, b: {op: field, path: src.x}}]}}";
        let plain = inv("", "x");
        let strict = inv(STRICT, "x");
        // Adding a declaration strengthens; a first version with one weakens nothing.
        assert!(diff(Some(&plain), &strict).is_empty());
        assert!(diff(None, &strict).is_empty());
        assert!(diff(Some(&strict), &strict).is_empty());
        let w = diff(Some(&strict), &plain);
        assert_eq!(kinds(&w), vec![WeakeningKind::InvariantRemoved], "{w:?}");
        assert_eq!(w[0].at, "/invariants/same");
        let w = diff(Some(&strict), &inv(LOOSE, "x"));
        assert_eq!(kinds(&w), vec![WeakeningKind::InvariantChanged], "{w:?}");
        // A renamed invariant still promises the same.
        assert!(diff(Some(&strict), &inv(&STRICT.replace("same", "id"), "x")).is_empty());

        let exact = inv("", "{path: x, to: x}");
        assert!(diff(Some(&plain), &exact).is_empty());
        assert!(diff(Some(&exact), &inv("", "{path: x, to: x, relation: exact}")).is_empty());
        assert_eq!(
            kinds(&diff(Some(&exact), &plain)),
            vec![WeakeningKind::RelationRemoved]
        );
        for changed in [
            "{path: x, to: y}",
            "{path: x, to: x, relation: {minorUnits: 2}}",
        ] {
            assert_eq!(
                kinds(&diff(Some(&exact), &inv("", changed))),
                vec![WeakeningKind::RelationChanged],
                "{changed}"
            );
        }
        // In bijective mode too: dropping a preserved path is no loss there, but the relation is.
        let b = spec("mode: bijective\npreserve: [{path: x, to: x}]");
        assert_eq!(
            kinds(&diff(Some(&b), &spec("mode: bijective"))),
            vec![WeakeningKind::RelationRemoved]
        );
        for k in [
            WeakeningKind::RelationRemoved,
            WeakeningKind::RelationChanged,
            WeakeningKind::InvariantRemoved,
            WeakeningKind::InvariantChanged,
        ] {
            assert_eq!(serde_json::to_value(k).unwrap(), k.as_str());
        }
    }

    #[test]
    fn tolerances_are_compared_exactly() {
        let t = |v: &str| {
            spec(&format!(
                "mode: preserve_selected\npreserve: [{{path: n, tolerance: '{v}'}}]"
            ))
        };
        assert_eq!(
            kinds(&diff(Some(&t("0.01")), &t("0.010000001"))),
            vec![WeakeningKind::ToleranceWidened]
        );
        assert!(diff(Some(&t("0.01")), &t("0.010")).is_empty());
        assert!(diff(Some(&t("0.01")), &t("0.001")).is_empty());
        let exact = spec("mode: preserve_selected\npreserve: [n]");
        assert_eq!(
            kinds(&diff(Some(&exact), &t("0"))),
            vec![WeakeningKind::ToleranceWidened],
            "any tolerance where there was none is reviewed"
        );
    }

    #[test]
    fn narrowed_domains_are_weakenings_and_widened_ones_are_not() {
        let d = |r: &str| {
            spec(&format!(
                "mode: preserve_selected\npreserve: [x]\ndomain: {{n: {r}}}"
            ))
        };
        let base = d("{min: '0', max: '100', values: null}");
        assert_eq!(
            kinds(&diff(Some(&base), &d("{min: '1', max: '100'}"))),
            vec![WeakeningKind::DomainNarrowed]
        );
        assert_eq!(
            kinds(&diff(Some(&base), &d("{min: '0', max: '99.5'}"))),
            vec![WeakeningKind::DomainNarrowed]
        );
        assert!(diff(Some(&base), &d("{min: '-1', max: '1000'}")).is_empty());
        assert!(
            diff(Some(&base), &spec("mode: preserve_selected\npreserve: [x]")).is_empty(),
            "dropping a rule widens the proved domain"
        );
        let v = |vals: &str| {
            spec(&format!(
                "mode: preserve_selected\npreserve: [x]\ndomain: {{s: {{values: [{vals}]}}}}"
            ))
        };
        assert_eq!(
            kinds(&diff(Some(&v("a, b, c")), &v("a, b"))),
            vec![WeakeningKind::DomainNarrowed]
        );
        assert!(diff(Some(&v("a, b")), &v("a, b, c")).is_empty());
        let w = diff(Some(&base), &d("{min: '0', max: '100', notNull: true}"));
        assert_eq!(w.len(), 1);
        assert!(w[0].detail.contains("notNull"), "{w:?}");
        let t = spec("mode: preserve_selected\npreserve: [x]\ntargetDomain: {y: {maxLen: 3}}");
        assert_eq!(
            kinds(&diff(
                Some(&spec("mode: preserve_selected\npreserve: [x]")),
                &t
            )),
            vec![WeakeningKind::TargetDomainNarrowed]
        );
    }

    #[test]
    fn unparsable_bounds_count_as_narrowed() {
        let d = |r: &str| {
            spec(&format!(
                "mode: preserve_selected\npreserve: [x]\ndomain: {{n: {r}}}"
            ))
        };
        assert_eq!(
            kinds(&diff(
                Some(&d("{min: '2020-01-01'}")),
                &d("{min: '2019-12-31'}")
            )),
            vec![WeakeningKind::DomainNarrowed]
        );
    }

    #[test]
    fn mode_loss_and_preserve_changes_are_listed() {
        let a = spec("mode: preserve_selected\npreserve: [x, s]\nlossPolicy: {prohibited: [p]}");
        let b = spec("mode: preserve_selected\npreserve: [x]");
        let k = kinds(&diff(Some(&a), &b));
        assert!(k.contains(&WeakeningKind::PreserveRemoved), "{k:?}");
        assert!(k.contains(&WeakeningKind::ProhibitionRemoved), "{k:?}");
        let c = spec("mode: bijective\npreserve: [x]");
        let k = kinds(&diff(Some(&b), &c));
        assert_eq!(k, vec![WeakeningKind::ModeChanged]);
        // In bijective mode every field stays preserved: dropping it from the list is not loss.
        assert!(
            !kinds(&diff(Some(&spec("mode: bijective\npreserve: [x, s]")), &c))
                .contains(&WeakeningKind::PreserveRemoved)
        );
        let e = spec("mode: explicit_loss\nlossPolicy: {allow: [z]}");
        let f = spec("mode: explicit_loss\nlossPolicy: {allow: [z, w]}");
        let w = diff(Some(&e), &f);
        assert_eq!(kinds(&w), vec![WeakeningKind::LossAllowed]);
        assert_eq!(w[0].at, "/lossPolicy/allow/w");
        // A path moved from preserve to prohibited stays preserved exactly.
        let g = spec("mode: preserve_selected\npreserve: [x]\nlossPolicy: {prohibited: [s]}");
        assert!(diff(Some(&spec("mode: preserve_selected\npreserve: [x, s]")), &g).is_empty());
    }

    #[test]
    fn complement_changes_are_listed() {
        let a = spec(
            "mode: lens\npreserve: [x]\nlossPolicy: {complement: enabled}\ncomplement: {fields: [z], ttlSeconds: 60}",
        );
        let b = spec(
            "mode: lens\npreserve: [x]\nlossPolicy: {complement: enabled}\ncomplement: {fields: [z, w], ttlSeconds: 3600, allowSensitive: true}",
        );
        let k = kinds(&diff(Some(&a), &b));
        assert_eq!(
            k,
            vec![
                WeakeningKind::ComplementSensitiveAllowed,
                WeakeningKind::ComplementFieldAdded,
                WeakeningKind::ComplementRetentionExtended
            ]
        );
        let c = spec(
            "mode: lens\npreserve: [x]\nlossPolicy: {complement: enabled}\ncomplement: {fields: [z]}",
        );
        assert_eq!(
            kinds(&diff(Some(&a), &c)),
            vec![WeakeningKind::ComplementRetentionExtended]
        );
        assert!(diff(Some(&c), &a).is_empty());
    }

    #[test]
    fn output_is_deterministic_and_serializes_snake_case_kinds() {
        let n = spec(
            "mode: preserve_selected\npreserve: [{path: s, equiv: [[b, a]]}]\ndomain: {n: {min: '0'}}",
        );
        let w1 = diff(None, &n);
        let w2 = diff(None, &n);
        assert_eq!(w1, w2);
        let j = serde_json::to_value(&w1).unwrap();
        assert_eq!(j[0]["kind"], "domain_narrowed", "{j}");
        assert_eq!(j[1]["kind"], "equivalence_widened", "{j}");
        assert!(j[1]["detail"].as_str().unwrap().contains("a = b"), "{j}");
        for x in &w1 {
            assert_eq!(serde_json::to_value(x.kind).unwrap(), x.kind.as_str());
        }
    }
}
