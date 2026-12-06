#!/bin/sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$root"

step() {
  printf '\n==> %s\n' "$1"
  shift
  "$@"
}

step '1/12 Fetch libghostty-vt' scripts/fetch-ghostty-vt.sh
step '2/12 Rust formatting' cargo fmt --all --check
step '3/12 Rust lint' cargo clippy --locked --workspace --all-targets -- -D warnings
step '4/12 Rust tests' cargo test --locked --workspace
step '5/12 Rust release archive' cargo build --locked --release --target-dir "$root/target" -p anyone-core
step '6/12 Generated C header' env ANYONE_HEADER=check cargo build --locked --release --target-dir "$root/target" -p anyone-core
step '7/12 Swift formatting' swift format lint --strict --recursive apps/macos
step '8/12 Swift build' swift build --package-path apps/macos
bin=$(swift build --package-path apps/macos --show-bin-path)
if [ ! -f "$bin/anyOne_AnyOneApp.bundle/Contents/Resources/default.metallib" ]; then
  echo 'default.metallib was not built: SwiftPM compiles .metal resources only with Xcode 27+ and the Metal toolchain (xcodebuild -downloadComponent metaltoolchain)' >&2
  exit 1
fi
step '9/12 Swift tests' swift test --package-path apps/macos
step '10/12 Bundle anyOne.app' scripts/bundle-app.sh

app=build/anyOne.app
daemon=$app/Contents/Helpers/anyoned.app
plist=$daemon/Contents/Info.plist
step '11/12 Verify bundled helpers' test -x "$daemon/Contents/MacOS/anyoned"
test -x "$app/Contents/Helpers/anyone"
test ! -e "$app/Contents/MacOS/anyoned"
test "$(plutil -extract CFBundleExecutable raw -expect string "$plist")" = anyoned
test "$(plutil -extract CFBundleIdentifier raw -expect string "$plist")" = dev.anyone.app.daemon
test "$(plutil -extract CFBundleName raw -expect string "$plist")" = anyoned
test "$(plutil -extract CFBundlePackageType raw -expect string "$plist")" = APPL
test "$(plutil -extract LSBackgroundOnly raw -expect bool "$plist")" = true
test "$(plutil -extract LSMinimumSystemVersion raw -expect string "$plist")" = \
  "$(plutil -extract LSMinimumSystemVersion raw -expect string "$app/Contents/Info.plist")"
step '12/12 Verify App signature and static VT linkage' codesign --verify --strict --deep "$app"
linked=$(otool -L "$app/Contents/MacOS/anyOne")
printf '%s\n' "$linked"
if printf '%s\n' "$linked" | grep -qi 'ghostty.*\.dylib'; then
  echo 'Unexpected dynamic libghostty-vt dependency' >&2
  exit 1
fi
printf '\nAll checks passed.\n'
