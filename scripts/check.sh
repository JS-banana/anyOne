#!/bin/sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$root"

step() {
  printf '\n==> %s\n' "$1"
  shift
  "$@"
}

step '1/11 Fetch libghostty-vt' scripts/fetch-ghostty-vt.sh
step '2/11 Rust formatting' cargo fmt --all --check
step '3/11 Rust lint' cargo clippy --locked --all-targets -- -D warnings
step '4/11 Rust tests' cargo test --locked
step '5/11 Rust release archive' cargo build --locked --release --target-dir "$root/target" -p anyone-core
step '6/11 Generated C header' env ANYONE_HEADER=check cargo build --locked --release --target-dir "$root/target" -p anyone-core
step '7/11 Swift formatting' swift format lint --strict --recursive apps/macos
step '8/11 Swift build' swift build --package-path apps/macos
bin=$(swift build --package-path apps/macos --show-bin-path)
if [ ! -f "$bin/anyOne_AnyOneApp.bundle/Contents/Resources/default.metallib" ]; then
  echo 'default.metallib was not built: SwiftPM compiles .metal resources only with Xcode 27+ and the Metal toolchain (xcodebuild -downloadComponent metaltoolchain)' >&2
  exit 1
fi
step '9/11 Swift tests' swift test --package-path apps/macos
step '10/11 Bundle anyOne.app' scripts/bundle-app.sh

app=build/anyOne.app
step '11/11 Verify signature and static VT linkage' codesign --verify --strict "$app"
linked=$(otool -L "$app/Contents/MacOS/anyOne")
printf '%s\n' "$linked"
if printf '%s\n' "$linked" | grep -qi 'ghostty.*\.dylib'; then
  echo 'Unexpected dynamic libghostty-vt dependency' >&2
  exit 1
fi
printf '\nAll checks passed.\n'
