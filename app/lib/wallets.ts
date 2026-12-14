/**
 * Browser wallets found through the Wallet Standard (Phantom, Solflare,
 * Backpack): which are installed, a subscription for the ones that
 * register later, connect, and the name to reconnect to silently on the
 * next visit. Signing is `walletStandardSigner` of rollup-kit.
 */
import { getWallets } from "@wallet-standard/app";

/** The Wallet Standard's own types, taken from the registry so that only `@wallet-standard/app` is depended on. */
export type Wallet = ReturnType<ReturnType<typeof getWallets>["get"]>[number];
export type WalletAccount = Wallet["accounts"][number];

/** An installed Solana wallet. */
export interface SolanaWalletOption { name: string; icon: string; wallet: Wallet }

interface ConnectFeature { connect(input?: { silent?: boolean }): Promise<{ accounts: readonly WalletAccount[] }> }
interface DisconnectFeature { disconnect(): Promise<void> }
interface EventsFeature { on(event: "change", listener: (properties: { accounts?: readonly WalletAccount[] }) => void): () => void }

const feature = <T>(wallet: Wallet, name: string) => (wallet.features as Record<string, unknown>)[name] as T | undefined;
const onSolana = (item: { chains: readonly string[] }) => item.chains.some((chain) => chain.startsWith("solana:"));
const isSolana = (wallet: Wallet) => onSolana(wallet) && !!feature(wallet, "standard:connect") && !!feature(wallet, "solana:signTransaction");

/** Installed Solana wallets that can sign a transaction, one per name. */
export function listSolanaWallets(): SolanaWalletOption[] {
  if (typeof window === "undefined") return [];
  const seen = new Set<string>();
  return getWallets().get().filter(isSolana).filter((wallet) => !seen.has(wallet.name) && seen.add(wallet.name)).map((wallet) => ({ name: wallet.name, icon: wallet.icon, wallet }));
}

/** Calls `listener` whenever a wallet extension registers or unregisters. */
export function onWalletsChanged(listener: () => void): () => void {
  if (typeof window === "undefined") return () => undefined;
  const api = getWallets();
  const off = [api.on("register", listener), api.on("unregister", listener)];
  return () => off.forEach((dispose) => dispose());
}

/** The wallet's Solana account, if it has one among `accounts`. */
export const solanaAccount = (accounts: readonly WalletAccount[]) => accounts.find(onSolana) ?? accounts[0];

/** `silent` reconnects only if the wallet already trusts this site (no popup). */
export async function connectWallet(wallet: Wallet, silent = false): Promise<WalletAccount> {
  const { accounts } = await feature<ConnectFeature>(wallet, "standard:connect")!.connect(silent ? { silent: true } : undefined);
  const account = solanaAccount(accounts);
  if (!account) throw new Error(`${wallet.name} returned no account`);
  return account;
}

export async function disconnectWallet(wallet: Wallet): Promise<void> {
  await feature<DisconnectFeature>(wallet, "standard:disconnect")?.disconnect().catch(() => undefined);
}

/** Calls `listener` with the wallet's accounts when the user switches account or revokes access in the wallet. */
export function onAccountsChanged(wallet: Wallet, listener: (accounts: readonly WalletAccount[]) => void): () => void {
  return feature<EventsFeature>(wallet, "standard:events")?.on("change", ({ accounts }) => { if (accounts) listener(accounts); }) ?? (() => undefined);
}

// A cached snapshot for useSyncExternalStore: recomputed on register events.
const NO_WALLETS: SolanaWalletOption[] = [];
let snapshot: SolanaWalletOption[] | null = null;
const sameWallets = (a: readonly SolanaWalletOption[], b: readonly SolanaWalletOption[]) => a.length === b.length && a.every((option, index) => option.wallet === b[index].wallet);
export function subscribeSolanaWallets(listener: () => void): () => void {
  const refresh = () => {
    const next = listSolanaWallets();
    if (snapshot && sameWallets(snapshot, next)) return;
    snapshot = next;
    listener();
  };
  const off = onWalletsChanged(refresh);
  // Extensions register asynchronously at page load: one that registered
  // after the first snapshot but before this subscription fired no event
  // we could hear, so re-read once now.
  refresh();
  return off;
}
export function getSolanaWalletsSnapshot(): SolanaWalletOption[] {
  snapshot ??= listSolanaWallets();
  return snapshot;
}
export const getServerSolanaWalletsSnapshot = () => NO_WALLETS;

const REMEMBERED = "depthmark:wallet";
/** The wallet the visitor last picked, for a silent reconnect on the next visit. */
export function rememberedWallet(): string | null {
  try { return localStorage.getItem(REMEMBERED); } catch { return null; }
}
export function rememberWallet(name: string | null) {
  try { if (name) localStorage.setItem(REMEMBERED, name); else localStorage.removeItem(REMEMBERED); } catch { /* storage blocked */ }
}
