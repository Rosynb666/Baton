#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if [[ "$(uname -sm)" != 'Darwin arm64' ]]; then
  echo '请在 Apple Silicon macOS 上构建' >&2
  exit 1
fi
(cd web && npm ci && npm test && npm run build && node scripts/notices.cjs --check)
cargo test --locked --workspace
sep=$'\037'
flags="${CARGO_ENCODED_RUSTFLAGS:-}"
if [[ -z "$flags" && -n "${RUSTFLAGS:-}" ]]; then
  read -r -a original <<< "$RUSTFLAGS"
  flags="$(IFS="$sep"; printf '%s' "${original[*]}")"
fi
for mapping in "$HOME=/build" "${CARGO_HOME:-$HOME/.cargo}=/cargo" "$PWD=/baton"; do
  flags+="${flags:+$sep}--remap-path-prefix=$mapping"
done
touch crates/baton-server/src/main.rs
CARGO_ENCODED_RUSTFLAGS="$flags" cargo build --target-dir target --target aarch64-apple-darwin --release --locked --bin baton
mkdir -p bin
cp target/aarch64-apple-darwin/release/baton bin/baton
cp web/node_modules/typescript/lib/typescript.js bin/typescript.cjs
cp web/node_modules/typescript/LICENSE.txt bin/TypeScript-LICENSE.txt
cp web/node_modules/typescript/ThirdPartyNoticeText.txt bin/TypeScript-NOTICES.txt
chmod +x bin/baton start.sh
python3 qa/smoke.py
python3 scripts/package.py macos-arm64
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
version=$(node -p "require('./web/package.json').version")
for kind in release maintenance; do
  pkg="baton-v$version-macos-arm64-$kind"
  unzip -q "dist/$pkg.zip" -d "$stage"
  python3 "$stage/$pkg/qa/smoke.py"
done
