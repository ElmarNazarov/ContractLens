# Your first mapping

In about ten minutes you will connect two schemas, watch ContractLens find a real data-loss bug, fix
it, prove the fix and compile an adapter.

The scenario: an ERP system sends orders to an accounting system. Accounting knows fewer order states
than the ERP.

You need the `contractlens` command, a solver and the WASM runtime from the
[install guide](install.md). `contractlens doctor` tells
you whether they work. Run the commands from the root of the repository. Digests, result ids and times
in your output will differ from the ones shown here.

## 1. Create a project

```sh
contractlens init orders
cp examples/status-collision/schemas/* orders/schemas/
cd orders
```

Replace the content of `contractlens.yaml` so that it names the two schemas:

```yaml
apiVersion: contractlens.io/v1
kind: Project
name: orders
schemas:
  erp: {file: schemas/erp-openapi.yaml}
  accounting: {file: schemas/accounting.schema.json}
policy: {requireVerified: true, strictGate: true, requireSignature: true}
```

## 2. Look at the schemas

```text
$ contractlens schema inspect --file schemas/erp-openapi.yaml
entity Order: record
  amount: {"kind":"decimal","precision":18,"scale":2,"min":"0"}
  currency: {"kind":"enum","values":["EUR","USD"]}
  order_id: {"kind":"string","maxLen":20}
  status: {"kind":"enum","values":["cancelled","pending","reserved","shipped"]}
```

The accounting `Invoice` has `order_ref`, `currency`, `total_cents` (an integer) and `state`, which is
`open`, `done` or `void`. An order has four states and an invoice three. Keep that in mind.

## 3. Write the mapping

Save this as `mappings/invoice.yaml`. The `preserve` line is the promise you want checked: the order id
and the status must survive.

```yaml
apiVersion: contractlens.io/v1
name: order-to-invoice
source: erp#Order
target: accounting#Invoice
mode: preserve_selected
preserve: [order_id, status]
mapping:
  order_ref: {op: field, path: order_id}
  currency: {op: field, path: currency}
  total_cents: {op: field, path: amount}
  state:
    op: map_enum
    value: {op: field, path: status}
    cases: {pending: open, reserved: open, shipped: done, cancelled: void}
```

`contractlens mapping suggest --source 'erp#Order' --target 'accounting#Invoice'` can draft a mapping
from field names and types. It leaves open questions for you to answer.

## 4. Check it

```text
$ contractlens check mappings/invoice.yaml
error[TYPE_INCOMPATIBLE] /mapping/total_cents (line 10, col 16): decimal to integer needs an explicit conversion (exact_minor_units, rescale or cast_exact)
mappings/invoice.yaml does not type-check
```

The exit code is 2. `12.34` is a decimal and `total_cents` an integer, and ContractLens never converts
silently. Change that line to convert exactly, with two fraction digits:

```yaml
  total_cents: {op: exact_minor_units, value: {op: field, path: amount}, scale: 2}
```

`contractlens check mappings/invoice.yaml` now prints `ok`.

## 5. Verify it: rejected

```text
$ contractlens verify mappings/invoice.yaml
result 27692b5d4fd0: REJECTED
solver: z3 4.13.3 (binary)
  PROVED           domain_sat                     16ms
  PROVED           totality                       16ms
  PROVED           target_validity                16ms
  PROVED           collision:order_id             21ms
  COUNTEREXAMPLE   collision:status               33ms
      witness: two legal inputs differ in preserved field 'status' ("reserved" vs "pending") but produce the same target
        input1: {"amount":0.00,"currency":"EUR","order_id":"a","status":"reserved"}
        input2: {"amount":0.00,"currency":"EUR","order_id":"a","status":"pending"}
```

The exit code is 3. The types are fine, but the promise is broken: a reserved and a pending order give
the same invoice, so accounting can never tell them apart. ContractLens ran both inputs through the
mapping before showing them, so this is a real case and not a guess.

## 6. Repair it

The same output ends with suggestions:

```text
suggested repairs (review required, then verify again):
  - collision:status: Keep `status` distinguishable: widen the target enum of `<target_field>` with a value for `pending` and map [reserved, pending] to different cases. The target-schema owner must approve the new value.
  - collision:status: Or carry the distinction of `status` in an approved companion target field, so [reserved, pending] stay distinguishable without changing the enum.
  - collision:status: If the business treats [reserved, pending] as the same `status`, declare that equivalence; a domain reviewer must approve it. [weakens contract: domain reviewer]
  - collision:status: Or stop preserving `status` and declare its loss explicitly; the domain reviewer must approve it. [weakens contract: domain reviewer]
```

The first two keep the information and need a change in the target. The last two accept the loss. None is
applied for you, because the right one is a business decision.

Suppose the finance team confirms that both states mean `open` in accounting. Record that decision by
replacing the `preserve` line:

```yaml
preserve:
  - order_id
  - {path: status, equiv: [[pending, reserved]], rationale: accounting books both as open}
lossPolicy: {reviewer: finance-integration-owner}
```

Verify again:

```text
$ contractlens verify mappings/invoice.yaml
result accb346a16f9: VERIFIED
solver: z3 4.13.3 (binary)
  PROVED           domain_sat                     18ms
  PROVED           totality                       21ms
  PROVED           target_validity                73ms
  PROVED           collision:order_id             18ms
  PROVED           collision:status               22ms
assumptions (approved domain rules):
  - target integers without declared bounds (total_cents) are limited to the signed 64-bit range [-9223372036854775808, 9223372036854775807]
  - approved equivalence on status: [["pending","reserved"]]; reviewer finance-integration-owner; rationale: accounting books both as open
summary: 5 proved, 0 counterexample, 0 unknown, 0 not applicable, 0 invalid domain; empirical 0 pass / 0 fail
```

This holds for every legal order, not only for tested ones, under the assumptions it lists. The second one
is the decision you just recorded. `reviewer` is a note, not a signature: on the command line,
approval is your normal code review. Read [what a proof covers](../proof-scope.md) before you rely on
one.

## 7. Add a test

A proof does not check that the mapping means what you intended, so pin a few examples. Save this as
`fixtures.yaml`:

```yaml
format: contractlens.io/v1 Fixtures
fixtures:
  - name: pending order
    input: {order_id: "007", currency: EUR, amount: "12.34", status: pending}
    expect: {order_ref: "007", currency: EUR, total_cents: 1234, state: open}
  - name: unknown status
    input: {order_id: "1", currency: EUR, amount: 1, status: lost}
    expectError: E_DOMAIN
```

```text
$ contractlens test mappings/invoice.yaml --fixtures fixtures.yaml
fixtures: 2 passed, 0 failed; differential (wasm+interpreter) cases: 649, mismatches: 0
```

The same run also compared the compiled module with the reference interpreter.

## 8. Compile it

```text
$ contractlens compile mappings/invoice.yaml --out out
wrote out/wasm/mapping.wasm (1621181 bytes)
self-test (wasm+interpreter): 349 cases, 0 mismatches (seed 12648430)
```

With `requireVerified: true`, `compile` refuses a mapping that has no current `verified` result. Edit the
mapping, and you must verify again. A warning that the WASM runtime is not pinned is expected when you
build from source.

`out/wasm/mapping.wasm` is a sandboxed adapter that any WebAssembly host can call; see the
[artifact ABI](artifact-abi.md). Add `--target python` or `--target typescript` for a ready-made package.

## The whole tutorial as a script

<!-- smoke -->
```sh
contractlens init orders
cp examples/status-collision/schemas/* orders/schemas/
cd orders
cat > contractlens.yaml <<'YAML'
apiVersion: contractlens.io/v1
kind: Project
name: orders
schemas:
  erp: {file: schemas/erp-openapi.yaml}
  accounting: {file: schemas/accounting.schema.json}
policy: {requireVerified: true, strictGate: true, requireSignature: true}
YAML
contractlens schema inspect --file schemas/erp-openapi.yaml

write_mapping() {  # $1: preserve section, $2: expression for total_cents
  cat > mappings/invoice.yaml <<YAML
apiVersion: contractlens.io/v1
name: order-to-invoice
source: erp#Order
target: accounting#Invoice
mode: preserve_selected
$1
mapping:
  order_ref: {op: field, path: order_id}
  currency: {op: field, path: currency}
  total_cents: $2
  state:
    op: map_enum
    value: {op: field, path: status}
    cases: {pending: open, reserved: open, shipped: done, cancelled: void}
YAML
}
expect_exit() {  # $1: expected exit code, then the command
  want=$1; shift
  got=0; "$@" || got=$?
  test "$got" -eq "$want"
}
cents='{op: exact_minor_units, value: {op: field, path: amount}, scale: 2}'
approved='preserve:
  - order_id
  - {path: status, equiv: [[pending, reserved]], rationale: accounting books both as open}
lossPolicy: {reviewer: finance-integration-owner}'

write_mapping 'preserve: [order_id, status]' '{op: field, path: amount}'
expect_exit 2 contractlens check mappings/invoice.yaml      # decimal into integer
write_mapping 'preserve: [order_id, status]' "$cents"
contractlens check mappings/invoice.yaml
expect_exit 3 contractlens verify mappings/invoice.yaml     # validated counterexample
expect_exit 2 contractlens compile mappings/invoice.yaml --out out   # not verified
write_mapping "$approved" "$cents"
contractlens verify mappings/invoice.yaml

cat > fixtures.yaml <<'YAML'
format: contractlens.io/v1 Fixtures
fixtures:
  - name: pending order
    input: {order_id: "007", currency: EUR, amount: "12.34", status: pending}
    expect: {order_ref: "007", currency: EUR, total_cents: 1234, state: open}
  - name: unknown status
    input: {order_id: "1", currency: EUR, amount: 1, status: lost}
    expectError: E_DOMAIN
YAML
contractlens test mappings/invoice.yaml --fixtures fixtures.yaml
contractlens compile mappings/invoice.yaml --out out
test -s out/wasm/mapping.wasm
```

## Next steps

- [Mapping DSL reference](../dsl-reference.md): every operation and mode.
- [Examples](../../examples): decimals and units, missing and null, lists, lenses and chains of mappings.
- [CLI guide](../cli.md): add `contractlens gate` and `contractlens drift` to your CI.
