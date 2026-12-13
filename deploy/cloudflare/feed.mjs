import universe from "./markets.json";
import wasm from "./target/wasm32-unknown-unknown/release/depthmark_preview.wasm";

const coins = Object.assign({}, ...universe.sectors.map(s => s.coins));
const ids = Object.keys(coins);
const now = () => Math.floor(Date.now() / 1000);
const positive = n => Number.isFinite(Number(n)) && Number(n) > 0;

let retryAfter = 0;
async function gecko(key, path, signal = AbortSignal.timeout(8000)) {
  if (retryAfter > now()) throw Error("Market source cooling down");
  const res = await fetch("https://pro-api.coingecko.com/api/v3/" + path, {
    headers: { "x-cg-pro-api-key": key, Accept: "application/json" },
    redirect: "manual", signal,
  });
  if ([429,503].includes(res.status)) {
    const retry = res.headers.get("Retry-After") || "";
    const wait = /^\d+$/.test(retry) ? Number(retry) : Date.parse(retry)/1000 - now();
    retryAfter = now() + Math.max(30, Math.min(3600, wait || 60));
  }
  if (!res.ok) throw Error("Market source HTTP " + res.status);
  return res.json();
}

// One cache entry per feed, shared across every page, token and custom rule.
// The market watchlist is fixed so a submitted rule cannot trigger new upstream URLs.
const pending = new Map();
async function cached(name, ttl, read) {
  if (pending.has(name)) return pending.get(name);
  const task = (async () => {
    const key = new Request("https://depthmark.ansht.in/_internal/" + name);
    const hit = await caches.default.match(key).catch(() => null);
    const item = hit && await hit.json();
    const time = now();
    const valid = item && time >= item.time && time - item.time < ttl;
    if (valid && time < item.retry) return item.data;
    const data = await read(valid ? item.data : null).catch(() => null);
    const start = valid ? item.time : time;
    const incomplete = !data || (name === "history-v2" && Object.keys(data).length < ids.length);
    const retry = incomplete ? time + 180 : start + ttl;
    const value = Response.json({time:start, retry, data}, {
      headers: {"Cache-Control":"public, max-age=" + (data ? start + ttl - time : 30)},
    });
    await caches.default.put(key, value).catch(() => {});
    return data;
  })();
  pending.set(name, task);
  try { return await task; } finally { pending.delete(name); }
}

async function prices(key) {
  const [markets, ...pages] = await Promise.all([
    gecko(key, "coins/markets?vs_currency=usd&per_page=100&ids=" + ids.join(",")),
    ...[0,30].map(i => gecko(key, "onchain/networks/solana/pools/multi/" +
      universe.pools.slice(i,i+30).join(",") + "?include_composition=true")),
  ]);
  const time = now();
  const tokens = {};
  let asOf = time;
  for (const row of markets) {
    const updated = Math.floor(Date.parse(row.last_updated) / 1000);
    if (!Object.hasOwn(coins,row.id) || !positive(row.current_price) || !positive(row.market_cap) ||
        !(updated >= time-600 && updated <= time+60) || !row.symbol || !row.name) continue;
    const mint = coins[row.id];
    tokens[mint] = {mint, name: row.name, symbol: row.symbol.toUpperCase(),
      price: Number(row.current_price), cap: Number(row.market_cap),
      fdv: positive(row.fully_diluted_valuation) ? Number(row.fully_diluted_valuation) : null, pools: []};
    asOf = Math.min(asOf, updated);
  }
  const seen = new Set();
  for (const row of pages.flatMap(page => page.data)) {
    const a = row.attributes, rel = row.relationships;
    if (!universe.pools.includes(a.address) || seen.has(a.address)) continue;
    seen.add(a.address);
    for (const [side, other] of [["base","quote"],["quote","base"]]) {
      const mint = rel[side+"_token"]?.data?.id?.replace(/^solana_/, "");
      const quoteId = rel[other+"_token"]?.data?.id;
      if (!Object.hasOwn(tokens,mint) || !quoteId?.startsWith("solana_")) continue;
      const created = Math.floor(Date.parse(a.pool_created_at)/1000);
      const price = Number(a[side+"_token_price_usd"]), liquidity = Number(a[other+"_token_liquidity_usd"]);
      const volume = Number(a.volume_usd?.h24);
      if (!(created>0 && created<=time && positive(price) && positive(liquidity) && positive(volume)) || !rel.dex?.data?.id) continue;
      tokens[mint].pools.push({address:a.address,dex:rel.dex.data.id,quote:quoteId.slice(7),created,liquidity,volume,price});
    }
  }
  if (!Object.values(tokens).some(t=>t.pools.length)) throw Error("No pool data");
  return {tokens, asOf};
}

async function daily(key, partial) {
  const closes = {...partial};
  const signal = AbortSignal.timeout(12000);
  for (let i=0; i<ids.length; i+=5) {
    if (signal.aborted || retryAfter > now()) break;
    await Promise.allSettled(ids.slice(i,i+5).map(async id=>{
      if (closes[coins[id]]) return;
      const {prices} = await gecko(key,"coins/"+id+"/market_chart?vs_currency=usd&days=31&interval=daily",signal);
      // The final point is often an intraday tick. Never call it a daily close.
      const days = prices.filter(([t,p])=>t%86400000===0 && t<=Date.now() && t>Date.now()-31*86400000 && positive(p));
      if (days.length) closes[coins[id]] = days.slice(-30).map(([t,p])=>[t/1000, Number(p)]);
    }));
  }
  return closes;
}

export async function market(env) {
  const key = env.COINGECKO_API_KEY;
  if (!key) throw Error("Market source missing");
  const [live, closes] = await Promise.all([
    cached("spot-v2", 180, ()=>prices(key)),
    cached("history-v2", 14400, partial=>daily(key, partial)),
  ]);
  if (!live || now()-live.asOf > 900) throw Error("Market source stale");
  return {...live, closes: closes || {}};
}

export function preview(feed, sector, rule) {
  const mints = Object.values(sector.coins);
  const payload = new TextEncoder().encode(JSON.stringify({
    rule, category:sector.category, as_of:feed.asOf,
    tokens:mints.flatMap(mint=>feed.tokens[mint] || []),
    closes:Object.fromEntries(mints.map(m=>[m,feed.closes[m] || []])),
  }));
  if (payload.length > 131072) throw Error("Market data exceeds size limit");
  const api = new WebAssembly.Instance(wasm).exports;
  const ptr=api.input();
  new Uint8Array(api.memory.buffer,ptr,payload.length).set(payload);
  const result=api.preview(ptr,payload.length);
  return JSON.parse(new TextDecoder().decode(new Uint8Array(api.memory.buffer,Number(result&0xffffffffn),Number(result>>32n))));
}

export function index(feed, sector) {
  const {id, category, name} = sector;
  const rule=JSON.stringify({v:1,universe:{categories:[category]},filter:{sellable_min:5000,pool_age_h_min:72},
    select:{by:"sellable",top:20},weight:{by:"sellable",cap_bps:2500},impact_bps:200});
  const result=preview(feed,sector,rule);
  if(result.error) throw Error(result.error);
  const {snapshot,history,change7d}=result;
  const {active,sellableShare,activeShare,constituents}=snapshot.selection;
  const last=history.at(-1);
  const common={id,name,slug:category+"-"+id,status:active?"active":"suspended"};
  const level=last ? {level:last.level, capLevel:last.capLevel, publishTime:last.time, updatedAt:snapshot.asOf} : null;
  return {
    summary:{...common,level:last?.level??null,capLevel:last?.capLevel??null,
      gap:last?last.level/last.capLevel-1:null,change7d,sellableShare,activeShare,
      constituents:constituents.length,impactBps:snapshot.impactBps,state:null},
    view:{...common,rule:result.canonicalRule,snapshot,history,level},
  };
}
