# Example: OData mock ($metadata of an ERP document)

The importer reads a mock OData v4 CSDL document. `NavigationProperty` is retained as an
unsupported construct (not silently dropped), `Edm.Guid` becomes an identifier and
`Edm.Decimal Scale=2` an exact decimal.

    contractlens schema inspect --file schemas/metadata.xml
    contractlens verify mappings/invoice.yaml   # exit 0: bijective, round trips PROVED
    contractlens compile mappings/invoice.yaml --target all --out out

## Adaptation demo: fixture HTTP gateway, verified adapter, sandbox target (offline)

`gateway/` turns the example into a runnable REST/OData adaptation, without any live system:

- `gateway/gateway.py`: a local fixture HTTP gateway on 127.0.0.1 that serves the mock
  `$metadata` and the `Document_SalesInvoice` entity set from `gateway/fixtures/`, and a sandbox
  of the target API (`POST /portal/invoices`) that checks each body against
  `schemas/portal.schema.json` and answers 422 with the violations. It refuses schema keywords it
  does not check instead of accepting payloads against them.
- `gateway/request_builder.py`: the pure request builder. `source_records` strips OData
  annotations (navigation links are not payload); `build_request` produces the POST with a
  canonical JSON body and an idempotency key derived from it.
- `gateway/demo.py`: source (OData) -> generated adapter (`mappings/invoice.yaml`, source
  `erp#Document_SalesInvoice`, target `portal#Invoice`) -> request builder -> sandbox target.

```sh
contractlens verify mappings/invoice.yaml
contractlens compile mappings/invoice.yaml --target python --out out
pip install wasmtime==51.0.0
python gateway/demo.py --adapter out/python
# adapter rejected 5b6c7d8e-...: E_DOMAIN at Total (not sent)
# 2 accepted, 1 rejected by the adapter, 0 rejected by the target
```

The third fixture record has `Total: 12.345`, outside the `Edm.Decimal Scale=2` domain, so the
adapter's domain guard rejects it before any request is built. `python -m pytest gateway` runs
the builder and sandbox tests offline.
