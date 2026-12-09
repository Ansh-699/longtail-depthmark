/**
 * A hand-written declaration of the few Privy exports the app uses, so the
 * app type-checks without the package installed (it and Next were left out
 * of this round's install to save disk). It is NOT Privy's own typing:
 * delete this file once `@privy-io/react-auth` is installed and fix
 * whatever the real types disagree with.
 */
declare module "@privy-io/react-auth" {
  import type { ReactNode } from "react";
  export function PrivyProvider(props: { appId: string; config?: Record<string, unknown>; children: ReactNode }): ReactNode;
  export function usePrivy(): { ready: boolean; authenticated: boolean; login(): void; logout(): Promise<void>; getAccessToken(): Promise<string | null> };
}
declare module "@privy-io/react-auth/solana" {
  export interface ConnectedSolanaWallet {
    address: string;
  }
  export function useWallets(): { ready: boolean; wallets: ConnectedSolanaWallet[] };
  export function useSignTransaction(): { signTransaction(input: { transaction: Uint8Array; wallet: ConnectedSolanaWallet; chain?: "solana:devnet" | "solana:mainnet" }): Promise<{ signedTransaction: Uint8Array }> };
}
