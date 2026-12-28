#!/usr/bin/env bash
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT_DIR"

HOST="${HOST:-0.0.0.0}"
PORT="${1:-${PORT:-8080}}"

echo "==> Перевірка таргета wasm32-unknown-unknown..."
if command -v rustup >/dev/null 2>&1; then
  if ! rustup target list --installed | grep -q '^wasm32-unknown-unknown$'; then
    rustup target add wasm32-unknown-unknown
  fi
fi

echo "==> Збірка gmvm-rs у WebAssembly (release)..."
cargo build --lib --target wasm32-unknown-unknown --release --no-default-features --features web

CRATE_VER="$(awk '/^name = "wasm-bindgen"$/{getline; if ($0 ~ /^version = /) { gsub(/"/, "", $3); print $3; exit }}' Cargo.lock)"

if ! command -v wasm-bindgen >/dev/null 2>&1; then
  echo "==> Встановлюю wasm-bindgen-cli ${CRATE_VER:-latest}..."
  if [ -n "$CRATE_VER" ]; then
    cargo install wasm-bindgen-cli --version "$CRATE_VER"
  else
    cargo install wasm-bindgen-cli
  fi
else
  CLI_VER="$(wasm-bindgen --version | awk '{print $2}')"
  if [ -n "$CRATE_VER" ] && [ -n "$CLI_VER" ] && [ "$CLI_VER" != "$CRATE_VER" ]; then
    echo "==> Синхронізація wasm-bindgen crate (${CRATE_VER}) з CLI (${CLI_VER})..."
    if cargo update -p wasm-bindgen --precise "$CLI_VER"; then
      cargo build --lib --target wasm32-unknown-unknown --release --no-default-features --features web
    else
      echo "==> Оновлюю wasm-bindgen-cli до ${CRATE_VER}..."
      cargo install -f wasm-bindgen-cli --version "$CRATE_VER"
    fi
  fi
fi

echo "==> Генерація JS/WASM бандлу у web/pkg..."
mkdir -p web/pkg
wasm-bindgen \
  --target web \
  --no-typescript \
  --out-dir web/pkg \
  target/wasm32-unknown-unknown/release/gmvm.wasm

LAN_IP=""
if command -v hostname >/dev/null 2>&1; then
  LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
fi

echo ""
echo "==> Збірка завершена! Запускаю веб-сервер на http://${HOST}:${PORT}"
if [ -n "$LAN_IP" ]; then
  echo "    Локальна мережа: http://${LAN_IP}:${PORT}"
fi
echo "    Натисніть Ctrl+C для зупинки."
echo ""

if command -v python3 >/dev/null 2>&1; then
  exec python3 - "$HOST" "$PORT" "$ROOT_DIR/web" << 'PY'
import functools
import http.server
import sys

host = sys.argv[1]
port = int(sys.argv[2])
directory = sys.argv[3]

class WasmHandler(http.server.SimpleHTTPRequestHandler):
    extensions_map = {
        **http.server.SimpleHTTPRequestHandler.extensions_map,
        ".wasm": "application/wasm",
        ".js": "application/javascript",
        ".mjs": "application/javascript",
    }

    def end_headers(self):
        self.send_header("Cache-Control", "no-store, no-cache, must-revalidate, max-age=0")
        self.send_header("Pragma", "no-cache")
        self.send_header("Expires", "0")
        super().end_headers()

handler = functools.partial(WasmHandler, directory=directory)
with http.server.ThreadingHTTPServer((host, port), handler) as httpd:
    httpd.serve_forever()
PY
elif command -v miniserve >/dev/null 2>&1; then
  exec miniserve --interfaces "$HOST" --port "$PORT" --index index.html "$ROOT_DIR/web"
elif command -v npx >/dev/null 2>&1; then
  exec npx --yes serve -l "tcp://${HOST}:${PORT}" "$ROOT_DIR/web"
else
  echo "Помилка: не знайдено python3, miniserve або npx для запуску HTTP-сервера." >&2
  exit 1
fi
