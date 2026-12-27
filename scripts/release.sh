#!/usr/bin/env bash
# Build the release binary and publish a GitHub release (tag + asset + sha256).
# RULE: releases happen only when Rodrigo explicitly decides — never mint a
# tag/release automatically from a commit or fix. Commits go to main untagged.
# Future setup installs only need the asset: download, verify, put it on PATH.
set -euo pipefail
cd "$(dirname "$0")/.."

VERSION="${1:-$(grep -m1 '^version' Cargo.toml | cut -d'"' -f2)}"
TAG="v$VERSION"

if git rev-parse "$TAG" >/dev/null 2>&1; then
  echo "tag $TAG ja existe; suba a versao no Cargo.toml antes" >&2
  exit 1
fi
if [ -n "$(git status --porcelain)" ]; then
  echo "arvore suja; commite antes de lancar" >&2
  exit 1
fi
# gh tags the remote branch, so an unpushed commit would tag the wrong source.
git fetch -q origin main
if [ "$(git rev-parse HEAD)" != "$(git rev-parse origin/main)" ]; then
  echo "HEAD difere de origin/main; faca push antes de lancar" >&2
  exit 1
fi

export PATH="$HOME/.local/share/cargo/bin:$PATH"
cargo build --release

asset="rn-pad-linux-x86_64"
cp target/release/rn-pad "$asset"
sha256sum "$asset" > "$asset.sha256"

gh release create "$TAG" \
  --title "RN-pad $TAG" \
  --notes "Daemon RN-pad $TAG (linux x86_64). Verifique com: sha256sum -c $asset.sha256" \
  "$asset" "$asset.sha256"

rm -f "$asset" "$asset.sha256"
echo "release $TAG publicada"
