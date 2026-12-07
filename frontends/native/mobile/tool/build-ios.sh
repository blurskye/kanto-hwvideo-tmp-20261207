#!/usr/bin/env bash
# Builds the iOS app on a Mac with Xcode, Flutter, flutter_rust_bridge_codegen and the
# rustup targets aarch64-apple-ios and aarch64-apple-ios-sim:
#   bash frontends/native/mobile/tool/build-ios.sh
# The ios/ project is not kept in the repository: it is Flutter's template with
# ios-overlay/ copied over it.
set -euo pipefail
kanto=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../../.." && pwd)
app="$kanto/frontends/native/mobile"

cd "$app"
if [[ ! -d ios ]]; then
  # Made in a scratch directory: `flutter create .` would also add its sample test and
  # other missing template files to the app.
  scratch=$(mktemp -d)
  trap 'rm -rf "$scratch"' EXIT
  flutter create --platforms=ios --org bot.kanto --project-name kanto "$scratch/kanto"
  cp -R "$scratch/kanto/ios" ios
fi
cp -R ios-overlay/. ios/
for config in Debug Release; do
  file="ios/Flutter/$config.xcconfig"
  grep -q '"Kanto.xcconfig"' "$file" || echo '#include "Kanto.xcconfig"' >> "$file"
done

flutter pub get
CARGO_MANIFEST_DIR="$(cd "$app/../mobile_bridge" && pwd)" flutter_rust_bridge_codegen generate

# The bridge as a static library for phones and the Apple-silicon simulator.
cd "$kanto"
for target in aarch64-apple-ios aarch64-apple-ios-sim; do
  cargo rustc --release -p kanto-mobile-bridge --lib --target "$target" --crate-type staticlib
  mkdir -p "$app/ios/rust/$target"
  cp "$kanto/target/$target/release/libkanto_mobile_bridge.a" "$app/ios/rust/$target/"
done

cd "$app"
flutter build ios --release --no-codesign
