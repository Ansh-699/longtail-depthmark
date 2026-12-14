// What scripts/real-journey.mjs is built from: numbered steps that print
// PASS or FAIL, HTTP reads that never throw, explorer links, consistent
// reads of the rollup, the level as the program computes it, and how a
// rollup transaction on a level page was sent. Nothing here signs or sends.
import { getBase58Encoder } from "@solana/kit";
import { HYDRA_EPHEMERAL_PROGRAM_ID } from "rollup-kit-web";
import { setTimeout as sleep } from "node:timers/promises";

import { dm } from "./lib.mjs";

export { sleep };

export const DEVNET_GENESIS = "EtWTRABZaYq6iMfeYKouRu166VU2xqa1wcaWoxPkrZBG";
export const TOKEN_PROGRAM = "TokenkegQfeZyiNwAJbNbGKPFXCWuBvf9Ss623VQ5DA";
export const TOKEN_2022_PROGRAM = "TokenzQdBNbLqP5VEhdkAS6EPFLC1PHnBqCXEpPxuEb";
const CLOCK = "SysvarC1ock11111111111111111111111111111111";

/** An error as one line of a report: its first three lines, which for a Playwright timeout name the locator it waited for. */
export const firstLine = (error) =>
  String(error?.message ?? error)
    .split("\n")
    .map((line) => line.trim())
    .filter((line) => line && !/^=+/.test(line))
    .slice(0, 3)
    .join(" ")
    .slice(0, 500);

/** JSON without bigints: a safe one as a number, the rest as text. */
export const plain = (value) => JSON.parse(JSON.stringify(value, (_, x) => (typeof x === "bigint" ? (Number.isSafeInteger(Number(x)) ? Number(x) : x.toString()) : x instanceof Uint8Array ? Buffer.from(x).toString("hex") : x)));

/**
 * Numbered steps. `step(number, title, body)` runs `body(t)`: `t.check(ok,
 * what)` records one assertion and returns `ok`, `t.fail(what)` a failure,
 * `t.note(what)` something reported but not asserted. A step fails when a
 * check failed or the body threw. After the first failed step the rest are
 * printed as SKIP and not run: a later step would only fail for the same
 * reason, and the browser part spends a sponsored publish.
 */
export function runner(log = console.log) {
  const results = [];
  let stopped = null;
  async function step(number, title, body) {
    if (stopped !== null) {
      results.push({ step: number, title, status: "SKIP", failures: [], notes: [`not run: step ${stopped} failed`] });
      log(`SKIP ${number} · ${title} (step ${stopped} failed)`);
      return false;
    }
    log(`\n${number} · ${title}`);
    const failures = [];
    const notes = [];
    const t = {
      check(ok, what) {
        if (ok) log(`  ok: ${what}`);
        else t.fail(what);
        return Boolean(ok);
      },
      fail(what) {
        failures.push(what);
        log(`  FAILED: ${what}`);
      },
      note(what) {
        notes.push(what);
        log(`  note: ${what}`);
      },
    };
    const started = Date.now();
    try {
      await body(t);
    } catch (error) {
      t.fail(`the step stopped: ${firstLine(error)}`);
    }
    const status = failures.length ? "FAIL" : "PASS";
    results.push({ step: number, title, status, seconds: Math.round((Date.now() - started) / 100) / 10, failures, notes });
    log(`${status} ${number} · ${title}`);
    if (failures.length) stopped = number;
    return !failures.length;
  }
  return { step, results, failed: () => results.some((result) => result.status === "FAIL"), stoppedAt: () => stopped };
}

/** A GET (or `init`) that answers `{ ok, status, body, error }` and never throws: 404, no JSON and no connection are answers. */
export async function getJson(url, init = {}) {
  let response;
  try {
    response = await fetch(url, { headers: { accept: "application/json" }, signal: AbortSignal.timeout(20_000), ...init });
  } catch (error) {
    return { ok: false, status: 0, body: null, error: `is unreachable (${error.cause?.code ?? error.cause?.message ?? error.name})` };
  }
  const text = await response.text().catch(() => "");
  let body = null;
  try {
    body = JSON.parse(text);
  } catch {
    // Not JSON: reported below.
  }
  if (!response.ok) return { ok: false, status: response.status, body, error: `answered ${response.status}` };
  if (body === null) return { ok: false, status: response.status, body, error: `answered ${response.status} without JSON` };
  return { ok: true, status: response.status, body, error: null };
}

/** `fn()` again after 1.5 s, 3 s, 6 s: public RPCs answer 429 now and then. */
export async function retry(what, fn, tries = 4) {
  for (let i = 0; ; i++) {
    try {
      return await fn();
    } catch (error) {
      if (i === tries - 1) throw new Error(`${what}: ${firstLine(error)}`);
      await sleep(1_500 * 2 ** i);
    }
  }
}

/** `read()` every `everyMs` until `ok(value)`, for at most `timeoutMs`. Returns the value, or null at the timeout. */
export async function until(read, ok, timeoutMs, everyMs = 2_000) {
  const deadline = Date.now() + timeoutMs;
  for (;;) {
    const value = await read();
    if (ok(value)) return value;
    if (Date.now() + everyMs > deadline) return null;
    await sleep(everyMs);
  }
}

/**
 * Explorer links. Every address or signature that goes through one of these
 * is kept in `links`, so the report carries a URL for each: accounts and
 * transactions on Solana devnet, in the rollup (the explorer reads the
 * rollup's RPC as a custom cluster) and mints on mainnet.
 */
export function explorer(erUrl) {
  const links = {};
  const custom = `cluster=custom&customUrl=${encodeURIComponent(erUrl)}`;
  const keep = (key, url) => {
    if (key) links[key] = url;
    return key;
  };
  return {
    links,
    devnet: (account) => keep(account, `https://explorer.solana.com/address/${account}?cluster=devnet`),
    rollup: (account) => keep(account, `https://explorer.solana.com/address/${account}?${custom}`),
    mainnet: (mint) => keep(mint, `https://explorer.solana.com/address/${mint}`),
    txDevnet: (signature) => keep(signature, `https://explorer.solana.com/tx/${signature}?cluster=devnet`),
    txRollup: (signature) => keep(signature, `https://explorer.solana.com/tx/${signature}?${custom}`),
  };
}

/** A level's atoms (six decimals) as the site prints it: `1,042.50`. */
export const levelText = (atoms) => (Number(atoms) / Number(dm.LEVEL_SCALE)).toLocaleString("en-US", { minimumFractionDigits: 2, maximumFractionDigits: 2 });
export const levelNumber = (atoms) => Number(atoms) / Number(dm.LEVEL_SCALE);

const tidy = (list) => [...new Set(list ?? [])].sort();
/** A rule's canonical bytes (indexmath::rules::Rule::canonical): keys in struct order, lists sorted, empty parts left out. */
export function canonical(rule) {
  const u = rule?.universe ?? {};
  const f = rule?.filter ?? {};
  const [categories, include, exclude, checks] = [tidy(u.categories), tidy(u.include), tidy(u.exclude), tidy(f.checks)];
  return JSON.stringify({
    v: rule?.v,
    universe: {
      ...(categories.length ? { categories } : {}),
      ...(u.megafilter != null ? { megafilter: { age_h_max: u.megafilter.age_h_max } } : {}),
      ...(include.length ? { include } : {}),
      ...(exclude.length ? { exclude } : {}),
    },
    filter: { sellable_min: f.sellable_min, ...(f.fdv_min != null ? { fdv_min: f.fdv_min } : {}), pool_age_h_min: f.pool_age_h_min, ...(checks.length ? { checks } : {}) },
    select: { by: rule?.select?.by, top: rule?.select?.top },
    weight: { by: rule?.weight?.by, cap_bps: rule?.weight?.cap_bps },
    impact_bps: rule?.impact_bps,
  });
}

const utf8 = new TextDecoder();
/** The fields of a `CreateIndex` instruction's data, or null when it is another instruction. */
export function decodeCreateIndex(data) {
  if (!data || data.length < 41 || data[0] !== dm.OPCODE.createIndex) return null;
  const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
  const name = data.subarray(7, 39);
  const end = name.indexOf(0);
  const length = view.getUint16(39, true);
  if (41 + length !== data.length) return null;
  return { minN: data[1], topN: data[2], capBps: view.getUint16(3, true), impactBps: view.getUint16(5, true), name: utf8.decode(end < 0 ? name : name.subarray(0, end)), rule: utf8.decode(data.subarray(41, 41 + length)) };
}

/** Whether mainnet account `account` is an SPL mint: 82 bytes under the Token program, or a Token-2022 account of type Mint. */
export function mintKind(account) {
  if (!account) return null;
  const size = account.data.length;
  if (account.owner === TOKEN_PROGRAM) return size === 82 ? "token" : null;
  if (account.owner === TOKEN_2022_PROGRAM) return size === 82 || (size > 165 && account.data[165] === 1) ? "token-2022" : null;
  return null;
}

const RATIO_ONE = 1_000_000_000n;
const WEIGHT_ONE = BigInt(dm.WEIGHT_ONE);
/**
 * The level as `UpdateLevel` computes it (programs/depthmark/src/level.rs:
 * `ratio`, `Totals::add`, `scaled`), in the program's own integer
 * arithmetic: each price over its base price in billionths rounded down,
 * times the drifted weight, summed; the base level times that sum over
 * 1e18, rounded down. `boards` maps a board page number to its decoded
 * page. Throws when a slot no longer holds the constituent's mint.
 */
export function recompute(state, boards) {
  let [sell, cap] = [0n, 0n];
  for (const constituent of state.constituents) {
    const token = boards.get(constituent.page)?.slots[constituent.slot];
    if (!token) throw new Error(`board page ${constituent.page} is missing`);
    if (token.mint !== constituent.mint) throw new Error(`board slot ${constituent.page}.${constituent.slot} holds ${token.mint}, not the constituent ${constituent.mint}`);
    if (constituent.basePrice === 0n) throw new Error(`constituent ${constituent.mint} has no base price`);
    const ratio = (token.price * RATIO_ONE) / constituent.basePrice;
    sell += BigInt(constituent.dwSell) * ratio;
    cap += BigInt(constituent.dwCap) * ratio;
  }
  const one = RATIO_ONE * WEIGHT_ONE;
  return { level: (state.baseLevel * sell) / one, capLevel: (state.baseCapLevel * cap) / one };
}

/**
 * Reads of the program's accounts. `l1` is Solana, `er` the rollup. Every
 * multi-account read is one `getMultipleAccounts` at `confirmed`, so what
 * it returns is one moment of the ledger.
 */
export function reader(program, l1, er) {
  async function multi(rpc, keys) {
    const accounts = [];
    let slot = null;
    for (let at = 0; at < keys.length; at += 100) {
      const { context, value } = await rpc.getMultipleAccounts(keys.slice(at, at + 100), { encoding: "base64", commitment: "confirmed" }).send();
      slot ??= context.slot;
      for (const account of value) accounts.push(account ? { owner: account.owner, lamports: BigInt(account.lamports), data: new Uint8Array(Buffer.from(account.data[0], "base64")) } : null);
    }
    return { slot, accounts };
  }
  const ours = (account) => (account?.owner === program ? account : null);

  /** The registry on Solana, or null. */
  async function registry() {
    const [account] = (await multi(l1, [await dm.registryPda(program)])).accounts;
    return ours(account) ? dm.decodeRegistry(account.data) : null;
  }

  /** The IndexSpec of each id on Solana: `Map(id -> { key, lamports, spec })`, `spec` null where no account is. */
  async function specs(ids) {
    const keys = await Promise.all(ids.map((id) => dm.specPda(program, id)));
    const { accounts } = await multi(l1, keys);
    return new Map(ids.map((id, i) => [id, { key: keys[i], lamports: accounts[i]?.lamports ?? 0n, spec: ours(accounts[i]) ? dm.decodeSpec(accounts[i].data) : null }]));
  }

  /**
   * One moment of the rollup for `ids`: its clock (the time the program
   * itself compares prices with), the payer, every token board page, and
   * per id the level page, the level slot and the state's address. With
   * `states` the states are decoded too, read in the same call as the
   * pages; a state that moved between finding its nonce and that call
   * throws, so the caller reads again.
   */
  async function rollup(ids, { states = false } = {}) {
    const payerKey = await dm.payerPda(program);
    const [payerAccount] = (await multi(er, [payerKey])).accounts;
    if (!ours(payerAccount)) throw new Error(`the payer ${payerKey} is not in the rollup: nothing else can be found without its nonces`);
    const payer = dm.decodePayer(payerAccount.data);
    const levelKeys = new Map();
    for (const page of new Set(ids.map(dm.pageOf))) if (payer.levels[page]) levelKeys.set(page, await dm.levelsPda(program, page, payer.levels[page]));
    const boardKeys = new Map();
    for (const [page, nonce] of payer.boards.entries()) if (nonce) boardKeys.set(page, await dm.boardPda(program, page, nonce));
    const fixed = [CLOCK, ...levelKeys.values(), ...boardKeys.values()];

    async function take(read) {
      const at = new Map(fixed.map((key, i) => [key, read.accounts[i]]));
      const clock = at.get(CLOCK);
      // The Clock sysvar's unix_timestamp; a rollup without one is timed by this machine.
      const now = clock?.data.length >= 40 ? Number(new DataView(clock.data.buffer, clock.data.byteOffset).getBigInt64(32, true)) : Math.floor(Date.now() / 1000);
      const boards = new Map();
      for (const [page, key] of boardKeys) if (ours(at.get(key))) boards.set(page, dm.decodeTokenBoard(at.get(key).data));
      const index = new Map();
      for (const id of ids) {
        const key = levelKeys.get(dm.pageOf(id)) ?? null;
        const page = key && ours(at.get(key)) ? dm.decodeLevelBoard(at.get(key).data) : null;
        const level = page ? page.slots[dm.slotOf(id)] : null;
        index.set(id, { levelPage: page ? key : null, level, stateKey: level?.stateNonce ? await dm.statePda(program, id, level.stateNonce) : null, state: null });
      }
      return { slot: read.slot, now, payer: { key: payerKey, lamports: payerAccount.lamports, ...payer }, boards, boardKeys, index };
    }

    const first = await take(await multi(er, fixed));
    if (!states) return first;
    const withState = ids.filter((id) => first.index.get(id).stateKey);
    const read = await multi(er, [...fixed, ...withState.map((id) => first.index.get(id).stateKey)]);
    const second = await take(read);
    for (const [i, id] of withState.entries()) {
      const entry = second.index.get(id);
      if (entry.stateKey !== first.index.get(id).stateKey) throw new Error(`the state of index ${id} moved between two reads`);
      const account = read.accounts[fixed.length + i];
      entry.state = ours(account) ? dm.decodeIndexState(account.data) : null;
    }
    return second;
  }

  return { multi, registry, specs, rollup };
}

const OPCODE_NAME = Object.fromEntries(Object.entries(dm.OPCODE).map(([name, code]) => [code, name]));
const base58 = getBase58Encoder();

/**
 * How one rollup transaction (as `getTransaction` returns it with `json`
 * encoding) was sent: `by` is `crank` when Hydra's program is in it (the
 * crank runner pays), `reporter` when a registry reporter paid, else
 * `other`; `calls` are the program's instructions in it, each with its
 * opcode name and first account.
 */
export function describeTx(tx, program, reporters) {
  const message = tx?.transaction?.message;
  if (!message) return null;
  const keys = message.accountKeys ?? [];
  const calls = [];
  let hydra = false;
  for (const ix of message.instructions ?? []) {
    const owner = keys[ix.programIdIndex];
    if (owner === HYDRA_EPHEMERAL_PROGRAM_ID) hydra = true;
    if (owner !== program) continue;
    let opcode = null;
    try {
      opcode = base58.encode(ix.data)[0] ?? null;
    } catch {
      // Not base58: left unnamed.
    }
    calls.push({ name: OPCODE_NAME[opcode] ?? `opcode ${opcode}`, first: keys[ix.accounts?.[0]] ?? null });
  }
  const feePayer = keys[0] ?? null;
  return { feePayer, by: hydra ? "crank" : reporters.includes(feePayer) ? "reporter" : "other", calls, failed: Boolean(tx.meta?.err) };
}
