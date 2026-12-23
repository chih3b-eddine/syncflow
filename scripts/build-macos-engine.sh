#!/usr/bin/env sh
# Build the Rust sync engine as an XCFramework for the macOS app.
#
# The macOS app (apps/macos) is a SwiftPM package whose SyncFlowEngine
# target wraps the checked-in UniFFI Swift bindings and links the Rust
# static library through a binaryTarget:
#
#   apps/macos/Frameworks/SyncFlowEngineFFI.xcframework   (gitignored)
#
# SwiftPM requires that XCFramework to exist before `swift build`, so run
# this script first on a fresh checkout, and again after changing the
# Rust engine. CI and the release workflow run it before building.
#
# arm64 only: the target hardware is Apple Silicon (MacBook Air M4).
# Requires macOS with Xcode command-line tools (xcodebuild) and Rust
# with the aarch64-apple-darwin target:
#
#   rustup target add aarch64-apple-darwin
#   sh scripts/build-macos-engine.sh
#   cd apps/macos && swift build && swift test
set -eu

if [ "$(uname -s)" != "Darwin" ]; then
  echo "error: build-macos-engine.sh requires macOS (xcodebuild -create-xcframework);" >&2
  echo "       this host is $(uname -s). The XCFramework can only be assembled on a Mac." >&2
  exit 1
fi
command -v cargo >/dev/null 2>&1 || {
  echo "error: cargo not found; install Rust (https://rustup.rs) and run:" >&2
  echo "       rustup target add aarch64-apple-darwin" >&2
  exit 1
}
command -v xcodebuild >/dev/null 2>&1 || {
  echo "error: xcodebuild not found; install Xcode command-line tools." >&2
  exit 1
}

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
TARGET="aarch64-apple-darwin"
PROFILE="${SYNCFLOW_ENGINE_PROFILE:-release}"
case "$PROFILE" in
  release) CARGO_PROFILE_FLAG="--release" ;;
  debug)   CARGO_PROFILE_FLAG="" ;;
  *) echo "error: SYNCFLOW_ENGINE_PROFILE must be release or debug" >&2; exit 1 ;;
esac

echo "Building sync-engine staticlib ($TARGET, $PROFILE)..."
# shellcheck disable=SC2086
cargo build --manifest-path "$ROOT/crates/Cargo.toml" -p sync-engine \
  --target "$TARGET" $CARGO_PROFILE_FLAG

# Respect CARGO_TARGET_DIR the way cargo does.
TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/crates/target}"
LIB="$TARGET_DIR/$TARGET/$PROFILE/libsync_engine.a"
if [ ! -f "$LIB" ]; then
  echo "error: expected static library not found: $LIB" >&2
  echo "       (is the $TARGET Rust target installed? rustup target add $TARGET)" >&2
  exit 1
fi

# Headers for the XCFramework: the UniFFI-generated C header + modulemap.
# The modulemap declares module SyncFlowEngineFFI, matching the SwiftPM
# binaryTarget name, which is what the generated Swift bindings import.
HEADERS="$(mktemp -d)"
trap 'rm -rf "$HEADERS"' EXIT
cp "$ROOT/crates/sync-engine/bindings/swift/SyncFlowEngineFFI.h" "$HEADERS/"
cp "$ROOT/crates/sync-engine/bindings/swift/SyncFlowEngineFFI.modulemap" \
   "$HEADERS/module.modulemap"

OUT="$ROOT/apps/macos/Frameworks/SyncFlowEngineFFI.xcframework"
mkdir -p "$(dirname "$OUT")"
rm -rf "$OUT"
xcodebuild -create-xcframework \
  -library "$LIB" \
  -headers "$HEADERS" \
  -output "$OUT"

echo "XCFramework written to apps/macos/Frameworks/SyncFlowEngineFFI.xcframework"
echo "Next: cd apps/macos && swift build"
