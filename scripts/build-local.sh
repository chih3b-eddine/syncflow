#!/bin/sh
# Builds the Android and Mac apps on a Mac that has no developer tools yet.
#
#   sh scripts/build-local.sh VERSION [FOLDER] [KEY_FOLDER]
#
# FOLDER is where the apps go (default: dist/). KEY_FOLDER holds the key that signs
# the Android app: release.keystore, and its password in password.txt. Without it,
# the script offers to create one.
#
# Tools, caches and a copy of the source go in a temporary folder, deleted at the
# end even if the build fails. Only the two apps are left. What does stay is
# Apple's Command Line Tools, if they were missing, and Android's debug key in
# ~/.android, so that a later build can update an installed app.
#
# Instead of KEY_FOLDER, SYNCFLOW_KEYSTORE (a file) and SYNCFLOW_KEYSTORE_PASSWORD
# work too, with SYNCFLOW_KEY_ALIAS if the file holds several keys and
# SYNCFLOW_KEY_PASSWORD if the key has its own password.
set -eu

# Android's command line tools; Google publishes this SHA-1 in repository2-3.xml.
SDK_TOOLS="commandlinetools-mac-13114758_latest.zip"
SDK_TOOLS_SHA1="c3e06a1959762e89167d1cbaa988605f6f7c1d24"
JDK="https://api.adoptium.net/v3/binary/latest/17/ga/mac/aarch64/jdk/hotspot/normal/eclipse"
NDK_VERSION="27.0.12077973"  # the default of the Android Gradle plugin

fail() { echo "error: $*" >&2; exit 1; }
step() { printf '\n==> %s\n' "$*"; }
download() { curl -fL --retry 3 --progress-bar -o "$2" "$1"; }

if [ $# -lt 1 ] || [ $# -gt 3 ]; then
  fail "usage: sh scripts/build-local.sh VERSION [FOLDER] [KEY_FOLDER]"
fi
[ "$(uname -s)-$(uname -m)" = "Darwin-arm64" ] || fail "this needs a Mac with Apple silicon"

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
VERSION="${1#v}"
OUT="${2:-$ROOT/dist}"
mkdir -p "$OUT"
OUT="$(cd "$OUT" && pwd)"

# The key that signs the Android app. Asked first, so the build can be left alone.
KEYS=""
NEW_KEY=""
KEYSTORE=""
if [ $# -eq 3 ]; then
  KEYS="$3"
  [ -f "$KEYS/release.keystore" ] || fail "no release.keystore in $KEYS"
  [ -f "$KEYS/password.txt" ] || fail "no password.txt in $KEYS"
elif [ -n "${SYNCFLOW_KEYSTORE:-}" ]; then
  KEYSTORE="$SYNCFLOW_KEYSTORE"
  [ -f "$KEYSTORE" ] || fail "no keystore at $KEYSTORE"
  [ -n "${SYNCFLOW_KEYSTORE_PASSWORD:-}" ] || fail "set SYNCFLOW_KEYSTORE_PASSWORD too"
elif [ -t 0 ]; then
  echo "No signing key was given. An Android app can only be updated by one signed with"
  echo "the same key, so keep the key and use it for every version."
  printf 'Create a key, or use one from a folder? Otherwise a debug key is used. [y/N] '
  read -r answer || answer=""
  case "$answer" in
    [yY]*)
      printf 'Folder for the key [%s]: ' "$HOME/syncflow-signing"
      read -r KEYS || KEYS=""
      # A typed ~ is not expanded by the shell.
      case "$KEYS" in
        "") KEYS="$HOME/syncflow-signing" ;;
        "~/"*) KEYS="$HOME/${KEYS#??}" ;;
      esac
      if [ -f "$KEYS/release.keystore" ] && [ -f "$KEYS/password.txt" ]; then
        echo "That folder has a key already; using it."
      elif [ -e "$KEYS/release.keystore" ] || [ -e "$KEYS/password.txt" ]; then
        fail "$KEYS holds only one of release.keystore and password.txt; nothing was changed"
      else
        case "$KEYS" in /*) ;; *) KEYS="$PWD/$KEYS" ;; esac
        case "$KEYS/" in "$ROOT"/*) fail "keep the key outside the repository" ;; esac
        mkdir -p "$KEYS"
        NEW_KEY=1
      fi ;;
  esac
else
  echo "No signing key was given: using this Mac's debug key."
fi
if [ -n "$KEYS" ]; then
  KEYS="$(cd "$KEYS" && pwd)"
  KEYSTORE="$KEYS/release.keystore"
elif [ -n "$KEYSTORE" ]; then
  # Gradle would look for a relative path in the temporary copy.
  KEYSTORE="$(cd "$(dirname "$KEYSTORE")" && pwd)/$(basename "$KEYSTORE")"
fi

if ! xcode-select -p >/dev/null 2>&1; then
  step "Installing Apple's Command Line Tools: accept the window that opens"
  xcode-select --install >/dev/null 2>&1 || true
  until xcode-select -p >/dev/null 2>&1; do sleep 5; done
fi

WORK="$(mktemp -d)"
TOOLS_PID=""
cleanup() {
  if [ -n "$TOOLS_PID" ]; then
    # Stop the downloads first, or they could write to the folder again.
    pkill -P "$TOOLS_PID" 2>/dev/null || true
    kill "$TOOLS_PID" 2>/dev/null || true
    wait "$TOOLS_PID" 2>/dev/null || true
  fi
  rm -rf "$WORK"
}
trap cleanup EXIT
trap 'exit 130' INT
trap 'exit 143' TERM HUP

# Only the tools below are used, never ones already on this Mac.
unset SDKROOT CARGO_TARGET_DIR CARGO_BUILD_TARGET RUSTFLAGS RUSTUP_TOOLCHAIN \
  ANDROID_SDK_ROOT ANDROID_NDK_ROOT ANDROID_NDK SYNCFLOW_ENGINE_PROFILE
export TMPDIR="$WORK/tmp"
export RUSTUP_HOME="$WORK/rustup" CARGO_HOME="$WORK/cargo"
export JAVA_HOME="$WORK/jdk/Contents/Home"
export ANDROID_HOME="$WORK/android-sdk"
export ANDROID_NDK_HOME="$ANDROID_HOME/ndk/$NDK_VERSION"
export GRADLE_USER_HOME="$WORK/gradle"
export PATH="$CARGO_HOME/bin:$JAVA_HOME/bin:/usr/bin:/bin:/usr/sbin:/sbin"
SRC="$WORK/src"
mkdir -p "$TMPDIR" "$SRC" "$WORK/jdk" "$ANDROID_HOME" "$WORK/done"

step "Copying the source and setting version $VERSION"
tar -C "$ROOT" -cf - --exclude .git --exclude target --exclude .build \
  --exclude .gradle --exclude build --exclude dist --exclude jniLibs \
  --exclude '*.xcframework' --exclude '*.keystore' --exclude '*.jks' . | tar -C "$SRC" -xf -
python3 "$SRC/scripts/sync-version.py" --set "$VERSION"
cd "$SRC"

step "Getting Java"
download "$JDK" "$WORK/jdk.tar.gz"
tar -xzf "$WORK/jdk.tar.gz" -C "$WORK/jdk" --strip-components 1

if [ -n "$KEYSTORE" ]; then
  step "Signing key"
  if [ -n "$NEW_KEY" ]; then
    (
      umask 077
      mkdir "$WORK/key"
      openssl rand -hex 24 > "$WORK/key/password.txt"
      KEY_PASSWORD="$(cat "$WORK/key/password.txt")"
      export KEY_PASSWORD
      keytool -genkeypair -keystore "$WORK/key/release.keystore" -storetype PKCS12 \
        -storepass:env KEY_PASSWORD -alias syncflow -dname "CN=SyncFlow" \
        -keyalg RSA -keysize 4096 -validity 10000
    )
    # The keystore last: it is what tells that the key is complete.
    mv -n "$WORK/key/password.txt" "$KEYS/"
    mv -n "$WORK/key/release.keystore" "$KEYS/"
    echo "Created in $KEYS"
    echo "Keep a copy of that folder somewhere safe; it cannot be made again."
  fi
  if [ -n "$KEYS" ]; then
    SYNCFLOW_KEYSTORE_PASSWORD="$(head -1 "$KEYS/password.txt")"
    SYNCFLOW_KEY_PASSWORD="$SYNCFLOW_KEYSTORE_PASSWORD"
    SYNCFLOW_KEY_ALIAS=""
  fi
  export SYNCFLOW_KEYSTORE="$KEYSTORE" SYNCFLOW_KEYSTORE_PASSWORD
  export SYNCFLOW_KEY_PASSWORD="${SYNCFLOW_KEY_PASSWORD:-$SYNCFLOW_KEYSTORE_PASSWORD}"
  KEYS_LIST="$(keytool -J-Duser.language=en -list -keystore "$KEYSTORE" \
    -storepass:env SYNCFLOW_KEYSTORE_PASSWORD 2>&1)" ||
    fail "the password does not open $KEYSTORE: $KEYS_LIST"
  if [ -z "${SYNCFLOW_KEY_ALIAS:-}" ]; then
    SYNCFLOW_KEY_ALIAS="$(echo "$KEYS_LIST" | sed -n 's/^\([^,]*\),.*PrivateKeyEntry.*/\1/p')"
    [ "$(echo "$SYNCFLOW_KEY_ALIAS" | grep -c .)" = 1 ] ||
      fail "expected one key in $KEYSTORE; use the SYNCFLOW_KEYSTORE variables to choose one"
  fi
  export SYNCFLOW_KEY_ALIAS
  echo "Signing with the key \"$SYNCFLOW_KEY_ALIAS\" in $KEYSTORE"
fi

get_android_tools() {
  download "https://dl.google.com/android/repository/$SDK_TOOLS" "$WORK/sdk-tools.zip"
  echo "$SDK_TOOLS_SHA1  $WORK/sdk-tools.zip" | shasum -c -
  unzip -q "$WORK/sdk-tools.zip" -d "$WORK"
  SDKMANAGER="$WORK/cmdline-tools/bin/sdkmanager"
  yes | "$SDKMANAGER" --sdk_root="$ANDROID_HOME" --licenses >/dev/null
  "$SDKMANAGER" --sdk_root="$ANDROID_HOME" \
    "platforms;android-35" "build-tools;34.0.0" "ndk;$NDK_VERSION" >/dev/null
}

step "Getting the Android SDK in the background (accepts Google's licences)"
get_android_tools >"$WORK/android-tools.log" 2>&1 &
TOOLS_PID=$!

step "Getting Rust"
download https://sh.rustup.rs "$WORK/rustup-init.sh"
sh "$WORK/rustup-init.sh" -y --quiet --no-modify-path --profile minimal \
  --default-toolchain none
rustup toolchain install  # the version in rust-toolchain.toml
rustup target add aarch64-linux-android aarch64-apple-darwin
cargo install --quiet --locked cargo-ndk

step "Building the Mac app"
# From macOS 27 on, SwiftUI needs a compiler plugin that only Xcode has. The
# Command Line Tools include the older SDK too, which does not need it.
OLDER_SDK="$(xcode-select -p)/SDKs/MacOSX26.sdk"
if [ -d "$OLDER_SDK" ]; then export SDKROOT="$OLDER_SDK"; fi
python3 scripts/package-release.py --icon-optional --out "$WORK/mac"
tar -xzf "$WORK/mac/"syncflow-*.tar.gz -C "$WORK/done" --strip-components 1
unset SDKROOT

step "Waiting for the Android SDK"
wait "$TOOLS_PID" || { cat "$WORK/android-tools.log" >&2; fail "could not get the Android SDK"; }
TOOLS_PID=""

step "Building the Android app"
(cd crates && cargo ndk -t arm64-v8a -o ../apps/android/app/src/main/jniLibs \
  build --release -p sync-engine)
if [ -n "$KEYSTORE" ]; then
  TASK=assembleRelease
  BUILT=release/app-release.apk
  APK="syncflow-v$VERSION-android-arm64.apk"
else
  TASK=assembleDebug
  BUILT=debug/app-debug.apk
  APK="syncflow-v$VERSION-android-arm64-debug.apk"
fi
# No daemons, which would outlive this script.
(cd apps/android && sh ./gradlew --no-daemon \
  -Pkotlin.compiler.execution.strategy=in-process "$TASK")
cp "apps/android/app/build/outputs/apk/$BUILT" "$WORK/done/$APK"

# Both builds worked, so replace what an earlier run left.
rm -rf "$OUT/SyncFlow.app"
mv "$WORK/done/SyncFlow.app" "$WORK/done/$APK" "$OUT/"

step "Done"
echo "$OUT/$APK"
echo "$OUT/SyncFlow.app"
