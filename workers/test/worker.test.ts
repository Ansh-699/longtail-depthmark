import { generateKeyPairSigner } from "@solana/kit";
import { afterEach, describe, expect, it, vi } from "vitest";

import worker, { type Env } from "../src/index.js";
import { clientKey } from "../src/limits.js";
import { LAYOUT } from "../../clients/depthmark/src/index.js";
import { FEE_LAMPORTS, RENT_TTL_MS, STALE_AFTER_S, placesOf } from "../src/sponsor.js";
import { NOON, assets, harness, index, rentOf, service, site, spec, type Harness } from "./harness.js";

let h: Harness;
afterEach(() => h?.close());

const error = async (response: Response) => ((await response.json()) as { error: string }).error;
/** What a publish takes from the relayer on devnet: the IndexSpec's rent and two signatures. */
const PER_PUBLISH = rentOf(LAYOUT.IndexSpec.size) + 10_000;
/** Lets the Worker run until `ready`: real time, since only the clock is faked. */
const until = async (ready: () => boolean) => {
  for (let i = 0; i < 2_000 && !ready(); i++) await new Promise((resolve) => setTimeout(resolve, 1));
  expect(ready()).toBe(true);
};
const status = async (h: Harness) => (await worker.fetch(new Request(site + "/api/relay"), h.env)).json() as Promise<Record<string, unknown>>;

describe("sponsored publishing", () => {
  it("knows a wallet by its signature: no login, no token", async () => {
    h = await harness();
    const alice = await generateKeyPairSigner();
    // A token of any kind is not looked at.
    const response = await h.post(await h.body(alice, 1), { authorization: "Bearer anything" });
    expect(response.status).toBe(200);
    const { signature, spec: address } = (await response.json()) as { signature: string; spec: string };
    expect(address).toBe(await spec(1));
    expect(h.chain.sent).toEqual([signature]);
    expect(h.rows()).toEqual([{ spec: address, identity: `wallet:${alice.address}`, signature, state: "sent" }]);
    // The service judged exactly what the transaction says, and was asked as the Worker.
    expect(h.api.admitted).toEqual([{ authorization: "Bearer s3cret", body: { ...index, creator: alice.address, payer: h.relayer } }]);
    // A transaction is still refused for what it is: here, a body that is none.
    expect(await error(await h.post(JSON.stringify({ transaction: "AQID" })))).toBe("not a transaction");
    expect((await h.post("{}")).status).toBe(400);
    expect((await h.post(await h.body(alice, 2), { origin: "https://elsewhere.example" })).status).toBe(403);
    expect(h.rows()).toHaveLength(1);
  });

  it("publishes two indices per wallet", async () => {
    h = await harness();
    const [alice, bob] = [await generateKeyPairSigner(), await generateKeyPairSigner()];
    expect((await h.publish(alice, 1)).status).toBe(200);
    expect((await h.publish(alice, 2)).status).toBe(200);
    const third = await h.publish(alice, 3);
    expect(third.status).toBe(429);
    expect(await error(third)).toBe("The sponsor publishes 2 indices per wallet, and this wallet has had them.");
    // Refused before the service or the chain is asked.
    expect(h.api.admitted).toHaveLength(2);
    expect(h.chain.sent).toHaveLength(2);
    expect((await h.publish(bob, 3)).status).toBe(200);
  });

  it("holds simultaneous requests of one wallet to its limit", async () => {
    h = await harness();
    const alice = await generateKeyPairSigner();
    // All four are admitted before any reserves: each saw an unused allowance.
    h.api.together = 4;
    const answers = await Promise.all([1, 2, 3, 4].map((id) => h.publish(alice, id)));
    expect(h.api.admitted).toHaveLength(4);
    expect(answers.map((response) => response.status).sort()).toEqual([200, 200, 429, 429]);
    expect(h.chain.sent).toHaveLength(2);
    expect(h.rows()).toHaveLength(2);
    // The same for the day's cap, across wallets.
    h.close();
    h = await harness({ RELAY_MAX_PER_DAY: "1" });
    h.api.together = 3;
    const wallets = await Promise.all([1, 2, 3].map(() => generateKeyPairSigner()));
    const day = await Promise.all(wallets.map((wallet, i) => h.publish(wallet, i + 1)));
    expect(h.api.admitted).toHaveLength(3);
    expect(day.map((response) => response.status).sort()).toEqual([200, 429, 429]);
    expect(h.chain.sent).toHaveLength(1);
  });

  it("stops at the day's cap and starts again at 00:00 UTC", async () => {
    h = await harness({ RELAY_MAX_PER_DAY: "2" });
    const wallets = await Promise.all([1, 2, 3].map(() => generateKeyPairSigner()));
    expect((await h.publish(wallets[0], 1)).status).toBe(200);
    expect((await h.publish(wallets[1], 2)).status).toBe(200);
    expect(await status(h)).toMatchObject({ remainingToday: 0, perWallet: 2 });
    const third = await h.publish(wallets[2], 3);
    expect(third.status).toBe(429);
    expect(await error(third)).toBe("Today's 2 sponsored publishes are used. They reset at 00:00 UTC.");
    expect(h.chain.sent).toHaveLength(2);
    // One second before midnight it still holds; at midnight it does not.
    vi.setSystemTime(NOON + 12 * 3_600_000 - 1_000);
    expect((await h.publish(wallets[2], 3)).status).toBe(429);
    vi.setSystemTime(NOON + 12 * 3_600_000);
    expect(await status(h)).toMatchObject({ remainingToday: 2 });
    expect((await h.publish(wallets[2], 3)).status).toBe(200);
  });

  it("sends nothing when the sponsor's balance is under the floor", async () => {
    h = await harness();
    const alice = await generateKeyPairSigner();
    h.chain.lamports = 19_999_999;
    const response = await h.publish(alice, 1);
    expect(response.status).toBe(503);
    expect(await error(response)).toBe("Sponsor wallet is empty today");
    expect(h.api.admitted).toEqual([]);
    expect(h.chain.sent).toEqual([]);
    expect(h.rows()).toEqual([]);
    expect(await status(h)).toEqual({ relayer: h.relayer, lamports: 19_999_999, remainingToday: 0, perWallet: 2, perPublishLamports: PER_PUBLISH });
    // Exactly the floor is enough.
    h.chain.lamports = 20_000_000;
    expect(await status(h)).toMatchObject({ lamports: 20_000_000, remainingToday: 5 });
    expect((await h.publish(alice, 1)).status).toBe(200);
    // A node that does not answer is not an empty wallet.
    h.chain.down = true;
    const away = await h.publish(alice, 2);
    expect(away.status).toBe(503);
    expect(await error(away)).toBe("Solana devnet did not answer. Try again shortly.");
    expect(h.rows()).toHaveLength(1);
  });

  it("passes on the service's refusal as 409 with its reason", async () => {
    h = await harness();
    const alice = await generateKeyPairSigner();
    h.api.admit = { status: 409, body: { ok: false, reason: "Preview this rule first." } };
    const response = await h.publish(alice, 1);
    expect(response.status).toBe(409);
    expect(await error(response)).toBe("Preview this rule first.");
    // A 200 that does not say ok is a refusal too.
    h.api.admit = { status: 200, body: { ok: false, reason: "The served set is full." } };
    expect(await error(await h.publish(alice, 1))).toBe("The served set is full.");
    expect(h.chain.sent).toEqual([]);
    expect(h.rows()).toEqual([]);
    // A service that is away has refused nothing: the visitor is told to try again.
    h.api.admit = null;
    expect((await h.publish(alice, 1)).status).toBe(503);
    h.api.admit = { status: 502, body: {} };
    expect((await h.publish(alice, 1)).status).toBe(503);
    expect(h.rows()).toEqual([]);
    h.api.admit = { status: 200, body: { ok: true } };
    expect((await h.publish(alice, 1)).status).toBe(200);
  });

  it("lets one of two publishers racing for a spec reserve it; the other rebuilds", async () => {
    h = await harness();
    const [alice, bob] = [await generateKeyPairSigner(), await generateKeyPairSigner()];
    h.api.together = 2;
    const answers = await Promise.all([h.publish(alice, 1), h.publish(bob, 1)]);
    expect(answers.map((response) => response.status).sort()).toEqual([200, 409]);
    const lost = answers.find((response) => response.status === 409)!;
    expect(await lost.json()).toEqual({ error: "rebuild" });
    // Both were admitted before either reserved: the reservation decided, not an earlier look.
    expect(h.api.admitted).toHaveLength(2);
    // One transaction went out, and the loser's allowance is untouched.
    expect(h.chain.sent).toHaveLength(1);
    expect(h.rows()).toHaveLength(1);
    const loser = h.rows()[0].identity === `wallet:${alice.address}` ? bob : alice;
    // Later too: the spec is taken, whoever asks.
    expect(await (await h.publish(loser, 1)).json()).toEqual({ error: "rebuild" });
    expect((await h.publish(loser, 2)).status).toBe(200);
    expect((await h.publish(loser, 3)).status).toBe(200);
  });

  it("frees the spec and the allowance when the send is refused", async () => {
    h = await harness({ RELAY_MAX_PER_WALLET: "1", RELAY_MAX_PER_DAY: "1" });
    const [alice, bob] = [await generateKeyPairSigner(), await generateKeyPairSigner()];
    h.chain.refuse = 2;
    const refused = await h.publish(alice, 1);
    expect(refused.status).toBe(502);
    // In the relay's words, not the node's: a node's error can quote the transaction.
    const text = await refused.text();
    expect(JSON.parse(text)).toEqual({ error: "Solana devnet refused the transaction. Rebuild it and try again." });
    expect(h.wires).toHaveLength(1);
    expect(text).not.toContain(h.wires[0]);
    expect(h.rows()).toEqual([]);
    expect(await status(h)).toMatchObject({ remainingToday: 1 });
    // Bob's refusal does not cost Alice the day's only publish, nor her own.
    expect((await h.publish(bob, 1)).status).toBe(502);
    expect((await h.publish(alice, 1)).status).toBe(200);
    expect(h.chain.sent).toHaveLength(1);
    expect(h.rows()).toHaveLength(1);
    expect((await h.publish(bob, 2)).status).toBe(429);
  });

  it("clears a stale reservation only when its spec is not on Solana", async () => {
    h = await harness();
    const alice = await generateKeyPairSigner();
    const identity = `wallet:${alice.address}`;
    const [absent, present, fresh] = [await spec(7), await spec(8), await spec(9)];
    const old = NOON / 1000 - STALE_AFTER_S - 1;
    const reserve = h.db.prepare("INSERT INTO relays (spec, identity, signature, created_at, state) VALUES (?, ?, ?, ?, 'inflight')");
    reserve.run(absent, identity, "never-landed", old);
    reserve.run(present, identity, "landed-unheard", old);
    // Not old enough to judge: its transaction may still land.
    reserve.run(fresh, "wallet:someone-else", "in-flight", NOON / 1000 - STALE_AFTER_S);
    h.chain.specs.add(present);

    // Two reservations would fill Alice's allowance. One was never paid for.
    expect((await h.publish(alice, 1)).status).toBe(200);
    expect(h.rows().map((row) => [row.spec, row.state])).toEqual([[present, "sent"], [fresh, "inflight"], [await spec(1), "sent"]]);
    expect(h.rows().map((row) => row.spec)).not.toContain(absent);
    // The one that landed still counts.
    expect((await h.publish(alice, 2)).status).toBe(429);

    // A node that does not answer settles nothing.
    const bob = await generateKeyPairSigner();
    reserve.run(await spec(10), `wallet:${bob.address}`, "unknown", old);
    h.chain.down = true;
    expect((await h.publish(bob, 2)).status).toBe(503);
    expect(h.rows().map((row) => row.spec)).toContain(await spec(10));
  });

  it("answers a replay of the same signed body with the same signature and creates nothing", async () => {
    h = await harness();
    const alice = await generateKeyPairSigner();
    const body = await h.body(alice, 1);
    const first = await h.post(body);
    const again = await h.post(body);
    expect([first.status, again.status]).toEqual([200, 200]);
    const answer = await first.json();
    expect(await again.json()).toEqual(answer);
    expect(h.chain.sent).toHaveLength(1);
    expect(h.api.admitted).toHaveLength(1);
    expect(h.rows()).toHaveLength(1);
    // Even with the sponsor empty: nothing is being paid for.
    h.chain.lamports = 0;
    expect(await (await h.post(body)).json()).toEqual(answer);
    h.chain.lamports = 150_000_000;
    // The same wallet and index in a new transaction is another request for a spec that is taken.
    expect(await (await h.post(await h.body(alice, 1, "4vJ9JU1bJJE96FWSJKvHsmmFADCg4gpZQff4P3bkLKi"))).json()).toEqual({ error: "rebuild" });

  });

  it("gives the relayer's signature out only for a publish that is counted for good", async () => {
    h = await harness({ RELAY_MAX_PER_DAY: "1" });
    const [alice, bob] = [await generateKeyPairSigner(), await generateKeyPairSigner()];
    const body = await h.body(alice, 1);
    let release = () => {};
    h.chain.hold = new Promise<void>((resolve) => (release = resolve));

    // The first request is at the node. The same bytes again: accepted, and told nothing that completes the transaction.
    const first = h.post(body);
    await until(() => h.chain.asked === 1);
    expect(h.rows().map((row) => row.state)).toEqual(["inflight"]);
    const during = await h.post(body);
    expect(during.status).toBe(202);
    expect(await during.json()).toEqual({ spec: await spec(1) });
    expect(h.chain.asked).toBe(1);

    // The node then refuses. The reservation goes, and nobody outside holds a signature for it.
    h.chain.refuse = 1;
    release();
    const refused = await first;
    expect(refused.status).toBe(502);
    expect(Object.keys((await refused.json()) as object)).toEqual(["error"]);
    expect(h.rows()).toEqual([]);

    // The replay starts from nothing: it is refused the same way, learns no signature and leaves no row.
    h.chain.hold = null;
    h.chain.refuse = 1;
    const replay = await h.post(body);
    expect(replay.status).toBe(502);
    expect(Object.keys((await replay.json()) as object)).toEqual(["error"]);
    expect(h.rows()).toEqual([]);
    expect(h.chain.sent).toEqual([]);
    expect(await status(h)).toMatchObject({ remainingToday: 1 });

    // Once the node takes it, both the sender and a replay get the one signature, and it is counted.
    h.chain.hold = new Promise<void>((resolve) => (release = resolve));
    const second = h.post(body);
    await until(() => h.chain.asked === 3);
    expect(await (await h.post(body)).json()).toEqual({ spec: await spec(1) });
    release();
    const landed = await second;
    expect(landed.status).toBe(200);
    const answer = (await landed.json()) as { signature: string; spec: string };
    expect(Object.keys(answer).sort()).toEqual(["signature", "spec"]);
    expect(h.chain.sent).toEqual([answer.signature]);
    expect(await (await h.post(body)).json()).toEqual(answer);
    expect(h.rows().map((row) => row.state)).toEqual(["sent"]);
    expect((await h.publish(bob, 2)).status).toBe(429);
    // What went to the node, co-signed, is in no answer.
    expect(new Set(h.wires).size).toBe(1);
    expect(JSON.stringify(answer)).not.toContain(h.wires[0]);
  });

  it("counts a publish whose answer was lost, whether or not it lands", async () => {
    for (const fate of ["landed", "dropped"] as const) {
      h?.close();
      h = await harness({ RELAY_MAX_PER_DAY: "1" });
      const [alice, bob] = [await generateKeyPairSigner(), await generateKeyPairSigner()];
      h.chain.lose = fate;
      const body = await h.body(alice, 1);
      // The node may have forwarded it: the signature is given out, so the row is `sent` first.
      const lost = await h.post(body);
      expect(lost.status, fate).toBe(202);
      const answer = (await lost.json()) as { signature: string; spec: string };
      expect(answer.spec).toBe(await spec(1));
      expect(h.rows()).toEqual([{ spec: answer.spec, identity: `wallet:${alice.address}`, signature: answer.signature, state: "sent" }]);
      expect(await status(h)).toMatchObject({ remainingToday: 0 });
      expect((await h.publish(bob, 2)).status).toBe(429);
      // A replay is not sent again and gets the same signature.
      const again = await h.post(body);
      expect(again.status).toBe(200);
      expect(await again.json()).toEqual(answer);
      expect(h.chain.asked).toBe(1);
      // Long after, with the spec on Solana or not, the row stands: the signed transaction left the Worker.
      vi.setSystemTime(NOON + (STALE_AFTER_S + 1) * 1_000);
      expect(h.chain.specs.has(answer.spec)).toBe(fate === "landed");
      expect((await h.publish(bob, 2)).status).toBe(429);
      expect(h.rows().map((row) => row.state)).toEqual(["sent"]);
      expect(await (await h.post(body)).json()).toEqual(answer);
    }
  });

  it("settles a reservation whose send never came back", async () => {
    h = await harness();
    const alice = await generateKeyPairSigner();
    const body = await h.body(alice, 1);
    // The Worker is cut off mid-send: the transaction reached the node, and the request never finishes.
    h.chain.hold = new Promise<void>(() => {});
    void h.post(body);
    await until(() => h.chain.asked === 1);
    expect(h.rows().map((row) => row.state)).toEqual(["inflight"]);
    expect(await (await h.post(body)).json()).toEqual({ spec: await spec(1) });
    // Too early to judge.
    vi.setSystemTime(NOON + STALE_AFTER_S * 1_000);
    expect((await h.post(body)).status).toBe(202);
    // Later the spec is on Solana: the publish is counted and its signature may be told.
    h.chain.specs.add(await spec(1));
    vi.setSystemTime(NOON + (STALE_AFTER_S + 1) * 1_000);
    const settled = await h.post(body);
    expect(settled.status).toBe(200);
    expect(Object.keys((await settled.json()) as object).sort()).toEqual(["signature", "spec"]);
    expect(h.rows().map((row) => row.state)).toEqual(["sent"]);
    expect(h.chain.asked).toBe(1);
  });

  it("reports the sponsor", async () => {
    h = await harness();
    const response = await worker.fetch(new Request(site + "/api/relay"), h.env);
    expect(response.status).toBe(200);
    expect(response.headers.get("cache-control")).toBe("public, max-age=15");
    expect(await response.json()).toEqual({ relayer: h.relayer, lamports: 150_000_000, remainingToday: 5, perWallet: 2, perPublishLamports: PER_PUBLISH });
    expect((await worker.fetch(new Request(site + "/api/relay", { method: "DELETE" }), h.env)).status).toBe(405);
  });

  it("says before anyone signs whether the service has a place for another visitor's index", async () => {
    h = await harness();
    // The service's own count: two places, one free, the other back at a known second.
    h.api.status = { maxLive: 5, pinned: [2, 3, 4], served: [2, 3, 4, 8], admitted: 0, visitorPlaces: 2, visitorPlacesFree: 1, visitorTtlS: 172_800, visitorPlaceFreeAt: 1_797_400_000 };
    expect(await status(h)).toEqual({
      relayer: h.relayer, lamports: 150_000_000, remainingToday: 5, perWallet: 2, perPublishLamports: PER_PUBLISH,
      visitorPlaces: 2, visitorPlacesFree: 1, visitorTtlS: 172_800, visitorPlaceFreeAt: 1_797_400_000,
    });
    // Both taken: the page refuses before the wallet is asked.
    h.api.status = { ...(h.api.status as object), served: [2, 3, 4, 8, 9], visitorPlacesFree: 0 };
    expect(await status(h)).toMatchObject({ visitorPlaces: 2, visitorPlacesFree: 0, visitorPlaceFreeAt: 1_797_400_000 });
    // A service that does not answer, or answers something else: no figure is made up, and the rest stands.
    for (const silent of [null, {}, "down", { maxLive: 5 }]) {
      h.api.status = silent;
      expect(await status(h)).toEqual({ relayer: h.relayer, lamports: 150_000_000, remainingToday: 5, perWallet: 2, perPublishLamports: PER_PUBLISH });
    }
    // Nothing is published or admitted by asking.
    expect([h.api.admitted.length, h.chain.asked, h.rows().length]).toEqual([0, 0, 0]);
  });

  it("counts the places of a service that reports only what they are made of", () => {
    // The live service on 14 Dec 2026: five served at most, three of them pinned, nothing admitted.
    const live = { maxLive: 5, pinned: [2, 3, 4], served: [2, 3, 4], admitted: 0 };
    expect(placesOf(live)).toEqual({ visitorPlaces: 2, visitorPlacesFree: 2, visitorTtlS: null, visitorPlaceFreeAt: null });
    // One visitor's index served and one admission waiting for its draft: both places are held.
    expect(placesOf({ ...live, served: [2, 3, 4, 8], admitted: 1 })).toMatchObject({ visitorPlaces: 2, visitorPlacesFree: 0 });
    // A pinned id whose index is retired is not served and leaves its place to a visitor.
    expect(placesOf({ ...live, served: [2, 3] })).toMatchObject({ visitorPlaces: 3, visitorPlacesFree: 3 });
    // More admitted than there is room for is still no place, never a negative count.
    expect(placesOf({ ...live, admitted: 9 })).toMatchObject({ visitorPlacesFree: 0 });
    // The service's own fields win, and a zero time is no time.
    expect(placesOf({ ...live, visitorPlaces: 4, visitorPlacesFree: 0, visitorTtlS: 21_600, visitorPlaceFreeAt: 0 })).toEqual({ visitorPlaces: 4, visitorPlacesFree: 0, visitorTtlS: 21_600, visitorPlaceFreeAt: null });
    for (const nothing of [null, undefined, 7, {}, { maxLive: "5", pinned: [], served: [], admitted: 0 }, { maxLive: 5, pinned: [], served: [] }]) expect(placesOf(nothing)).toBeNull();
  });

  it("asks the cluster what an IndexSpec's rent is, once an hour", async () => {
    h = await harness();
    // Devnet today: 2,575 lamports a byte, 4,346,600 for an IndexSpec.
    expect(PER_PUBLISH).toBe(4_346_600 + FEE_LAMPORTS);
    expect(FEE_LAMPORTS).toBe(10_000);
    expect(await status(h)).toMatchObject({ perPublishLamports: 4_356_600 });
    // The cluster changes its price: the answer in hand is used until the hour is over.
    h.chain.lamportsPerByte = 6_960;
    vi.setSystemTime(NOON + RENT_TTL_MS - 1);
    expect(await status(h)).toMatchObject({ perPublishLamports: 4_356_600 });
    expect(h.chain.rentAsked).toBe(1);
    vi.setSystemTime(NOON + RENT_TTL_MS);
    expect(await status(h)).toMatchObject({ perPublishLamports: 11_748_480 + 10_000 });
    expect(h.chain.rentAsked).toBe(2);
    h.close();

    // A node that does not say what rent costs: no figure is made up.
    h = await harness();
    h.chain.lamportsPerByte = 0;
    const unknown = await worker.fetch(new Request(site + "/api/relay"), h.env);
    expect(unknown.status).toBe(503);
    expect(await unknown.json()).toEqual({ error: "Solana devnet did not answer. Try again shortly." });
    h.chain.lamportsPerByte = 2_575;
    expect(await status(h)).toMatchObject({ perPublishLamports: 4_356_600 });
    // Publishing does not wait on it.
    h.close();
    h = await harness();
    h.chain.lamportsPerByte = 0;
    expect((await h.publish(await generateKeyPairSigner(), 1)).status).toBe(200);
    expect(h.chain.rentAsked).toBe(0);
  });

  it("answers 503 in a sentence when the deployment has no database, no key or no token", async () => {
    h = await harness();
    const alice = await generateKeyPairSigner();
    const body = await h.body(alice, 1);
    const closed = { error: "Publishing is not open yet." };
    const without = (...names: (keyof Env)[]) => Object.fromEntries(Object.entries(h.env).filter(([name]) => !names.includes(name as keyof Env))) as unknown as Env;
    const cases: Env[] = [
      { ASSETS: assets, DEPTHMARK_API_URL: service } as Env,
      without("DB"),
      without("RELAYER_KEYPAIR_JSON"),
      without("SERVICE_TOKEN"),
      { ...h.env, RELAYER_KEYPAIR_JSON: "not a key" },
      { ...h.env, RELAYER_KEYPAIR_JSON: "[1,2,3]" },
    ];
    for (const env of cases) {
      const post = await worker.fetch(new Request(site + "/api/relay", { method: "POST", headers: { "content-type": "application/json" }, body }), env);
      expect(post.status).toBe(503);
      expect(await post.json()).toEqual(closed);
      const get = await worker.fetch(new Request(site + "/api/relay"), env);
      expect(get.status).toBe(503);
      expect(get.headers.get("cache-control")).toBe("no-store");
      expect(await get.json()).toEqual(closed);
    }
    // A database without its tables (migrations not applied) is a sentence too, not an exception.
    h.db.exec("DROP TABLE relays");
    const broken = await h.post(body);
    expect(broken.status).toBe(503);
    expect(typeof (await error(broken))).toBe("string");
    expect((await worker.fetch(new Request(site + "/api/relay"), h.env)).status).toBe(503);
    expect(h.chain.sent).toEqual([]);
  });
});

describe("previews", () => {
  const rule = index.rule;
  const preview = (h: Harness, ip: string | null, init: { body?: string; headers?: Record<string, string> } = {}, env: Env = h.env) =>
    worker.fetch(new Request(site + "/api/preview", {
      method: "POST",
      headers: { "content-type": "application/json", origin: site, ...(ip ? { "cf-connecting-ip": ip } : {}), ...init.headers },
      body: init.body ?? JSON.stringify({ rule }),
    }), env);

  it("counts an IPv6 client by its /64 and an IPv4 client by its address", async () => {
    expect(clientKey("2001:db8:12:3400:aaaa:bbbb:cccc:dddd")).toBe("2001:db8:12:3400::/64");
    expect(clientKey("2001:0DB8:0012:3400::1")).toBe("2001:db8:12:3400::/64");
    expect(clientKey("2001:db8:12:3401::1")).toBe("2001:db8:12:3401::/64");
    expect(clientKey("2001:db8::1")).toBe("2001:db8:0:0::/64");
    expect(clientKey("::1")).toBe("0:0:0:0::/64");
    expect(clientKey("fe80::1%eth0")).toBe("fe80:0:0:0::/64");
    expect(clientKey("203.0.113.7")).toBe("203.0.113.7");
    expect(clientKey("::ffff:203.0.113.7")).toBe("203.0.113.7");
    expect(clientKey(null)).toBe("unknown");
    expect(clientKey("not:an:address")).toBe("not:an:address");

    h = await harness();
    // Twelve previews from twelve addresses of one /64 are one client's twelve.
    for (let i = 1; i <= 12; i++) expect((await preview(h, `2001:db8:12:3400::${i.toString(16)}`)).status, `preview ${i}`).toBe(200);
    const over = await preview(h, "2001:db8:12:3400:ffff:ffff:ffff:ffff");
    expect(over.status).toBe(429);
    expect(await error(over)).toBe("Preview limit reached: 12 an hour. Try again next hour.");
    expect(h.api.previews).toHaveLength(12);
    // The /64 next door, and IPv4 neighbours, are other clients.
    expect((await preview(h, "2001:db8:12:3401::1")).status).toBe(200);
    for (let i = 0; i < 12; i++) expect((await preview(h, "203.0.113.7")).status).toBe(200);
    expect((await preview(h, "203.0.113.7")).status).toBe(429);
    expect((await preview(h, "203.0.113.8")).status).toBe(200);
    // No address is stored as written.
    const kept = h.db.prepare("SELECT key, n FROM preview_hits ORDER BY n").all() as { key: string; n: number }[];
    expect(kept.map((row) => row.n)).toEqual([1, 1, 13, 13]);
    expect(kept.every((row) => /^[0-9a-f]{64}$/.test(row.key))).toBe(true);
    // The next hour is a new allowance, and the last hour's rows are gone.
    vi.setSystemTime(NOON + 3_600_000);
    expect((await preview(h, "2001:db8:12:3400::1")).status).toBe(200);
    expect(h.db.prepare("SELECT COUNT(*) AS n FROM preview_hits").get()?.n).toBe(1);
  });

  it("asks the service as the Worker, without a login, for one rule of publishable size", async () => {
    h = await harness({ PREVIEWS_PER_HOUR_PER_IP: "2" });
    const response = await preview(h, "203.0.113.7", { body: JSON.stringify({ rule: JSON.parse(rule), pinned: rule, extra: 1 }) });
    expect(response.status).toBe(200);
    expect(response.headers.get("cache-control")).toBe("no-store");
    expect(await response.json()).toEqual({ canonicalRule: rule });
    expect(h.api.previews).toEqual([{ authorization: "Bearer s3cret", body: { rule } }]);

    // Refused before anything is counted or asked.
    expect((await preview(h, "203.0.113.7", { headers: { origin: "https://elsewhere.example" } })).status).toBe(403);
    expect((await preview(h, "203.0.113.7", { headers: { "content-type": "text/plain" } })).status).toBe(415);
    expect((await preview(h, "203.0.113.7", { body: JSON.stringify({ rule: "x".repeat(17_000) }) })).status).toBe(413);
    for (const body of ["", "{}", "[]", JSON.stringify({ rule: "not json" }), JSON.stringify({ rule: [1] }), JSON.stringify({ rule: 7 }), JSON.stringify({ rule: { v: 1, pad: "x".repeat(510) } })]) {
      expect((await preview(h, "203.0.113.7", { body })).status, body.slice(0, 40)).toBe(422);
    }
    // 510 bytes is the program's limit, and it is bytes: "é" is two.
    const fits = JSON.stringify({ v: 1, pad: "é".repeat(247) });
    expect(new TextEncoder().encode(fits).length).toBe(510);
    expect((await preview(h, "203.0.113.7", { body: JSON.stringify({ rule: fits }) })).status).toBe(200);
    expect((await preview(h, "203.0.113.7", { body: JSON.stringify({ rule: JSON.stringify({ v: 1, pad: "é".repeat(248) }) }) })).status).toBe(422);
    expect(h.api.previews).toHaveLength(2);
    // The configured allowance is what counts.
    expect((await preview(h, "203.0.113.7")).status).toBe(429);

    // Without the database or the token there is nothing to ration with: closed, in a sentence.
    for (const env of [{ ...h.env, DB: undefined }, { ...h.env, SERVICE_TOKEN: undefined }] as Env[]) {
      const closed = await preview(h, "203.0.113.9", {}, env);
      expect(closed.status).toBe(503);
      expect(await closed.json()).toEqual({ error: "Previews are not open yet." });
    }
    expect((await worker.fetch(new Request(site + "/api/preview"), h.env)).status).toBe(405);
  });
});
