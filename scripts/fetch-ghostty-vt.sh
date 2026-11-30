#!/bin/sh
set -eu

version=1.0.2
sha=15477209ce86ad1c944f217e925c84acf796ecc51aba7a935aaa1a7769890bd6
name=ghostty-vt-$version
zip=$name.xcframework.zip
cache=${ANYONE_DEPS_DIR:-$HOME/Library/Caches/anyone-deps}

if [ "$(uname -sm)" != 'Darwin arm64' ]; then
  echo 'libghostty-vt setup requires macOS arm64' >&2
  exit 1
fi
mkdir -p "$cache"
cache=$(cd "$cache" && pwd -P)
prefix=$cache/$name

verify_zip() {
  printf '%s  %s\n' "$sha" "$1" | shasum -a 256 -c -
}

manifest() (
  cd "$1"
  find lib include -type f -print | LC_ALL=C sort | while IFS= read -r file; do
    shasum -a 256 "$file" || exit 1
  done
)

if ! [ -f "$cache/$zip" ] || ! verify_zip "$cache/$zip"; then
  download=$(mktemp "$cache/.ghostty-download.XXXXXX")
  trap 'rm -f "$download"' EXIT
  curl -fLSs --retry 2 "https://release.files.ghostty.org/libghostty-vt/$version/$zip" -o "$download"
  verify_zip "$download"
  mv -f "$download" "$cache/$zip"
  trap - EXIT
fi

if [ -f "$prefix/lib/libghostty-vt.a" ] && [ -f "$prefix/include/ghostty/vt.h" ] &&
  [ -f "$cache/$name.sha256" ] && [ "$(ls -A "$prefix/lib")" = libghostty-vt.a ] &&
  hashes=$(manifest "$prefix") && [ "$hashes" = "$(cat "$cache/$name.sha256")" ]; then
  printf 'libghostty-vt %s already verified\n' "$version"
  exit 0
fi

stage=$(mktemp -d "$cache/.ghostty-install.XXXXXX")
trap 'rm -rf "$stage"' EXIT
unzip -oq "$cache/$zip" -d "$stage"
slice=$stage/ghostty-vt.xcframework/macos-arm64_x86_64
mkdir -p "$stage/prefix/lib" "$stage/prefix/include"
# No dylibs in the link search directory, even for a static Rust link on Darwin.
lipo "$slice/libghostty-vt.a" -thin arm64 -output "$stage/prefix/lib/libghostty-vt.a"
cp -R "$slice/Headers/." "$stage/prefix/include/"
manifest "$stage/prefix" > "$stage/manifest"
rm -rf "$prefix"
mv "$stage/prefix" "$prefix"
mv -f "$stage/manifest" "$cache/$name.sha256"
printf 'Installed %s\n' "$prefix"
