#!/bin/sh
set -eu

app=${1:?expected app path}
info=$app/Contents/Info.plist
daemon=$app/Contents/Helpers/anyoned.app
plist=$daemon/Contents/Info.plist
test "$(plutil -extract CFBundleIdentifier raw "$info")" = dev.anyone.app
test "$(plutil -extract CFBundleExecutable raw "$info")" = anyOne
for binary in "$app/Contents/MacOS/anyOne" "$daemon/Contents/MacOS/anyoned" "$app/Contents/Helpers/anyone"; do
  test -x "$binary"
  test "$(lipo -archs "$binary")" = arm64
done
for field in CFBundleVersion CFBundleShortVersionString LSMinimumSystemVersion; do
  value=$(plutil -extract "$field" raw -expect string "$info")
  test -n "$value"
  test "$(plutil -extract "$field" raw -expect string "$plist")" = "$value"
done
test -s "$app/Contents/Resources/anyOne_AnyOneApp.bundle/Contents/Resources/default.metallib"
test "$(plutil -extract CFBundleIconFile raw -expect string "$app/Contents/Info.plist")" = anyOne.icns
test -s "$app/Contents/Resources/anyOne.icns"
test -s "$app/Contents/Resources/anyOne_AnyOneApp.bundle/Contents/Resources/Assets.car"
test ! -e "$app/Contents/MacOS/anyoned"
test "$(plutil -extract CFBundleExecutable raw -expect string "$plist")" = anyoned
test "$(plutil -extract CFBundleIdentifier raw -expect string "$plist")" = dev.anyone.app.daemon
test "$(plutil -extract CFBundleName raw -expect string "$plist")" = anyoned
test "$(plutil -extract CFBundlePackageType raw -expect string "$plist")" = APPL
test "$(plutil -extract LSBackgroundOnly raw -expect bool "$plist")" = true
codesign --verify --strict --deep "$app"
linked=$(otool -L "$app/Contents/MacOS/anyOne")
printf '%s\n' "$linked"
if printf '%s\n' "$linked" | grep -qi 'ghostty.*\.dylib'; then
  echo 'Unexpected dynamic libghostty-vt dependency' >&2
  exit 1
fi
