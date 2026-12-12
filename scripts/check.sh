#!/bin/sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$root"

step() {
  printf '\n==> %s\n' "$1"
  shift
  "$@"
}

step '1/13 Fetch libghostty-vt' scripts/fetch-ghostty-vt.sh
step '2/13 Rust formatting' cargo fmt --all --check
step '3/13 Rust lint' cargo clippy --locked --workspace --all-targets -- -D warnings
step '4/13 Rust tests' cargo test --locked --workspace
step '5/13 Rust release archive' cargo build --locked --release --target-dir "$root/target" -p anyone-core
step '6/13 Generated C header' env ANYONE_HEADER=check cargo build --locked --release --target-dir "$root/target" -p anyone-core
step '7/13 Swift formatting' swift format lint --strict --recursive apps/macos
step '8/13 Swift build' swift build --package-path apps/macos
bin=$(swift build --package-path apps/macos --show-bin-path)
if [ ! -f "$bin/anyOne_AnyOneApp.bundle/Contents/Resources/default.metallib" ]; then
  echo 'default.metallib was not built: SwiftPM compiles .metal resources only with Xcode 27+ and the Metal toolchain (xcodebuild -downloadComponent metaltoolchain)' >&2
  exit 1
fi
step '9/13 Swift tests' swift test --package-path apps/macos
step '10/13 Bundle anyOne.app' scripts/bundle-app.sh

app=build/anyOne.app
daemon=$app/Contents/Helpers/anyoned.app
plist=$daemon/Contents/Info.plist
step '11/13 Verify bundled helpers' test -x "$daemon/Contents/MacOS/anyoned"
test -x "$app/Contents/Helpers/anyone"
test "$(plutil -extract CFBundleIconFile raw -expect string "$app/Contents/Info.plist")" = anyOne.icns
test -s "$app/Contents/Resources/anyOne.icns"
test -s "$app/Contents/Resources/anyOne_AnyOneApp.bundle/Contents/Resources/Assets.car"
test ! -e "$app/Contents/MacOS/anyoned"
test "$(plutil -extract CFBundleExecutable raw -expect string "$plist")" = anyoned
test "$(plutil -extract CFBundleIdentifier raw -expect string "$plist")" = dev.anyone.app.daemon
test "$(plutil -extract CFBundleName raw -expect string "$plist")" = anyoned
test "$(plutil -extract CFBundlePackageType raw -expect string "$plist")" = APPL
test "$(plutil -extract LSBackgroundOnly raw -expect bool "$plist")" = true
test "$(plutil -extract LSMinimumSystemVersion raw -expect string "$plist")" = \
  "$(plutil -extract LSMinimumSystemVersion raw -expect string "$app/Contents/Info.plist")"
step '12/13 Verify App signature and static VT linkage' codesign --verify --strict --deep "$app"
linked=$(otool -L "$app/Contents/MacOS/anyOne")
printf '%s\n' "$linked"
if printf '%s\n' "$linked" | grep -qi 'ghostty.*\.dylib'; then
  echo 'Unexpected dynamic libghostty-vt dependency' >&2
  exit 1
fi
step '13/13 LaunchServices lifecycle' cargo test --locked -p anyone-core --lib \
  io::daemon::launch_services_tests::launch_services_lifecycle -- --ignored --exact --nocapture
printf '\nAll checks passed.\n'
