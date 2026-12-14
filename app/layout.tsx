import type { ReactNode } from "react";
import { Attribution } from "./components/attribution";
import { PUBLISHES } from "./lib/mode";
import localFont from "next/font/local";
import "./globals.css";

const geist = localFont({ src: "./fonts/geist-latin.woff2", weight: "100 900", variable: "--geist" });
const mono = localFont({ src: "./fonts/geist-mono-latin.woff2", weight: "100 900", variable: "--mono" });

export const metadata = {
  title: "Depthmark | Solana sector indices",
  description: "Compare Solana token markets by the liquidity you can sell into and by market capitalization.",
};

export default function RootLayout({ children }: { children: ReactNode }) {
  const demo = process.env.NEXT_PUBLIC_DEMO === "1";
  return (
    <html lang="en" className={`${geist.variable} ${mono.variable}`}>
      <body>
        <header>
          <div className="frame">
            <a href="/" className="brand">
              <img src="/icon.svg" alt="" width="30" height="30" />
              Depthmark
            </a>
            <nav aria-label="Main">
              <a href="/">Indices</a>
              <a href="/#sectors">Sectors</a>
              <a href="/methodology">Methodology</a>
            </nav>
            {demo && <span className="demo-flag">Sample data</span>}
            <a className="primary" href="/create">{PUBLISHES ? <><span aria-hidden="true">+</span> Create index</> : "Preview a rule"}</a>
          </div>
        </header>
        <main className="frame">{children}</main>
        <footer className="frame">
          <p>{demo ? "Invented prices and pools. Signing is disabled." : "Levels computed on MagicBlock devnet. Depth figures are estimates: fees and private liquidity are excluded."}</p>
          <Attribution />
        </footer>
      </body>
    </html>
  );
}
