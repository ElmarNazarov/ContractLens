# Example: serial cardinality

A delivery carries a list of serial numbers; the service desk ticket has one `serial`.

    contractlens verify mappings/first-serial.yaml  # exit 3: totality (empty list -> E_INDEX) and collision:serials
    contractlens verify mappings/all-serials.yaml   # exit 0 with the approved domain rule maxItems 8

Vectors are reasoned about up to the proof-profile bound; the bound is reported as proof scope.
