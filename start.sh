#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(CDPATH= cd -- "$(dirname -- "$0")" && pwd -P)"
DB_PATH="${BATON_DB_PATH:-$ROOT_DIR/data/baton.db}"
LISTEN_HOST="${BATON_HOST:-${HOST:-127.0.0.1}}"
LISTEN_PORT="${PORT:-3840}"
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

EXTRA_ARGS=("$@")
HAS_HOST=0
HAS_PORT=0
for arg in "${EXTRA_ARGS[@]}"; do
  case "$arg" in
    --host|--host=*) HAS_HOST=1 ;;
    -p|--port|--port=*) HAS_PORT=1 ;;
  esac
done

CMD_ARGS=("--db=$DB_PATH" serve)
if [[ "$HAS_HOST" -eq 0 ]]; then
  CMD_ARGS+=("--host=$LISTEN_HOST")
fi
if [[ "$HAS_PORT" -eq 0 ]]; then
  CMD_ARGS+=("--port=$LISTEN_PORT")
fi

# Auto-detect headless Linux / SSH sessions where xdg-open cannot launch a desktop browser.
HEADLESS=0
if [[ "$(uname -s)" == "Linux" && -z "${DISPLAY:-}" && -z "${WAYLAND_DISPLAY:-}" ]]; then
  HEADLESS=1
fi
if [[ "${BATON_NO_BROWSER:-}" != "1" && "$HEADLESS" -eq 0 ]]; then
  CMD_ARGS+=(--open-browser)
fi
if [[ "${#EXTRA_ARGS[@]}" -gt 0 ]]; then
  CMD_ARGS+=("${EXTRA_ARGS[@]}")
fi

ACCESS_HOST="$LISTEN_HOST"
if [[ "$ACCESS_HOST" == "0.0.0.0" || "$ACCESS_HOST" == "::" ]]; then
  ACCESS_HOST="127.0.0.1"
fi
printf '[Baton] 数据文件: %s\n' "$DB_PATH"
printf '[Baton] 访问地址: http://%s:%s (监听 %s:%s)\n' "$ACCESS_HOST" "$LISTEN_PORT" "$LISTEN_HOST" "$LISTEN_PORT"
if [[ "$HEADLESS" -eq 1 || -n "${SSH_CONNECTION:-}" || -n "${SSH_TTY:-}" ]]; then
  printf '[Baton] 无头/远程模式：如需本机访问，可使用 SSH 端口转发 ssh -L %s:127.0.0.1:%s <host> 或设置 HOST=0.0.0.0\n' "$LISTEN_PORT" "$LISTEN_PORT"
fi
printf '[Baton] 按 Ctrl+C 停止服务\n'
exec "$BIN" "${CMD_ARGS[@]}"
