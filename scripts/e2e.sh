#!/usr/bin/env bash
# End-to-end acceptance run of the CLI on the reference examples (runs in the dev container).
# Checks documented exit codes, compiled artifacts, generated wrappers, bundles and gates.
set -u
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
: "${CARGO_TARGET_DIR:=$ROOT/target}"
cargo build -q --release -p contractlens-cli || exit 5
cargo build -q -p contractlens-wasm-runtime --profile wasm --target wasm32-unknown-unknown || exit 5
CL="$CARGO_TARGET_DIR/release/contractlens"
export CONTRACTLENS_RUNTIME_WASM="$CARGO_TARGET_DIR/wasm32-unknown-unknown/wasm/contractlens_wasm_runtime.wasm"
WORK="$(mktemp -d)"
cp -r "$ROOT/examples" "$WORK/"
FAIL=0
expect() { # expect <code> <description> <command...>
  local want=$1 what=$2; shift 2
  "$@" > "$WORK/last.out" 2>&1
  local got=$?
  if [ "$got" = "$want" ]; then echo "ok   [$got] $what"; else echo "FAIL [$got, want $want] $what"; sed 's/^/     /' "$WORK/last.out" | head -40; FAIL=1; fi
}
grep_last() { grep -q "$1" "$WORK/last.out" || { echo "FAIL output lacks '$1'"; FAIL=1; }; }

cd "$WORK/examples/status-collision"
expect 0 "doctor" "$CL" doctor
expect 0 "schema inspect openapi" "$CL" schema inspect --file schemas/erp-openapi.yaml
expect 0 "check" "$CL" check mappings/order-to-invoice.yaml
expect 3 "status collision is a validated counterexample" "$CL" verify mappings/order-to-invoice.yaml
grep_last "COUNTEREXAMPLE   collision:status"
expect 3 "counterexample listing" "$CL" counterexample latest
grep_last "pending"
expect 3 "gate fails on violation" "$CL" gate latest
expect 2 "compile blocked by policy" "$CL" compile mappings/order-to-invoice.yaml
expect 0 "approved equivalence verifies" "$CL" verify mappings/order-to-invoice.explicit-loss.yaml
expect 0 "gate passes" "$CL" gate latest
expect 0 "fixtures + differential test" "$CL" test mappings/order-to-invoice.explicit-loss.yaml --fixtures fixtures.yaml
REJ=$("$CL" --json results | python3 -c 'import json,sys; print(next(r["id"] for r in json.load(sys.stdin) if r["verdict"] == "rejected"))')
expect 2 "witness fixtures refuse to pin a rejected mapping" "$CL" fixtures export "$REJ" --out witness-fixtures.yaml
grep_last "APPROVAL_REQUIRED"
expect 0 "witness -> versioned regression fixtures" "$CL" fixtures export "$REJ" --mapping mappings/order-to-invoice.explicit-loss.yaml --out witness-fixtures.yaml
grep -q 'format: "contractlens.io/v1 Fixtures"' witness-fixtures.yaml || { echo "FAIL witness fixtures lack the format version"; FAIL=1; }
expect 0 "witness regression fixtures run" "$CL" test mappings/order-to-invoice.explicit-loss.yaml --fixtures witness-fixtures.yaml
grep_last "0 failed"
expect 0 "keygen" "$CL" bundle keygen keys/team
expect 0 "bundle export (signed)" "$CL" bundle export latest --key keys/team.key --out bundle.zip
expect 0 "bundle verify" "$CL" bundle verify bundle.zip --trusted keys/team.pub
expect 3 "bundle verify rejects untrusted" "$CL" bundle verify bundle.zip
expect 0 "bundle replay" "$CL" bundle replay bundle.zip --trusted keys/team.pub
python3 - <<'PY'
import zipfile, shutil
src = zipfile.ZipFile("bundle.zip")
with zipfile.ZipFile("tampered.zip", "w", zipfile.ZIP_STORED) as out:
    for i in src.infolist():
        data = src.read(i.filename)
        if i.filename == "mapping.yaml":
            data = data.replace(b"void", b"open")
        out.writestr(i.filename, data)
PY
expect 3 "tampered bundle rejected" "$CL" bundle verify tampered.zip --trusted keys/team.pub
sed -i 's/cancelled: void/cancelled: done/' mappings/order-to-invoice.explicit-loss.yaml
expect 4 "strict gate fails on a stale result" "$CL" gate latest
grep_last "stale"

cd "$WORK/examples/decimal-units"
expect 3 "inexact cents without a domain rule" "$CL" verify mappings/charge.yaml
grep_last "E_INEXACT"
expect 0 "domain rule verifies" "$CL" verify mappings/charge.domain.yaml
expect 0 "fixtures" "$CL" test mappings/charge.domain.yaml --fixtures fixtures.yaml
expect 0 "compile all targets" "$CL" compile mappings/charge.domain.yaml --target all --out out
if python3 -c "import wasmtime" 2>/dev/null; then
  expect 0 "generated python wrapper runs" python3 -c "
import sys; sys.path.insert(0, 'out/python')
from decimal import Decimal
import contractlens_shipment_charge_cents as m
r = m.forward({'shipment_id': 'S1', 'price': Decimal('10.50'), 'weight_kg': '1.250'})
assert r == {'shipment': 'S1', 'amount_cents': 1050, 'weight_g': 1250}, r
try:
    m.forward({'shipment_id': 'S1', 'price': '10.505', 'weight_kg': 1}); raise SystemExit('no error')
except m.ContractLensError as e:
    assert e.code == 'E_DOMAIN', e.code
print('python wrapper ok')"
else
  echo "skip python wrapper (pip install wasmtime)"
fi
if command -v node >/dev/null; then
  expect 0 "generated typescript/js wrapper runs" node --input-type=module -e "
import { forward, ContractLensError } from '$WORK/examples/decimal-units/out/ts/index.mjs';
const r = forward({ shipment_id: 'S1', price: '10.50', weight_kg: '1.250' });
if (JSON.stringify(r) !== JSON.stringify({ amount_cents: 1050, shipment: 'S1', weight_g: 1250 })) throw new Error(JSON.stringify(r));
try { forward({ shipment_id: 'S1', price: '10.505', weight_kg: 1 }); throw new Error('no error'); } catch (e) { if (!(e instanceof ContractLensError) || e.code !== 'E_DOMAIN') throw e; }
console.log('js wrapper ok');"
fi
cp schemas/billing.schema.json /tmp/billing-old.json
sed 's/"maximum": 1000000}/"maximum": 100000}/' schemas/billing.schema.json > /tmp/billing-new.json
expect 3 "drift: narrowed weight range affects the mapping" "$CL" drift /tmp/billing-old.json /tmp/billing-new.json --mapping mappings/charge.domain.yaml
expect 0 "drift: identical schemas" "$CL" drift /tmp/billing-old.json /tmp/billing-old.json

cd "$WORK/examples/serial-cardinality"
expect 3 "first serial loses cardinality" "$CL" verify mappings/first-serial.yaml
grep_last "E_INDEX"
expect 0 "all serials verifies" "$CL" verify mappings/all-serials.yaml
expect 0 "fixtures" "$CL" test mappings/all-serials.yaml --fixtures fixtures.yaml

cd "$WORK/examples/null-missing"
expect 3 "null/missing/empty collapse" "$CL" verify mappings/collapse.yaml
grep_last "collision:middle_name"
expect 0 "bijective keep" "$CL" verify mappings/keep.yaml
expect 0 "fixtures" "$CL" test mappings/keep.yaml --fixtures fixtures.yaml

cd "$WORK/examples/odata-mock"
expect 0 "odata inspect" "$CL" schema inspect --file schemas/metadata.xml --format odata
grep_last "NavigationProperty"
expect 0 "odata bijective verifies" "$CL" verify mappings/invoice.yaml
expect 0 "fixtures" "$CL" test mappings/invoice.yaml --fixtures fixtures.yaml
expect 0 "compile odata adapter (python)" "$CL" compile mappings/invoice.yaml --target python --out out
if python3 -c "import wasmtime" 2>/dev/null; then
  expect 0 "adaptation demo: fixture OData gateway -> adapter -> sandbox target" python3 gateway/demo.py --adapter out/python
  grep_last "2 accepted, 1 rejected by the adapter, 0 rejected by the target"
  grep_last "E_DOMAIN"
else
  echo "skip adaptation demo (pip install wasmtime)"
fi

cd "$WORK/examples/multi-hop"
expect 0 "hop 1 verifies" "$CL" verify mappings/shop-to-hub.yaml
expect 0 "hop 2 verifies" "$CL" verify mappings/hub-to-bi.yaml
expect 3 "composition loses channel" "$CL" compose chain.yaml
grep_last "COUNTEREXAMPLE   collision:channel"
grep_last "PROVED           collision:amount"

# CI gate template (deploy/ci/gitlab-ci.yml): run its script on a downstream repository whose
# merge request changes a schema, exactly as the GitLab job would.
GATE="$WORK/gate"
mkdir -p "$GATE" && cp -r "$ROOT/examples/odata-mock/." "$GATE/" && rm -rf "$GATE/.contractlens" "$GATE/out"
git -C "$GATE" init -q -b main && git -C "$GATE" add -A && git -C "$GATE" -c user.email=e2e@localhost -c user.name=e2e commit -qm base
git clone -q --bare "$GATE" "$WORK/gate-origin.git" && git -C "$GATE" remote add origin "$WORK/gate-origin.git"
python3 - "$ROOT/deploy/ci/gitlab-ci.yml" > "$WORK/gate.sh" <<'PY'
import sys
lines = open(sys.argv[1], encoding="utf-8").read().splitlines()
i, out = lines.index("  script:") + 1, []
while i < len(lines) and (lines[i].startswith("    ") or not lines[i].strip()):
    if lines[i].startswith("    - |"):
        i, block = i + 1, []
        while i < len(lines) and (lines[i].startswith("      ") or not lines[i].strip()):
            block.append(lines[i][6:])
            i += 1
        out.append("\n".join(block))
        continue
    if lines[i].startswith("    - "):
        out.append(lines[i][6:])
    i += 1
print("\n".join(out))
PY
cd "$GATE"
sed -i 's/"format": "date"}/"format": "date", "description": "posting date"}/' schemas/portal.schema.json
expect 0 "gitlab gate: changed schema without semantic impact passes" env PATH="$(dirname "$CL"):$PATH" CI_DEFAULT_BRANCH=main bash -e "$WORK/gate.sh"
# A source constraint the importer cannot model: forward proofs over-approximate it soundly,
# but the backward direction of this bijective mapping may produce values that violate it, so
# verify is inconclusive and the gate stops there.
sed -i 's|MaxLength="11" Nullable="false"/>|MaxLength="11" Nullable="false"><Annotation Term="Org.OData.Validation.V1.Pattern" String="^[0-9]+$"/></Property>|' schemas/metadata.xml
expect 4 "gitlab gate: unmodeled source constraint keeps inverse_totality inconclusive" "$CL" verify mappings/invoice.yaml
grep_last "UNKNOWN          inverse_totality"
grep_last "Validation.V1.Pattern"
expect 4 "gitlab gate: the pipeline fails on the inconclusive result" env PATH="$(dirname "$CL"):$PATH" CI_DEFAULT_BRANCH=main bash -e "$WORK/gate.sh"
# The gate's drift step, as the template runs it, against the default-branch schema.
mkdir -p "$WORK/gate-old/schemas" && git show main:schemas/metadata.xml > "$WORK/gate-old/schemas/metadata.xml"
expect 3 "gitlab gate: drift reports the added unmodeled constraint" "$CL" drift "$WORK/gate-old/schemas/metadata.xml" schemas/metadata.xml --mapping mappings/invoice.yaml
grep_last "unsupported_added"
grep_last "mapping affected by"
git checkout -q schemas/metadata.xml
sed -i 's/"maxLength": 11}/"maxLength": 8}/' schemas/portal.schema.json
expect 3 "gitlab gate: narrowed target field fails the pipeline at verify" env PATH="$(dirname "$CL"):$PATH" CI_DEFAULT_BRANCH=main bash -e "$WORK/gate.sh"
grep_last "COUNTEREXAMPLE"
# Both CI templates (GitLab and the reusable GitHub workflow): exit codes, policy and report artifacts.
expect 0 "ci templates: gitlab and github gates keep report artifacts" bash "$ROOT/deploy/ci/test-templates.sh" "$CL"
grep_last "CI TEMPLATES PASSED"

cd "$WORK" && mkdir fresh && cd fresh
expect 0 "init" "$CL" init . --name fresh
expect 2 "init twice conflicts" "$CL" init .
expect 0 "suggest draft" "$CL" mapping suggest --source "$WORK/examples/status-collision/schemas/erp-openapi.yaml#Order" --target "$WORK/examples/status-collision/schemas/accounting.schema.json#Invoice"
grep_last "review before approval"
expect 2 "model suggestions are opt-in" "$CL" mapping suggest --source a --target b --model


# ---------------------------------------------------------------- artifacts (W3: CL-FR-28/29/31)
# offline <cmd...>: run without network. A user + network namespace when the kernel allows it;
# otherwise (default Docker seccomp) every socket connect and DNS lookup of Python and Node
# processes raises, so any network use by the generated packages fails the step.
mkdir -p "$WORK/nonet"
cat > "$WORK/nonet/sitecustomize.py" <<'PY'
import socket
def _deny(*a, **k):
    raise OSError("network disabled for this offline step")
socket.socket.connect = socket.socket.connect_ex = _deny
socket.create_connection = socket.getaddrinfo = socket.gethostbyname = _deny
PY
cat > "$WORK/nonet/deny.mjs" <<'JS'
import net from 'node:net'; import dns from 'node:dns'; import tls from 'node:tls';
const deny = () => { throw new Error('network disabled for this offline step'); };
net.connect = net.createConnection = tls.connect = deny;
net.Socket.prototype.connect = deny;
dns.lookup = dns.resolve = deny; dns.promises.lookup = dns.promises.resolve = deny;
globalThis.fetch = deny;
JS
offline() {
  if unshare -rn true 2>/dev/null; then unshare -rn "$@"; else
    env PYTHONPATH="$WORK/nonet${PYTHONPATH:+:$PYTHONPATH}" NODE_OPTIONS="--import=$WORK/nonet/deny.mjs" "$@"
  fi
}
if unshare -rn true 2>/dev/null; then echo "offline steps: network namespace"; else echo "offline steps: socket/DNS denial in Python and Node (no user namespaces here)"; fi
expect 1 "offline guard denies network" offline python3 -c "import socket; socket.create_connection(('192.0.2.1', 80), timeout=1)"
HAVE_WASMTIME=0; python3 -c "import wasmtime" 2>/dev/null && HAVE_WASMTIME=1

cd "$WORK/examples/status-collision"
# Earlier steps edited this mapping to show staleness; start again from the reviewed version.
cp "$ROOT/examples/status-collision/mappings/order-to-invoice.explicit-loss.yaml" mappings/
expect 0 "explicit-loss mapping verifies again" "$CL" verify mappings/order-to-invoice.explicit-loss.yaml
expect 0 "differential self-test runs wasm+interpreter" "$CL" test mappings/order-to-invoice.explicit-loss.yaml --fixtures fixtures.yaml
grep_last "differential (wasm+interpreter) cases: [1-9]"
grep_last "mismatches: 0"
expect 4 "test without the WASM backend is INCONCLUSIVE" env CONTRACTLENS_RUNTIME_WASM=off "$CL" test mappings/order-to-invoice.explicit-loss.yaml --fixtures fixtures.yaml
expect 0 "--interpreter-only accepts an interpreter-only run" env CONTRACTLENS_RUNTIME_WASM=off "$CL" test mappings/order-to-invoice.explicit-loss.yaml --fixtures fixtures.yaml --interpreter-only
expect 0 "edge fixtures from schema rules" "$CL" fixtures generate mappings/order-to-invoice.explicit-loss.yaml --out edge-fixtures.yaml
expect 0 "edge fixtures run on interpreter and WASM" "$CL" test mappings/order-to-invoice.explicit-loss.yaml --fixtures edge-fixtures.yaml
grep_last "0 failed"
# Demo A: the explicit-loss status mapping as an adapter for every target, self-tested.
expect 0 "Demo A: compile --target all (self-test before writing)" "$CL" --json compile mappings/order-to-invoice.explicit-loss.yaml --target all --out outA
grep_last '"backend": "wasm+interpreter"'
grep_last '"mismatches": 0'
expect 0 "doctor reports the runtime pin status" "$CL" doctor
grep_last "wasm-runtime-pin"
expect 5 "a runtime that does not match the pin is refused" env CONTRACTLENS_RUNTIME_SHA256=sha256:0000 "$CL" compile mappings/order-to-invoice.explicit-loss.yaml --target wasm --out outPin
grep_last "does not match the pinned runtime digest"
PKG=contractlens_order_to_invoice_explicit_loss
if [ $HAVE_WASMTIME = 1 ]; then
  expect 0 "Demo A: python wrapper runs offline" offline python3 -c "
import sys; sys.path.insert(0, 'outA/python')
from decimal import Decimal
import $PKG as m
assert m.PROOF_STATUS == 'verified' and m.ABI_VERSION == 1, (m.PROOF_STATUS, m.ABI_VERSION)
r = m.forward({'order_id': 'A-1', 'currency': 'EUR', 'amount': Decimal('12.30'), 'status': 'reserved'})
assert r == {'order_ref': 'A-1', 'currency': 'EUR', 'total_cents': 1230, 'state': 'open'}, r
req = m.build_request(r)
assert req.method == 'POST' and dict(req.headers)['Idempotency-Key'] == __import__('hashlib').sha256(req.body).hexdigest()
print('demo A python ok')"
  # Package tests replay the compile-time corpus (interpreter envelopes) through the package.
  expect 0 "generated python package tests (corpus parity)" sh -c "cd outA/python && python3 -m unittest discover -s tests"
  grep_last "python parity: [1-9][0-9]* cases, 0 mismatches"
  # Fresh venv, offline install with the declared build system (setuptools from the local wheel
  # cache) and wasmtime from a wheel re-packed from the installed distribution.
  CACHE="${CONTRACTLENS_WHEEL_CACHE:-$WORK/wheels}"
  if [ -z "${CONTRACTLENS_WHEEL_CACHE:-}" ]; then
    mkdir -p "$CACHE" && cp /usr/share/python-wheels/setuptools-*.whl "$CACHE/" 2>/dev/null
    python3 - "$CACHE" <<'PY'
import base64, csv, hashlib, io, sys, zipfile
from importlib import metadata
d = metadata.distribution("wasmtime")
tag = next(l.split(": ", 1)[1] for l in d.read_text("WHEEL").splitlines() if l.startswith("Tag: "))
name = f"{sys.argv[1]}/wasmtime-{d.version}-{tag}.whl"
rows, buf = [], io.BytesIO()
with zipfile.ZipFile(buf, "w", zipfile.ZIP_DEFLATED) as z:
    for f in d.files:
        p = str(f)
        if p.endswith("RECORD") or p.startswith("..") or "__pycache__" in p or p.endswith("INSTALLER"):
            continue
        b = f.locate().read_bytes()
        z.writestr(p, b)
        rows.append((p, "sha256=" + base64.urlsafe_b64encode(hashlib.sha256(b).digest()).rstrip(b"=").decode(), str(len(b))))
    rec = f"wasmtime-{d.version}.dist-info/RECORD"
    out = io.StringIO(); csv.writer(out).writerows(rows + [(rec, "", "")])
    z.writestr(rec, out.getvalue())
open(name, "wb").write(buf.getvalue())
PY
  fi
  python3 -m venv --without-pip "$WORK/venv"
  expect 0 "wrapper: offline install into a fresh venv (no index, no build isolation)" offline python3 -m pip --python "$WORK/venv/bin/python" install -q --no-index --find-links "$CACHE" setuptools wasmtime
  expect 0 "wrapper: pip install of the generated package (declared build-system)" offline python3 -m pip --python "$WORK/venv/bin/python" install -q --no-index --find-links "$CACHE" --no-build-isolation ./outA/python
  expect 0 "wrapper: installed package runs offline" offline sh -c "cd / && '$WORK/venv/bin/python' -c 'import $PKG as m; print(m.PACKAGE_VERSION, m.info()[\"irDigest\"] == m.IR_DIGEST)'"
  grep_last "+ir\..* True"
  if command -v mypy >/dev/null; then
    printf 'from %s import forward, Source\nx: Source = {"order_id": "A", "currency": "EUR", "amount": __import__("decimal").Decimal("1"), "status": "shipped"}\nprint(forward(x)["state"])\n' "$PKG" > "$WORK/usage.py"
    expect 0 "wrapper: mypy --strict on a usage file" sh -c "cd outA/python && mypy --strict '$WORK/usage.py'"
  else
    echo "skip mypy --strict (mypy is not installed in this image)"
  fi
else
  echo "skip python wrapper checks (pip install wasmtime)"
fi
if command -v node >/dev/null; then
  expect 0 "generated ts package tests (corpus parity)" sh -c "cd outA/ts && node --test test/"
  grep_last "ts parity: [1-9][0-9]* cases, 0 mismatches"
  expect 0 "npm pack of the generated package" sh -c "cd outA/ts && npm pack --silent --pack-destination '$WORK' >/dev/null"
  mkdir -p "$WORK/npm-app" && (cd "$WORK/npm-app" && npm init -y >/dev/null 2>&1)
  expect 0 "npm offline install of the packed package" offline sh -c "cd '$WORK/npm-app' && npm install --offline --no-audit --no-fund '$WORK'/contractlens-order-to-invoice-explicit-loss-*.tgz"
  expect 0 "installed js package runs offline" offline sh -c "cd '$WORK/npm-app' && node --input-type=module -e \"import * as m from 'contractlens-order-to-invoice-explicit-loss'; const r = m.forward({order_id: 'A-1', currency: 'EUR', amount: '12.30', status: 'pending'}); if (r.state !== 'open' || r.total_cents !== 1230) throw new Error(JSON.stringify(r)); console.log('js package ok', m.PACKAGE_VERSION);\""
  if command -v tsc >/dev/null; then
    printf 'import { forward, type Source } from "contractlens-order-to-invoice-explicit-loss";\nconst x: Source = { order_id: "A", currency: "EUR", amount: "1.00", status: "shipped" };\nconsole.log(forward(x).state);\n' > "$WORK/npm-app/usage.ts"
    expect 0 "wrapper: tsc --noEmit --strict on a usage file" sh -c "cd '$WORK/npm-app' && tsc --noEmit --strict --module nodenext --moduleResolution nodenext usage.ts"
  else
    echo "skip tsc --noEmit --strict (typescript is not installed in this image)"
  fi
fi
# core#23: changing the mode of a verified mapping makes its stored result stale.
expect 0 "verified result before the mode change" "$CL" verify mappings/order-to-invoice.explicit-loss.yaml
sed -i 's/^mode: preserve_selected$/mode: explicit_loss/; s/^lossPolicy: {reviewer: finance-integration-owner}$/lossPolicy: {allow: [status], reviewer: finance-integration-owner}/' mappings/order-to-invoice.explicit-loss.yaml
expect 4 "gate --strict: mode changed to explicit_loss, result is stale" "$CL" gate latest --strict
grep_last "STALE\|stale"

# Demo C: an enum value added to the hub schema affects the second hop and the composition.
cd "$WORK/examples/multi-hop"
cp schemas/hub.csv "$WORK/hub-old.csv"
sed -i '1s/enum(WEB|APP|STORE)/enum(WEB|APP|STORE|KIOSK)/' schemas/hub.csv
expect 3 "Demo C: drift of the hub enum affects hub-to-bi" "$CL" drift "$WORK/hub-old.csv" schemas/hub.csv --mapping mappings/hub-to-bi.yaml
grep_last "mapping affected by"
expect 3 "Demo C: re-composed chain is re-verified and still loses channel" "$CL" compose chain.yaml
grep_last "COUNTEREXAMPLE   collision:channel"

# Demo D: lens with a caller-owned, encrypted complement store.
cd "$WORK/examples/lens-complement"
expect 0 "Demo D: lens verifies" "$CL" verify mappings/order-view.yaml
expect 0 "Demo D: lens fixtures (lens_put_get) on interpreter and WASM" "$CL" test mappings/order-view.yaml --fixtures fixtures.yaml
grep_last "0 failed"
expect 0 "Demo D: compile lens adapters" "$CL" compile mappings/order-view.yaml --target all --out out
if [ $HAVE_WASMTIME = 1 ]; then
  expect 0 "Demo D: python store-backed lens offline" offline python3 demo.py out/python
  grep_last "demo D (encrypted file store"
fi
if command -v node >/dev/null; then
  expect 0 "Demo D: node store-backed lens offline" offline node demo.mjs out/ts
  grep_last "demo D (AES-256-GCM file store)"
fi

rm -rf "$WORK"
if [ $FAIL = 0 ]; then echo "E2E PASSED"; else echo "E2E FAILED"; fi
exit $FAIL
