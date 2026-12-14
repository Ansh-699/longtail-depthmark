#!/usr/bin/env node
// The real journey on Solana devnet and MagicBlock's devnet rollup, against
// what is deployed. Nothing is mocked. Every step prints PASS or FAIL with
// its number; the first failed step ends the run (the rest print SKIP) and
// the exit code is 1.
//
//   node scripts/real-journey.mjs --program <id> --pinned 2,3,4 \
//     [--site https://depthmark.ansht.in] [--api https://api.ansht.in/depthmark] \
//     [--l1 <rpc>] [--er <rpc>] [--mainnet <rpc>] [--only chain|browser|all] \
//     [--out <file.json>] [--reclaim --keypair <admin>]
//
// A (steps 1-8, `--only chain`): RPC and HTTP GETs only. No browser, no
//   wallet, no key, nothing sent. The persistent indices exist, hold real
//   mainnet mints, and their levels keep moving with live prices.
// B (9-14) and C (15-18), `--only browser`: headless Chrome on --site. A
//   keypair made here, holding 0 SOL and never written to disk, is offered to
//   the page as the Wallet Standard wallet "Journey Wallet"; the page asks it
//   to sign and the signing happens in this process. The visitor previews a
//   `depin` rule, publishes it through the site's relay, and the site shows
//   the level the chain holds. This part publishes one index: it uses one
//   sponsored publish of the day and locks the IndexSpec's rent of the relayer's until
//   the index is reclaimed. There is no --send: the site sends.
// D (19, only with `--reclaim --keypair <admin>`): RetireIndex and
//   CloseIndex on Solana for the index this run published, signed by the
//   registry's admin. The key file is read only then. RetireIndex is final.
//   The rollup side (crank, state) is the service's sweep. Like every step
//   it is skipped once an earlier step has failed; scripts/reclaim.mjs then
//   returns the rent.
//
// --sample-seconds (default 90) is the wait between the two samples of step 5.
//
// --out writes the evidence as JSON: timestamps, the cluster, the registry,
// each pinned index, the journey, balances, an explorer URL for every address
// and signature, and PASS or FAIL per step. A failed browser step also saves
// a screenshot next to it.
import { address, generateKeyPairSigner, getAddressEncoder } from "@solana/kit";
import { mkdirSync, writeFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { decodeRelayRequest, keyPairSigner } from "rollup-kit-web";
import { accountBytes, fetchTx, loadSigner, options, rpcFor, send } from "rollup-kit-web/scripts";

import { DEVNET_GENESIS, canonical, decodeCreateIndex, describeTx, explorer, firstLine, getJson, levelNumber, levelText, mintKind, plain, reader, recompute, retry, runner, sleep, until } from "./journey-lib.mjs";
import { dm } from "./lib.mjs";

// ---------------------------------------------------------------------------
// What the script looks for on the site. Visible text and ARIA roles only: no
// class names, no ids. When the site's wording changes, change it here.
// ---------------------------------------------------------------------------
const WALLET_NAME = "Journey Wallet";
const SECTOR = "depin";
const UI = {
  // The header's call to action: "+ Create index" where a relayer sponsors publishing, else "Preview a rule".
  headerAction: (page) => page.getByRole("banner").getByRole("link", { name: /create index|preview a rule/i }),
  headerPublishes: /create index/i,
  // /create: the index's name.
  name: (page) => page.getByRole("textbox", { name: /^name/i }),
  // /create: the sector, as a group of checkboxes named by category id ...
  sectorChecks: (page) => page.getByRole("group", { name: /sector|categor/i }).getByRole("checkbox"),
  sectorCheck: (page, id) => page.getByRole("checkbox", { name: id, exact: true }),
  // ... or as a search field with a list of options.
  sectorSearch: (page) => page.getByRole("combobox", { name: /sector|categor/i }).or(page.getByRole("searchbox", { name: /sector|categor/i })).or(page.getByRole("textbox", { name: /sector|categor/i })),
  // ... and the sectors already chosen, each a list item with its category id and a Remove button.
  chosenSectors: (page) => page.getByRole("list", { name: /chosen categories/i }).getByRole("listitem"),
  sectorOption: (page, id) => page.getByRole("option", { name: new RegExp(`(^|[^a-z0-9-])${id}($|[^a-z0-9-])`, "i") }),
  preview: (page) => page.getByRole("button", { name: /^preview/i }),
  connect: (page) => page.getByRole("button", { name: /connect wallet/i }),
  // The injected wallet in the site's wallet list.
  wallet: (page, name) => page.getByRole("button", { name }).or(page.getByRole("option", { name })).or(page.getByRole("menuitem", { name })).or(page.getByRole("radio", { name })),
  publish: (page) => page.getByRole("button", { name: /^publish$/i }),
  alerts: (page) => page.getByRole("alert"),
  // An index page: "1,042.50 cap-weighted 1,010.00" and "seq 1,234".
  levelText: /([\d,]+\.\d{2})\s*cap-weighted/i,
  seqText: /\bseq\s+([\d,]+)/i,
  // An index page: the constituents table and its two weight columns.
  constituents: (page) => page.getByRole("region", { name: /constituents/i }),
  sellColumn: /^sellable weight/i,
  capColumn: /^cap weight/i,
  // The home page: the ranking table and its level column.
  ranking: (page) => page.getByRole("table", { name: /sector ranking/i }),
  levelColumn: /^on-chain level/i,
  // Every page says where its data comes from, and none calls it anything else.
  attribution: "Data by CoinGecko API",
  forbidden: [/\bsample/i, /invented/i, /read-only/i, /reserve estimate/i, /backtest close/i],
  // A Privy bundle: its URL, or what its code contains.
  privyUrl: /privy/i,
  privyCode: /auth\.privy\.io|privy\.systems/,
};
// The only places the site's pages may talk to, besides the site itself (its CSP's connect-src).
const CLUSTER_ORIGINS = ["https://api.devnet.solana.com", "https://devnet-as.magicblock.app"];
// A sponsored publish costs the relayer two signatures and the IndexSpec's rent, which the cluster sets (asked in step 11).
const PUBLISH_FEE_LAMPORTS = 10_000;
const GECKOTERMINAL = "https://api.geckoterminal.com/api/v2/networks/solana/tokens/multi/";

// ---------------------------------------------------------------------------
// Options
// ---------------------------------------------------------------------------
const USAGE = "usage: node scripts/real-journey.mjs --program <id> --pinned 2,3,4 [--site <url>] [--api <url>] [--l1 <rpc>] [--er <rpc>] [--mainnet <rpc>] [--only chain|browser|all] [--out <file.json>] [--reclaim --keypair <admin>]";
function usage(message) {
  console.error(`${message}\n${USAGE}`);
  process.exit(2);
}
const o = options({ program: process.env.DEPTHMARK_PROGRAM_ID ?? "", site: "https://depthmark.ansht.in", api: "https://api.ansht.in/depthmark", mainnet: "https://api.mainnet-beta.solana.com", pinned: "", out: "", only: "all", "sample-seconds": "90" });
if (o.send) usage("real-journey.mjs has no --send: --only chain only reads, and the browser part publishes through the site's relay");
if (!["chain", "browser", "all"].includes(o.only)) usage(`--only takes chain, browser or all, not "${o.only}"`);
if (!o.program) usage("--program <id> (or DEPTHMARK_PROGRAM_ID) is required");
let program;
try {
  program = address(o.program);
} catch {
  usage(`--program: not an address: ${o.program}`);
}
const pinned = [...new Set(o.pinned.split(",").map((text) => text.trim()).filter(Boolean).map(Number))];
if (!pinned.length || pinned.some((id) => !Number.isInteger(id) || id < 1 || id > dm.MAX_INDEX_ID)) usage("--pinned takes the ids of the persistent indices, e.g. 2,3,4");
const sampleS = Number(o["sample-seconds"]);
if (!Number.isFinite(sampleS) || sampleS < 1) usage("--sample-seconds takes a number of seconds");
const reclaim = o.has("reclaim");
if (reclaim && o.only === "chain") usage("--reclaim closes the index the browser part publishes: it cannot go with --only chain");
if (reclaim && !o.get("keypair")) usage("--reclaim needs --keypair <admin>: the registry's admin signs RetireIndex and CloseIndex");
const [site, api] = [o.site, o.api].map((url) => url.replace(/\/+$/, ""));
const runs = { chain: o.only !== "browser", browser: o.only !== "chain" };

const l1 = rpcFor(o.l1);
const er = rpcFor(o.er);
const mainnet = rpcFor(o.mainnet);
const chain = reader(program, l1, er);
const x = explorer(o.er);
const { step, results, failed } = runner();
const registryKey = await dm.registryPda(program);
const started = new Date();

console.log(`real journey (${o.only})\n  site ${site}\n  api  ${api}\n  L1   ${new URL(o.l1).origin}\n  ER   ${new URL(o.er).origin}\n  program ${program}\n  pinned  ${pinned.join(", ")}`);

/** The evidence written to --out. */
const out = {
  startedAt: started.toISOString(),
  finishedAt: null,
  only: o.only,
  site,
  api,
  l1: o.l1,
  er: o.er,
  program: x.devnet(program),
  cluster: {},
  registry: null,
  pinned: Object.fromEntries(pinned.map((id) => [id, { id }])),
  levelPages: {},
  journey: null,
  balances: { payerInRollup: {}, relayer: {} },
  explorer: x.links,
  steps: results,
};
const evidence = (id) => out.pinned[id];
/** What later steps need from earlier ones. */
const ctx = { registry: null, specs: new Map() };

/** The registry, read once. A browser-only run reads it here; step 1 asserts on it. */
async function need() {
  ctx.registry ??= await chain.registry();
  if (!ctx.registry) throw new Error(`no registry at ${registryKey} on ${new URL(o.l1).origin}: is the program id right?`);
  return ctx.registry;
}
const token = (read, constituent) => read.boards.get(constituent.page)?.slots[constituent.slot] ?? null;
const byMint = (rows) => [...rows].map((row) => `${row.mint}:${row.wSellBps}:${row.wCapBps}`).sort().join(" ");

// ---------------------------------------------------------------------------
// A. A persistent index exists and keeps updating from live prices
// ---------------------------------------------------------------------------
async function chainPart() {
  await step(1, "The registry is the program's, in rollup mode, and the rollup is the registry's validator", async (t) => {
    const genesis = await l1.getGenesisHash().send();
    out.cluster = { genesisHash: genesis, devnet: genesis === DEVNET_GENESIS };
    if (!t.check(genesis === DEVNET_GENESIS, `--l1 is Solana devnet (genesis hash ${genesis})`)) return;
    const account = await accountBytes(l1, registryKey);
    x.devnet(registryKey);
    if (!t.check(Boolean(account), `the registry ${registryKey} exists on Solana`)) return;
    if (!t.check(account.owner === program, `the registry is owned by the program (owner ${account.owner})`)) return;
    const registry = (ctx.registry = dm.decodeRegistry(account.data));
    out.registry = { address: registryKey, ...registry, admin: x.devnet(registry.admin), reporters: registry.reporters.map((key) => x.devnet(key)) };
    if (!t.check(registry.rollup, "the registry names a validator: rollup mode")) return;
    const { identity } = await er.getIdentity().send();
    t.check(identity === registry.validator, `the rollup at --er is that validator (getIdentity ${identity}, registry ${registry.validator})`);
    try {
      const read = await chain.rollup([]);
      out.balances.payerInRollup = { address: x.rollup(read.payer.key), before: read.payer.lamports };
      t.note(`the payer ${read.payer.key} holds ${read.payer.lamports} lamports in the rollup`);
    } catch (error) {
      t.fail(firstLine(error));
    }
  });

  await step(2, "Each pinned index is active on Solana with weights, and the service reports the same accounts and weights", async (t) => {
    const registry = await need();
    const specs = await chain.specs(pinned);
    for (const id of pinned) {
      const { key, spec } = specs.get(id);
      const e = evidence(id);
      e.spec = x.devnet(key);
      if (!spec) {
        t.fail(`index ${id}: no IndexSpec at ${key} on Solana (the registry's indexCount is ${registry.indexCount}: ${id > registry.indexCount ? "this id was never created; seed the persistent indices first, scripts/seed-indices.mjs" : "the spec was closed"})`);
        continue;
      }
      ctx.specs.set(id, { key, ...spec });
      Object.assign(e, { name: spec.name, status: spec.statusName, epoch: spec.epoch, n: spec.n, creator: x.devnet(spec.creator), payer: x.devnet(spec.payer), rule: spec.rule });
      t.check(spec.statusName === "active", `index ${id} "${spec.name}" is active (status ${spec.statusName})`);
      t.check(spec.epoch >= 1, `index ${id} has weights (epoch ${spec.epoch})`);
      t.check(spec.n >= 5, `index ${id} holds at least 5 constituents (${spec.n})`);
      let rule = null;
      try {
        rule = JSON.parse(spec.rule);
      } catch {
        // Reported by the check below.
      }
      e.categories = Array.isArray(rule?.universe?.categories) ? rule.universe.categories : [];
      t.check(rule !== null && e.categories.length > 0, `index ${id}: the rule parses and names a category (${e.categories.join(", ") || "none"})`);
    }

    // The service: what it says it serves, and whether its view of each index is the chain's.
    const status = await getJson(`${api}/status`);
    if (!status.ok) {
      t.fail(`GET ${api}/status ${status.error}: the service is not answering at --api, so its categories and index views were not compared`);
      return;
    }
    const listed = (name) => (Array.isArray(status.body[name]) ? status.body[name].map((entry) => Number(entry?.id ?? entry)) : null);
    for (const name of ["pinned", "served"]) {
      const ids = listed(name);
      if (!t.check(ids !== null, `/status lists the ${name} ids`)) continue;
      for (const id of pinned) t.check(ids.includes(id), `/status lists index ${id} as ${name} (${name}: ${ids.join(", ") || "none"})`);
    }
    out.service = { slotMs: status.body.slotMs ?? null, reporter: status.body.reporter ? x.devnet(status.body.reporter) : null, reporterLamports: status.body.reporterLamports ?? null, budget: status.body.budget ?? null };

    const categories = await getJson(`${api}/v1/categories`);
    if (categories.status === 404) t.note(`GET ${api}/v1/categories answered 404: the route is not deployed yet, so the rules' categories were not checked against CoinGecko's list`);
    else if (!categories.ok) t.fail(`GET ${api}/v1/categories ${categories.error}`);
    else {
      const list = Array.isArray(categories.body) ? categories.body : categories.body.categories;
      const known = new Set((Array.isArray(list) ? list : []).map((entry) => entry?.id ?? entry));
      if (t.check(known.size > 0, `/v1/categories lists ${known.size} CoinGecko categories`)) for (const id of pinned) for (const category of evidence(id).categories ?? []) t.check(known.has(category), `index ${id}: "${category}" is a CoinGecko category`);
    }

    let live = null;
    try {
      live = await chain.rollup(pinned);
    } catch (error) {
      t.fail(firstLine(error));
    }
    for (const id of pinned) {
      const spec = ctx.specs.get(id);
      if (!spec || !live) continue;
      const answer = await getJson(`${api}/v1/index/${id}`);
      const view = answer.body?.index;
      if (!answer.ok || !view) {
        t.fail(`GET ${api}/v1/index/${id} ${answer.error ?? "has no index in its answer"}`);
        continue;
      }
      const derived = live.index.get(id);
      const accounts = view.accounts ?? {};
      t.check(accounts.spec === spec.key, `index ${id}: the service's spec address is the derived one (${accounts.spec})`);
      t.check((accounts.levelPage ?? null) === derived.levelPage, `index ${id}: the service's level page is the derived one (${accounts.levelPage ?? "none"}, derived ${derived.levelPage ?? "none"})`);
      t.check((accounts.state ?? null) === derived.stateKey, `index ${id}: the service's state address is the derived one (${accounts.state ?? "none"}, derived ${derived.stateKey ?? "none"})`);
      t.check(Array.isArray(view.weights) && byMint(view.weights) === byMint(spec.constituents), `index ${id}: the service's weights are the ${spec.constituents.length} constituents of the IndexSpec`);
      evidence(id).service = { served: view.served ?? null, pinned: view.pinned ?? null, status: view.status ?? null };
    }
  });

  await step(3, "Every constituent is a mint that exists on Solana mainnet", async (t) => {
    const mints = [...new Set(pinned.flatMap((id) => ctx.specs.get(id).constituents.map((c) => c.mint)))];
    const { accounts } = await retry(`reading ${mints.length} mints from ${new URL(o.mainnet).origin}`, () => chain.multi(mainnet, mints));
    const kind = new Map(mints.map((mint, i) => [mint, { kind: mintKind(accounts[i]), owner: accounts[i]?.owner ?? null }]));
    for (const id of pinned) {
      const rows = ctx.specs.get(id).constituents.map((c) => ({ mint: x.mainnet(c.mint), ...kind.get(c.mint) }));
      evidence(id).mints = rows.map(({ mint, kind }) => ({ mint, program: kind }));
      for (const row of rows.filter((row) => !row.kind)) t.fail(`index ${id}: ${row.mint} is not a mint on mainnet (${row.owner ? `an account owned by ${row.owner}` : "no account"})`);
      t.check(rows.every((row) => row.kind), `index ${id}: all ${rows.length} constituents are Token or Token-2022 mints on mainnet`);
    }
  });

  await step(4, "Each level slot is fresh and live, and its page exists only in the rollup", async (t) => {
    const read = await chain.rollup(pinned);
    t.note(`rollup clock ${read.now} at slot ${read.slot}; this machine's clock is ${Math.round(Date.now() / 1000 - read.now)} s ahead of it`);
    for (const id of pinned) {
      const { levelPage, level } = read.index.get(id);
      if (!t.check(Boolean(levelPage), `index ${id}: its level page exists in the rollup`)) continue;
      const e = evidence(id);
      e.levelPage = x.rollup(levelPage);
      Object.assign(e, { level: level.level, levelText: levelText(level.level), capLevel: level.capLevel, live: level.live, confBps: level.confBps });
      t.check(level.indexId === id, `index ${id}: the level slot names it (indexId ${level.indexId})`);
      if (!t.check(level.seq > 0n, `index ${id}: the level was published (seq ${level.seq}, level ${levelText(level.level)}${level.stateNonce ? "" : "; the index has no state in the rollup yet"})`)) continue;
      t.check(read.now - Number(level.updatedAt) <= 60, `index ${id}: updated ${read.now - Number(level.updatedAt)} s ago (at most 60)`);
      t.check(read.now - Number(level.publishTime) <= 180, `index ${id}: its oldest price is ${read.now - Number(level.publishTime)} s old (at most 180)`);
      t.check(!(level.flags & dm.FLAG_HALTED), `index ${id}: not halted (${level.live} of ${level.n} prices fresh, flags ${level.flags})`);
      t.check((await accountBytes(l1, levelPage)) === null, `index ${id}: the level page ${levelPage} does not exist on Solana`);
    }
  });

  await step(5, `Two samples ${sampleS} s apart: every level advanced and prices were posted`, async (t) => {
    const before = await chain.rollup(pinned, { states: true });
    t.note(`first sample at rollup slot ${before.slot}; waiting ${sampleS} s`);
    await sleep(sampleS * 1_000);
    const after = await chain.rollup(pinned, { states: true });
    for (const id of pinned) {
      const [a, b] = [before.index.get(id), after.index.get(id)];
      if (!t.check(Boolean(a.level && b.level && a.state && b.state), `index ${id}: its level slot and state were read in both samples`)) continue;
      evidence(id).state = x.rollup(b.stateKey);
      evidence(id).seq = { before: a.level.seq, after: b.level.seq, seconds: after.now - before.now };
      t.check(b.level.seq > a.level.seq, `index ${id}: seq ${a.level.seq} -> ${b.level.seq}, level ${levelText(a.level.level)} -> ${levelText(b.level.level)}`);
      const pairs = b.state.constituents.map((c) => [token(before, c), token(after, c)]).filter(([p, q]) => p && q && p.mint === q.mint);
      const posted = pairs.filter(([p, q]) => q.seq > p.seq || q.publishTime > p.publishTime).length;
      const changed = pairs.filter(([p, q]) => q.price !== p.price).length;
      evidence(id).prices = { constituents: b.state.constituents.length, posted, changed };
      t.check(posted > 0, `index ${id}: ${posted} of ${b.state.constituents.length} board prices were posted again (${changed} changed value)`);
    }
  });

  await step(6, "The level recomputed from the state and the token board equals the level slot", async (t) => {
    for (const id of pinned) {
      let last = "not read";
      let matched = null;
      for (let attempt = 1; attempt <= 5 && !matched; attempt++) {
        if (attempt > 1) await sleep(8_000);
        try {
          const read = await chain.rollup([id], { states: true });
          const { level, state } = read.index.get(id);
          if (!level || !state) {
            last = "the level slot or the state is missing";
            continue;
          }
          const mine = recompute(state, read.boards);
          const off = mine.level > level.level ? mine.level - level.level : level.level - mine.level;
          last = `recomputed ${mine.level}, slot ${level.level} at seq ${level.seq} (rollup slot ${read.slot})`;
          if (off <= 1n) matched = { attempt, slot: read.slot, seq: level.seq, level: level.level, recomputed: mine.level, capLevel: level.capLevel, recomputedCap: mine.capLevel, baseLevel: state.baseLevel, constituents: state.n };
        } catch (error) {
          last = firstLine(error);
        }
      }
      evidence(id).recomputed = matched ?? { failed: last };
      // A price posted after the last UpdateLevel makes one read disagree; five reads 8 s apart do not all fall in that gap.
      if (t.check(Boolean(matched), `index ${id}: ${matched ? `recomputed ${matched.recomputed} atoms, slot ${matched.level} (seq ${matched.seq}, read ${matched.attempt} of 5)` : `no read out of 5 agreed to within 1 atom; last: ${last}`}`)) {
        const capOff = matched.recomputedCap > matched.capLevel ? matched.recomputedCap - matched.capLevel : matched.capLevel - matched.recomputedCap;
        t.note(`index ${id}: cap-weighted twin recomputed ${matched.recomputedCap}, slot ${matched.capLevel} (${capOff} atoms apart)`);
      }
    }
  });

  await step(7, "Three board prices per index are within 3% of GeckoTerminal's token price", async (t) => {
    const read = await chain.rollup(pinned, { states: true });
    // The heaviest constituents first; a few spares in case GeckoTerminal has no price for one.
    const candidates = new Map(pinned.map((id) => [id, [...(read.index.get(id).state?.constituents ?? [])].sort((a, b) => b.dwSell - a.dwSell).slice(0, 8)]));
    const wanted = [...new Set([...candidates.values()].flat().map((c) => c.mint))];
    const quotes = new Map();
    for (let at = 0; at < wanted.length; at += 30) {
      const url = `${GECKOTERMINAL}${wanted.slice(at, at + 30).join(",")}`;
      let answer = await getJson(url);
      for (let again = 0; again < 3 && answer.status === 429; again++) {
        await sleep(10_000);
        answer = await getJson(url);
      }
      if (!answer.ok) {
        t.fail(`GeckoTerminal ${answer.error}: the prices were not compared`);
        return;
      }
      for (const row of answer.body.data ?? []) if (Number(row.attributes?.price_usd) > 0) quotes.set(row.attributes.address, Number(row.attributes.price_usd));
    }
    for (const id of pinned) {
      const rows = [];
      for (const constituent of candidates.get(id)) {
        const slot = token(read, constituent);
        const quote = quotes.get(constituent.mint);
        if (!slot || !slot.price || !quote) continue;
        const board = Number(slot.price) / Number(dm.PRICE_SCALE);
        rows.push({ mint: x.mainnet(constituent.mint), board, geckoTerminal: quote, differencePct: Math.round(Math.abs(board / quote - 1) * 1e4) / 100, boardAgeS: read.now - Number(slot.publishTime) });
        if (rows.length === 3) break;
      }
      evidence(id).priceChecks = rows;
      if (!t.check(rows.length === 3, `index ${id}: three constituents have both a board price and a GeckoTerminal price (${rows.length})`)) continue;
      for (const row of rows) t.check(row.differencePct <= 3, `index ${id}: ${row.mint} board $${row.board.toPrecision(6)} (${row.boardAgeS} s old), GeckoTerminal $${row.geckoTerminal.toPrecision(6)}: ${row.differencePct}% apart`);
    }
  });

  await step(8, "Who sent the last 20 transactions on each level page (reported, not asserted)", async (t) => {
    const registry = await need();
    const read = await chain.rollup(pinned);
    const idOf = new Map(pinned.map((id) => [ctx.specs.get(id)?.key, id]));
    for (const page of new Set(pinned.map((id) => read.index.get(id).levelPage).filter(Boolean))) {
      const signatures = await er.getSignaturesForAddress(page, { limit: 20 }).send();
      const tally = { transactions: signatures.length, crank: 0, reporter: 0, other: 0, failed: 0, unreadable: 0, calls: {}, updateLevel: Object.fromEntries(pinned.map((id) => [id, { crank: 0, reporter: 0, other: 0 }])) };
      for (let at = 0; at < signatures.length; at += 5) {
        const batch = await Promise.all(signatures.slice(at, at + 5).map(async ({ signature }) => describeTx(await fetchTx(er, signature).catch(() => null), program, registry.reporters)));
        for (const tx of batch) {
          if (!tx) {
            tally.unreadable += 1;
            continue;
          }
          tally[tx.by] += 1;
          if (tx.failed) tally.failed += 1;
          for (const call of tx.calls) {
            tally.calls[call.name] = (tally.calls[call.name] ?? 0) + 1;
            if (call.name === "updateLevel" && !tx.failed && idOf.has(call.first)) tally.updateLevel[idOf.get(call.first)][tx.by] += 1;
          }
        }
      }
      out.levelPages[x.rollup(page)] = { ...tally, newest: signatures[0] ? x.txRollup(signatures[0].signature) : null };
      t.note(`level page ${page}: last ${tally.transactions} transactions: ${tally.crank} by a Hydra crank, ${tally.reporter} by a reporter, ${tally.other} by others; ${tally.failed} failed, ${tally.unreadable} unreadable; calls ${JSON.stringify(tally.calls)}`);
      for (const id of pinned) {
        if (read.index.get(id).levelPage !== page) continue;
        evidence(id).updateLevelSenders = tally.updateLevel[id];
        t.note(`index ${id}: UpdateLevel landed ${tally.updateLevel[id].crank} times by crank, ${tally.updateLevel[id].reporter} by a reporter`);
      }
    }
  });
}

// ---------------------------------------------------------------------------
// B and C. A visitor publishes with a wallet holding 0 SOL; the site shows the chain
// ---------------------------------------------------------------------------
/** Runs in the page before its scripts: registers the wallet with every Wallet Standard app, now or when one is ready. */
function injectWallet({ name, address, publicKey }) {
  const account = Object.freeze({ address, publicKey: Uint8Array.from(publicKey), chains: ["solana:devnet"], features: ["solana:signTransaction"] });
  const listeners = new Set();
  let accounts = [];
  const change = (next) => {
    accounts = next;
    for (const listener of listeners) listener({ accounts });
  };
  const wallet = {
    version: "1.0.0",
    name,
    icon: "data:image/svg+xml;base64,PHN2ZyB4bWxucz0iaHR0cDovL3d3dy53My5vcmcvMjAwMC9zdmciIHZpZXdCb3g9IjAgMCA4IDgiPjxjaXJjbGUgY3g9IjQiIGN5PSI0IiByPSI0Ii8+PC9zdmc+",
    chains: ["solana:devnet"],
    get accounts() {
      return accounts;
    },
    features: {
      // A silent connect only returns an account the visitor already connected.
      "standard:connect": {
        version: "1.0.0",
        connect: async (input) => {
          if (!input?.silent && !accounts.length) change([account]);
          return { accounts };
        },
      },
      "standard:disconnect": { version: "1.0.0", disconnect: async () => change([]) },
      "standard:events": {
        version: "1.0.0",
        on: (event, listener) => {
          if (event !== "change") return () => {};
          listeners.add(listener);
          return () => listeners.delete(listener);
        },
      },
      "solana:signTransaction": {
        version: "1.0.0",
        supportedTransactionVersions: ["legacy", 0],
        signTransaction: async (...inputs) => {
          const signed = [];
          for (const { transaction } of inputs) signed.push({ signedTransaction: Uint8Array.from(await window.journeySign(Array.from(transaction))) });
          return signed;
        },
      },
    },
  };
  const register = (app) => app.register(wallet);
  try {
    window.dispatchEvent(new CustomEvent("wallet-standard:register-wallet", { detail: register }));
  } catch {
    // An app that loads later asks through app-ready.
  }
  window.addEventListener("wallet-standard:app-ready", (event) => register(event.detail));
}

async function browserPart() {
  const { chromium } = await import("playwright");
  const key = await generateKeyPairSigner();
  const wallet = keyPairSigner(key);
  const journey = (out.journey = { wallet: x.devnet(key.address), lamports: null, name: `journey-${Math.floor(Date.now() / 1000)}`, sector: SECTOR });
  const balance = async (who) => (await l1.getBalance(who, { commitment: "confirmed" }).send()).value;
  const allowed = new Set([site, ...CLUSTER_ORIGINS].map((url) => new URL(url).host));
  /** Everything the pages asked the network for: hosts outside `allowed`, and Privy bundles. */
  const net = { foreign: new Set(), privy: new Set(), pending: new Set(), requests: 0 };
  /** Every transaction the page asked the wallet to sign, decoded. */
  const signs = [];
  /** Every answer of POST /api/relay, with the body that was sent. */
  const relays = [];
  /** The visible text of each page, as last seen. */
  const texts = {};

  const browser = await chromium.launch({ channel: process.env.CHROME_CHANNEL || "chrome", headless: true });
  let page = null;
  const browserStep = async (number, title, body) => {
    const ok = await step(number, title, body);
    if (!ok && page && o.out && results.at(-1)?.status === "FAIL") {
      const shot = `${resolve(o.out)}.step-${number}.png`;
      await page.screenshot({ path: shot, fullPage: true }).then(() => console.log(`  screenshot ${shot}`), () => {});
    }
    return ok;
  };
  try {
    const context = await browser.newContext({ viewport: { width: 1336, height: 960 } });
    const watch = (url) => {
      let parsed;
      try {
        parsed = new URL(url);
      } catch {
        return;
      }
      if (!/^(https?|wss?):$/.test(parsed.protocol)) return;
      net.requests += 1;
      if (!allowed.has(parsed.host)) net.foreign.add(parsed.origin);
      if (UI.privyUrl.test(url)) net.privy.add(url);
    };
    const track = (promise) => {
      net.pending.add(promise);
      promise.finally(() => net.pending.delete(promise));
    };
    context.on("request", (request) => watch(request.url()));
    context.on("response", (response) => {
      const request = response.request();
      const url = new URL(response.url());
      if (request.resourceType() === "script" && url.host === new URL(site).host) {
        track(response.text().then((code) => UI.privyCode.test(code) && net.privy.add(response.url()), () => {}));
      }
      if (request.method() === "POST" && url.pathname === "/api/relay") {
        track(response.json().catch(() => null).then((body) => relays.push({ at: Date.now(), status: response.status(), body, sent: request.postData() })));
      }
    });
    const settle = async () => {
      await page.waitForLoadState("networkidle", { timeout: 15_000 }).catch(() => {});
      await Promise.allSettled([...net.pending]);
    };
    await context.exposeFunction("journeySign", async (bytes) => {
      const wire = Uint8Array.from(bytes);
      const request = await decodeRelayRequest(wire).catch(() => null);
      signs.push({ at: Date.now(), request });
      return Array.from(await wallet.signTransaction(wire));
    });
    await context.addInitScript(injectWallet, { name: WALLET_NAME, address: key.address, publicKey: Array.from(getAddressEncoder().encode(key.address)) });
    page = await context.newPage();
    page.setDefaultTimeout(20_000);
    page.on("websocket", (socket) => watch(socket.url()));
    const open = async (path) => {
      await page.goto(`${site}${path}`, { waitUntil: "load", timeout: 60_000 });
      await settle();
    };
    const see = async (path) => (texts[path] = await page.locator("body").innerText());

    let relayInfo = null;
    let preview = null;
    let rule = null;
    let published = null;
    let countBefore = null;

    await browserStep(9, "/create talks only to the site and the two clusters, loads no Privy code, and its header matches the relay", async (t) => {
      await need();
      const info = await getJson(`${site}/api/relay`);
      relayInfo = info.ok && typeof info.body?.relayer === "string" && info.body.relayer ? info.body : null;
      if (!relayInfo) t.note(`GET ${site}/api/relay ${info.error ?? "names no relayer"}: no relayer is configured on this site`);
      await open("/create");
      t.check(net.foreign.size === 0, `no request left for another origin (${net.requests} requests${net.foreign.size ? `; foreign: ${[...net.foreign].join(", ")}` : ""})`);
      t.check(net.privy.size === 0, `no Privy code was loaded${net.privy.size ? ` (${[...net.privy].join(", ")})` : ""}`);
      const label = (await UI.headerAction(page).first().innerText()).replace(/\s+/g, " ").trim();
      t.check(UI.headerPublishes.test(label) === Boolean(relayInfo), `the header button reads "${label}" and the site ${relayInfo ? `has the relayer ${relayInfo.relayer}` : "has no relayer"}`);
      await see("/create");
    });

    await browserStep(10, `Preview a "${SECTOR}" rule: the service measures it and answers with the same rule`, async (t) => {
      await UI.name(page).first().fill(journey.name);
      // The sector: a checkbox per category, or a search field with options.
      const boxes = UI.sectorChecks(page);
      if (await UI.sectorCheck(page, SECTOR).count()) {
        await UI.sectorCheck(page, SECTOR).first().check();
        for (const box of await boxes.all()) if ((await box.isChecked()) && !(await box.evaluate((input, id) => (input.closest("label")?.innerText ?? input.getAttribute("aria-label") ?? "").trim() === id, SECTOR))) await box.uncheck();
        journey.sectorChosenBy = "checkbox";
      } else {
        const search = UI.sectorSearch(page).first();
        await search.fill(SECTOR);
        const option = UI.sectorOption(page, SECTOR).first();
        if (await option.waitFor({ timeout: 10_000 }).then(() => true, () => false)) await option.click();
        else await search.press("Enter");
        // The form opens with a sector already chosen. A visitor who wants
        // only this one removes the others, each by its own Remove button.
        const rows = UI.chosenSectors(page);
        for (let guard = 0; guard < 20; guard++) {
          const ids = await rows.evaluateAll((items) => items.map((item) => (item.querySelector("code")?.textContent ?? item.querySelector("span")?.textContent ?? "").trim()));
          const other = ids.findIndex((id) => id !== SECTOR);
          if (other < 0) break;
          await rows.nth(other).getByRole("button", { name: /^remove/i }).click();
        }
        journey.sectorChosenBy = "search";
      }
      const before = await getJson(`${api}/status`);
      const answered = page.waitForResponse((response) => response.request().method() === "POST" && new URL(response.url()).pathname === "/api/preview", { timeout: 240_000 });
      const asked = Date.now();
      const [response] = await Promise.all([answered.catch(() => null), UI.preview(page).first().click()]);
      if (!t.check(Boolean(response), "POST /api/preview answered within 240 s")) return;
      const body = await response.json().catch(() => null);
      let sent = null;
      try {
        sent = JSON.parse(response.request().postData() ?? "").rule;
      } catch {
        // Reported below.
      }
      if (!t.check(response.status() === 200 && Boolean(body?.snapshot), `POST /api/preview answered ${response.status()} in ${Math.round((Date.now() - asked) / 1000)} s${body?.error ? `: ${body.error}` : ""}`)) return;
      let parsed = null;
      try {
        parsed = JSON.parse(sent);
      } catch {
        // Reported below.
      }
      const categories = parsed?.universe?.categories ?? [];
      if (!t.check(categories.length === 1 && categories[0] === SECTOR, `the form's rule names only "${SECTOR}" (categories: ${categories.join(", ") || "none"}; chosen by ${journey.sectorChosenBy})`)) return;
      t.check(canonical(parsed) === sent, "the form's rule is canonical");
      t.check(body.canonicalRule === sent, "the preview's canonicalRule is the form's rule, byte for byte");
      const selection = body.snapshot.selection ?? {};
      t.check(selection.active === true, `the selection is active (${selection.constituents?.length ?? 0} constituents)`);
      const methods = {};
      for (const row of body.snapshot.tokens ?? []) for (const pool of row.pools ?? []) methods[String(pool.method).split(":")[0]] = (methods[String(pool.method).split(":")[0]] ?? 0) + 1;
      const walked = (methods.walked ?? 0) + (methods.measured ?? 0);
      if (walked > 0) t.check(true, `${walked} pools were walked on chain or measured from trades (${JSON.stringify(methods)})`);
      else if (t.check((methods.composition ?? 0) > 0, `the preview has pool rows (${JSON.stringify(methods)})`)) t.note("this sector has only constant-product pools: none was walked or measured");
      const after = await getJson(`${api}/status`);
      const used = (answer) => (answer.ok && Number.isFinite(answer.body?.budget?.usedTotal) ? answer.body.budget.usedTotal : null);
      rule = sent;
      preview = body;
      journey.rule = rule;
      journey.preview = { asOf: body.snapshot.asOf, seconds: Math.round((Date.now() - asked) / 1000), constituents: selection.constituents?.length ?? 0, poolMethods: methods, coingeckoCalls: used(before) !== null && used(after) !== null ? used(after) - used(before) : null, coingeckoCallsNote: "the service's total CoinGecko calls after the preview minus before: its own polling in those seconds is included" };
    });

    await browserStep(11, `Connect "${WALLET_NAME}" holding 0 SOL and publish through the relay`, async (t) => {
      if (!t.check(Boolean(relayInfo), "the site has a relayer to sponsor the publish")) return;
      journey.relayer = x.devnet(relayInfo.relayer);
      const specRent = Number(await l1.getMinimumBalanceForRentExemption(BigInt(dm.LAYOUT.IndexSpec.size)).send());
      t.check(relayInfo.perPublishLamports === specRent + PUBLISH_FEE_LAMPORTS, `GET /api/relay says a publish costs ${relayInfo.perPublishLamports} lamports (the cluster's rent for ${dm.LAYOUT.IndexSpec.size} bytes, ${specRent}, plus two signatures)`);
      if (!t.check(!(relayInfo.remainingToday <= 0), `the relay has sponsored publishes left today (${relayInfo.remainingToday ?? "not stated"})`)) return;
      out.balances.relayer = { address: relayInfo.relayer, before: await balance(relayInfo.relayer) };
      countBefore = (await chain.registry()).indexCount;

      const pick = UI.wallet(page, WALLET_NAME).first();
      const connect = UI.connect(page).first();
      await pick.or(connect).first().waitFor({ timeout: 30_000 });
      if (!(await pick.isVisible())) {
        await connect.click();
        await pick.waitFor({ timeout: 10_000 });
      }
      await pick.click();
      const publish = UI.publish(page).first();
      await publish.waitFor({ timeout: 30_000 });
      if (!t.check((await until(() => publish.isEnabled(), Boolean, 30_000, 500)) !== null, "the Publish button is enabled once the wallet is connected")) return;
      journey.lamports = await balance(key.address);
      if (!t.check(journey.lamports === 0n, `the wallet ${key.address} holds ${journey.lamports} lamports on devnet`)) return;

      await publish.click();
      // One answer with a signature, or the answers that end the attempt: an id race is 409 "rebuild", retried once.
      const rebuilds = () => relays.filter((answer) => answer.status === 409 && answer.body?.error === "rebuild").length;
      const landed = () => relays.find((answer) => (answer.status === 200 || answer.status === 202) && answer.body?.signature);
      const refused = () => relays.find((answer) => answer.status >= 400 && !(answer.status === 409 && answer.body?.error === "rebuild"));
      await until(() => landed() || refused() || rebuilds() >= 2, Boolean, 120_000, 500);
      await Promise.allSettled([...net.pending]);
      journey.relayAnswers = relays.map((answer) => ({ status: answer.status, error: answer.body?.error ?? null }));
      const answer = landed();
      if (!answer) {
        const shown = (await UI.alerts(page).allInnerTexts().catch(() => [])).filter(Boolean).join(" | ");
        t.fail(refused() ? `the relay refused: ${refused().status} ${JSON.stringify(refused().body)}` : rebuilds() >= 2 ? "the relay asked for a rebuild twice" : `no answer from POST /api/relay within 120 s (${relays.length} answers${shown ? `; the page says: ${shown}` : ""})`);
        return;
      }
      t.check(rebuilds() <= 1, `the client rebuilt for a moved index id ${rebuilds()} time${rebuilds() === 1 ? "" : "s"} (at most once)`);
      t.check(typeof answer.body.spec === "string", `the relay answered ${answer.status} with a signature and the spec ${answer.body.spec}`);
      published = { at: answer.at, signature: answer.body.signature, spec: answer.body.spec, sent: answer.sent };
      Object.assign(journey, { signature: x.txDevnet(published.signature), spec: x.devnet(published.spec), publishedAt: new Date(published.at).toISOString() });

      // What the wallet was asked to sign: CreateIndex for this rule, paid by the relayer, and nothing else of the program's.
      t.check(signs.length === relays.length && signs.length >= 1, `the wallet was asked to sign ${signs.length} transaction${signs.length === 1 ? "" : "s"}, one per relay request`);
      for (const [i, { request }] of signs.entries()) {
        const ours = request?.instructions.filter((ix) => ix.programAddress === program) ?? [];
        const create = ours.length === 1 ? decodeCreateIndex(Uint8Array.from(ours[0].data)) : null;
        if (!t.check(Boolean(create), `signing request ${i + 1} holds exactly one instruction of the program, a CreateIndex`)) continue;
        const [payer, creator] = ours[0].accounts.map((account) => account.address);
        t.check(request.feePayer === relayInfo.relayer && payer === relayInfo.relayer, `signing request ${i + 1}: the relayer pays the fee and the rent (fee payer ${request.feePayer}, payer ${payer})`);
        t.check(creator === key.address, `signing request ${i + 1}: the wallet is the creator`);
        t.check(create.rule === rule && create.name === journey.name, `signing request ${i + 1}: the previewed rule under the name "${create.name}"`);
      }
      await see("/create");
    });

    await browserStep(12, "On Solana: confirmed, paid by the relayer, created by the wallet, a draft that becomes active", async (t) => {
      const confirmed = await until(async () => (await l1.getSignatureStatuses([published.signature], { searchTransactionHistory: true }).send()).value[0], (status) => status?.err || status?.confirmationStatus === "confirmed" || status?.confirmationStatus === "finalized", 60_000, 1_000);
      if (!t.check(Boolean(confirmed) && !confirmed.err, `the transaction ${published.signature} is ${confirmed ? (confirmed.err ? `failed: ${JSON.stringify(plain(confirmed.err))}` : confirmed.confirmationStatus) : "not confirmed within 60 s"}`)) return;
      const tx = await fetchTx(l1, published.signature);
      const feePayer = tx?.transaction?.message?.accountKeys?.[0] ?? null;
      t.check(feePayer === relayInfo.relayer, `its fee payer is the relayer (${feePayer})`);
      journey.fee = tx?.meta?.fee ?? null;

      const readSpec = async () => {
        const account = await accountBytes(l1, published.spec);
        return account?.owner === program ? dm.decodeSpec(account.data) : null;
      };
      const first = await until(readSpec, Boolean, 30_000, 1_000);
      if (!t.check(Boolean(first), `the IndexSpec ${published.spec} exists`)) return;
      journey.id = first.id;
      t.check((await dm.specPda(program, first.id)) === published.spec, `it is the spec of index ${first.id}`);
      t.check(!pinned.includes(first.id), `index ${first.id} is not one of the pinned ids`);
      t.check(first.creator === key.address, `its creator is the wallet (${first.creator})`);
      t.check(first.payer === relayInfo.relayer, `its payer is the relayer (${first.payer})`);
      t.check(first.rule === rule && first.name === journey.name, `it holds the previewed rule under the name "${first.name}"`);
      journey.draftSeen = first.statusName === "draft";
      t.note(first.statusName === "draft" ? "first read: draft" : `first read: already ${first.statusName}`);
      const active = await until(readSpec, (spec) => spec && spec.statusName !== "draft", Math.max(5_000, published.at + 300_000 - Date.now()), 3_000);
      if (!t.check(active?.statusName === "active", `the index is active within 300 s of publishing (${active ? `${active.statusName} after ${Math.round((Date.now() - published.at) / 1000)} s` : "still a draft"})`)) return;
      journey.secondsToActive = Math.round((Date.now() - published.at) / 1000);
      ctx.specs.set(active.id, { key: published.spec, ...active });
      t.check(active.n === preview.snapshot.selection.constituents.length, `it holds as many constituents as the preview chose (${active.n} of ${preview.snapshot.selection.constituents.length})`);
      t.note(byMint(active.constituents) === byMint(preview.snapshot.selection.constituents) ? "its weights are the preview's, mint for mint" : "its weights differ from the preview's: the service measured the rule again");
    });

    await browserStep(13, "In the rollup: the new index gets a level that keeps moving; the wallet still holds 0 SOL", async (t) => {
      const id = journey.id;
      const slot = async () => (await chain.rollup([id])).index.get(id);
      const first = await until(slot, (entry) => entry.level && entry.level.indexId === id && entry.level.seq > 0n, Math.max(5_000, published.at + 300_000 - Date.now()), 3_000);
      if (!t.check(Boolean(first), `the level slot of index ${id} is published within 300 s of publishing${first ? ` (seq ${first.level.seq}, level ${levelText(first.level.level)}, after ${Math.round((Date.now() - published.at) / 1000)} s)` : ""}`)) return;
      journey.secondsToFirstLevel = Math.round((Date.now() - published.at) / 1000);
      Object.assign(journey, { levelPage: x.rollup(first.levelPage), state: x.rollup(first.stateKey), firstLevel: first.level.level, firstSeq: first.level.seq });
      const next = await until(slot, (entry) => entry.level && entry.level.seq > first.level.seq, 60_000, 2_000);
      t.check(Boolean(next), `seq rises again within 60 s (${first.level.seq} -> ${next?.level.seq ?? "no change"})`);
      const lamports = await balance(key.address);
      t.check(lamports === 0n, `the wallet still holds ${lamports} lamports`);
    });

    await browserStep(14, "The same signed request, sent again, gives the same signature and no second index", async (t) => {
      const again = await page.evaluate(async (body) => {
        const response = await fetch("/api/relay", { method: "POST", headers: { "content-type": "application/json" }, body });
        return { status: response.status, body: await response.json().catch(() => null) };
      }, published.sent);
      t.check((again.status === 200 || again.status === 202) && again.body?.signature === published.signature, `the replay answered ${again.status} with ${again.body?.signature === published.signature ? "the same signature" : JSON.stringify(again.body)}`);
      const count = (await chain.registry()).indexCount;
      const later = Array.from({ length: Math.max(0, count - countBefore) }, (_, i) => countBefore + 1 + i).filter((id) => id !== journey.id);
      const mine = [...(await chain.specs(later))].filter(([, entry]) => entry.spec?.creator === key.address).map(([id]) => id);
      t.check(mine.length === 0, `the wallet created no other index (indexCount ${countBefore} -> ${count}${mine.length ? `; also ${mine.join(", ")}` : ""})`);
      t.note("a third publish from this wallet is not attempted: the relay sponsors two per wallet");
    });

    /** Opens an index page and returns what it shows next to what the chain holds. */
    async function indexPage(t, id) {
      const path = `/i/${id}`;
      await open(path);
      const main = page.getByRole("main");
      const shown = await until(async () => UI.levelText.exec(await main.innerText())?.[1] ?? null, Boolean, 45_000, 1_000);
      if (!t.check(Boolean(shown), `${path} shows a level`)) return null;
      // The page reads the rollup every 2 s: its number must be the slot's just before or just after it was read.
      let seen = null;
      let chainLevels = [];
      for (let attempt = 0; attempt < 8 && !seen; attempt++) {
        if (attempt) await sleep(2_500);
        const before = (await chain.rollup([id])).index.get(id);
        const text = await main.innerText();
        const after = (await chain.rollup([id])).index.get(id);
        const level = UI.levelText.exec(text)?.[1] ?? null;
        chainLevels = [before, after].map((entry) => (entry.level ? levelText(entry.level.level) : null));
        if (level && chainLevels.includes(level)) seen = { level, seq: UI.seqText.exec(text)?.[1] ?? null, chainSeq: (after.level ?? before.level).seq, entry: after.levelPage ? after : before };
      }
      if (!t.check(Boolean(seen), `${path}: the level shown is the level slot's (${seen ? seen.level : `shown ${UI.levelText.exec(await main.innerText())?.[1] ?? "none"}, slot ${chainLevels.join(" then ")}`})`)) return null;
      const seq = seen.seq === null ? null : BigInt(seen.seq.replaceAll(",", ""));
      t.check(seq !== null && seq > 0n && seq <= seen.chainSeq + 1n, `${path}: it shows seq ${seen.seq ?? "nowhere"} (slot ${seen.chainSeq})`);
      const links = (await page.getByRole("link").evaluateAll((all) => all.map((a) => a.href))).flatMap((href) => {
        try {
          const url = new URL(href);
          const account = /^\/address\/([^/]+)$/.exec(url.pathname)?.[1];
          return url.host === "explorer.solana.com" && account ? [{ account, cluster: url.searchParams.get("cluster"), customUrl: url.searchParams.get("customUrl") }] : [];
        } catch {
          return [];
        }
      });
      const spec = await dm.specPda(program, id);
      const sameRollup = (url) => {
        try {
          return new URL(url).host === new URL(o.er).host;
        } catch {
          return false;
        }
      };
      t.check(links.some((link) => link.account === spec && link.cluster === "devnet"), `${path}: links the IndexSpec ${spec} on the devnet explorer`);
      t.check(links.some((link) => link.account === seen.entry.levelPage && link.cluster === "custom" && sameRollup(link.customUrl)), `${path}: links the level page ${seen.entry.levelPage} on the explorer with the rollup as its cluster`);
      await see(path);
      return seen;
    }

    await browserStep(15, "Index pages show the level slot's level, its seq, and explorer links to the derived accounts", async (t) => {
      journey.pages = {};
      for (const id of [journey.id, pinned[0]]) {
        const seen = await indexPage(t, id);
        if (seen) journey.pages[id] = { url: `${site}/i/${id}`, level: seen.level, seq: seen.seq };
      }
    });

    await browserStep(16, "The constituents table shows the IndexSpec's weights", async (t) => {
      for (const id of [pinned[0], journey.id]) {
        if (!page.url().endsWith(`/i/${id}`)) await open(`/i/${id}`);
        const region = UI.constituents(page).first();
        if (!t.check(await region.waitFor({ timeout: 45_000 }).then(() => true, () => false), `/i/${id} has a constituents table`)) continue;
        const rows = await region.getByRole("row").evaluateAll((all) => all.map((row) => ({ cells: [...row.querySelectorAll("th,td")].map((cell) => cell.innerText.trim()), links: [...row.querySelectorAll("a")].map((a) => a.getAttribute("href") ?? "") })));
        const head = rows[0]?.cells ?? [];
        const [sell, cap] = [UI.sellColumn, UI.capColumn].map((name) => head.findIndex((cell) => name.test(cell)));
        if (!t.check(sell >= 0 && cap >= 0, `/i/${id}: the table has the two weight columns (${head.join(" | ")})`)) continue;
        const bps = (text) => (/([\d.]+)\s*%/.test(text ?? "") ? Math.round(Number(/([\d.]+)\s*%/.exec(text)[1]) * 100) : null);
        const shown = rows.slice(1).map((row) => ({ mint: row.links.map((href) => /\/(?:token|address)\/([1-9A-HJ-NP-Za-km-z]{32,44})/.exec(href)?.[1]).find(Boolean) ?? null, wSellBps: bps(row.cells[sell]), wCapBps: bps(row.cells[cap]) }));
        const spec = (await chain.specs([id])).get(id).spec;
        t.check(Boolean(spec) && byMint(shown) === byMint(spec.constituents), `/i/${id}: its ${shown.length} rows are the ${spec?.constituents.length ?? 0} constituents of the IndexSpec, basis point for basis point`);
      }
    });

    await browserStep(17, "Every page credits CoinGecko and none calls its data a sample, an estimate of reserves or a backtest close", async (t) => {
      await open("/");
      await UI.ranking(page).first().waitFor({ timeout: 45_000 }).catch(() => {});
      await see("/");
      for (const [path, text] of Object.entries(texts)) {
        t.check(text.includes(UI.attribution), `${path} says "${UI.attribution}"`);
        const hits = UI.forbidden.flatMap((pattern) => {
          const hit = pattern.exec(text);
          return hit ? [`"${text.slice(Math.max(0, hit.index - 30), hit.index + 40).replace(/\s+/g, " ").trim()}"`] : [];
        });
        t.check(hits.length === 0, `${path} uses none of the forbidden words${hits.length ? `: ${hits.join("; ")}` : ""}`);
      }
      await Promise.allSettled([...net.pending]);
      t.check(net.foreign.size === 0 && net.privy.size === 0, `in the whole visit no request left for another origin and no Privy code was loaded (${net.requests} requests${net.foreign.size ? `; foreign: ${[...net.foreign].join(", ")}` : ""})`);
    });

    await browserStep(18, "The home page lists every pinned index at its level slot's level", async (t) => {
      if (!page.url().replace(/\/+$/, "").endsWith(new URL(site).host)) await open("/");
      const table = UI.ranking(page).first();
      if (!t.check(await table.waitFor({ timeout: 45_000 }).then(() => true, () => false), "the home page has the ranking table")) return;
      const rows = await table.getByRole("row").evaluateAll((all) => all.map((row) => ({ cells: [...row.querySelectorAll("th,td")].map((cell) => cell.innerText.trim()), links: [...row.querySelectorAll("a")].map((a) => a.getAttribute("href") ?? "") })));
      const column = (rows[0]?.cells ?? []).findIndex((cell) => UI.levelColumn.test(cell));
      if (!t.check(column >= 0, `the table has the on-chain level column (${(rows[0]?.cells ?? []).join(" | ")})`)) return;
      const listed = new Map();
      for (const row of rows.slice(1)) {
        const id = row.links.map((href) => /\/i\/(?:[^/?#]*-)?(\d+)(?:[?#]|$)/.exec(href)?.[1]).find(Boolean);
        const level = /([\d,]+\.\d{2})\s*$/.exec(row.cells[column] ?? "")?.[1];
        if (id) listed.set(Number(id), level ? Number(level.replaceAll(",", "")) : null);
      }
      const read = await chain.rollup(pinned);
      for (const id of pinned) {
        const slot = read.index.get(id).level;
        const shown = listed.get(id);
        if (!t.check(listed.has(id) && shown !== null && Boolean(slot), `index ${id} is listed with a level (${shown ?? "none"})`)) continue;
        const off = Math.abs(shown / levelNumber(slot.level) - 1);
        t.check(off <= 0.005, `index ${id}: listed at ${shown}, level slot ${levelText(slot.level)} (${(off * 100).toFixed(3)}% apart, at most 0.5%)`);
      }
    });
  } finally {
    out.requests = { total: net.requests, foreignOrigins: [...net.foreign], privy: [...net.privy] };
    await browser.close().catch(() => {});
  }
}

// ---------------------------------------------------------------------------
// D. Cleanup: the journey's index is retired and closed, the rent goes back to the relayer
// ---------------------------------------------------------------------------
async function reclaimPart() {
  await step(19, "Reclaim: RetireIndex and CloseIndex for the journey's index return its rent to the relayer", async (t) => {
    const journey = out.journey;
    if (!t.check(Number.isInteger(journey?.id) && Boolean(journey.relayer), "this run published an index to reclaim")) return;
    const registry = await need();
    if (!t.check((await l1.getGenesisHash().send()) === DEVNET_GENESIS, "--l1 is Solana devnet: nothing is sent anywhere else")) return;
    const admin = await loadSigner(o.keypair);
    if (!t.check(admin.address === registry.admin, `--keypair is the registry's admin (${admin.address}, admin ${registry.admin})`)) return;
    const { key, lamports, spec } = (await chain.specs([journey.id])).get(journey.id);
    // Only the index this run made: created by the journey's wallet, paid by the relayer, never a pinned one.
    if (!t.check(Boolean(spec) && spec.creator === journey.wallet && spec.payer === journey.relayer && !pinned.includes(journey.id), `index ${journey.id} is the journey's: creator ${spec?.creator}, payer ${spec?.payer}`)) return;
    const live = { send: true };
    const readSpec = async () => {
      const account = await accountBytes(l1, key);
      return account?.owner === program ? dm.decodeSpec(account.data) : null;
    };
    const balance = async () => (await l1.getBalance(journey.relayer, { commitment: "confirmed" }).send()).value;
    if (spec.statusName !== "retired") {
      const retired = await send(live, l1, `RetireIndex ${journey.id}`, [await dm.retireIndex(program, { signer: admin.address, id: journey.id })], admin);
      journey.retire = x.txDevnet(retired.signature);
      if (!t.check((await until(readSpec, (read) => read?.statusName === "retired", 30_000, 500)) !== null, `index ${journey.id} is retired`)) return;
    }
    const before = await balance();
    const closed = await send(live, l1, `CloseIndex ${journey.id}`, [await dm.closeIndex(program, { signer: admin.address, id: journey.id, rentTo: spec.payer })], admin);
    journey.close = x.txDevnet(closed.signature);
    t.check((await until(readSpec, (read) => read === null, 30_000, 500)) === null, `the IndexSpec ${key} is closed`);
    const after = await until(balance, (value) => value !== before, 30_000, 500) ?? before;
    journey.reclaimed = { relayerBefore: before, relayerAfter: after, rent: lamports };
    t.check(after - before === lamports, `the relayer's balance rose by the spec's rent (${before} -> ${after}, ${after - before} of ${lamports} lamports; another publish in the same seconds would change this)`);
    t.note("the rollup side is left to the service: its sweep cancels the crank and closes the state of a closed spec");
  });
}

// ---------------------------------------------------------------------------
let crashed = null;
try {
  if (runs.chain) await chainPart();
  if (runs.browser) await browserPart();
  if (reclaim) await reclaimPart();
} catch (error) {
  // A step catches its own failures; this is the script's plumbing (the browser not starting, a missing dependency).
  crashed = firstLine(error);
  console.error(`\nthe journey could not continue: ${crashed}`);
}

// Balances after, read best effort: they are evidence, not assertions.
try {
  if (out.balances.payerInRollup.address) out.balances.payerInRollup.after = (await chain.rollup([])).payer.lamports;
  if (out.balances.relayer.address) out.balances.relayer.after = (await l1.getBalance(out.balances.relayer.address, { commitment: "confirmed" }).send()).value;
} catch {
  // Left out of the report.
}
out.finishedAt = new Date().toISOString();
out.crashed = crashed;
const tally = (status) => results.filter((result) => result.status === status).length;
out.result = crashed || failed() ? "FAIL" : "PASS";
console.log(`\n${out.result}: ${tally("PASS")} passed, ${tally("FAIL")} failed, ${tally("SKIP")} skipped (${Math.round((Date.now() - started.getTime()) / 1000)} s)`);
for (const result of results.filter((result) => result.status === "FAIL")) console.log(`  step ${result.step} failed:\n${result.failures.map((failure) => `    - ${failure}`).join("\n")}`);
if (o.out) {
  const file = resolve(o.out);
  mkdirSync(dirname(file), { recursive: true });
  writeFileSync(file, `${JSON.stringify(plain(out), null, 2)}\n`);
  console.log(`evidence written to ${file}`);
}
process.exit(out.result === "PASS" ? 0 : 1);
