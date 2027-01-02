#!/usr/bin/env bash
# Builds, packs and tests the macOS package on a Mac with Apple silicon, from the current checkout.
# Usage: build-macos.sh OUTPUT_FOLDER, or build-macos.sh strip BUILD_FOLDER for the last step only.
set -euo pipefail
cd "$(dirname "$0")/../.."
strip_and_sign() {
  install_name_tool -id @rpath/romedb.node "$1/libromedb_node.dylib"
  install_name_tool -id @rpath/libromedb_c.dylib "$1/libromedb_c.dylib"
  strip -S "$1/libromedb_node.dylib" "$1/romedb" "$1/libromedb_c.dylib"
  codesign --force --sign - "$1/libromedb_node.dylib" "$1/romedb" "$1/libromedb_c.dylib"
}
if [ "$1" = strip ]; then strip_and_sign "$2"; exit; fi
output="$1"
target=aarch64-apple-darwin
export MACOSX_DEPLOYMENT_TARGET=12.0
cargo build --locked --profile romedb-production --target "$target" -p romedb-node -p romedb-cli -p romedb-c
stripped=$(mktemp -d)
trap 'rm -rf "$stripped"' EXIT
cp "${CARGO_TARGET_DIR:-target}/$target/romedb-production/"{libromedb_node.dylib,romedb,libromedb_c.dylib} "$stripped/"
strip_and_sign "$stripped"
python3 romedb/scripts/pack-platform.py "$target" "$stripped" "$output"
node romedb/scripts/check-platform-package.mjs "$output"
cp "$stripped/libromedb_node.dylib" romedb/bindings/node/romedb.node
mkdir -p romedb/bindings/node/node_modules/@romedb
ln -sfn ../../../client romedb/bindings/node/node_modules/@romedb/client
cd romedb/bindings/node
node --test --test-concurrency=2 test.cjs client-native.test.cjs embedded-client.test.cjs shared-classes.test.cjs
