#!/bin/sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd -P)
package=$root/apps/macos
app=$root/build/anyOne.app
daemon=$app/Contents/Helpers/anyoned.app

if [ ! -f "$root/target/release/libanyone_core.a" ]; then
  echo 'Build the Rust release archive first (or run scripts/check.sh).' >&2
  exit 1
fi
cargo build --locked --release --manifest-path "$root/Cargo.toml" --target-dir "$root/target" -p anyoned -p anyone
swift build --package-path "$package" --configuration release
bin=$(swift build --package-path "$package" --configuration release --show-bin-path)
resources=$bin/anyOne_AnyOneApp.bundle
if [ ! -f "$resources/Contents/Resources/default.metallib" ]; then
  echo 'default.metallib was not built: SwiftPM compiles .metal resources only with Xcode 27+ and the Metal toolchain (xcodebuild -downloadComponent metaltoolchain)' >&2
  exit 1
fi

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$daemon/Contents/MacOS"
cp "$package/Info.plist" "$app/Contents/Info.plist"
cp "$package/AnyOned-Info.plist" "$daemon/Contents/Info.plist"
cp -R "$resources" "$app/Contents/Resources/"
if [ ! -f "$app/Contents/Resources/anyOne_AnyOneApp.bundle/Contents/Resources/default.metallib" ]; then
  echo 'default.metallib was not built: SwiftPM compiles .metal resources only with Xcode 27+ and the Metal toolchain (xcodebuild -downloadComponent metaltoolchain)' >&2
  exit 1
fi
install -m 755 "$bin/anyOne" "$app/Contents/MacOS/anyOne"
install -m 755 "$root/target/release/anyoned" "$daemon/Contents/MacOS/anyoned"
install -m 755 "$root/target/release/anyone" "$app/Contents/Helpers/anyone"
codesign --force --sign - "$daemon"
codesign --force --sign - "$app/Contents/Helpers/anyone"
codesign --force --sign - "$app"
printf 'Bundled %s\n' "$app"
