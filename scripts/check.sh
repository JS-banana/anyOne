#!/bin/sh
set -eu

# --quick stops after the Swift tests: no bundle, LaunchServices, launch or
# signing smoke. Pull requests use it; main and releases run everything.
quick=false
case "${1-}" in
  --quick) quick=true ;;
  '') ;;
  *) echo "usage: scripts/check.sh [--quick]" >&2; exit 64 ;;
esac

root=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$root"
unset ANYONE_APP_VERSION ANYONE_RUST_TARGET SPARKLE_PRIVATE_ED_KEY
# Do not depend on callers exporting an isolated home.
ANYONE_HOME=$(mktemp -d /tmp/ac.XXXXXX)
export ANYONE_HOME
trap 'rm -rf "$ANYONE_HOME"' EXIT

step() {
  printf '\n==> %s\n' "$1"
  shift
  "$@"
}

step '1/13 Fetch libghostty-vt' scripts/fetch-ghostty-vt.sh
step '2/13 Rust formatting' cargo fmt --all --check
step '3/13 Rust lint' cargo clippy --locked --workspace --all-targets -- -D warnings
step '4/13 Rust tests' cargo test --locked --workspace
step '5/13 Rust release and generated C header' env ANYONE_HEADER=check cargo build --locked --release --target-dir "$root/target" --workspace
step '6/13 Release metadata and workflow tests' python3 -B scripts/test_release.py
step '7/13 Swift formatting' swift format lint --strict --recursive apps/macos
step '8/13 Swift build' swift build --package-path apps/macos
bin=$(swift build --package-path apps/macos --show-bin-path)
if [ ! -f "$bin/anyOne_AnyOneApp.bundle/Contents/Resources/default.metallib" ]; then
  echo 'default.metallib was not built: SwiftPM compiles .metal resources only with Xcode 27+ and the Metal toolchain (xcodebuild -downloadComponent metaltoolchain)' >&2
  exit 1
fi
step '9/13 Swift tests' swift test --package-path apps/macos
if $quick; then
  printf '\nQuick checks passed (steps 10-13 skipped).\n'
  exit 0
fi
step '10/13 Bundle and verify the development app' scripts/bundle-app.sh --check
step '11/13 LaunchServices lifecycle' cargo test --locked -p anyone-core --lib \
  io::daemon::launch_services_tests::launch_services_lifecycle -- --ignored --exact --nocapture
app=build/check/anyOne.app
step '12/13 Launch the development app and protect an in-use bundle' test ! -e "$app/Contents/Frameworks/Sparkle.framework"
# Hold the helper open like a daemon that outlives the main window.
if scripts/bundle-app.sh --check 8<"$app/Contents/Helpers/anyoned.app/Contents/MacOS/anyoned" >"$ANYONE_HOME/busy.log" 2>&1; then
  echo "Replaced an in-use app" >&2
  exit 1
fi
grep -q 'Refusing to replace' "$ANYONE_HOME/busy.log" || { cat "$ANYONE_HOME/busy.log" >&2; exit 1; }
sessions=$("$app/Contents/MacOS/anyOne" --sessions)
test "$sessions" = '[]'
step '13/13 Signed distribution smoke test' python3 -B scripts/release.py test
printf '\nAll checks passed.\n'
