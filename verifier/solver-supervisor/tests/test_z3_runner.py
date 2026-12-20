"""The Python runner answers like `z3 -in -smt2` (ADR-0002), including errors inside a script."""
import subprocess
import sys
from pathlib import Path

RUNNER = Path(__file__).resolve().parents[1] / "z3_runner.py"


def run(script: str) -> str:
    done = subprocess.run(
        [sys.executable, str(RUNNER)], input=script, capture_output=True, text=True, check=True
    )
    return done.stdout


def test_a_model_request_after_unsat_keeps_the_answer():
    out = run("(declare-const x Int)\n(assert (> x 0))\n(assert (< x 0))\n(check-sat)\n(get-value (x))\n")
    assert out.splitlines()[0] == "unsat"
    assert "model is not available" in out
    assert "b'" not in out


def test_a_satisfiable_script_returns_its_model():
    assert run("(declare-const x Int)\n(assert (> x 3))\n(check-sat)\n(get-value (x))\n").split() == ["sat", "((x", "4))"]


def test_malformed_input_is_one_error_line():
    out = run("(assert (oops\n")
    assert out.startswith("(error ") and out.count("\n") == 1
