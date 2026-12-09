import type { ReactNode } from "react";

import { ATTRIBUTION } from "./lib/api";
import "./globals.css";

export const metadata = {
  title: "Depthmark: sector indices weighted by what can be sold",
  description: "Indices for long-tail Solana tokens weighted by sellable value, next to their cap-weighted twins.",
};

export default function RootLayout({ children }: { children: ReactNode }) {
  return (
    <html lang="en">
      <body>
        <header>
          <a href="/" className="brand">
            Depthmark
          </a>
          <nav>
            <a href="/">Indices</a>
            <a href="/create">Create</a>
            <a href="/methodology">Methodology</a>
          </nav>
        </header>
        <main>{children}</main>
        <footer>
          <p>
            Market data: <a href="https://www.coingecko.com">{ATTRIBUTION}</a>. Levels are computed on chain in a MagicBlock rollup from prices a reporter posts. Not investment advice.
          </p>
        </footer>
      </body>
    </html>
  );
}
