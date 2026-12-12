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
  const capture = async (name) => {
    if (process.env.DEPTHMARK_SCREENSHOTS === "1") {
      await page.screenshot({ path: `docs/screenshots/${name}.png`, fullPage: true, animations: "disabled" });
    }
  };
  await page.goto(site, { waitUntil: "networkidle" });
  const sectors = page.getByRole("region", {name:"Sector indices"});
  const desktop = await sectors.locator("tbody tr").first().locator("td").allInnerTexts();
  assert.equal(desktop.length, 6);
  const sort = page.getByRole("button", { name: "Level", exact: true });
  await sort.click();
  assert.equal(await sort.evaluate((button) => button.parentElement.getAttribute("aria-sort")), "descending");
  await capture("leaderboard");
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
  await venues.getByRole("button", {name:"Reset venues"}).click();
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
  await page.getByRole("slider").first().press("Home");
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
  assert.equal(await second.getByRole("slider").first().inputValue(), "5");
  await second.close();
  await page.getByRole("slider").nth(1).press("Home");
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
      const row = sectors.locator("tbody tr").first();
      for (const width of [375, 320, 768]) {
        await page.setViewportSize({ width, height: 800 });
        const labels = await row.innerText();
        for (const value of [...desktop, "Level", "7D backtest", "Sellable share", "Gap vs cap", "tokens"]) {
          assert(labels.includes(value), width + "px is missing " + value);
        }
        assert(await sectors.evaluate((region) => {
          const {left, right} = region.getBoundingClientRect();
          return [...region.querySelectorAll("tbody td")].every(cell => {
            const rect = cell.getBoundingClientRect();
            return rect.left >= left && rect.right <= right && rect.width > 0 && cell.clientWidth >= cell.scrollWidth;
          });
        }), width + "px sector values must fit without scrolling");
      }
      await field.selectOption("gap");
      await sectors.getByRole("button", {name:/Sort ascending/}).press("Enter");
      await sectors.getByRole("button", {name:/Sort descending/}).waitFor();
      await page.setViewportSize({ width: 1336, height: 960 });
      assert.equal(await sectors.getByRole("columnheader", {name:/Gap vs cap/}).getAttribute("aria-sort"), "ascending");
      await page.setViewportSize({ width: 375, height: 800 });
    }
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= window.innerWidth), route + " overflows");
  }
  assert.deepEqual(errors, []);
  console.log("Passed chart windows and keyboard input, sorting, token context, pool and venue scenarios, draft round-trip, rule editing, comparison, invalidation, embed and mobile widths.");
} finally {
  await browser.close();
}
