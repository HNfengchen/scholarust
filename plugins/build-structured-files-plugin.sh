#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/structured-files"

CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-1}" cargo build --release --target wasm32-unknown-unknown

# 打包到仓库内的 zip（plugin.json + wasm + README.md 位于包根部）。
# 在应用「扩展」面板手动导入该 zip 即可。
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cp plugin.json README.md target/wasm32-unknown-unknown/release/structured_files.wasm "$stage"
out="$(pwd)/../structured-files.zip"
if command -v zip >/dev/null 2>&1; then
  (cd "$stage" && zip -j "$out" plugin.json structured_files.wasm README.md)
else
  win_out="$(cygpath -w "$out")"
  win_stage="$(cygpath -w "$stage")"
  powershell -Command "Compress-Archive -Path '$win_stage/*' -DestinationPath '$win_out' -Force"
fi
echo "packaged to plugins/structured-files.zip — 在应用「扩展」面板导入该 zip"