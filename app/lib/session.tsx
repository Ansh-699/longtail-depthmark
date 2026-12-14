"use client";
/**
 * Who is acting on /create. A browser wallet found through the Wallet
 * Standard is always available: connect one, and the next visit reconnects
 * to it without a prompt. Email sign-in through Privy is a second path that
 * exists only in a build with `NEXT_PUBLIC_PRIVY_APP_ID`: its provider and
 * SDK are a separate chunk that such a build alone requests, mounted beside
 * the page so that loading it never remounts the form. Privy's hooks may
 * not be called outside its provider, so that chunk reports its state here.
 */
import { createContext, lazy, Suspense, useCallback, useContext, useEffect, useMemo, useRef, useState, useSyncExternalStore, type ReactNode } from "react";
import { noSigner, walletStandardSigner, type SigningWallet } from "rollup-kit-web";

import {
  connectWallet, disconnectWallet, getServerSolanaWalletsSnapshot, getSolanaWalletsSnapshot, onAccountsChanged, rememberedWallet, rememberWallet,
  solanaAccount, subscribeSolanaWallets, type SolanaWalletOption, type Wallet, type WalletAccount,
} from "./wallets";

/** What the Privy chunk reports once it has loaded. */
export interface EmailSession {
  /** False until Privy has loaded. */
  ready: boolean;
  signedIn: boolean;
  /** The embedded wallet, `noSigner` until it exists. */
  wallet: SigningWallet;
  login(): void;
  logout(): Promise<void>;
  token(): Promise<string | null>;
}

export interface Session {
  /** False until the remembered wallet was tried, so that a page does not flash "Connect wallet" at a returning visitor. */
  ready: boolean;
  /** The wallet that signs: `noSigner` until one is connected. */
  wallet: SigningWallet;
  kind: "standard" | "privy" | null;
  /** The name of the connected browser wallet. */
  name: string | null;
  /** Installed browser wallets. */
  wallets: SolanaWalletOption[];
  /** Asks the named wallet to connect. Rejects with the wallet's reason when it refuses. */
  connect(name: string): Promise<void>;
  disconnect(): Promise<void>;
  /** Email sign-in, where this build has it. */
  privy: { enabled: boolean; ready: boolean; signedIn: boolean; login(): void };
  /** A Privy access token on the email path; `null` for a browser wallet, whose signature is its proof. */
  token(): Promise<string | null>;
}

const NO_EMAIL: EmailSession = { ready: false, signedIn: false, wallet: noSigner, login() {}, logout: async () => {}, token: async () => null };
const SIGNED_OUT: Session = {
  ready: false, wallet: noSigner, kind: null, name: null, wallets: [], connect: async () => {}, disconnect: async () => {},
  privy: { enabled: false, ready: false, signedIn: false, login() {} }, token: async () => null,
};
const SessionContext = createContext<Session>(SIGNED_OUT);

// Without an app id there is no email path, and nothing of Privy's is requested.
const Email = process.env.NEXT_PUBLIC_PRIVY_APP_ID ? lazy(() => import("./privy-provider")) : null;
const PRIVY_APP_ID = process.env.NEXT_PUBLIC_PRIVY_APP_ID;

export function SessionProvider({ children }: { children: ReactNode }) {
  const wallets = useSyncExternalStore(subscribeSolanaWallets, getSolanaWalletsSnapshot, getServerSolanaWalletsSnapshot);
  const [connected, setConnected] = useState<{ wallet: Wallet; account: WalletAccount } | null>(null);
  const [ready, setReady] = useState(false);
  const [email, setEmail] = useState<EmailSession>(NO_EMAIL);
  // One silent attempt per page load: a wallet the visitor disconnected stays disconnected.
  const tried = useRef(false);

  useEffect(() => {
    if (tried.current || connected) return;
    const name = rememberedWallet();
    if (!name) {
      tried.current = true;
      setReady(true);
      return;
    }
    const option = wallets.find((candidate) => candidate.name === name);
    if (!option) {
      // The extension may register a moment after the page: stop waiting for it soon.
      const patience = setTimeout(() => setReady(true), 1_500);
      return () => clearTimeout(patience);
    }
    // An attempt this effect abandoned (the wallet list changed, or React ran the effect twice) is repeated, not counted.
    let abandoned = false;
    connectWallet(option.wallet, true)
      .then((account) => { if (!abandoned) setConnected({ wallet: option.wallet, account }); })
      .catch(() => { /* The wallet no longer trusts this site: the visitor connects again. */ })
      .finally(() => {
        if (abandoned) return;
        tried.current = true;
        setReady(true);
      });
    return () => { abandoned = true; };
  }, [wallets, connected]);

  // The visitor switched account or revoked access in the wallet, or removed the extension.
  useEffect(() => {
    if (!connected) return;
    if (!wallets.some((option) => option.wallet === connected.wallet)) {
      setConnected(null);
      return;
    }
    return onAccountsChanged(connected.wallet, (accounts) => {
      const account = solanaAccount(accounts);
      setConnected(account ? { wallet: connected.wallet, account } : null);
    });
  }, [connected, wallets]);

  const connect = useCallback(async (name: string) => {
    const option = getSolanaWalletsSnapshot().find((candidate) => candidate.name === name);
    if (!option) throw new Error(`${name} is not installed in this browser.`);
    const account = await connectWallet(option.wallet);
    tried.current = true;
    rememberWallet(option.name);
    setConnected({ wallet: option.wallet, account });
  }, []);

  const disconnect = useCallback(async () => {
    rememberWallet(null);
    const wallet = connected?.wallet;
    setConnected(null);
    if (wallet) await disconnectWallet(wallet);
    else if (email.signedIn) await email.logout();
  }, [connected, email]);

  const session = useMemo<Session>(() => {
    const standard = connected ? walletStandardSigner(connected.wallet, connected.account) : noSigner;
    const kind = standard.address ? "standard" : email.wallet.address ? "privy" : null;
    return {
      ready, wallets, kind, connect, disconnect,
      wallet: kind === "standard" ? standard : kind === "privy" ? email.wallet : noSigner,
      name: kind === "standard" ? connected!.wallet.name : null,
      privy: { enabled: !!Email, ready: email.ready, signedIn: email.signedIn, login: email.login },
      token: kind === "privy" ? email.token : SIGNED_OUT.token,
    };
  }, [ready, wallets, connected, email, connect, disconnect]);

  return (
    <SessionContext.Provider value={session}>
      {children}
      {Email && PRIVY_APP_ID && <Suspense fallback={null}><Email appId={PRIVY_APP_ID} report={setEmail} /></Suspense>}
    </SessionContext.Provider>
  );
}

export const useSession = (): Session => useContext(SessionContext);
