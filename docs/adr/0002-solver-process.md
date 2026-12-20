# ADR-0002: Z3 runs as an isolated child process

Status: accepted.

Every SMT query runs in a fresh child process started by the supervisor in
`crates/verify/src/solver.rs`. Two backends speak the same textual SMT-LIB2 protocol:

- `binary`: a native `z3` executable (`z3 -in -smt2 -T:<s> -memory:<MB>`). This is the
  reference setup on Linux x86_64 (Debian `z3` 4.13.3 in `deploy/docker/dev.Dockerfile`).
- `python-runner`: `verifier/solver-supervisor/z3_runner.py`, which evaluates the script with
  libz3 from the pinned `z3-solver==4.13.3.0` wheel. Used where only the wheel is available
  (its Windows build ships no executable).

`CONTRACTLENS_SOLVER` selects the backend (`z3`, a path, or `python:<runner.py>`).

The supervisor clears the child's environment (only PATH and interpreter variables pass), enforces a
wall-clock timeout (solver timeout + 5 s), and caps output at 4 MiB. The memory cap is applied by
Z3 itself; on Unix the supervisor also sets `RLIMIT_AS` (the cap plus 512 MiB of headroom, 1 GiB for
the Python runner) and `RLIMIT_CPU` (the solver timeout + 5 s) as a hard backstop. Windows has no
such backstop. A set cancellation flag kills the running process. Malformed, truncated or erroring
output, and any output of a process that a signal terminated, is UNKNOWN, never SAT/UNSAT. A SAT model is only a
candidate: it becomes a COUNTEREXAMPLE once the reference interpreter reproduces the violation.
