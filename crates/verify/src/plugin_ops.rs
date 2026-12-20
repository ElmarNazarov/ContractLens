//! Plugin operations in verification (CL-FR-35, CL-T-31). A plugin cannot add a proof rule: every
//! obligation whose runtime path evaluates a plugin operation is UNKNOWN before anything is
//! encoded, so no verdict that depends on one can be `verified`. The operation still runs in the
//! randomized test, which is reported separately as empirical evidence.
use crate::obligations::{Empirical, Ob};
use contractlens_core::ir::TransformIr;
use contractlens_core::plugin_op::uses_in;

/// Phrase every refusal carries.
pub(crate) const MARK: &str = "is implemented by a plugin";

/// Why `ob` cannot be proved, when the functions it speaks about call a plugin operation.
pub(crate) fn unproved(stages: &[TransformIr], ob: &Ob) -> Option<String> {
    let forward = !matches!(ob, Ob::DomainSat | Ob::InverseTotality);
    let inverse = matches!(
        ob,
        Ob::RoundtripLeft
            | Ob::RoundtripRight
            | Ob::InverseTotality
            | Ob::LensGetPut
            | Ob::LensPutGet
            | Ob::HopLaw(..)
    );
    // The relation an invariant states may itself call a plugin.
    let relation = match ob {
        Ob::Invariant(k, i, _) => Some(&stages[*k].invariants[*i].node),
        _ => None,
    };
    let outputs = stages.iter().filter(|_| forward).flat_map(|s| &s.outputs);
    let inverses = stages.iter().filter(|_| inverse);
    let inverses = inverses.flat_map(|s| s.inverse.iter().flatten());
    let nodes = outputs.chain(inverses).map(|o| &o.node).chain(relation);
    uses_in(nodes).first().map(|u| {
        format!(
            "outside the certified fragment at {}: operation '{}.{}' {MARK}, which is never proved (runtime-only, outside the proof fragment)",
            u.at, u.call.plugin, u.call.operation
        )
    })
}

/// Run a randomized test and drop its outcome when a plugin call was interrupted (denied,
/// cancelled, over a limit, or another build installed): that is not evidence about the mapping.
/// The second value is appended to the reason of the UNKNOWN result.
pub(crate) fn observed(
    f: impl FnOnce() -> Option<Empirical>,
) -> (Option<Empirical>, Option<String>) {
    match contractlens_core::plugin_op::observe(f) {
        (r, None) => (r, None),
        (_, Some(e)) => (
            None,
            Some(format!("; not tested either: {} ({})", e.message, e.code)),
        ),
    }
}
