"use client";
import { Attribution } from "./attribution";
import { useState } from "react";
import { scenario } from "../lib/analysis";
import type { TokenRow } from "../lib/api";
import { pct, short, usd } from "../lib/format";

export function Pools({ row, impact }: { row: TokenRow; impact: string }) {
  const [excluded, setExcluded] = useState(new Set<string>());
  const { counted, base, available, ratio, lost } = scenario(row, excluded);
  return (
    <>
      <section className="stress">
        <div className="summary" aria-live="polite">
          <p>{excluded.size ? "Scenario" : "Measured"} exit ratio</p>
          <strong className="big">{pct(ratio)}</strong>
          <p className="explain">{usd(available)} sellable at {impact} impact</p>
          <dl className="metrics">
            <div><dt>Pools included</dt><dd>{counted.filter(p => !excluded.has(p.address)).length} of {counted.length}</dd></div>
            <div><dt>Depth lost</dt><dd>{pct(lost)}</dd></div>
          </dl>
        </div>
        <div className="simulator">
          <div className="headline">
            <h2>Pool availability</h2>
            <button type="button" className="text-button" disabled={!excluded.size} onClick={() => setExcluded(new Set())}>Reset</button>
          </div>
          <p className="muted">Remove a pool to see how much liquidity would remain. Other pools stay unchanged.</p>
          {!counted.length && <p>No pool met the rule’s requirements. Review the reasons below.</p>}
          {counted.map((pool) => {
            const percent = pool.sellableUsd / base;
            const included = !excluded.has(pool.address);
            return (
              <label key={pool.address} className="contribution">
                <input type="checkbox" checked={included} onChange={() => {
                  const next = new Set(excluded);
                  if (included) next.add(pool.address); else next.delete(pool.address);
                  setExcluded(next);
                }} />
                <span>{pool.dex} <small>{short(pool.address)}</small></span>
                <span>{usd(pool.sellableUsd)} <small>{pct(percent)}</small></span>
                <span className="liquidity"><i style={{width: percent * 100 + "%"}} /></span>
              </label>
            );
          })}
        </div>
      </section>
      <h2>Pool measurements</h2>
      <div className="table-scroll" role="region" tabIndex={0} aria-label="Pools"><table>
        <thead>
          <tr><th>Pool</th><th>DEX</th><th>Depth method</th><th>{process.env.NEXT_PUBLIC_MARKET_DATA === "1" ? "Eligible quote reserve" : "Seasoned quote side"}</th><th>Depth</th><th>Sellable</th></tr>
        </thead>
        <tbody>
          {row.pools.map((pool) => (
            <tr key={pool.address}>
              <td>{process.env.NEXT_PUBLIC_MARKET_DATA === "1" ? <a title={pool.address} href={`https://www.geckoterminal.com/solana/pools/${pool.address}`}>{short(pool.address)}</a> : <code title={pool.address}>{short(pool.address)}</code>}</td>
              <td>{pool.dex}</td>
              <td>{pool.method === "measured" ? `Measured from ${pool.trades} trades` : pool.method}</td>
              <td className="num">{usd(pool.seasonedUsd)}</td>
              <td className="num">{usd(pool.depthUsd)}</td>
              <td className="num">{usd(pool.sellableUsd)}</td>
            </tr>
          ))}
        </tbody>
      </table></div>
    </>
  );
}

export function Venues({ amounts }: { amounts: [string, number][] }) {
  const [excluded, setExcluded] = useState<string[]>([]);
  const total = amounts.reduce((sum, [, amount]) => sum + amount, 0);
  const active = amounts.filter(([dex]) => !excluded.includes(dex));
  const remaining = active.reduce((sum, [, amount]) => sum + amount, 0);
  if (!total) return null;
  return (
    <details className="venue-test">
      <summary>What if a trading venue goes offline?</summary>
      <div className="headline">
        <strong aria-live="polite">{usd(remaining)} sellable · {pct(1 - remaining / total)} lost</strong>
        <button className="text-button" type="button" disabled={!excluded.length} onClick={() => setExcluded([])}>Reset venues</button>
      </div>
      <p className="muted">Uncheck a venue to remove its liquidity from the whole sector. Membership, prices and the other pools stay fixed.</p>
      {amounts.map(([dex, value]) => (
        <label className="contribution" key={dex}>
          <input type="checkbox" checked={!excluded.includes(dex)} onChange={event =>
            setExcluded(event.target.checked ? excluded.filter(v => v !== dex) : [...excluded, dex])} />
          <span>{dex}</span><span>{usd(value)} <small>{pct(value / total)}</small></span>
          <span className="liquidity"><i style={{width: value / total * 100 + "%"}} /></span>
        </label>
      ))}
      <Attribution />
    </details>
  );
}
