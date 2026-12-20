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
pub mod inverse;
pub mod ir;
pub mod limits;
pub mod schema;
#[cfg(feature = "yaml")]
pub mod srcmap;
pub mod typecheck;
pub mod value;
pub mod weakening;

/// Version of the semantics implemented by this crate. Any change in evaluation
/// semantics, IR shape or encoding must bump this; proofs bound to an older value
/// become stale (CL-NFR-17).
pub const SEMANTICS_VERSION: &str = "cl-sem-1";
/// Version of the canonical transform IR serialization.
pub const IR_VERSION: &str = "contractlens.transform-ir/v1";
/// Version of the schema IR serialization.
pub const SCHEMA_IR_VERSION: &str = "contractlens.schema-ir/v1";
/// Crate (compiler) version.
pub const COMPILER_VERSION: &str = env!("CARGO_PKG_VERSION");
