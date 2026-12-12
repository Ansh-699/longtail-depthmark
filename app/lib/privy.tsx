"use client";
/**
 * Privy gates only /create. The session lives in a context: inside Privy's
 * provider it comes from Privy's hooks, and without an app id (a build or a
 * preview with no Privy app configured) it is a signed-out session, so the
 * page renders and publishing is simply off. Privy's hooks may not be
 * called outside its provider.
 */
import { createContext, lazy, Suspense, useContext, type ReactNode } from "react";
import { noSigner, type SigningWallet } from "rollup-kit-web";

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
export const SessionContext = createContext<Session>(SIGNED_OUT);

// The fixture-only bundle has no login path and ships no wallet SDK.
const Provider = process.env.NEXT_PUBLIC_DEMO === "1" ? null : lazy(() => import("./privy-provider"));

export function Auth({ children }: { children: ReactNode }) {
  const appId = process.env.NEXT_PUBLIC_PRIVY_APP_ID;
  if (!Provider || !appId) return <SessionContext.Provider value={SIGNED_OUT}>{children}</SessionContext.Provider>;
  return (
    <Suspense fallback={<p className="muted" role="status">Loading sign-in…</p>}>
      <Provider appId={appId}>{children}</Provider>
    </Suspense>
  );
}

export const useSession = (): Session => useContext(SessionContext);
