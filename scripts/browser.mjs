// Run against NEXT_PUBLIC_DEMO=1 and the local fixture service. No wallet or credentials.
import assert from "node:assert/strict";
import { chromium } from "playwright";

const site = process.env.SITE || "http://127.0.0.1:3100";
const browser = await chromium.launch({ channel: process.env.CHROME_CHANNEL || "chrome" });
try {
  const page = await browser.newPage({ viewport: { width: 1336, height: 960 } });
  page.setDefaultTimeout(12_000);
  const errors = [];
  page.on("pageerror", (error) => errors.push(error.message));
  page.on("console", (message) => {
    if (message.type() === "error") errors.push(message.text());
  });
  // Sample images go to the ignored target/, never to docs/: docs/screenshots holds the live site only.
  const capture = async (name) => {
    if (process.env.DEPTHMARK_SCREENSHOTS === "1") {
      await page.screenshot({ path: `target/screenshots/${name}.png`, fullPage: true, animations: "disabled" });
    }
  };
  await page.goto(site, { waitUntil: "networkidle" });
  const shares = page.getByRole("group", {name:"Select a sector by sellable share"});
  const button = name => page.getByRole("button", {name, exact:true});
  // Nothing on the page is drawn from anything but a measurement: no canvas and no motion to control.
  assert.equal(await page.locator("canvas").count(), 0);
  assert.equal(await page.getByRole("button", {name:/motion/i}).count(), 0);
  // Each sector's bar is its measured sellable share against the largest of the three.
  const measured = [];
  for (const id of [1, 2, 3]) {
    const {index} = await (await fetch(`${site}/api/index/${id}`)).json();
    measured.push({name: index.name.replace(/ \(sample data\)$/, ""), share: index.snapshot.selection.sellableShare});
  }
  const largest = Math.max(...measured.map(sector => sector.share));
  assert(largest > 0);
  const bars = await shares.getByRole("button").evaluateAll(buttons => buttons.map(node => ({
    name: node.querySelector("span").innerText,
    width: parseFloat(node.querySelector(".liquidity i").style.width),
    drawn: node.querySelector(".liquidity i").getBoundingClientRect().width / node.querySelector(".liquidity").getBoundingClientRect().width * 100,
    pressed: node.getAttribute("aria-pressed"),
  })));
  assert.equal(bars.length, 3);
  assert.deepEqual(bars.map(bar => bar.pressed), ["true", "false", "false"]);
  for (const bar of bars) {
    const sector = measured.find(sector => sector.name === bar.name);
    assert(sector, "No measurement for the bar of " + bar.name);
    // Chrome keeps about six significant digits of an inline percentage.
    assert(Math.abs(bar.width - sector.share / largest * 100) < 1e-3, `${bar.name} bar is ${bar.width}%, its measured share is ${sector.share / largest * 100}%`);
    assert(Math.abs(bar.drawn - bar.width) < 1, bar.name + " bar is not drawn at its width");
  }
  const value = page.locator(".feature .big");
  const initial = await value.innerText();
  const chartValue = page.getByRole("slider", {name:"Inspect daily closes"});
  const initialLevel = await chartValue.getAttribute("aria-valuetext");
  await shares.getByRole("button", {name:/Cloud compute/}).click();
  assert.notEqual(await value.innerText(), initial);
  assert.notEqual(await chartValue.getAttribute("aria-valuetext"), initialLevel);
  assert.match(await page.locator(".feature h2 a").getAttribute("href"), /-2$/);
  await button("Next sector").click();
  assert.equal(await shares.getByRole("button", {name:/Data networks/}).getAttribute("aria-pressed"), "true");
  await button("Next sector").click();
  assert.equal(await value.innerText(), initial);
  await button("Previous sector").click();
  await shares.getByRole("button", {name:/AI agents/}).press("Enter");
  assert.equal(await value.innerText(), initial);
  assert.equal(await shares.getByRole("button", {name:/AI agents/}).getAttribute("aria-pressed"), "true");
  assert.equal(await shares.locator('[aria-pressed="true"]').count(), 1);
  const sectors = page.getByRole("region", {name:"Sector indices"});
  const desktop = await sectors.locator("tbody tr").evaluateAll(rows => rows.map(row => [...row.cells].map(cell => cell.innerText)));
  assert.equal(desktop.length, 3);
  assert(desktop.every(row => row.length === 6));
  const sectorNames = () => sectors.locator("tbody a").allInnerTexts();
  const names = ["AI agents (sample data)", "Cloud compute (sample data)", "Data networks (sample data)"];
  assert.deepEqual((await sectorNames()).sort(), names);
  const sort = page.getByRole("button", { name: "Level", exact: true });
  await sort.click();
  assert.equal(await sort.evaluate((button) => button.parentElement.getAttribute("aria-sort")), "descending");
  await capture("leaderboard");
  const descending = await sectorNames();
  await sort.click();
  assert.deepEqual(await sectorNames(), descending.reverse());
  const find = page.getByRole("searchbox", { name: "Find a sector" });
  await find.fill("clOuD");
  assert.deepEqual(await sectorNames(), [names[1]]);
  await find.fill("nowhere");
  await sectors.getByRole("button", {name:"Clear search"}).click();
  assert.equal((await sectorNames()).length, 3);
  // Shared token CCC must keep the originating sector, including in the packaged demo.
  for (const id of [2, 3]) {
    await sectors.getByRole("link", {name:names[id - 1]}).click();
    await page.getByRole("heading", {name:names[id - 1]}).waitFor();
    await page.getByRole("region", {name:"Constituents"}).getByRole("link", {name:"CCC"}).click();
    assert.equal(new URL(page.url()).searchParams.get("index"), String(id));
    const back = page.locator(".back");
    assert.equal(await back.getAttribute("href"), "/i/" + id);
    assert((await back.innerText()).includes(names[id - 1]));
    await back.click();
    await page.getByRole("link", {name:"Adjust this rule"}).click();
    await page.getByText((8-id) + " tokens", {exact:true}).waitFor();
    assert.equal(await page.getByLabel("Sample sector").inputValue(), id===2?"sample-cloud-compute":"sample-data-networks");
    await page.goto(site, {waitUntil:"networkidle"});
  }
  await page.getByRole("button", {name:"7D", exact:true}).click();
  const plot = page.getByRole("slider", {name:"Inspect daily closes"});
  assert.equal(await plot.getAttribute("aria-valuemax"), "6");
  await plot.press("Home");
  assert.equal(await plot.getAttribute("aria-valuenow"), "0");
  await plot.press("ArrowRight");
  assert.equal(await plot.getAttribute("aria-valuenow"), "1");
  await plot.press("End");
  assert.equal(await plot.getAttribute("aria-valuenow"), "6");
  await page.locator(".feature h2 a").click();
  await page.waitForLoadState("networkidle");
  await page.getByText("Sample closing level").waitFor();
  await page.getByText("Sample confidence ±0.12%", {exact:true}).waitFor();
  const size = page.getByLabel("Exit target · USD");
  await size.fill("-2");
  await page.getByText(/Enter a positive whole dollar/).waitFor();
  await size.fill("1000000000");
  const meters = page.getByRole("meter");
  assert.equal(await meters.count(),2);
  await page.getByRole("button",{name:/Test worst single outage/}).click();
  await page.getByText(/^Offline ·/).waitFor();
  await page.getByRole("button",{name:"Restore all venues"}).click();
  await size.fill("100000");
  await capture("index-page");
  await page.getByText("What if a trading venue goes offline?").click();
  const venues = page.locator(".venue-test");
  const included = venues.getByRole("checkbox");
  const total = await venues.locator("strong").innerText();
  assert.match(total, /0.00% lost/);
  assert.ok(await included.count() > 1);
  await included.first().uncheck();
  assert.notEqual(await venues.locator("strong").innerText(), total);
  await capture("venues");
  for (const venue of await included.all()) await venue.uncheck();
  assert.match(await venues.locator("strong").innerText(), /100.00% lost/);
  for (const m of await meters.all()) assert.equal(await m.getAttribute("aria-valuenow"),"0");
  await venues.getByRole("button", {name:"Reset venues"}).click();
  for (const m of await meters.all()) assert.ok(Number(await m.getAttribute("aria-valuenow"))>0);
  assert.equal(await venues.locator("strong").innerText(), total);
  await page.getByRole("button", {name:"Exit ratio"}).click();
  assert.equal(await page.locator("tbody a").first().innerText(), "III");
  await page.getByRole("button", {name:"Sellable weight"}).click();
  await page.locator("tbody a").first().click();
  await page.waitForLoadState("networkidle");
  await page.getByText(/exit ratio/i).first().waitFor();
  await capture("token");
  const tokenPath = new URL(page.url());
  assert.equal(tokenPath.searchParams.get("index"), "1");
  const active = page.getByRole("checkbox");
  assert.equal(await active.count(), 2);
  const before = await page.locator(".big").innerText();
  await active.first().uncheck();
  assert.notEqual(await page.locator(".big").innerText(), before);
  await active.last().uncheck();
  assert.equal(await page.locator(".big").innerText(), "0.00%");
  await page.getByRole("button", {name:"Reset"}).click();
  assert.equal(await page.locator(".big").innerText(), before);
  await page.locator(".back").click();
  await page.getByRole("link", {name:"Adjust this rule"}).click();
  assert.match(page.url(), /create#rule=/);
  await page.getByText("7 tokens").waitFor();
  await page.setViewportSize({ width: 480, height: 280 });
  await page.goto(site + "/embed/1");
  assert.equal(await page.locator("script").count(), 0);
  assert.equal(await page.locator("a").first().evaluate(a => new URL(a.href).origin), new URL(site).origin);
  await capture("embed");
  await page.setViewportSize({ width: 1336, height: 960 });
  await page.goto(site + "/create", { waitUntil: "networkidle" });
  await page.getByText("7 tokens").waitFor();
  await capture("create");
  await page.getByRole("button", {name:"Pin for comparison"}).click();
  const sector = page.getByLabel("Sample sector");
  await sector.selectOption("sample-cloud-compute");
  await page.getByText("6 tokens").waitFor();
  await page.getByText(/adds 2 and removes 3/).waitFor();
  await page.locator(".comparison").getByText("Pinned · AI agents").waitFor();
  await capture("sectors");
  await sector.selectOption("sample-data-networks");
  await page.getByText("5 tokens").waitFor();
  await page.getByText(/adds 2 and removes 4/).waitFor();
  await sector.selectOption("artificial-intelligence");
  await page.getByText("7 tokens").waitFor();
  await page.getByRole("slider", {name:/Maximum tokens/}).press("Home");
  await page.getByText("5 tokens").waitFor();
  assert.equal(await page.locator("tbody tr").count(), 5);
  await page.getByText(/adds 0 and removes 2/).waitFor();
  await page.locator(".comparison").getByText(/Removed · FFF, III/).waitFor();
  await capture("comparison");
  await page.getByText("Rule JSON").click();
  const draft = await page.getByRole("link", {name:"Open this draft in a new tab"}).getAttribute("href");
  const second = await browser.newPage();
  await second.goto(site + draft);
  await second.getByText("5 tokens").waitFor({timeout: 5000});
  assert.equal(await second.getByRole("slider", {name:/Maximum tokens/}).inputValue(), "5");
  await second.close();
  const impact = page.getByRole("slider", {name:/Price impact/});
  await impact.press("Home");
  await page.getByRole("heading", {name:"1 token", exact:true}).waitFor();
  await page.getByRole("alert").filter({hasText:/Too few tokens/}).waitFor();
  assert.equal(await plot.count(), 0);
  assert.equal(await page.locator(".comparison").count(), 0);
  await impact.press("End");
  await page.getByText("5 tokens", {exact:true}).waitFor();
  await plot.waitFor();
  await page.locator(".comparison").getByText(/Removed · FFF, III/).waitFor();
  await page.getByRole("slider", {name:/Cap per token/}).press("Home");
  await page.getByRole("alert").first().waitFor();
  assert.equal(await page.locator("tbody tr").count(), 0, "invalid rules must clear the preview");
  assert.equal(await page.getByRole("button", { name: /publish|sign in/i }).count(), 0);
  await page.getByRole("button", {name:"Reset", exact:true}).click();
  await page.getByText("7 tokens").waitFor();
  assert.equal(await page.locator(".comparison").count(), 0);
  await page.setViewportSize({ width: 375, height: 800 });
  for (const route of ["/", "/i/1", tokenPath.pathname + tokenPath.search, "/create", "/methodology"]) {
    await page.goto(site + route, { waitUntil: "networkidle" });
    if (route === "/") {
      await capture("mobile");
      const field = sectors.getByRole("combobox", {name:"Sort by"});
      assert.equal(await field.inputValue(), "sellableShare");
      assert.equal(await field.getByRole("option").count(), 6);
      const rows = sectors.locator("tbody tr");
      for (const width of [375, 320, 768]) {
        await page.setViewportSize({ width, height: 800 });
        const labels = await rows.allInnerTexts();
        desktop.forEach((row, i) => {
          for (const value of [...row, "Level", "7D backtest", "Sellable share", "Gap vs cap", "tokens"]) {
            assert(labels[i].includes(value), width + "px is missing " + value);
          }
        });
        assert(await sectors.evaluate((region) => {
          const {left, right} = region.getBoundingClientRect();
          return [...region.querySelectorAll("tbody td")].every(cell => {
            const rect = cell.getBoundingClientRect();
            return rect.left >= left && rect.right <= right && rect.width > 0 && cell.clientWidth >= cell.scrollWidth;
          });
        }), width + "px sector values must fit without scrolling");
      }
      await field.selectOption("constituents");
      assert.deepEqual(await sectorNames(), names);
      await field.selectOption("gap");
      const byGap = await sectorNames();
      await sectors.getByRole("button", {name:/Sort ascending/}).press("Enter");
      await sectors.getByRole("button", {name:/Sort descending/}).waitFor();
      assert.deepEqual(await sectorNames(), byGap.reverse());
      await page.setViewportSize({ width: 1336, height: 960 });
      assert.equal(await sectors.getByRole("columnheader", {name:/Gap vs cap/}).getAttribute("aria-sort"), "ascending");
      await page.setViewportSize({ width: 375, height: 800 });
    }
    if (route === "/i/1") {
      // A phone shows three of the table's columns. A symbol stays on one line, and the frame's edge says
      // there are more columns until the last one is in view.
      const region = page.getByRole("region", {name:"Constituents"});
      const first = await region.locator("tbody td:first-child").evaluateAll(cells => cells.map(cell => {
        const style = getComputedStyle(cell);
        return {nowrap: style.whiteSpace, lines: (cell.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom)) / parseFloat(style.lineHeight)};
      }));
      assert(first.length > 0 && first.every(cell => cell.nowrap === "nowrap" && cell.lines < 1.5), "a symbol in the constituents table can break across lines");
      const frame = region.locator("xpath=..");
      assert(await region.evaluate(node => node.scrollWidth > node.clientWidth), "the constituents table should be wider than a phone");
      await page.waitForFunction(node => node.dataset.more === "true", await frame.elementHandle());
      assert.match(await frame.evaluate(node => getComputedStyle(node, "::after").content), /→/, "no cue that the table has more columns");
      await region.evaluate(node => node.scrollTo({left: node.scrollWidth}));
      await page.waitForFunction(node => node.dataset.more === undefined, await frame.elementHandle());
      assert.equal(await frame.evaluate(node => getComputedStyle(node, "::after").content), "none");
    }
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), route + " overflows");
  }
  assert.deepEqual(errors, []);
  console.log("Passed sector selection by measured share bars, chart windows and keyboard input, three-sector sorting, search, shared token context, pool and venue scenarios, draft round-trip, rule editing, comparison, invalidation, embed and mobile widths.");
} finally {
  await browser.close();
}
