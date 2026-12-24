"""Isolated Z3 runner used when no native z3 executable is available (ADR-0002).

Reads one SMT-LIB2 script on stdin, evaluates it with libz3 from the pinned `z3-solver`
wheel and writes the solver's textual response on stdout, exactly like `z3 -in -smt2`.
The supervisor enforces the wall-clock timeout and output cap; this process sets the
solver timeout and memory ceiling.
"""
import argparse
import sys

import z3


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--version", action="store_true")
    ap.add_argument("--timeout-ms", type=int, default=60000)
    ap.add_argument("--memory-mb", type=int, default=1024)
    a = ap.parse_args()
    if a.version:
        print(z3.get_version_string())
        return 0
    z3.set_param("timeout", a.timeout_ms)
    z3.set_param("memory_max_size", a.memory_mb)
    script = sys.stdin.read()
    ctx = z3.Context()
    try:
        out = z3.Z3_eval_smtlib2_string(ctx.ref(), script)
    except z3.Z3Exception as e:
        # libz3 reports an error inside the script (such as `get-value` after `unsat`) by raising
        # with the whole response as bytes; that text is what `z3 -in -smt2` prints, so pass it
        # on unchanged and let the supervisor judge it. Anything else becomes one error line,
        # which the supervisor reports as UNKNOWN.
        msg = e.value.decode("utf-8", "replace") if isinstance(e.value, bytes) else str(e.value)
        if msg.lstrip().startswith(("sat", "unsat", "unknown", "(")):
            sys.stdout.write(msg if msg.endswith("\n") else msg + "\n")
        else:
            sys.stdout.write('(error "{}")\n'.format(msg.replace('"', "'")))
        return 0
    sys.stdout.write(out)
    return 0


if __name__ == "__main__":
    sys.exit(main())
