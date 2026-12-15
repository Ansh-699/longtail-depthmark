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

/** Runs before first paint: a stored choice wins over the system's, and the header button flips and stores it.
 * Without a stored choice no attribute is set and the stylesheet follows `prefers-color-scheme`. */
const THEME = `(function(){var d=document.documentElement;try{var t=localStorage.getItem("theme");if(t==="light"||t==="dark")d.dataset.theme=t}catch(e){}
document.addEventListener("click",function(e){var b=e.target instanceof Element&&e.target.closest("[data-theme-toggle]");if(!b)return;
var dark=d.dataset.theme?d.dataset.theme==="dark":matchMedia("(prefers-color-scheme: dark)").matches;var t=dark?"light":"dark";
d.dataset.theme=t;try{localStorage.setItem("theme",t)}catch(e){}})})()`;

export default function RootLayout({ children }: { children: ReactNode }) {
  const demo = process.env.NEXT_PUBLIC_DEMO === "1";
  return (
    <html lang="en" className={`${geist.variable} ${mono.variable}`} suppressHydrationWarning>
      <head>
        <script dangerouslySetInnerHTML={{ __html: THEME }} />
      </head>
      <body>
        <header>
          <div className="frame">
            <a href="/" className="brand">
              <svg width="28" height="28" viewBox="0 0 40 40" aria-hidden="true">
                <path className="mark-top" d="M2 12 20 3l18 9-18 9-18-9Z" />
                <path className="mark-mid" d="M2 17.8l18 8.9 18-8.9v5L20 31.7 2 22.8Z" />
                <path className="mark-deep" d="M2 26.6l18 8.9 18-8.9v3.7L20 39.2 2 30.3Z" />
              </svg>
              Depthmark
            </a>
            <nav aria-label="Main">
              <a href="/">Indices</a>
              <a href="/#sectors">Sectors</a>
              <a href="/methodology">Methodology</a>
              <a href="/docs">Docs</a>
            </nav>
            {demo && <span className="demo-flag">Sample data</span>}
            <button type="button" className="theme-toggle" data-theme-toggle aria-label="Switch between light and dark theme" title="Light or dark">
              <svg width="16" height="16" viewBox="0 0 16 16" aria-hidden="true">
                <circle cx="8" cy="8" r="6.5" fill="none" stroke="currentColor" strokeWidth="1.5" />
                <path d="M8 1.5a6.5 6.5 0 0 1 0 13Z" fill="currentColor" />
              </svg>
            </button>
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
