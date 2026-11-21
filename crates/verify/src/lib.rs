//! ContractLens verifier: obligation generation, SMT-LIB encoding, isolated solver
//! supervision, witness validation, minimization, empirical fallback and composition.
pub mod conformance;
pub mod sample;
pub mod obligations;
pub mod smt;
pub mod solver;
pub mod witness;

pub use obligations::{plan, proj_eq, run_chain, Empirical, EmpiricalStatus, ObligationResult, Report, Status, Summary, Verifier, Witness};
pub use smt::Profile;
pub use solver::{Solver, SolverInfo};
