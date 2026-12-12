"use client";
/**
 * Privy gates only /create. The session lives in a context: inside Privy's
 * provider it comes from Privy's hooks, and without an app id (a build or a
 * preview with no Privy app configured) it is a signed-out session, so the
 * page renders and publishing is simply off. Privy's hooks may not be
 * called outside its provider.
 */
import { PrivyProvider, usePrivy } from "@privy-io/react-auth";
import { useSignTransaction, useWallets } from "@privy-io/react-auth/solana";
import { createContext, useContext, type ReactNode } from "react";
import { noSigner, privySigner, type SigningWallet } from "rollup-kit-web";

export interface Session {
  /** False until Privy has loaded, and always without an app id. */
  ready: boolean;
  /** Whether sign-in is configured at all. */
  enabled: boolean;
  signedIn: boolean;
  wallet: SigningWallet;
  login(): void;
  token(): Promise<string | null>;
}

const SIGNED_OUT: Session = { ready: false, enabled: false, signedIn: false, wallet: noSigner, login() {}, token: async () => null };
const SessionContext = createContext<Session>(SIGNED_OUT);

function PrivySession({ children }: { children: ReactNode }) {
  const { ready, authenticated, login, getAccessToken } = usePrivy();
  const { wallets } = useWallets();
  const { signTransaction } = useSignTransaction();
  const session: Session = { ready, enabled: true, signedIn: authenticated, wallet: authenticated ? privySigner(signTransaction, wallets[0]) : noSigner, login, token: getAccessToken };
  return <SessionContext.Provider value={session}>{children}</SessionContext.Provider>;
}

export function Auth({ children }: { children: ReactNode }) {
  const appId = process.env.NEXT_PUBLIC_DEMO === "1" ? null : process.env.NEXT_PUBLIC_PRIVY_APP_ID;
  if (!appId) return <SessionContext.Provider value={SIGNED_OUT}>{children}</SessionContext.Provider>;
  return (
    <PrivyProvider appId={appId} config={{ embeddedWallets: { solana: { createOnLogin: "users-without-wallets" } } }}>
      <PrivySession>{children}</PrivySession>
    </PrivyProvider>
  );
}

export const useSession = (): Session => useContext(SessionContext);
