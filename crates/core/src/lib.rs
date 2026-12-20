//! ContractLens core: canonical schema IR, exact numeric semantics, mapping DSL,
//! type checker producing the canonical transform IR, and the reference interpreter.
//!
//! This crate is deliberately free of IO, networking, clocks and randomness so that
//! the very same code can be compiled to `wasm32-unknown-unknown` and used as the
//! certified WASM runtime (see ADR-0003). All evaluation is deterministic.

pub mod decimal;
pub mod diag;
pub mod digest;
pub mod dsl;
pub mod interp;
pub mod invariant;
pub mod inverse;
pub mod ir;
pub mod limits;
pub mod plugin_op;
pub mod regex_subset;
pub mod schema;
#[cfg(feature = "yaml")]
pub mod srcmap;
pub mod typecheck;
pub mod value;
pub mod weakening;

/// Version of the semantics implemented by this crate. Any change in evaluation
/// semantics, IR shape or encoding must bump this; proofs bound to an older value
/// become stale (CL-NFR-17).
///
/// `cl-sem-2`: vectors are brought to their unified item type and uniqueness is numeric
/// equality; inverses run only in bijective/lens mode and lens operations only in lens mode;
/// literals that are not exact values of their type are errors; domain rules can close
/// records; complements record their PII paths.
///
/// `cl-sem-3`: string and identifier patterns are read in the certified ECMA-262 subset
/// ([`regex_subset`]: ASCII `\d`, `\w`, `\b`; constructs outside it are refused) instead of the
/// syntax and Unicode classes of the Rust `regex` crate, so an existing IR with a pattern can
/// accept other strings; new types (tagged unions, nullable items, charsets, timestamp
/// profiles) and operations (`match_tag`, `tagged`, `join`, `lookup`, fixed-offset `ts_date`).
pub const SEMANTICS_VERSION: &str = "cl-sem-3";
/// Version of the canonical transform IR serialization.
pub const IR_VERSION: &str = "contractlens.transform-ir/v1";
/// Version of the schema IR serialization.
pub const SCHEMA_IR_VERSION: &str = "contractlens.schema-ir/v1";
/// Crate (compiler) version.
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Every runtime error code the reference interpreter, the runtime guards and the certified
/// WASM runtime can report, in one place (CL-FR-13, CL-FR-21). Generated wrappers and the
/// documentation list these codes; a test checks that every code emitted by this crate is
/// listed here.
pub const ERROR_CODES: &[&str] = &[
    "E_CAST",
    "E_COMPLEMENT_EXPIRED",
    "E_COMPLEMENT_INVALID",
    "E_COMPLEMENT_MISSING",
    "E_COMPLEMENT_STALE",
    "E_COMPLEMENT_TAMPERED",
    "E_COMPLEMENT_UNBOUND",
    "E_DOMAIN",
    "E_ENUM_UNCOVERED",
    "E_INDEX",
    "E_INEXACT",
    "E_INPUT",
    "E_INTERNAL",
    "E_INVERSE_DOMAIN",
    "E_IR_INVALID",
    "E_JOIN_BOUND",
    "E_LIMIT",
    "E_MISSING",
    "E_NO_COMPLEMENT",
    "E_NO_INVERSE",
    "E_NULL",
    "E_OVERFLOW",
    "E_PARSE",
    "E_PLUGIN_CANCELLED",
    "E_PLUGIN_DENIED",
    "E_PLUGIN_FAILED",
    "E_PLUGIN_INPUT",
    "E_PLUGIN_LIMIT",
    "E_PLUGIN_MISMATCH",
    "E_PLUGIN_RESULT",
    "E_RUNTIME",
    "E_SPLIT",
    "E_TARGET_INVALID",
    "E_TRAP",
    "E_TYPE",
    "E_UNSUPPORTED",
];

/// One-line description of a runtime error code, or `None` for an unknown code.
pub fn describe_error_code(code: &str) -> Option<&'static str> {
    Some(match code {
        "E_CAST" => "an exact conversion is not possible for this value",
        "E_COMPLEMENT_EXPIRED" => "the complement snapshot is older than its TTL",
        "E_COMPLEMENT_INVALID" => "the complement snapshot does not match the complement type",
        "E_COMPLEMENT_MISSING" => "no complement (snapshot) was supplied",
        "E_COMPLEMENT_STALE" => {
            "the snapshot belongs to another mapping revision, entity or version"
        }
        "E_COMPLEMENT_TAMPERED" => "the snapshot integrity hash does not match",
        "E_COMPLEMENT_UNBOUND" => "a lens put needs a bound snapshot, not a raw complement",
        "E_DOMAIN" => "the input is outside the verified domain",
        "E_ENUM_UNCOVERED" => "an enum value has no case",
        "E_INDEX" => "a vector index is out of range",
        "E_INEXACT" => "the conversion would round",
        "E_INPUT" => "the input is not valid JSON for the call",
        "E_INTERNAL" => "malformed IR (not produced by the compiler)",
        "E_INVERSE_DOMAIN" => "the inverse produced a value outside the source domain",
        "E_IR_INVALID" => "the IR failed structural validation",
        "E_JOIN_BOUND" => "a join or lookup key matched more items than its declared bound",
        "E_LIMIT" => "a runtime resource limit was exceeded",
        "E_MISSING" => "a required value is missing",
        "E_NO_COMPLEMENT" => "the mapping is not a lens with a retained complement",
        "E_NO_INVERSE" => "the mapping has no verified inverse",
        "E_NULL" => "a value is null where a value is required",
        "E_OVERFLOW" => "an arithmetic result is outside the supported range",
        "E_PARSE" => "a string could not be parsed",
        "E_PLUGIN_CANCELLED" => "a plugin operation was cancelled",
        "E_PLUGIN_DENIED" => "the plugin operation is not installed, granted or declared",
        "E_PLUGIN_FAILED" => "the plugin operation refused the value or crashed",
        "E_PLUGIN_INPUT" => "the operand is outside the plugin operation's declared input type",
        "E_PLUGIN_LIMIT" => "a plugin operation exceeded its fuel, memory, time or size limit",
        "E_PLUGIN_MISMATCH" => "the installed plugin is not the pinned one",
        "E_PLUGIN_RESULT" => "the plugin returned a malformed, oversized or ill-typed result",
        "E_RUNTIME" => "the runtime failed to run the transform",
        "E_SPLIT" => "a split produced more parts than allowed",
        "E_TARGET_INVALID" => "the output violates the target schema",
        "E_TRAP" => "the WASM runtime trapped",
        "E_TYPE" => "a value has the wrong type",
        "E_UNSUPPORTED" => "an unsupported construct was reached",
        _ => return None,
    })
}

#[cfg(test)]
mod error_code_tests {
    use super::*;

    /// Every `"E_..."` literal in this crate's sources is a listed code, and every listed code
    /// is described.
    #[test]
    fn every_emitted_code_is_listed() {
        let sources = [
            include_str!("decimal.rs"),
            include_str!("diag.rs"),
            include_str!("dsl.rs"),
            include_str!("interp.rs"),
            include_str!("inverse.rs"),
            include_str!("ir.rs"),
            include_str!("limits.rs"),
            include_str!("plugin_op.rs"),
            include_str!("regex_subset.rs"),
            include_str!("schema.rs"),
            include_str!("typecheck.rs"),
            include_str!("value.rs"),
        ];
        let mut missing = vec![];
        for src in sources {
            for (i, _) in src.match_indices("\"E_") {
                let rest = &src[i + 1..];
                let end = rest
                    .find(|c: char| !(c.is_ascii_uppercase() || c == '_'))
                    .unwrap_or(rest.len());
                let code = &rest[..end];
                if rest[end..].starts_with('"') && !ERROR_CODES.contains(&code) {
                    missing.push(code.to_string());
                }
            }
        }
        assert!(missing.is_empty(), "unlisted error codes: {missing:?}");
        for c in ERROR_CODES {
            assert!(describe_error_code(c).is_some(), "{c} has no description");
        }
        let mut sorted = ERROR_CODES.to_vec();
        sorted.sort();
        sorted.dedup();
        assert_eq!(sorted, ERROR_CODES, "ERROR_CODES must be sorted and unique");
    }
}
