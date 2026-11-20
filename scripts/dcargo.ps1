# Run cargo inside the reference Linux toolchain container (Linux x86_64 is the reference platform, spec §2).
# Usage: ./scripts/dcargo.ps1 test --workspace
$root = Split-Path -Parent $PSScriptRoot
docker run --rm -v "${root}:/src" -v cl-cargo:/usr/local/cargo/registry -v cl-target:/target -e CARGO_TARGET_DIR=/target -w /src rust:1.100-trixie cargo @args
