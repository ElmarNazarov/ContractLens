# Example: decimal units

`numeric(15,3)` prices into integer cents. Without a domain rule `10.505` has no exact cent
value: `totality` gets a validated COUNTEREXAMPLE (`E_INEXACT`), never silent rounding.

    contractlens verify mappings/charge.yaml          # exit 3
    contractlens verify mappings/charge.domain.yaml   # exit 0 (domain rule recorded as an assumption)

The domain rule is enforced by the runtime guard too, so the proof never covers inputs the
adapter would accept.
