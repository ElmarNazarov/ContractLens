# Run the end-to-end example suite inside the reference toolchain container.
$root = Split-Path -Parent $PSScriptRoot
docker run --rm -v "${root}:/src" -v cl-cargo:/usr/local/cargo/registry -v cl-target:/target -e CARGO_TARGET_DIR=/target -w /src contractlens-dev:local bash scripts/e2e.sh
