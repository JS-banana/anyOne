#!/bin/sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd -P)
package=$root/apps/macos
app=$root/build/anyOne.app

if [ ! -f "$root/target/release/libanyone_core.a" ]; then
  echo 'Build the Rust release archive first (or run scripts/check.sh).' >&2
  exit 1
fi
swift build --package-path "$package" --configuration release
bin=$(swift build --package-path "$package" --configuration release --show-bin-path)

rm -rf "$app"
mkdir -p "$app/Contents/MacOS"
cp "$package/Info.plist" "$app/Contents/Info.plist"
install -m 755 "$bin/anyOne" "$app/Contents/MacOS/anyOne"
codesign --force --sign - "$app"
printf 'Bundled %s\n' "$app"
