#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)"
# Let clap apply CLI overrides, including compact options such as -p3841.
export BATON_DB_PATH="${BATON_DB_PATH:-$ROOT_DIR/data/baton.db}"
export BATON_HOST="${BATON_HOST:-${HOST:-127.0.0.1}}"
export PORT="${PORT:-3840}"
BIN=""
for candidate in bin/baton target/release/baton target/debug/baton; do
  if [[ -f "$ROOT_DIR/$candidate" && -x "$ROOT_DIR/$candidate" ]]; then
    BIN="$ROOT_DIR/$candidate"
    break
  fi
done
if [[ -z "${BIN:-}" ]]; then
  echo "[Baton] 未找到可运行的 baton。请检查解压后的 bin/baton 和执行权限（chmod +x bin/baton）。" >&2
  exit 1
fi

# Forward "$@" directly so an empty argument list also works with Bash 3.2 and set -u.
AUTO_OPEN=1
for arg in "$@"; do
  if [[ "$arg" == --open-browser ]]; then
    AUTO_OPEN=0
  fi
done
if [[ "$AUTO_OPEN" == 1 && "${BATON_NO_BROWSER:-}" != 1 && -z "${SSH_CONNECTION:-}${SSH_TTY:-}" ]]; then
  set -- --open-browser "$@"
fi
exec "$BIN" serve "$@"
