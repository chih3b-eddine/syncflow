#!/bin/sh
# Compile the icon macOS 26 and later show in its default, dark, clear and tinted styles.
# Needs macOS 26 and Xcode 26.
set -eu
cd "$(dirname "$0")/../apps/macos"
out=.build/icon
rm -rf "$out"
mkdir -p "$out"
xcrun actool SyncFlow.icon --compile "$out" --app-icon SyncFlow \
  --platform macosx --target-device mac --minimum-deployment-target 26.0 \
  --output-partial-info-plist "$out/partial.plist" \
  --output-format human-readable-text --errors --warnings --notices
# actool can fail without saying so in its exit code.
if ! xcrun assetutil --info "$out/Assets.car" | grep -q '"Name" : "SyncFlow"'; then
  echo "actool did not produce the SyncFlow icon" >&2
  exit 1
fi
echo "Icon written to apps/macos/$out/Assets.car"
