#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/text-translate"

cargo build --release --target wasm32-unknown-unknown

# 打包到仓库内的 zip（plugin.json + wasm + README.md 位于包根部）。
# 在应用「扩展」面板手动导入该 zip 即可。
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT
cp plugin.json README.md target/wasm32-unknown-unknown/release/text_translate.wasm "$stage"
out="$(pwd)/../text-translate.zip"
if command -v zip >/dev/null 2>&1; then
  (cd "$stage" && zip -j "$out" plugin.json text_translate.wasm README.md)
else
  powershell -Command "Compress-Archive -Path '$(cygpath -w "$stage")\*' -DestinationPath '$(cygpath -w "$out")' -Force"
fi
echo "packaged to plugins/text-translate.zip — 在应用「扩展」面板导入该 zip"