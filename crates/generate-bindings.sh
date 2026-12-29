#!/usr/bin/env sh
# Regenerates the Swift, Kotlin and Python bindings. Run after changing the FFI or the uniffi
# version.
set -eu

cd "$(dirname "$0")"

# The generator must be the same uniffi version as the library.
cargo build -p sync-engine
cargo build -p sync-engine --features bindgen --bin uniffi-bindgen

case "$(uname -s)" in
  Darwin) LIB="target/debug/libsync_engine.dylib" ;;
  *)      LIB="target/debug/libsync_engine.so" ;;
esac

# --no-format keeps the output the same on every machine.
for language in swift kotlin python; do
  ./target/debug/uniffi-bindgen generate \
    --language "$language" \
    --no-format \
    --out-dir "sync-engine/bindings/$language" \
    "$LIB"
done

# The macOS app compiles its own copy.
cp sync-engine/bindings/swift/SyncFlowEngine.swift \
  ../apps/macos/Sources/SyncFlowEngine/SyncFlowEngine.swift

echo "Bindings written to sync-engine/bindings/{swift,kotlin,python}"
