#!/bin/sh
set -eu

root=$(cd "$(dirname "$0")/.." && pwd -P)
cd "$root"

cargo fmt --all
swift format format --in-place --recursive apps/macos
