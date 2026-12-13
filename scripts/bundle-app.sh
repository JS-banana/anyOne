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

art="$package/Sources/AnyOneApp/Marks.xcassets/AnyOneMark.imageset/anyOne.svg"
iconset=$(mktemp -d "${TMPDIR:-/tmp}/anyone-icons.XXXXXX")
trap 'rm -rf "$iconset"' EXIT
mkdir "$iconset/anyOne.iconset"
for size in 16 32 128 256 512; do
  for scale in 1 2; do
    pixels=$((size * scale))
    suffix=
    if [ "$scale" = 2 ]; then suffix=@2x; fi
    sips -s format png -z "$pixels" "$pixels" "$art" \
      --out "$iconset/anyOne.iconset/icon_${size}x${size}${suffix}.png" >/dev/null
  done
done
iconutil -c icns -o "$iconset/anyOne.icns" "$iconset/anyOne.iconset"

rm -rf "$app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" "$daemon/Contents/MacOS"
cp "$package/Info.plist" "$app/Contents/Info.plist"
# Include the source revision when building from a checkout. Source archives
# still use the version from Info.plist. The app never runs git for this.
if [ -e "$root/.git" ] &&
  revision=$(git --no-optional-locks -C "$root" rev-parse --verify --short=10 HEAD 2>/dev/null) &&
  changes=$(git --no-optional-locks -C "$root" status --porcelain --untracked-files=normal 2>/dev/null); then
  if [ -n "$changes" ]; then revision="$revision · 本地改动"; fi
  plutil -insert AnyOneSourceRevision -string "$revision" "$app/Contents/Info.plist"
fi
cp "$package/AnyOned-Info.plist" "$daemon/Contents/Info.plist"
cp -R "$resources" "$app/Contents/Resources/"
cp "$iconset/anyOne.icns" "$app/Contents/Resources/anyOne.icns"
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
