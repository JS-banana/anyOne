#!/bin/bash
set -euo pipefail

usage() {
  printf 'Usage: %s [--minutes N] [--out FILE]\n' "$0"
}

minutes=240
out=/tmp/anyone-wo/m3-z2-soak.csv
while (($#)); do
  case "$1" in
    --minutes|--out)
      if (($# < 2)); then
        usage >&2
        exit 2
      fi
      if [[ "$1" == --minutes ]]; then
        minutes=$2
      else
        out=$2
      fi
      shift 2 ;;
    --help|-h) usage; exit 0 ;;
    *) usage >&2; exit 2 ;;
  esac
done
if [[ ! "$minutes" =~ ^[1-9][0-9]{0,7}$ ]] || ((minutes > 71582788)); then
  printf '%s\n' '--minutes must be a positive integer in range' >&2
  exit 2
fi
if [[ -z "$out" ]]; then
  printf '%s\n' '--out requires a file path' >&2
  exit 2
fi
# Keep a relative output path relative to the caller.
case "$out" in
  /*) ;;
  *) out=$PWD/$out ;;
esac
mkdir -p "$(dirname "$out")"

cd "$(dirname "$0")/.."
cargo build --locked --release -p anyoned
runner=$(
  cargo test --locked --release -p anyone-core --lib --no-run --message-format=json |
    /usr/bin/perl -MJSON::PP -ne '
      my $event = decode_json($_);
      print "$event->{executable}\n" if $event->{reason} eq "compiler-artifact"
        && $event->{target}{name} eq "anyone_core" && $event->{profile}{test}
        && $event->{executable};
    '
)
test -x "$runner"
export ANYONE_SOAK_MINUTES=$minutes ANYONE_SOAK_OUT=$out
# Run the test directly so INT/TERM reach its cleanup handler.
exec "$runner" --exact state::tests::benchmark::bench_workspace_soak --ignored --nocapture
