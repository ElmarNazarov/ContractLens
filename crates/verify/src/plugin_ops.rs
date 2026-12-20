//! Plugin operations in verification (CL-FR-35, CL-T-31). A plugin cannot add a proof rule: every
//! obligation whose runtime path evaluates a plugin operation is UNKNOWN before anything is
//! encoded, so no verdict that depends on one can be `verified`. The operation still runs in the
//! randomized test, which is reported separately as empirical evidence.
use crate::obligations::{Empirical, Ob};
use contractlens_core::ir::TransformIr;
use contractlens_core::plugin_op::{PluginUse, uses_in};

/// Phrase every refusal carries.
pub(crate) const MARK: &str = "is implemented by a plugin";

pub(crate) fn reason(plugin: &str, operation: &str) -> String {
    format!(
        "operation '{plugin}.{operation}' {MARK}, which is never proved (runtime-only, outside the proof fragment)"
    )
}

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
    let first = |f: &dyn Fn(&TransformIr) -> Option<String>| stages.iter().find_map(f);
    let describe = |uses: Vec<PluginUse<'_>>| {
        uses.first().map(|u| {
            format!(
                "outside the certified fragment at {}: {}",
                u.at,
                reason(u.call.plugin, u.call.operation)
            )
        })
    };
    forward
        .then(|| first(&|s| describe(uses_in(&s.outputs))))
        .flatten()
        .or_else(|| {
            inverse
                .then(|| first(&|s| describe(uses_in(s.inverse.iter().flatten()))))
                .flatten()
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
