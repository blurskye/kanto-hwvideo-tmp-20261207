#!/usr/bin/env bash
# Builds the release APK inside the flutter builder shell, from the kanto directory:
#   scripts/builder flutter --artifact frontends/native/mobile/build/app/outputs/flutter-apk/app-release.apk -- bash frontends/native/mobile/tool/build-apk.sh 0.1.0 2
# Use the release version and a build number greater than the last distributed APK.
set -euo pipefail
if [[ $# != 2 || -z ${1:-} || ! ${2:-} =~ ^[1-9][0-9]{0,9}$ ]] || (( $2 > 2100000000 )); then
  echo "Usage: $0 VERSION_NAME VERSION_CODE (1–2100000000)" >&2
  exit 2
fi
kanto=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)
app="$kanto/frontends/native/mobile"
jni="$app/android/app/src/main/jniLibs"
# Gradle and Android state live in the target directory, beside the Cargo builds.
export GRADLE_USER_HOME="$kanto/target/gradle"
export ANDROID_USER_HOME="$kanto/target/android-user"
mkdir -p "$GRADLE_USER_HOME" "$ANDROID_USER_HOME"

cd "$app"
flutter pub get
# Setting CARGO_MANIFEST_DIR to the bridge crate makes the codegen read its sources
# directly instead of running cargo-expand, which would rebuild every dependency.
CARGO_MANIFEST_DIR="$(cd "$app/../mobile_bridge" && pwd)" flutter_rust_bridge_codegen generate

# The bridge library for the phone (arm64) and the x86_64 emulator, in the
# Android release profile.
cd "$kanto"
cargo build --profile android-release -p kanto-mobile-bridge --target aarch64-linux-android
cargo build --profile android-release -p kanto-mobile-bridge --target x86_64-linux-android
# OpenH264, the software video decoder, is C++ and links the NDK's shared C++ runtime,
# which the APK must carry beside the bridge.
ndk=${ANDROID_NDK_HOME:-${ANDROID_NDK_ROOT:-}}
for pair in arm64-v8a:aarch64-linux-android x86_64:x86_64-linux-android; do
  abi=${pair%%:*}
  triple=${pair#*:}
  mkdir -p "$jni/$abi"
  cp "$kanto/target/$triple/android-release/libkanto_mobile_bridge.so" "$jni/$abi/"
  cxx="$ndk/toolchains/llvm/prebuilt/linux-x86_64/sysroot/usr/lib/$triple/libc++_shared.so"
  if [[ ! -f $cxx ]]; then
    echo "The NDK has no libc++_shared.so for $triple (ANDROID_NDK_HOME=${ndk:-unset})" >&2
    exit 1
  fi
  cp "$cxx" "$jni/$abi/"
done

cd "$app"
flutter build apk --release --build-name="$1" --build-number="$2"
ls -la build/app/outputs/flutter-apk/app-release.apk
