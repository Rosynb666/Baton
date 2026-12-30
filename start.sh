#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)"
DB_PATH="${BATON_DB_PATH:-$ROOT_DIR/data/baton.db}"
BIN=""
for candidate in bin/baton target/release/baton target/debug/baton; do
  if [[ -f "$ROOT_DIR/$candidate" && -x "$ROOT_DIR/$candidate" ]]; then
    BIN="$ROOT_DIR/$candidate"
    break
  fi
done
if [[ -z "${BIN:-}" ]]; then
  echo "[Baton] 未找到可运行的 baton。请检查解压后的 bin/baton 和执行权限。" >&2
  exit 1
fi

# Baton creates parent directories and opens the browser only after binding.
set -- "--db=$DB_PATH" serve "--port=${PORT:-3840}"
if [[ "${BATON_NO_BROWSER:-}" != 1 ]]; then
  set -- "$@" --open-browser
fi
printf '[Baton] 数据文件 %s\n[Baton] 按 Ctrl+C 停止服务\n' "$DB_PATH"
exec "$BIN" "$@"
