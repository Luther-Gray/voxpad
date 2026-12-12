#!/usr/bin/env bash
# Build a self-contained Linux release tarball under dist/.
#
#   scripts/package.sh          # run the full test suite first
#   scripts/package.sh --quick  # skip tests (build + assemble only)
set -euo pipefail

root="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$root"

quick=false
if [[ "${1:-}" == "--quick" ]]; then
    quick=true
fi

version="$(sed -n 's/^version = "\(.*\)"$/\1/p' Cargo.toml | head -n1)"
arch="$(uname -m)"
name="voxpad-${version}-linux-${arch}"

if [[ "$quick" == false ]]; then
    cargo test --workspace
fi
cargo build --release

rm -rf "dist/${name}"
mkdir -p "dist/${name}"
install -m755 target/release/voxpad "dist/${name}/voxpad"
install -m644 packaging/voxpad.desktop "dist/${name}/voxpad.desktop"
install -m644 packaging/voxpad.svg "dist/${name}/voxpad.svg"
install -m755 packaging/install.sh "dist/${name}/install.sh"
install -m644 LICENSE README.md "dist/${name}/"

tar -C dist -czf "dist/${name}.tar.gz" "${name}"
printf 'wrote dist/%s.tar.gz\n' "$name"
