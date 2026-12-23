#!/usr/bin/env sh
# Regenerate the checked-in Swift/Kotlin/Python UniFFI bindings from the compiled
# sync-engine library. Run this after changing src/ffi.rs or the uniffi
# version in sync-engine/Cargo.toml, and commit the result.
#
# Usage: crates/generate-bindings.sh
set -eu

cd "$(dirname "$0")"

# Build the cdylib the bindgen reads the interface metadata from, plus the
# bindgen binary itself (same uniffi version as the runtime, by
# construction: both come from this workspace's Cargo.lock).
cargo build -p sync-engine
cargo build -p sync-engine --features bindgen --bin uniffi-bindgen

case "$(uname -s)" in
  Darwin) LIB="target/debug/libsync_engine.dylib" ;;
  *)      LIB="target/debug/libsync_engine.so" ;;
esac

# Per-crate config (Kotlin package, Swift module name) is read from
# sync-engine/uniffi.toml automatically. --no-format keeps generation
# reproducible without swift-format/ktlint installed.
for language in swift kotlin python; do
  ./target/debug/uniffi-bindgen generate \
    --language "$language" \
    --no-format \
    --out-dir "sync-engine/bindings/$language" \
    "$LIB"
done

# The macOS app compiles the generated Swift bindings as its own
# SwiftPM target (module SyncFlowEngine); keep that checked-in copy in
# sync here so there is exactly one generation path. CI's bindings
# drift check covers this path too.
cp sync-engine/bindings/swift/SyncFlowEngine.swift \
  ../apps/macos/Sources/SyncFlowEngine/SyncFlowEngine.swift

echo "Bindings written to sync-engine/bindings/{swift,kotlin,python}"
