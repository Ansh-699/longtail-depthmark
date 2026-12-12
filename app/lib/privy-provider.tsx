"use client";

import type { ReactNode } from "react";
import { noSigner, privySigner } from "rollup-kit-web";
import { SessionContext, type Session } from "./privy";
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";

function PrivySession({ children }: { children: ReactNode }) {
  const { ready, authenticated, login, getAccessToken } = usePrivy();
  const { wallets } = useWallets();
  const { signTransaction } = useSignTransaction();
  const session: Session = { ready, enabled: true, signedIn: authenticated, wallet: authenticated ? privySigner(signTransaction, wallets[0]) : noSigner, login, token: getAccessToken };
  return <SessionContext.Provider value={session}>{children}</SessionContext.Provider>;
}

export default function PrivyAuth({ appId, children }: { appId: string; children: ReactNode }) {
  return (
    <PrivyProvider appId={appId} config={{ embeddedWallets: { solana: { createOnLogin: "users-without-wallets" } } }}>
      <PrivySession>{children}</PrivySession>
    </PrivyProvider>
  );
}
