"use client";
/**
 * Email sign-in with a Privy embedded Solana wallet. Loaded only by a build
 * with a Privy app id (`session.tsx`), it renders nothing of its own: it
 * holds Privy's provider and reports the session Privy's hooks give it.
 */
import { useEffect, useRef } from "react";
import { embeddedSolanaWallet, noSigner, privySigner } from "rollup-kit-web";
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";

import type { EmailSession } from "./session";

function Reporter({ report }: { report: (session: EmailSession) => void }) {
  const { ready, authenticated, user, login, logout, getAccessToken } = usePrivy();
  const { wallets, ready: walletsReady } = useWallets();
  const { signTransaction } = useSignTransaction();
  const wallet = embeddedSolanaWallet(user?.linkedAccounts, wallets);
  // Privy's functions change identity between renders: report the latest without reporting on every render.
  const latest = useRef({ login, logout, getAccessToken, signTransaction, wallet });
  latest.current = { login, logout, getAccessToken, signTransaction, wallet };
  const address = ready && authenticated && walletsReady ? wallet?.address ?? null : null;
  useEffect(() => {
    report({
      ready,
      signedIn: authenticated,
      wallet: address ? privySigner((input) => latest.current.signTransaction(input), latest.current.wallet) : noSigner,
      login: () => latest.current.login(),
      logout: () => latest.current.logout(),
      token: () => latest.current.getAccessToken(),
    });
  }, [report, ready, authenticated, address]);
  return null;
}

export default function PrivyAuth({ appId, report }: { appId: string; report: (session: EmailSession) => void }) {
  return (
    <PrivyProvider appId={appId} config={{ loginMethods: ["email"], appearance: { walletChainType: "solana-only" }, embeddedWallets: { solana: { createOnLogin: "all-users" } } }}>
      <Reporter report={report} />
    </PrivyProvider>
  );
}
