# Example: status collision

`pending` and `reserved` both map to `open`, but `status` is declared preserved.

    contractlens verify mappings/order-to-invoice.yaml               # exit 3: COUNTEREXAMPLE collision:status
    contractlens verify mappings/order-to-invoice.explicit-loss.yaml # exit 0: merge approved as equivalence

The witness is two orders that differ only in `status` (`pending` vs `reserved`) and produce
the same invoice. It is validated by the reference interpreter before it is reported.
