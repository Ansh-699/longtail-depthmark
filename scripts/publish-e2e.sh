#!/usr/bin/env bash
# From the repo root, with CoinGecko Pro credentials in the environment.
# All transactions go to disposable validators. Only depthmarkd receives the API key.
set -euo pipefail
umask 077
cd "$(dirname "$0")/.."
: "${COINGECKO_API_KEY:?Set the Pro key for a live preview}"
wrangler=$(realpath "$(command -v "${WRANGLER:-wrangler}")")
export WRANGLER_SEND_METRICS=false NEXT_TELEMETRY_DISABLED=1
export COINGECKO_PLAN=pro
key=$COINGECKO_API_KEY
unset COINGECKO_API_KEY NEXT_PUBLIC_DEMO NEXT_PUBLIC_MARKET_DATA L1_SEND_URL
mkdir -p target
tmp=$(mktemp -d "$PWD/target/publish.XXXXXX")
trap 'rm -rf "$tmp"' EXIT
for role in program admin relayer; do
  solana-keygen new -s --no-bip39-passphrase -o "$tmp/$role.json"
done
export NEXT_PUBLIC_RELAYER=$(solana-keygen pubkey "$tmp/relayer.json")
export DEPTHMARK_PROGRAM_ID=$(solana-keygen pubkey "$tmp/program.json")
export NEXT_PUBLIC_DEPTHMARK_PROGRAM_ID=$DEPTHMARK_PROGRAM_ID
export NEXT_PUBLIC_L1_RPC_URL=http://127.0.0.1:8899 NEXT_PUBLIC_ER_RPC_URL=http://127.0.0.1:7799
export NEXT_PUBLIC_PRIVY_APP_ID=local-only NEXT_PUBLIC_API_URL=http://127.0.0.1:18172 NEXT_PUBLIC_SITE_URL=http://127.0.0.1:18173
export LOCAL_ROLLUP_CRANKER=1 LOCAL_ROLLUP_DIR=$tmp/stack LOCAL_ROLLUP_MINUTES=8
pnpm build:client
cargo build-sbf --manifest-path programs/depthmark/Cargo.toml --features bpf-entrypoint --sbf-out-dir "$tmp"
cargo build --locked -p depthmarkd
bin=$(realpath "${CARGO_TARGET_DIR:-target}/debug/depthmarkd")
cp -r app clients workers tsconfig.json next.config.ts package.json "$tmp/"
ln -s "$PWD/node_modules" "$tmp/node_modules"
# Test session only in this throwaway build. Ed25519 signing stays in Chrome.
cat > "$tmp/app/lib/privy-provider.tsx" <<'TS'
"use client";
import {useState, useEffect, type ReactNode} from "react";
import {generateKeyPairSigner} from "@solana/kit";
import {keyPairSigner, type SigningWallet} from "rollup-kit-web";
import {SessionContext} from "./privy";
export default function Local({children}: {children: ReactNode, appId: string}) {
  const [wallet, set] = useState<SigningWallet>();
  useEffect(() => { void generateKeyPairSigner().then(s => set(keyPairSigner(s))); }, []);
  if (!wallet) return null;
  return <SessionContext.Provider value={{ready:true, enabled:true, signedIn:true, wallet, login(){}, token: () => (window as any).localIdentity()}}>{children}</SessionContext.Provider>;
}
TS
(cd "$tmp" && node_modules/.bin/next build --webpack)
printf %s "$key" > "$tmp/key"
../rollup-kit/scripts/local-rollup.sh "$DEPTHMARK_PROGRAM_ID=$tmp/depthmark.so@$tmp/admin.json" -- \
  node scripts/publish-e2e.mjs "$tmp" "$bin" "$wrangler"
