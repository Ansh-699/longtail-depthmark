"use client";
import { Attribution } from "./attribution";
import { useState } from "react";
import { basketExit, methodLabel, scenario } from "../lib/analysis";
import type { Holding, TokenRow } from "../lib/api";
import { DEMO } from "../lib/mode";
import { pct, short, usd } from "../lib/format";
import { TableScroll } from "./table-scroll";

export function Pools({ row, impact }: { row: TokenRow; impact: string }) {
  const [excluded, setExcluded] = useState(new Set<string>());
  const { counted, base, available, ratio, lost } = scenario(row, excluded);
  return (
    <>
      <section className="stress">
        <div className="summary" aria-live="polite">
          <p>{excluded.size ? "Scenario exit ratio" : "Estimated exit ratio"}</p>
          <strong className="big">{pct(ratio)}</strong>
          <p className="explain">{usd(available)} sellable at {impact} impact{!DEMO && " (estimate)"}</p>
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
          {counted.length > 0 && <>
            <p className="depth-label"><span>Sellable by pool{!DEMO && " (estimate)"}</span><b>{usd(available)} of {usd(base)}</b></p>
            <div className="depth-stack" aria-hidden="true">
              {counted.map((pool) => <i key={pool.address} className={excluded.has(pool.address) ? "out" : undefined}
                style={{ flexGrow: pool.sellableUsd }} title={`${pool.dex} ${short(pool.address)}: ${usd(pool.sellableUsd)}, ${pct(pool.sellableUsd / base)}`} />)}
            </div>
          </>}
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
          {counted.length > 0 && <div className="depth-axis" aria-hidden="true">
            {[0, 25, 50, 75, 100].map((tick) => <span key={tick} style={{ left: tick + "%" }}>{tick}%</span>)}
          </div>}
        </div>
      </section>
      <h2>Pool measurements</h2>
      <TableScroll label="Pools"><table>
        <thead>
          <tr><th>Pool</th><th>DEX</th><th>Depth method</th><th>Seasoned quote side</th><th>Depth</th><th>Sellable{!DEMO && " (estimate)"}</th></tr>
        </thead>
        <tbody>
          {row.pools.map((pool) => (
            <tr key={pool.address}>
              <td>{DEMO ? <code title={pool.address}>{short(pool.address)}</code>
                : <a title={pool.address} href={`https://www.geckoterminal.com/solana/pools/${pool.address}`}>{short(pool.address)}</a>}</td>
              <td>{pool.dex}</td>
              <td>{methodLabel(pool)}</td>
              <td className="num">{usd(pool.seasonedUsd)}</td>
              <td className="num">{usd(pool.depthUsd)}</td>
              <td className="num">{usd(pool.sellableUsd)}</td>
            </tr>
          ))}
        </tbody>
      </table></TableScroll>
    </>
  );
}

export function Venues({ amounts, rows, tokens, indexId, impact }: {
  amounts: [string, number][]; rows: Holding[]; tokens: TokenRow[]; indexId: number; impact: string;
}) {
  const [size, setSize] = useState("100000");
  const target = /^\d{1,10}$/.test(size) ? Number(size) : 0;
  const [excluded, setExcluded] = useState<string[]>([]);
  const total = amounts.reduce((sum, [, amount]) => sum + amount, 0);
  const active = amounts.filter(([dex]) => !excluded.includes(dex));
  const remaining = active.reduce((sum, [, amount]) => sum + amount, 0);
  if (!total) return null;
  const methods = [["wSellBps","Sellable weights"],["wCapBps","Cap weights"]] as const;
  const loss = (key: typeof methods[number][0], off: string[]) => basketExit(rows, tokens, off, target, key);
  const worst = target ? amounts.map(([venue]) => ({ venue, gap: loss("wSellBps",[venue])?.shortfall ?? 0 }))
    .sort((a,b) => b.gap-a.gap)[0] : null;
  const baseGap = loss("wSellBps",[])?.shortfall;
  return <>
    <section className="basket" aria-label="Basket exit test">
      <div className="headline">
        <h2>Can the whole basket exit?</h2>
        <label>Exit target · USD
          <input inputMode="numeric" value={size} aria-invalid={!target} onChange={e => setSize(e.target.value)} />
        </label>
      </div>
      <p className="muted">Each token must cover its own share of the sale at {impact} modeled impact. Spare capacity in another token cannot fill the gap.</p>
      {!target ? <p role="alert">Enter a positive whole dollar amount of up to ten digits.</p> :
        <div className="baskets" aria-live="polite">
          {methods.map(([key,name]) => {
            const exit = loss(key,excluded);
            if (!exit) return <div key={key}>{name} · Incomplete weights or pool data</div>;
            const { first, capacity, shortfall, limited } = exit;
            const covered = Math.max(0,1-shortfall/target);
            return <div key={key} className="basket-result">
              <h3>{name}</h3>
              <span className="basket-amount">{usd(target-shortfall)} <small>covered</small></span>
              <div role="meter" aria-label={name + " covered"} aria-valuemin={0} aria-valuemax={100}
                aria-valuenow={Number((covered*100).toFixed(5))} className="liquidity"><i style={{width:covered*100+"%"}} /></div>
              <p>{limited ? (shortfall < 1 ? "Under $1" : usd(shortfall)) + " short across " + limited + (limited === 1 ? " token" : " tokens") : "Every allocation fits"}</p>
              <p className="muted">First limit · <a href={`/token/${first.mint}?index=${indexId}`}>{first.symbol || short(first.mint)}</a> at a basket size of {usd(capacity)}</p>
            </div>;
          })}
        </div>}
      <div className="headline">
        {excluded.length ? <>
          <p>Offline · {excluded.join(", ")}</p>
          <button className="text-button" onClick={() => setExcluded([])}>Restore all venues</button>
        </> : worst && baseGap !== undefined && worst.gap > baseGap + .000001 ?
          <button className="text-button" onClick={() => setExcluded([worst.venue])}>Test worst single outage · {worst.venue}</button> :
          target && baseGap !== undefined && <p>Removing any one venue adds no sellable-weighted shortfall at this size.</p>}
      </div>
      <p className="muted">Covered dollars sum partial exits. The first limit is where selling in exact weights stops working. Estimates omit fees, rerouting and other orders. No swap is submitted.</p>
      <Attribution />
    </section>
    <details className="venue-test">
      <summary>What if a trading venue goes offline?</summary>
      <div className="headline">
        <strong aria-live="polite">{usd(remaining)} sellable{!DEMO && " (estimate)"} · {pct(1 - remaining / total)} lost</strong>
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
  </>;
}
