#!/usr/bin/env bash
# Generate the platform folders Flutter wants and lay our glue on top of them.
#
# `flutter create` owns android/ and ios/ (they contain hundreds of generated
# files and a full Xcode project). The hand-written pieces - the file-picker and
# background-transfer channels, the foreground service, and the manifest /
# Info.plist entries that go with them - live under `platform/` in this
# repository so they are reviewable, and this script copies them into place
# after generation.
#
# Usage:
#   apps/mobile/scripts/prepare_platforms.sh [--with-rust]
#
#   --with-rust  also build libbitfast_ffi.so for Android with cargo-ndk
#                (needs cargo-ndk and an Android NDK; skipped with a warning
#                otherwise)
set -euo pipefail

here="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
repo="$(cd "$here/../.." && pwd)"
with_rust="false"
for argument in "$@"; do
  case "$argument" in
    --with-rust) with_rust="true" ;;
    *) echo "unknown argument: $argument" >&2; exit 2 ;;
  esac
done

cd "$here"

if ! command -v flutter >/dev/null 2>&1; then
  echo "flutter is not on PATH. Install the Flutter SDK first (docs/MOBILE.md)." >&2
  exit 1
fi

echo "==> flutter create (android, ios)"
flutter create \
  --platforms=android,ios \
  --org com.bitfast \
  --project-name bitfast_mobile \
  --description "Bit-Fast mobile client" \
  .

# `flutter create` must not win over the files this repository owns: restore the
# Dart sources it may have touched, and drop the sample widget test it adds.
if git -C "$repo" rev-parse --is-inside-work-tree >/dev/null 2>&1; then
  echo "==> restoring tracked Dart sources"
  git -C "$repo" checkout -- \
    apps/mobile/lib apps/mobile/test apps/mobile/pubspec.yaml apps/mobile/analysis_options.yaml
fi
rm -f test/widget_test.dart

echo "==> installing the Bit-Fast platform glue"
install -D -m 0644 \
  platform/android/app/src/main/kotlin/com/bitfast/bitfast_mobile/MainActivity.kt \
  android/app/src/main/kotlin/com/bitfast/bitfast_mobile/MainActivity.kt
install -D -m 0644 \
  platform/android/app/src/main/kotlin/com/bitfast/bitfast_mobile/TransferService.kt \
  android/app/src/main/kotlin/com/bitfast/bitfast_mobile/TransferService.kt
install -D -m 0644 platform/android/app/src/main/AndroidManifest.xml android/app/src/main/AndroidManifest.xml
install -D -m 0644 platform/ios/Runner/AppDelegate.swift ios/Runner/AppDelegate.swift
install -D -m 0644 platform/ios/Runner/Info.plist ios/Runner/Info.plist

if [ "$with_rust" = "true" ]; then
  if command -v cargo-ndk >/dev/null 2>&1; then
    echo "==> building libbitfast_ffi.so for Android"
    mkdir -p "$here/android/app/src/main/jniLibs"
    (cd "$repo" && cargo ndk \
      -t arm64-v8a -t armeabi-v7a -t x86_64 \
      -o "$here/android/app/src/main/jniLibs" \
      build --release -p bitfast-ffi)
  else
    echo "!! cargo-ndk is not installed; the APK will build but the app will" >&2
    echo "   report a missing Rust bridge at runtime. Install it with:" >&2
    echo "     cargo install cargo-ndk && rustup target add aarch64-linux-android" >&2
  fi
fi

echo "==> done"
echo "Run 'flutter run' on a device, or 'flutter build apk --debug'."
