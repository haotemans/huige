#!/bin/sh
# Verify this candidate in a checkout without a commit or remote writes.
set -eu
case "${1:-}" in
  "") with_nsh=0 ;;
  --nsh) with_nsh=1 ;;
  *) printf 'Usage: sh scripts/test-huige32-foundation.sh [--nsh]\n' >&2; exit 2 ;;
esac
[ "$#" -le 1 ] || exit 2
root=$(CDPATH='' cd -- "$(dirname -- "$0")/.." && pwd)
cd "$root"
: "${CARGO_NET_OFFLINE:=true}"
export CARGO_NET_OFFLINE

# All process and database fixtures in these packages use isolated temp data.
cargo test --locked -p huige-core -p huige-agent -p huige-provider -p huige-cli

if [ "$with_nsh" = 1 ]; then
  case "$(nsh --version)" in
    'nsh 0.9.0'|'nsh 0.9.0 '*) ;;
    *) printf 'Expected official nsh 0.9.0; see apps/workbench/README.md\n' >&2; exit 2 ;;
  esac
  cd "$root/apps/workbench"
  nsh build
  tsc --noEmit
  cargo test --locked --manifest-path ext/huige-native/Cargo.toml
  nsh test -j 1
  printf 'NSH tests were headless (no desktop, visual or Windows acceptance).\n'
fi
