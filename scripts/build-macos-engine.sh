#!/usr/bin/env sh
# Builds the Rust engine as an XCFramework for the macOS app (arm64, needs Apple's Command Line Tools).
# Run before `swift build`, and again after changing the engine.
set -eu

if [ "$(uname -s)" != "Darwin" ]; then
  echo "error: build-macos-engine.sh requires macOS;" >&2
  echo "       this host is $(uname -s). The XCFramework can only be assembled on a Mac." >&2
  exit 1
fi
command -v cargo >/dev/null 2>&1 || {
  echo "error: cargo not found; install Rust (https://rustup.rs) and run:" >&2
  echo "       rustup target add aarch64-apple-darwin" >&2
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

# The oldest macOS the app supports, as in Package.swift; also for the C code.
export MACOSX_DEPLOYMENT_TARGET=13.0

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

# The module name must match what the generated Swift bindings import.
OUT="$ROOT/apps/macos/Frameworks/SyncFlowEngineFFI.xcframework"
rm -rf "$OUT"
mkdir -p "$OUT/macos-arm64/Headers"
cp "$LIB" "$OUT/macos-arm64/"
cp "$ROOT/crates/sync-engine/bindings/swift/SyncFlowEngineFFI.h" "$OUT/macos-arm64/Headers/"
cp "$ROOT/crates/sync-engine/bindings/swift/SyncFlowEngineFFI.modulemap" \
   "$OUT/macos-arm64/Headers/module.modulemap"
# Written by hand, because `xcodebuild -create-xcframework` needs all of Xcode.
cat > "$OUT/Info.plist" <<'PLIST'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>AvailableLibraries</key>
	<array>
		<dict>
			<key>BinaryPath</key>
			<string>libsync_engine.a</string>
			<key>HeadersPath</key>
			<string>Headers</string>
			<key>LibraryIdentifier</key>
			<string>macos-arm64</string>
			<key>LibraryPath</key>
			<string>libsync_engine.a</string>
			<key>SupportedArchitectures</key>
			<array>
				<string>arm64</string>
			</array>
			<key>SupportedPlatform</key>
			<string>macos</string>
		</dict>
	</array>
	<key>CFBundlePackageType</key>
	<string>XFWK</string>
	<key>XCFrameworkFormatVersion</key>
	<string>1.0</string>
</dict>
</plist>
PLIST

echo "XCFramework written to apps/macos/Frameworks/SyncFlowEngineFFI.xcframework"
echo "Next: cd apps/macos && swift build"
