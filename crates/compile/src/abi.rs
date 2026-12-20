//! The artifact ABI contract shared by the runtime module, the Rust host and the generated
//! wrappers (CL-FR-28, docs/guides/artifact-abi.md).
//!
//! `ABI_VERSION` is reported by `cl_info` (`abiVersion`); every host refuses a module that
//! reports another version. Bump it on any incompatible change of exports, envelopes or
//! limits, and keep the documentation and the compatibility matrix in step.

/// Version of the artifact ABI implemented by `crates/wasm-runtime` and every host.
pub const ABI_VERSION: u32 = 1;

/// Exports of an ABI v1 module, with their WebAssembly signatures.
pub const EXPORTS: &[(&str, &str)] = &[
    ("memory", "memory (one 32-bit memory, maximum declared)"),
    ("cl_alloc", "(len: i32) -> i32"),
    ("cl_free", "(ptr: i32, len: i32) -> ()"),
    ("cl_forward", "(ptr: i32, len: i32) -> i64"),
    ("cl_backward", "(ptr: i32, len: i32) -> i64"),
    ("cl_lens_get", "(ptr: i32, len: i32) -> i64"),
    ("cl_lens_put", "(ptr: i32, len: i32) -> i64"),
    ("cl_info", "() -> i64"),
    ("cl_oom", "() -> i32"),
];

/// Fixed error codes an artifact call can report, either inside the `{"error": {"code", "at",
/// "message"}}` envelope (codes raised by the reference interpreter or the runtime module) or
/// as a typed host failure (`E_LIMIT`, `E_TRAP`, `E_ABI`). The interpreter, the runtime and the
/// wrapper generator must not emit a code that is not listed here (checked by a test that scans
/// their sources).
///
/// The interpreter part repeats `contractlens_core::ERROR_CODES`; a test keeps the two in step.
pub const ERROR_CODES: &[(&str, &str)] = &[
    // Input decoding and domain guard.
    (
        "E_INPUT",
        "input is not valid UTF-8 JSON, or a required envelope member is missing or malformed",
    ),
    (
        "E_DOMAIN",
        "input violates the source schema/domain (type, bounds, enum, length, presence, nullability, closed record)",
    ),
    (
        "E_UNSUPPORTED",
        "input reaches a construct the runtime does not support (opaque or unresolved type)",
    ),
    // Transform evaluation.
    ("E_MISSING", "an operand is missing (absent key)"),
    ("E_NULL", "an operand is null"),
    (
        "E_OVERFLOW",
        "an integer result leaves the signed 64-bit range",
    ),
    (
        "E_INEXACT",
        "an exact conversion or rescale would lose digits",
    ),
    ("E_CAST", "an exact cast is not possible"),
    ("E_PARSE", "a string is not a valid integer or timestamp"),
    ("E_INDEX", "a list index is out of range"),
    (
        "E_SPLIT",
        "a split does not produce the declared number of parts",
    ),
    (
        "E_JOIN_BOUND",
        "a join or lookup found more matches than its declared bound",
    ),
    ("E_ENUM_UNCOVERED", "an enum value has no case in map_enum"),
    ("E_TYPE", "an operation received a value of the wrong kind"),
    (
        "E_INTERNAL",
        "an interpreter invariant failed (bug; report it)",
    ),
    // Output validation and inverse.
    ("E_TARGET_INVALID", "the result violates the target schema"),
    ("E_NO_INVERSE", "the mapping has no verified inverse"),
    (
        "E_INVERSE_DOMAIN",
        "the inverse result violates the source schema",
    ),
    // Lens complement (spec 8.4).
    ("E_NO_COMPLEMENT", "the mapping retains no complement"),
    (
        "E_COMPLEMENT_MISSING",
        "no complement snapshot was given; the source cannot be reconstructed",
    ),
    (
        "E_COMPLEMENT_STALE",
        "the snapshot belongs to another mapping revision, version or entity",
    ),
    (
        "E_COMPLEMENT_TAMPERED",
        "the snapshot integrity hash does not match",
    ),
    (
        "E_COMPLEMENT_EXPIRED",
        "the snapshot exceeded its retention TTL",
    ),
    ("E_COMPLEMENT_INVALID", "the snapshot is malformed"),
    (
        "E_COMPLEMENT_UNBOUND",
        "a raw complement was given where a bound snapshot is required",
    ),
    (
        "E_COMPLEMENT_CONFLICT",
        "wrapper store: the compare-and-set precondition failed (concurrent update)",
    ),
    // Plugin operations (interpreter only).
    ("E_PLUGIN_CANCELLED", "a plugin operation was cancelled"),
    (
        "E_PLUGIN_DENIED",
        "the plugin operation is not installed, granted or declared; artifacts never contain one",
    ),
    (
        "E_PLUGIN_FAILED",
        "the plugin operation refused the value or crashed",
    ),
    (
        "E_PLUGIN_INPUT",
        "the operand is outside the plugin operation's declared input type",
    ),
    (
        "E_PLUGIN_LIMIT",
        "a plugin operation exceeded its fuel, memory, time or size limit",
    ),
    (
        "E_PLUGIN_MISMATCH",
        "the installed plugin is not the pinned one",
    ),
    (
        "E_PLUGIN_RESULT",
        "the plugin returned a malformed, oversized or ill-typed result",
    ),
    // Runtime module and host.
    ("E_IR_INVALID", "the IR failed structural validation"),
    ("E_CANCELLED", "the caller cancelled the call"),
    (
        "E_RUNTIME",
        "the runtime module has no (valid) transform IR patched in",
    ),
    (
        "E_LIMIT",
        "a fuel, memory, time or input-size limit stopped the call",
    ),
    ("E_TRAP", "the guest trapped for another reason"),
    (
        "E_ABI",
        "the module violates the artifact ABI (imports, exports, ABI version, IR digest, result bounds)",
    ),
];

/// Whether `code` is a catalogued error code.
pub fn is_known_code(code: &str) -> bool {
    ERROR_CODES.iter().any(|(c, _)| *c == code)
}
