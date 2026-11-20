# Example: null vs missing

`null` (known to have no middle name), absent (unknown) and `""` are three different facts.

    contractlens verify mappings/collapse.yaml  # exit 3: collision:middle_name, witness {} vs {"middle_name": null} (or "")
    contractlens verify mappings/keep.yaml      # exit 0: bijective, both round trips PROVED
