import type { ReactNode } from "react";
import { Attribution } from "./components/attribution";
import "./globals.css";

export const metadata = {
  title: "Depthmark | Solana sector indices",
  description: "Compare Solana token markets by the liquidity you can sell into and by market capitalization.",
};

export default function RootLayout({ children }: { children: ReactNode }) {
  const demo = process.env.NEXT_PUBLIC_DEMO === "1";
  return (
    <html lang="en">
      <body>
        <header>
          <div className="frame">
            <a href="/" className="brand">
              <img src="/icon.svg" alt="" width="30" height="30" />
              Depthmark
            </a>
            <nav aria-label="Main">
              <a href="/">Indices</a>
              <a href="/methodology">Methodology</a>
            </nav>
            {demo && <span className="demo-flag">Sample data</span>}
            <a className="primary" href="/create"><span aria-hidden="true">+</span> Create index</a>
          </div>
        </header>
        <main className="frame">{children}</main>
        <footer className="frame">
          <p>{demo ? "Invented prices and pools. Signing is disabled." : "Levels computed on MagicBlock. Estimates exclude fees and private quotes."}</p>
          <Attribution />
        </footer>
      </body>
    </html>
  );
}
