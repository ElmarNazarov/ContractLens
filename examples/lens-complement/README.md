# Demo D: lens with a caller-owned complement store

An ERP order is shown in a customer portal as `{id, status}`. The warehouse and the internal note
must not leave the ERP, but a status change made in the portal has to be written back without
losing them. The mapping is a **lens** (`mappings/order-view.yaml`): `get` produces the view and a
complement snapshot bound to the order id, the mapping revision and a version; `put` rebuilds the
order from an edited view and that snapshot.

ContractLens never stores the complement. The generated packages return a
`ComplementUpdatePlan` (key, expected version, new version, snapshot or delete) and the caller
applies it to its own store with compare-and-set:

| Situation | What the package does |
| --- | --- |
| `lens_get_plan` / `lensGetPlan` | view + plan that records the snapshot (version + 1) |
| `lens_put_plan` / `lensPutPlan` | rebuilds the source, always checks the stored version, plan with the next snapshot (computed by the same WASM runtime) |
| two writers on the same version | the second `apply_plan` raises `E_COMPLEMENT_CONFLICT`; retry on the new version |
| replayed plan or old snapshot | refused (`E_COMPLEMENT_CONFLICT` / `E_COMPLEMENT_STALE`) |
| snapshot older than `ttlSeconds` | `E_COMPLEMENT_EXPIRED` with a delete plan; the inverse is unavailable for that order |

Encryption, retention and access control are the caller's policy (spec 8.4). `demo.py` and
`demo.mjs` show an encrypted file store next to the packages' in-memory store; both are examples,
not production key management.

```sh
contractlens verify mappings/order-view.yaml
contractlens compile mappings/order-view.yaml --target all --out out
contractlens test mappings/order-view.yaml --fixtures fixtures.yaml
python demo.py out/python
node demo.mjs out/ts
```

`scripts/e2e.sh` runs these steps (Python with the network disabled).
