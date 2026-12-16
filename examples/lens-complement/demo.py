"""Demo D: a lens whose complement lives in a caller-owned, encrypted store.

Run after `contractlens compile mappings/order-view.yaml --target python --out out`:

    python demo.py out/python

The generated package never writes anything: lens_get_plan / lens_put_plan return a
ComplementUpdatePlan (key, expected version, new version, snapshot or delete) and the caller
applies it with compare-and-set. This file shows two stores implementing the package's
ComplementStore protocol: the package's InMemoryComplementStore, and EncryptedFileComplementStore
below, which keeps one encrypted file per entity key.

EncryptedFileComplementStore is an EXAMPLE. It uses `cryptography`'s AES-GCM when that package is
installed; otherwise a stdlib-only construction (HMAC-SHA256 keystream + HMAC-SHA256 tag,
encrypt-then-MAC) so that the demo runs offline. Use a vetted AEAD and a real key store in
production; key handling, retention and access control are the caller's policy (spec 8.4).
"""
from __future__ import annotations

import hashlib
import hmac
import json
import os
import secrets
import sys
import tempfile
import threading
from pathlib import Path
from typing import Optional

sys.path.insert(0, sys.argv[1] if len(sys.argv) > 1 else "out/python")
import contractlens_order_view as m  # noqa: E402  (generated package)

try:  # pragma: no cover - optional dependency
    from cryptography.hazmat.primitives.ciphers.aead import AESGCM
except ImportError:  # stdlib fallback, see the module docstring
    AESGCM = None


class EncryptedFileComplementStore:
    """One encrypted JSON file per complement key; compare-and-set under a process lock."""

    def __init__(self, directory: Path, key: bytes) -> None:
        if len(key) != 32:
            raise ValueError("key must be 32 bytes")
        self.dir = directory
        self.dir.mkdir(parents=True, exist_ok=True)
        self._enc = hmac.new(key, b"contractlens-demo-enc", hashlib.sha256).digest()
        self._mac = hmac.new(key, b"contractlens-demo-mac", hashlib.sha256).digest()
        self._lock = threading.Lock()

    def _path(self, key: str) -> Path:
        # File names reveal nothing about the entity key.
        return self.dir / (hmac.new(self._mac, key.encode(), hashlib.sha256).hexdigest() + ".bin")

    def _seal(self, plain: bytes) -> bytes:
        nonce = secrets.token_bytes(12)
        if AESGCM is not None:
            return b"G" + nonce + AESGCM(self._enc).encrypt(nonce, plain, None)
        stream = b"".join(
            hmac.new(self._enc, nonce + i.to_bytes(4, "big"), hashlib.sha256).digest()
            for i in range(len(plain) // 32 + 1)
        )
        ct = bytes(a ^ b for a, b in zip(plain, stream))
        tag = hmac.new(self._mac, nonce + ct, hashlib.sha256).digest()
        return b"H" + nonce + ct + tag

    def _open(self, blob: bytes) -> bytes:
        kind, nonce, rest = blob[:1], blob[1:13], blob[13:]
        if kind == b"G":
            if AESGCM is None:
                raise ValueError("entry was written with AES-GCM; install cryptography")
            return AESGCM(self._enc).decrypt(nonce, rest, None)
        ct, tag = rest[:-32], rest[-32:]
        if not hmac.compare_digest(tag, hmac.new(self._mac, nonce + ct, hashlib.sha256).digest()):
            raise ValueError("complement entry failed authentication (tampered)")
        stream = b"".join(
            hmac.new(self._enc, nonce + i.to_bytes(4, "big"), hashlib.sha256).digest()
            for i in range(len(ct) // 32 + 1)
        )
        return bytes(a ^ b for a, b in zip(ct, stream))

    def get(self, key: str) -> Optional[m.StoredComplement]:
        p = self._path(key)
        if not p.exists():
            return None
        doc = json.loads(self._open(p.read_bytes()))
        return m.StoredComplement(doc["snapshot"], doc["version"])

    def compare_and_set(self, key: str, expected_version: Optional[int], plan: m.ComplementUpdatePlan) -> bool:
        with self._lock:
            cur = self.get(key)
            if (cur.version if cur is not None else None) != expected_version:
                return False
            p = self._path(key)
            if plan.delete:
                p.unlink(missing_ok=True)
                return True
            tmp = p.with_suffix(".tmp")
            tmp.write_bytes(self._seal(json.dumps({"snapshot": plan.snapshot, "version": plan.new_version}).encode()))
            os.replace(tmp, p)
            return True


def run(store: m.ComplementStore, label: str) -> None:
    order = {"id": "O-1", "status": "open", "warehouse": "W7", "internal_note": "fragile"}
    t0 = 1_700_000_000

    # get: the portal sees only id and status; the plan records the complement (version 1).
    view, plan = m.lens_get_plan(store, order, now=t0)
    assert view == {"id": "O-1", "status": "open"}, view
    assert plan.expected_version is None and plan.new_version == 1
    m.apply_plan(store, plan)

    # put: the portal ships the order; warehouse and note come back from the store.
    src, plan = m.lens_put_plan(store, {"id": "O-1", "status": "shipped"}, "O-1", now=t0 + 60)
    assert src == dict(order, status="shipped"), src
    assert plan.expected_version == 1 and plan.new_version == 2
    m.apply_plan(store, plan)

    # Two writers race on version 2: the first compare-and-set wins, the second conflicts and
    # retries on the new version.
    a_src, a_plan = m.lens_put_plan(store, {"id": "O-1", "status": "cancelled"}, "O-1", now=t0 + 120)
    b_src, b_plan = m.lens_put_plan(store, {"id": "O-1", "status": "open"}, "O-1", now=t0 + 121)
    m.apply_plan(store, a_plan)
    try:
        m.apply_plan(store, b_plan)
        raise SystemExit("second writer overwrote the first")
    except m.ComplementConflict as e:
        assert e.code == "E_COMPLEMENT_CONFLICT"
    b_src, b_plan = m.lens_put_plan(store, {"id": "O-1", "status": "open"}, "O-1", now=t0 + 122)
    m.apply_plan(store, b_plan)
    assert store.get(m.complement_key("O-1")).version == 4

    # Replay: applying an already-applied plan again is refused; an old snapshot is stale.
    try:
        m.apply_plan(store, b_plan)
        raise SystemExit("replayed plan applied twice")
    except m.ComplementConflict:
        pass
    try:
        m.lens_put({"id": "O-1", "status": "open"}, a_plan.snapshot, 4, t0 + 130)
        raise SystemExit("stale snapshot accepted")
    except m.ContractLensError as e:
        assert e.code == "E_COMPLEMENT_STALE", e

    # TTL: after a day the complement expired; the plan deletes it and the inverse is unavailable.
    try:
        m.lens_put_plan(store, {"id": "O-1", "status": "open"}, "O-1", now=t0 + 122 + 86_401)
        raise SystemExit("expired complement accepted")
    except m.ComplementExpired as e:
        assert e.plan.delete and e.code == "E_COMPLEMENT_EXPIRED"
        m.apply_plan(store, e.plan)
    try:
        m.lens_put_plan(store, {"id": "O-1", "status": "open"}, "O-1", now=t0 + 200_000)
        raise SystemExit("missing complement accepted")
    except m.ContractLensError as e:
        assert e.code == "E_COMPLEMENT_MISSING", e
    print(f"demo D ({label}): get/put, two-writer CAS, replay and TTL ok")


def main() -> None:
    run(m.InMemoryComplementStore(), "in-memory store")
    with tempfile.TemporaryDirectory() as d:
        store = EncryptedFileComplementStore(Path(d), secrets.token_bytes(32))
        run(store, "encrypted file store, " + ("AES-GCM" if AESGCM else "stdlib HMAC construction"))
        # Ciphertext only: neither the warehouse nor the note appears on disk.
        for f in Path(d).iterdir():
            raw = f.read_bytes()
            assert b"W7" not in raw and b"fragile" not in raw
    print(f"proof status of the package: {m.PROOF_STATUS} (IR {m.IR_DIGEST})")


if __name__ == "__main__":
    main()
