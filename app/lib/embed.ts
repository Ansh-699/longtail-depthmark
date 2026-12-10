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
    ? `<svg viewBox="0 0 ${drawn.width} ${drawn.height}" role="img" aria-label="${escape(view.name)}: sellable-weighted against cap-weighted"><path d="${drawn.gap}" fill="#2b6cb0" fill-opacity=".12"/><path d="${drawn.capLevel}" fill="none" stroke="#a0aec0" stroke-width="1.5"/><path d="${drawn.level}" fill="none" stroke="#2b6cb0" stroke-width="2"/></svg>`
    : "";
  const line = now ? `${level(now.level)} <small>${signedPct(now.level / now.capLevel - 1)} against cap-weighted</small>` : "<small>no level yet</small>";
  return `<!doctype html><html lang="en"><meta charset="utf-8"><title>${escape(view.name)} on Depthmark</title><style>body{margin:0;font:14px system-ui,sans-serif;color:#1a202c}a{color:inherit}p{margin:4px 8px}svg{display:block;width:100%}small{color:#718096}</style><p><a href="${escape(origin)}/i/${escape(view.slug)}" target="_top"><b>${escape(view.name)}</b></a> ${line}</p>${svg}<p><small>Depthmark. <a href="${COINGECKO_API_URL}" target="_top">${DATA_BY}</a>. <a href="${GECKOTERMINAL_URL}" target="_top">${ONCHAIN_BY}</a>.</small></p></html>`;
}
