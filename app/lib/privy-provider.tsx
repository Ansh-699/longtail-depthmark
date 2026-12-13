"use client";

import type { ReactNode } from "react";
import { embeddedSolanaWallet, noSigner, privySigner } from "rollup-kit-web";
import { SessionContext, type Session } from "./privy";
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";

function PrivySession({ children }: { children: ReactNode }) {
  const { ready, authenticated, user, login, getAccessToken } = usePrivy();
  const { wallets, ready: walletsReady } = useWallets();
  const { signTransaction } = useSignTransaction();
  const wallet = embeddedSolanaWallet(user?.linkedAccounts, wallets);
  const session: Session = { ready, enabled: true, signedIn: authenticated, wallet: ready && authenticated && walletsReady ? privySigner(signTransaction, wallet) : noSigner, login, token: getAccessToken };
  return <SessionContext.Provider value={session}>{children}</SessionContext.Provider>;
}

export default function PrivyAuth({ appId, children }: { appId: string; children: ReactNode }) {
  return (
    <PrivyProvider appId={appId} config={{ loginMethods: ["email"], appearance: { walletChainType: "solana-only" }, embeddedWallets: { solana: { createOnLogin: "all-users" } } }}>
      <PrivySession>{children}</PrivySession>
    </PrivyProvider>
  );
}
