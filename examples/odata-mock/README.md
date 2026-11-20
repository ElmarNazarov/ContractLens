# Example: OData mock ($metadata of an ERP document)

The importer reads a mock OData v4 CSDL document. `NavigationProperty` is retained as an
unsupported construct (not silently dropped), `Edm.Guid` becomes an identifier and
`Edm.Decimal Scale=2` an exact decimal.

    contractlens schema inspect --file schemas/metadata.xml
    contractlens verify mappings/invoice.yaml   # exit 0: bijective, round trips PROVED
    contractlens compile mappings/invoice.yaml --target all --out out
