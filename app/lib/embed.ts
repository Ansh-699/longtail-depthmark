/** The embed's markup: one HTML document with an inline SVG chart, the level and the attribution, and no script. */
import { COINGECKO_API_URL, DATA_BY, GECKOTERMINAL_URL, ONCHAIN_BY } from "../components/attribution";
import { chart } from "./chart";
import { level, signedPct } from "./format";

const escape = (text: string) => text.replace(/[&<>"']/g, (c) => `&#${c.charCodeAt(0)};`);

export interface Embedded {
  name: string;
  slug: string;
  level: { level: number; capLevel: number } | null;
  history: { time: number; level: number; capLevel: number }[];
}

export function embedHtml(view: Embedded, origin: string): string {
  const drawn = chart(view.history, 480, 180);
  const now = view.level;
  const svg = drawn
    ? `<svg viewBox="0 0 ${drawn.width} ${drawn.height}" role="img" aria-label="${escape(view.name)}: sellable-weighted against cap-weighted"><path d="${drawn.gap}" class="gap"/><path d="${drawn.capLevel}" class="cap" fill="none" stroke-width="1.5" stroke-dasharray="5 3"/><path d="${drawn.level}" class="lvl" fill="none" stroke-width="2"/></svg>`
    : "";
  const line = now ? `${level(now.level)} <small>${signedPct(now.level / now.capLevel - 1)} against cap-weighted</small>` : "<small>no level yet</small>";
  return `<!doctype html><html lang="en"><meta charset="utf-8"><link rel="icon" href="/icon.svg"><title>${escape(view.name)} on Depthmark</title><style>:root{color-scheme:light dark;--ink:light-dark(#121821,#ece9e1);--muted:light-dark(#575f6c,#979ea8);--accent:light-dark(#0a57b5,#68b1ff);--twin:light-dark(#a8176a,#f272b9)}body{margin:0;padding:9px;font:14px/1.4 system-ui,sans-serif;color:var(--ink);background:light-dark(#faf9f5,#11151a);font-variant-numeric:tabular-nums}a{color:inherit;text-underline-offset:3px}p{margin:3px 6px}b{color:var(--accent)}svg{display:block;width:100%}.lvl{stroke:var(--accent)}.cap{stroke:var(--twin)}.gap{fill:var(--accent);fill-opacity:.12}small{color:var(--muted);font-size:12px}</style><p><a href="${escape(origin)}/i/${escape(view.slug)}" target="_top"><b>${escape(view.name)}</b></a> ${line}</p>${svg}<p><small>Depthmark. <a href="${COINGECKO_API_URL}" target="_top">${DATA_BY}</a>. <a href="${GECKOTERMINAL_URL}" target="_top">${ONCHAIN_BY}</a>.</small></p></html>`;
}
