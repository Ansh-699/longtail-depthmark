import assert from "node:assert/strict";
import { chromium } from "playwright";

// Speed Brain can decline speculative requests for pages marked no-store.
const refusedPrefetch = r => r.status() === 503 && r.headers()["cf-speculation-refused"] !== undefined
    && r.request().headers()["sec-purpose"] === "prefetch";
const origin = process.argv[2] || "http://127.0.0.1:8923";
const post = (rule, site=origin) => fetch(origin+"/api/preview", {
  method:"POST", headers: {"Content-Type":"application/json", origin:site},
  body: JSON.stringify({rule})
});
const response = await fetch(origin + "/api/indices");
assert.equal(response.status, 200);
assert.match(response.headers.get("cache-control"), /no-store/);
const {indices, views, asOf} = await response.json();
assert(asOf >= Date.now()/1000-900 && asOf <= Date.now()/1000+60);
assert.deepEqual(views.map(v=>v.name), ["Meme coins","Solana DeFi","xStocks"]);
assert.equal(indices.length,3);
for (const {id} of indices) {
  const {index} = await (await fetch(origin+"/api/index/"+id)).json();
  const data = await (await post(index.rule)).json();
  assert.equal(data.canonicalRule, index.rule);
  if (data.snapshot.asOf === index.snapshot.asOf) {
    assert.deepEqual(data.snapshot, index.snapshot);
    assert.deepEqual(data.history, index.history);
  }
  assert(data.snapshot.tokens.length && data.snapshot.tokens.every(t=>t.priceUsd>0 && t.marketCapUsd>0));
  assert(data.snapshot.tokens.some(t=>t.pools.some(p=>p.sellableUsd>0)));
  if (data.snapshot.selection.active) {
    assert(data.history.length >= 2 && data.history.length <= 30);
    assert(data.history.every(p=>p.time % 86400 === 0 && p.level > 0 && p.capLevel > 0));
  }
  const embed = await fetch(origin+"/embed/"+id);
  assert.equal(embed.status,200);
  assert.doesNotMatch(embed.headers.get('content-security-policy'),/frame-ancestors 'none'/);
  assert.doesNotMatch(await embed.text(), /<script/i);
  console.log("PASS", index.name, data.history.length, "closes and embedded chart");
}
assert.equal((await post({})).status,422);
assert.equal((await post("x".repeat(17000))).status,413);
assert.equal((await post({}, "https://external.invalid")).status,403);
assert.equal((await fetch(origin+"/api/relay", {method:"POST"})).status,405);
assert.equal((await fetch(origin+"/worker.mjs")).status,404);
assert.equal((await fetch(origin+"/i/1", {headers:{RSC:"1"}})).headers.get("content-type").split(";")[0],"text/x-component");

const browser=await chromium.launch({channel:"chrome"});
try {
  const page=await browser.newPage();
  const errors=[];
  page.on("requestfailed",r=>console.log("Failed",r.url(),r.failure()));
  page.on("console",m=>{if(m.type()==="error") console.log(m.text().slice(0,200))});
  page.setDefaultTimeout(60000);
  page.on("pageerror",e=>errors.push(e.message));
  page.on("response",r=>{if (r.status()>=400 && !refusedPrefetch(r)) errors.push(r.status()+" "+r.url())});
  page.on("request",r=>{if(/^https?:/.test(r.url()) && new URL(r.url()).origin!==origin) errors.push(r.url())});
  await page.goto(origin, {waitUntil:"networkidle"});
  const click=name=>page.getByRole("button",{name,exact:true}).click();
  const text=name=>page.getByText(name,{exact:true}).waitFor();
  await page.locator(".market-time").waitFor();
  assert.doesNotMatch(await page.locator("body").innerText(),/sample data|invented prices/i);
  await click("7D");
  const chart=page.getByRole("slider",{name:"Inspect daily closes"});
  await chart.press("Home");
  assert.equal(await chart.getAttribute("aria-valuenow"),"0");
  const indexRead = page.waitForResponse(r => new URL(r.url()).pathname.startsWith("/api/index/"));
  await page.locator(".feature h2 a").click();
  const { index: { snapshot } } = await (await indexRead).json();
  const size = page.getByLabel("Exit target · USD");
  await size.fill("1000000000");
  const coverage = (key, off) => snapshot.selection.constituents.reduce((sum, c) => {
    const pools = snapshot.tokens.find(t=>t.mint===c.mint).pools;
    const available = pools.filter(p=>p.dex!==off && p.sellableUsd>0).reduce((s,p)=>s+p.sellableUsd,0);
    return sum + Math.min(1e9*c[key]/10000,available);
  },0);
  const check = async off => {
    for(const [name,key] of [["Sellable weights","wSellBps"],["Cap weights","wCapBps"]]) {
      const meter = page.getByRole("meter",{name:name+" covered"});
      const percent = Number(await meter.getAttribute("aria-valuenow"));
      assert.ok(Math.abs(percent - 100*coverage(key,off)/1e9)<.00001);
    }
  };
  await check();
  const worst = page.getByRole("button",{name:/Test worst single outage/});
  const venueName = (await worst.innerText()).split(" · ").at(-1);
  for(const t of snapshot.tokens) for(const p of t.pools) {
    assert.ok(coverage("wSellBps",venueName) <= coverage("wSellBps",p.dex)+.001);
  }
  await worst.click();
  await check(venueName);
  await click("Restore all venues");
  await size.fill("100000");
  await page.getByText("What if a trading venue goes offline?").click();
  const venues=page.locator(".venue-test");
  await page.waitForLoadState("networkidle");
  const before=await venues.locator("strong").innerText();
  await venues.getByRole("checkbox").first().uncheck();
  await page.waitForFunction(value=>document.querySelector(".venue-test strong").innerText!==value,before);
  assert.notEqual(await venues.locator("strong").innerText(),before);
  await page.getByText("Embed this chart").click();
  await page.getByText(/https:\/\/depthmark.ansht.in\/embed\//).waitFor();
  await page.getByRole("link",{name:"Adjust this rule"}).click();
  const count = Number.parseInt(await page.locator(".composer aside h2").innerText(),10);
  assert(count>=5);
  await click("Pin for comparison");
  await page.getByRole("slider",{name:/Maximum tokens/}).press("Home");
  await text("5 tokens");
  await text("Both rules use the same market snapshot.");
  await page.getByText(new RegExp("adds 0 and removes "+(count-5))).waitFor();
  assert.equal(await page.locator("tbody tr").count(),5);
  await click("Reset");
  const changed = page.waitForResponse(r=>r.url().endsWith("/api/preview") && r.request().postData()?.includes("solana-defi"));
  await page.getByRole("combobox", {name:"Sector"}).selectOption("solana-defi");
  await text((await (await changed).json()).snapshot.selection.constituents.length+" tokens");
  await page.goto(origin+"/i/1", {waitUntil:"networkidle"});
  await page.locator(".shifts a").first().click();
  await page.reload({waitUntil:"networkidle"});
  await page.getByRole("checkbox").first().uncheck();
  await text("Scenario exit ratio");
  await page.setViewportSize({width:375,height:830});
  assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  const feed = origin + "/api/indices";
  await page.route(feed, r => r.fulfill({json:{asOf:Math.floor(Date.now()/1000)-901, indices, views}}));
  await page.goto(origin);
  await text("Fresh market data is unavailable.");
  assert.equal(await page.locator(".feature").count(),0);
  await page.unroute(feed);
  await click("Retry");
  await page.locator(".feature").waitFor();
  assert(await page.evaluate(()=>document.documentElement.scrollWidth<=innerWidth));
  assert.deepEqual(errors,[]);
  console.log("PASS chart controls, shock tests, rule comparisons, token navigation, stale data, recovery and mobile");
} finally {await browser.close()}
