#!/usr/bin/env bash
# Fails if the built web app carries the name of a secret or anything shaped
# like a key. Run after `pnpm build:app`:
#
#   bash scripts/check-bundle.sh            # checks .next/static (what browsers get) and .next/server
set -uo pipefail
dir=${1:-.next}
[ -d "$dir/static" ] || { echo "no $dir/static: build the app first" >&2; exit 2; }
names='COINGECKO_API_KEY|COINGECKO_PLAN|SERVICE_TOKEN|PRIVY_APP_SECRET|PRIVY_VERIFICATION_KEY|RELAYER_KEYPAIR_JSON|REPORTER_KEYPAIR_JSON|ANTHROPIC_API_KEY|x-cg-(pro|demo)-api-key'
shapes='CG-[A-Za-z0-9]{20,}|sk-ant-[A-Za-z0-9_-]{20,}|-----BEGIN [A-Z ]*PRIVATE KEY-----'
found=0
if grep -rEl "$names" "$dir/static" "$dir/server"; then found=1; fi
if grep -rEo "$shapes" "$dir/static" "$dir/server"; then found=1; fi
# A 64-byte keypair written as a JSON array. All-zero arrays are library constants.
if grep -rEo '\[([0-9]{1,3},){63}[0-9]{1,3}\]' "$dir/static" "$dir/server" | grep -vE ':\[(0,){63}0\]$'; then found=1; fi
if [ "$found" = 1 ]; then
  echo "check-bundle: the built app carries something it must not" >&2
  exit 1
fi
echo "check-bundle: no secret names and nothing shaped like a key in $dir/static or $dir/server"
