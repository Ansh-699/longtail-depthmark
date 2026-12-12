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
const {indices} = await (await fetch(origin + "/api/indices")).json();
assert.equal(indices.length,3);
for (const {id} of indices) {
  const {index} = await (await fetch(origin+"/api/index/"+id)).json();
  const data = await (await post(index.rule)).json();
  assert.equal(data.canonicalRule, index.rule);
  assert.deepEqual(data.snapshot, index.snapshot);
  assert.deepEqual(data.history, index.history);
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
  await click("7D");
  const chart=page.getByRole("slider",{name:"Inspect daily closes"});
  await chart.press("Home");
  assert.equal(await chart.getAttribute("aria-valuenow"),"0");
  await page.locator(".feature h2 a").click();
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
  await text("7 tokens");
  await click("Pin for comparison");
  await page.getByRole("slider",{name:/Maximum tokens/}).press("Home");
  await text("5 tokens");
  await page.getByText(/adds 0 and removes 2/).waitFor();
  assert.equal(await page.locator("tbody tr").count(),5);
  await click("Reset");
  await page.getByLabel("Sample sector").selectOption("sample-cloud-compute");
  await text("6 tokens");
  await page.goto(origin+"/i/1", {waitUntil:"networkidle"});
  await page.locator(".shifts a").first().click();
  await page.reload({waitUntil:"networkidle"});
  await page.getByRole("checkbox").first().uncheck();
  await text("Scenario exit ratio");
  assert.deepEqual(errors,[]);
  console.log("PASS chart controls, shock tests, rule comparisons, token navigation and reload");
} finally {await browser.close()}
