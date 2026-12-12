#!/usr/bin/env bash
# Wasm-сборка UI (#2362): cargo build под wasm32 + wasm-bindgen CLI
# (версия — из Cargo.lock крейта, CLI обязан совпадать с крейтом).
# Результат: dist/ — index.html + uwuwu_ui.js/.wasm; сервер встраивает
# их в бинарь на своей сборке (server/crates/server/src/api/web_ui.rs
# читает UWUWU_UI_DIST, иначе — placeholder).
set -euo pipefail
cd "$(dirname "$0")"

cargo build --release --target wasm32-unknown-unknown --lib

ver="$(grep -A1 '^name = "wasm-bindgen"$' Cargo.lock | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n1)"
if [ -z "$ver" ]; then
  echo "wasm-bindgen не найден в Cargo.lock" >&2
  exit 1
fi
cli_ver="$(wasm-bindgen --version | grep -oE '[0-9]+\.[0-9]+\.[0-9]+' | head -n1 || true)"
if [ "$cli_ver" != "$ver" ]; then
  echo "нужен wasm-bindgen CLI $ver, стоит ${cli_ver:-нет}: cargo install wasm-bindgen-cli --version $ver --locked" >&2
  exit 1
fi

rm -rf dist
mkdir -p dist
wasm-bindgen --target web --out-dir dist --out-name uwuwu_ui --no-typescript \
  target/wasm32-unknown-unknown/release/uwuwu_ui.wasm
cp index.html dist/index.html
cp manifest.webmanifest sw.js dist/
cp icons/icon-192.png icons/icon-512.png icons/icon-maskable-512.png dist/
ls -lh dist
