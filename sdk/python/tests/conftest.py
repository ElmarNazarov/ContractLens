"""Starts a real contractlens-server for the SDK tests: personal mode, and team mode with two
bearer tokens (alice, bob)."""

from __future__ import annotations

import os
import shutil
import socket
import subprocess
import tempfile
import time
from collections.abc import Iterator

import httpx
import pytest


def _free_port() -> int:
    with socket.socket() as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


@pytest.fixture(scope="session")
def api_url() -> Iterator[str]:
    exe = os.environ.get("CONTRACTLENS_SERVER_BIN") or shutil.which("contractlens-server")
    if not exe:
        pytest.skip("contractlens-server binary not available (set CONTRACTLENS_SERVER_BIN)")
    port = _free_port()
    data = tempfile.mkdtemp(prefix="cl-mcp-")
    proc = subprocess.Popen([exe, "--bind", f"127.0.0.1:{port}", "--data", data], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    url = f"http://127.0.0.1:{port}"
    for _ in range(100):
        try:
            if httpx.get(url + "/health").status_code == 200:
                break
        except httpx.HTTPError:
            time.sleep(0.1)
    else:
        proc.kill()
        raise RuntimeError("server did not start")
    yield url
    proc.terminate()
    proc.wait(10)
    shutil.rmtree(data, ignore_errors=True)


@pytest.fixture(scope="session")
def team_api() -> Iterator[dict[str, str]]:
    exe = os.environ.get("CONTRACTLENS_SERVER_BIN") or shutil.which("contractlens-server")
    if not exe:
        pytest.skip("contractlens-server binary not available (set CONTRACTLENS_SERVER_BIN)")
    data = tempfile.mkdtemp(prefix="cl-sdk-team-")
    port = _free_port()
    tokens = {"alice": "alice-token-0001", "bob": "bob-token-0002"}
    lines = [f"mode: team\nbind: 127.0.0.1:{port}\ndataDir: {data}/data\nauth:\n  tokens:"]
    for who, tok in tokens.items():
        hashed = subprocess.check_output([exe, "hash-token", tok], text=True).strip()
        lines.append(f"    - {{sha256: {hashed}, principal: {who}}}")
    cfg = os.path.join(data, "server.yaml")
    with open(cfg, "w", encoding="utf-8") as f:
        f.write("\n".join(lines) + "\n")
    proc = subprocess.Popen([exe, "--config", cfg], stdout=subprocess.DEVNULL, stderr=subprocess.PIPE)
    url = f"http://127.0.0.1:{port}"
    for _ in range(100):
        try:
            if httpx.get(url + "/health").status_code == 200:
                break
        except httpx.HTTPError:
            time.sleep(0.1)
    else:
        proc.kill()
        raise RuntimeError("team server did not start")
    yield {"url": url, **tokens}
    proc.terminate()
    proc.wait(10)
    shutil.rmtree(data, ignore_errors=True)
