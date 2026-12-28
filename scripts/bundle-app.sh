#!/bin/sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd -P)
package=$root/apps/macos
cd "$root"
out=$root/build
sdk=
debug=
export ANYONE_RUST_TARGET=$root/target
unset ANYONE_APP_VERSION
case "${1:-}" in
  '') ;;
  --check) out=$root/build/check ;;
  --debug)
    # Debuggable build: Swift debug configuration and Rust line tables, in its
    # own Rust target and Swift scratch path so other bundles stay untouched.
    debug=1
    out=$root/build/debug
    export ANYONE_RUST_TARGET=$root/build/debug/rust
    export CARGO_PROFILE_RELEASE_DEBUG=line-tables-only ;;
  --distribution)
    sdk=${SPARKLE_SDK:?use scripts/release.py to build the distribution}
    out=$sdk
    export ANYONE_RUST_TARGET=$root/build/distribution/rust
    export ANYONE_APP_VERSION=${RELEASE_VERSION:?missing release version} ;;
  *) echo "Usage: $0 [--check | --debug | --distribution]" >&2; exit 2 ;;
esac
mkdir -p "$out"
# Serialize SwiftPM output and bundle replacement. The kernel releases this lock
# even on interruption, without a stale lock file or a PID reuse check.
exec 9<"$root/build"
lockf -t 0 9
destination=$out/anyOne.app
# An old anyoned may still own PTYs after the app exits. Never replace its bundle.
check_destination() {
  if [ ! -e "$destination" ] && [ ! -L "$destination" ]; then return; fi
  # On macOS +D can list an open executable but still return 1 when
  # other files were not matched. Treat diagnostics as a reason to stop too.
  if [ -n "$sdk" ] || [ -L "$destination" ] || [ ! -f "$destination/Contents/MacOS/anyOne" ] ||
    [ "$(plutil -extract CFBundleIdentifier raw "$destination/Contents/Info.plist")" != dev.anyone.app ] ||
    [ -n "$(lsof -nP -Fp +D "$destination" 2>&1 || :)" ]; then
    echo "Refusing to replace an unexpected or in-use bundle: $destination" >&2
    exit 1
  fi
}
check_destination

stage=$(mktemp -d "$out/.bundle.XXXXXX")
cleanup() {
  if [ -d "$stage/previous.app" ] && [ ! -e "$destination" ]; then
    mv "$stage/previous.app" "$destination" || return 1
  fi
  rm -rf "$stage"
}
trap cleanup EXIT
app=$stage/anyOne.app
daemon=$app/Contents/Helpers/anyoned.app

ANYONE_HEADER=check cargo build --locked --release --target-dir "$ANYONE_RUST_TARGET" --workspace
set -- --package-path "$package" --configuration release
if [ -n "$debug" ]; then
  set -- --package-path "$package" --configuration debug --scratch-path "$root/build/debug/swift"
fi
if [ -n "$sdk" ]; then
  set -- "$@" --scratch-path "$root/build/distribution/swift" -Xswiftc -DANYONE_DISTRIBUTION \
    -Xswiftc "-F$sdk" -Xlinker "-F$sdk" -Xlinker -rpath -Xlinker @executable_path/../Frameworks
fi
swift build "$@"
bin=$(swift build "$@" --show-bin-path)
resources=$bin/anyOne_AnyOneApp.bundle
if [ ! -f "$resources/Contents/Resources/default.metallib" ]; then
  echo 'default.metallib was not built: SwiftPM compiles .metal resources only with Xcode 27+ and the Metal toolchain (xcodebuild -downloadComponent metaltoolchain)' >&2
  exit 1
fi

art="$package/Sources/AnyOneApp/Marks.xcassets/AnyOneMark.imageset/anyOne.svg"
iconset=$stage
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
install -m 755 "$bin/anyOne" "$app/Contents/MacOS/anyOne"
install -m 755 "$ANYONE_RUST_TARGET/release/anyoned" "$daemon/Contents/MacOS/anyoned"
install -m 755 "$ANYONE_RUST_TARGET/release/anyone" "$app/Contents/Helpers/anyone"
# Keep the project and bundled dependency notices with every executable copy.
cp "$root/LICENSE" "$app/Contents/Resources/anyOne-LICENSE"
cp "$root/docs/licensing.md" "$app/Contents/Resources/anyOne-LICENSING.md"
cp -R "$root/docs/licenses" "$app/Contents/Resources/licenses"
if [ -n "$sdk" ]; then
  # Distribution is tied to this exact commit; link to the source, not main.
  commit=$(git rev-parse --verify HEAD)
  printf 'Corresponding source: https://github.com/JS-banana/anyOne/tree/%s\nSource archive: https://github.com/JS-banana/anyOne/archive/%s.tar.gz\nBuild guide: https://github.com/JS-banana/anyOne/blob/%s/CONTRIBUTING.md\n' \
    "$commit" "$commit" "$commit" > "$app/Contents/Resources/anyOne-SOURCE.txt"
  mkdir "$app/Contents/Frameworks"
  ditto "$sdk/Sparkle.framework" "$app/Contents/Frameworks/Sparkle.framework"
  cp "$sdk/LICENSE" "$app/Contents/Resources/Sparkle-LICENSE"
  python3 -B scripts/release.py configure "$app"
fi
for field in CFBundleVersion CFBundleShortVersionString; do
  value=$(plutil -extract "$field" raw "$app/Contents/Info.plist")
  plutil -insert "$field" -string "$value" "$daemon/Contents/Info.plist"
done
codesign --force --sign - "$daemon"
codesign --force --sign - "$app/Contents/Helpers/anyone"
codesign --force --sign - "$app"
scripts/verify-app.sh "$app"

check_destination
if [ -e "$destination" ]; then
  mv "$destination" "$stage/previous.app"
fi
mv "$app" "$destination"
printf 'Bundled %s\n' "$destination"
