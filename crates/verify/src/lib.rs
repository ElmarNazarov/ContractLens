//! ContractLens verifier: obligation generation, SMT-LIB encoding, isolated solver
//! supervision, witness validation, minimization, empirical fallback and composition.
pub mod conformance;
pub mod obligations;
mod plugin_ops;
pub mod repair;
pub mod sample;
pub mod smt;
pub mod solver;
pub mod witness;

pub use obligations::{
    Empirical, EmpiricalStatus, ObligationResult, Report, Status, Summary, Verifier, Witness, plan,
    proj_eq, run_chain,
};
pub use smt::Profile;
pub use solver::{Solver, SolverInfo};
