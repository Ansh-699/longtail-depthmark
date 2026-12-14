"use client";

import { useState } from "react";
import { DEMO } from "../lib/mode";
import { bps, pct, usd } from "../lib/format";
import { IndexChart } from "./index-chart";

import { type Sector, title } from "../lib/landscape";

export function Landscape({ sectors }: { sectors: Sector[] }) {
  const [choice, choose] = useState<number | undefined>();
  const selected = Math.max(0, sectors.findIndex(s => s.id === choice));
  const setSelected = (i: number) => choose(sectors[i]?.id);
  const current = sectors[selected];
  const impact = current && bps(current.impactBps);
  // Every bar is a measured share against the largest one shown.
  const widest = Math.max(...sectors.map((s) => s.sellableShare ?? 0), 1e-12);
  return (
    <>
      <section className="landscape" aria-labelledby="title">
        <div className="introduction">
          <div className="eyebrow">
            <svg width="18" height="14" viewBox="0 0 18 14" fill="currentColor" aria-hidden="true">
              <path d="M3 1h15l-3 3H0zm12 4.5H0l3 3h15zM3 10h15l-3 3H0z"/>
            </svg>
            Solana liquidity indices
          </div>
          <h1 id="title">What a sector is worth</h1>
          <p className="lede">Compare market cap with estimated proceeds from selling into Solana liquidity pools.</p>
        </div>
        {current && <div className="shares" role="group" aria-label="Select a sector by sellable share">
          <p className="eyebrow">Sellable share of market cap{!DEMO && " · estimate"}</p>
          {sectors.map((sector, i) => (
            <button key={sector.id} type="button" aria-pressed={selected === i} aria-controls="comparison" onClick={() => setSelected(i)}>
              <span>{title(sector.name)}</span>
              <b>{pct(sector.sellableShare)}</b>
              <span className="liquidity"><i style={{ width: (sector.sellableShare ?? 0) / widest * 100 + "%" }} /></span>
            </button>
          ))}
        </div>}
      </section>
      {current && (
        <section className="feature" id="comparison" aria-label="Sector comparison">
          <div className="summary">
            <div className="headline">
              <h2><a href={`/i/${current.slug}`}>{title(current.name)} <span aria-hidden="true">↗</span></a></h2>
              {sectors.length > 1 && <div className="stepper">
                {[-1, 1].map((dir) => <button key={dir} type="button"
                  aria-label={dir === 1 ? "Next sector" : "Previous sector"}
                  onClick={() => setSelected((selected + dir + sectors.length) % sectors.length)}>
                  <svg width="14" height="14" viewBox="0 0 16 16" fill="none" aria-hidden="true">
                    <path d={dir === 1 ? "m6 3 5 5-5 5" : "m10 3-5 5 5 5"} stroke="currentColor" strokeWidth="1.6" strokeLinecap="round"/>
                  </svg>
                </button>)}
              </div>}
            </div>
            <div aria-live="polite" key={current.id} className="readout">
              <p>Sellable at {impact} price impact{!DEMO && " · estimate"}</p>
              <strong className="big">{usd(current.sellableUsd)}</strong>
              <p className="explain">We estimate a seller could access <b>{pct(current.sellableShare)}</b> of the sector’s market cap before prices fall {impact}.</p>
            </div>
            <dl className="metrics">
              <div><dt>Market cap</dt><dd>{usd(current.marketCapUsd)}</dd></div>
              <div><dt>Constituents</dt><dd>{current.count}</dd></div>
            </dl>
          </div>
          <IndexChart points={current.history} weights={current.weights} />
        </section>
      )}
    </>
  );
}
