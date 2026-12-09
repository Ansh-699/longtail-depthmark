"use client";
/**
 * Privy gates only /create. Type-checked against `types/privy-shim.d.ts`,
 * not against Privy's package, and never run in a browser in this round.
 */
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";
import type { ReactNode } from "react";
import { noSigner, privySigner, type SigningWallet } from "rollup-kit-web";

export function Auth({ children }: { children: ReactNode }) {
  const appId = process.env.NEXT_PUBLIC_PRIVY_APP_ID;
  // Without an app id the page still renders; publishing is disabled.
  if (!appId) return <>{children}</>;
  return (
    <PrivyProvider appId={appId} config={{ embeddedWallets: { solana: { createOnLogin: "users-without-wallets" } } }}>
      {children}
    </PrivyProvider>
  );
}

export interface Session {
  ready: boolean;
  signedIn: boolean;
  wallet: SigningWallet;
  login(): void;
  token(): Promise<string | null>;
}

export function useSession(): Session {
  const { ready, authenticated, login, getAccessToken } = usePrivy();
  const { wallets } = useWallets();
  const { signTransaction } = useSignTransaction();
  return { ready, signedIn: authenticated, wallet: authenticated ? privySigner(signTransaction, wallets[0]) : noSigner, login, token: getAccessToken };
}
