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
    ? `<svg viewBox="0 0 ${drawn.width} ${drawn.height}" role="img" aria-label="${escape(view.name)}: sellable-weighted against cap-weighted"><path d="${drawn.gap}" fill="#75deff" fill-opacity=".12"/><path d="${drawn.capLevel}" fill="none" stroke="#b096ff" stroke-width="1.5"/><path d="${drawn.level}" fill="none" stroke="#75deff" stroke-width="2"/></svg>`
    : "";
  const line = now ? `${level(now.level)} <small>${signedPct(now.level / now.capLevel - 1)} against cap-weighted</small>` : "<small>no level yet</small>";
  return `<!doctype html><html lang="en"><meta charset="utf-8"><link rel="icon" href="/icon.svg"><title>${escape(view.name)} on Depthmark</title><style>body{margin:0;padding:9px;font:14px/1.4 system-ui,sans-serif;color:#f1f6ff;background:linear-gradient(140deg,#122645,#070c19);font-variant-numeric:tabular-nums}a{color:inherit;text-underline-offset:3px}p{margin:3px 6px}b{color:#75deff}svg{display:block;width:100%}small{color:#adc1da;font-size:12px}</style><p><a href="${escape(origin)}/i/${escape(view.slug)}" target="_top"><b>${escape(view.name)}</b></a> ${line}</p>${svg}<p><small>Depthmark. <a href="${COINGECKO_API_URL}" target="_top">${DATA_BY}</a>. <a href="${GECKOTERMINAL_URL}" target="_top">${ONCHAIN_BY}</a>.</small></p></html>`;
}
