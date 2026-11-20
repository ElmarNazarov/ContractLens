# Example: multi-hop composition

Each hop is fine on its own: `shop-to-hub` preserves `channel`, and `hub-to-bi` declares
the loss of `channel` explicitly. The composition still preserves the *first* hop's
`channel` contract only if the second hop does, and it does not: `web` and `app` both
become `online: true`.

    contractlens verify mappings/shop-to-hub.yaml   # exit 0
    contractlens verify mappings/hub-to-bi.yaml     # exit 0 (loss is explicit)
    contractlens compose chain.yaml                 # exit 3: collision:channel across the chain

Amounts survive both hops exactly: `collision:amount` is PROVED for the chain.
