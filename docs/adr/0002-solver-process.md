# ADR-0002: Z3 runs as an isolated child process through a JSON protocol

Status: proposed. The pinned `z3-solver` Python wheel ships `libz3` but no `z3` executable on Windows. The supervisor therefore starts a small Python runner (`verifier/solver-supervisor/z3_runner.py`) as a child process, passes SMT-LIB2 assertions on stdin and reads a JSON result with status, model and solver version. Wall-clock timeout and output-size caps are enforced by the supervisor; memory by Z3's `memory_max_size`. Malformed output becomes UNKNOWN, never SAT/UNSAT.
