//! Operations implemented by runtime-adapter plugins (CL-FR-35, spec §11 "unsafe plugin claims
//! proof"). This crate stays free of IO and of a WASM engine: evaluating a `plugin` node asks the
//! [`PluginHost`] the caller installed for the current thread. Without one, or when the host does
//! not hold the pinned module, the call fails with `E_PLUGIN_DENIED`; nothing is substituted.
//!
//! A plugin operation has no proof encoding. Obligations that depend on one are UNKNOWN and only
//! randomized tests run it; see `contractlens_verify::plugin_ops`.
use crate::interp::RtError;
use crate::ir::{Node, Op, TransformIr};
use crate::schema::Ty;
use crate::value::{Value, check_value, from_json_typed, to_json_typed};
use std::cell::RefCell;
use std::rc::Rc;

/// The plugin operation a node calls. The digest is part of the mapping, hence of the IR digest:
/// a new build of the plugin is a new mapping and makes earlier results stale.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PluginCall<'a> {
    pub plugin: &'a str,
    pub operation: &'a str,
    /// `sha256:<64 lowercase hex>` of the module.
    pub digest: &'a str,
}

/// Runs plugin operations on JSON values. Implementations sandbox and bound every call, validate
/// input and output against the plugin's declared contract, and report failures as one of the
/// `E_PLUGIN_*` codes (the `at` of the error is filled in by the interpreter).
pub trait PluginHost {
    fn call(
        &self,
        call: PluginCall<'_>,
        input: &serde_json::Value,
    ) -> Result<serde_json::Value, RtError>;
}

/// Failures that say nothing about the mapping: the plugin could not run to completion here.
/// They are never evidence of a violation (see [`observe`]).
pub const INTERRUPTIONS: &[&str] = &[
    "E_PLUGIN_CANCELLED",
    "E_PLUGIN_DENIED",
    "E_PLUGIN_LIMIT",
    "E_PLUGIN_MISMATCH",
];

thread_local! {
    static HOST: RefCell<Option<Rc<dyn PluginHost>>> = const { RefCell::new(None) };
    static OBSERVED: RefCell<Option<Option<RtError>>> = const { RefCell::new(None) };
}

/// Puts the previous value back, also when the closure panics.
struct Restore<T: 'static>(&'static std::thread::LocalKey<RefCell<T>>, Option<T>);

impl<T: 'static> Drop for Restore<T> {
    fn drop(&mut self) {
        if let Some(v) = self.1.take() {
            self.0.with(|c| *c.borrow_mut() = v);
        }
    }
}

/// Keeps a [`PluginHost`] installed on this thread; dropping it brings the previous one back.
pub struct HostGuard(#[allow(dead_code)] Restore<Option<Rc<dyn PluginHost>>>);

/// Let `host` serve the plugin operations evaluated on this thread while the guard lives.
#[must_use]
pub fn install(host: Rc<dyn PluginHost>) -> HostGuard {
    HostGuard(Restore(&HOST, Some(HOST.with(|h| h.replace(Some(host))))))
}

/// Run `f` with `host` serving the plugin operations evaluated on this thread.
pub fn with_host<R>(host: Rc<dyn PluginHost>, f: impl FnOnce() -> R) -> R {
    let _guard = install(host);
    f()
}

/// Run `f` and report whether a plugin call in it was interrupted ([`INTERRUPTIONS`]). After the
/// first interruption later plugin calls in `f` fail at once with the same error, so a stopped
/// plugin is not called again for every remaining sample.
pub fn observe<R>(f: impl FnOnce() -> R) -> (R, Option<RtError>) {
    let _restore = Restore(&OBSERVED, Some(OBSERVED.with(|o| o.replace(Some(None)))));
    let r = f();
    (r, OBSERVED.with(|o| o.borrow().clone()).flatten())
}

/// Whether `digest` is a pin as mappings write it: `sha256:` and 64 lowercase hex digits.
pub fn is_digest(digest: &str) -> bool {
    digest.strip_prefix("sha256:").is_some_and(|h| {
        h.len() == 64
            && h.bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

/// Whether `name` can name a plugin or an operation: `[a-z][a-z0-9_-]{0,63}`.
pub fn is_name(name: &str) -> bool {
    name.len() <= 64
        && name.starts_with(|c: char| c.is_ascii_lowercase())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_' || b == b'-')
}

/// Why `ty` cannot cross the plugin boundary: only fully known types can be validated.
pub fn boundary_type(ty: &Ty) -> Result<(), String> {
    match ty {
        Ty::Opaque { .. } | Ty::Ref { .. } | Ty::Null => Err(format!(
            "type {} cannot be validated at the plugin boundary",
            ty.kind_name()
        )),
        Ty::Record { fields, .. } => fields.iter().try_for_each(|f| boundary_type(&f.ty)),
        Ty::Vector { item, .. } => boundary_type(item),
        _ => Ok(()),
    }
}

/// One use of a plugin operation in an IR.
#[derive(Clone, Debug, PartialEq)]
pub struct PluginUse<'a> {
    pub call: PluginCall<'a>,
    pub at: &'a str,
    pub input: &'a Ty,
    pub output: &'a Ty,
}

/// The plugin operations of `nodes`, in evaluation order.
pub fn uses_in<'a>(nodes: impl IntoIterator<Item = &'a Node>) -> Vec<PluginUse<'a>> {
    let mut out = vec![];
    for node in nodes {
        node.walk(&mut |n| {
            if let (
                Op::Plugin {
                    plugin,
                    operation,
                    digest,
                },
                Some(arg),
            ) = (&n.op, n.args.first())
            {
                out.push(PluginUse {
                    call: PluginCall {
                        plugin,
                        operation,
                        digest,
                    },
                    at: &n.at,
                    input: &arg.ty,
                    output: &n.ty,
                });
            }
        });
    }
    out
}

/// The plugin operations of a mapping, its inverse and its declared invariants.
pub fn uses(ir: &TransformIr) -> Vec<PluginUse<'_>> {
    let outputs = ir.outputs.iter().chain(ir.inverse.iter().flatten());
    uses_in(
        outputs
            .map(|o| &o.node)
            .chain(ir.invariants.iter().map(|i| &i.node)),
    )
}

/// Evaluate a plugin operation on a present value and re-validate the result against `output`.
pub(crate) fn eval(
    call: PluginCall<'_>,
    value: &Value,
    input: &Ty,
    output: &Ty,
    at: &str,
) -> Result<Value, RtError> {
    if let Some(e) = OBSERVED.with(|o| o.borrow().clone()).flatten() {
        return Err(e);
    }
    let name = format!("{}.{}", call.plugin, call.operation);
    let Some(host) = HOST.with(|h| h.borrow().clone()) else {
        return Err(note(RtError::new(
            "E_PLUGIN_DENIED",
            at,
            format!("no plugin host is available for '{name}'"),
        )));
    };
    let out = host.call(call, &to_json_typed(value, input)).map_err(|e| {
        note(RtError::new(
            &e.code,
            at,
            format!("'{name}': {}", e.message),
        ))
    })?;
    from_json_typed(&out, output, "")
        .and_then(|v| check_value(&v, output, "").map(|_| v))
        .map_err(|e| {
            RtError::new(
                "E_PLUGIN_RESULT",
                at,
                format!("'{name}' returned a value outside its type: {}", e.message),
            )
        })
}

fn note(e: RtError) -> RtError {
    if INTERRUPTIONS.contains(&e.code.as_str()) {
        OBSERVED.with(|o| {
            if let Some(slot) = o.borrow_mut().as_mut() {
                slot.get_or_insert_with(|| e.clone());
            }
        });
    }
    e
}
