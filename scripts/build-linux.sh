#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."

UNAME_S="$(uname -s)"
UNAME_M="$(uname -m)"
if [[ "$UNAME_S" != "Linux" ]]; then
  echo "请在 Linux 环境下运行此构建脚本" >&2
  exit 1
fi

case "$UNAME_M" in
  x86_64|amd64)
    PLATFORM="linux-x86_64"
    MUSL_TARGET="x86_64-unknown-linux-musl"
    ;;
  aarch64|arm64)
    PLATFORM="linux-arm64"
    MUSL_TARGET="aarch64-unknown-linux-musl"
    ;;
  *)
    echo "暂不支持的 Linux 架构: $UNAME_M" >&2
    exit 1
    ;;
esac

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
BUILT_BIN=""
if [[ "${BATON_SKIP_MUSL:-0}" != "1" ]] && command -v musl-gcc >/dev/null 2>&1; then
  rustup target add "$MUSL_TARGET" >/dev/null 2>&1 || true
  musl_flags="$flags${flags:+$sep}-C${sep}target-feature=+crt-static"
  cc_env="CC_${MUSL_TARGET//-/_}"
  if env "$cc_env=musl-gcc" CARGO_ENCODED_RUSTFLAGS="$musl_flags" \
    cargo build --release --locked --target "$MUSL_TARGET" --bin baton; then
    BUILT_BIN="target/$MUSL_TARGET/release/baton"
  else
    echo "[Baton] musl 静态构建失败，回退到本地 glibc 构建。" >&2
  fi
fi

if [[ -z "$BUILT_BIN" ]]; then
  CARGO_ENCODED_RUSTFLAGS="$flags" cargo build --release --locked --bin baton
  BUILT_BIN="target/release/baton"
fi

mkdir -p bin
cp "$BUILT_BIN" bin/baton
cp web/node_modules/typescript/lib/typescript.js bin/typescript.cjs
cp web/node_modules/typescript/LICENSE.txt bin/TypeScript-LICENSE.txt
cp web/node_modules/typescript/ThirdPartyNoticeText.txt bin/TypeScript-NOTICES.txt
python3 -c "from pathlib import Path; p=Path('start.sh'); p.write_bytes(p.read_bytes().replace(b'\r\n', b'\n'))"
chmod 0755 bin/baton start.sh

python3 qa/smoke.py
python3 scripts/package.py "$PLATFORM"

stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
version=$(node -p "require('./web/package.json').version")
for kind in release maintenance; do
  pkg="baton-v$version-$PLATFORM-$kind"
  tar -xzf "dist/$pkg.tar.gz" -C "$stage"
  test -x "$stage/$pkg/start.sh"
  test -x "$stage/$pkg/bin/baton"
  python3 "$stage/$pkg/qa/smoke.py"
done
