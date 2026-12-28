import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { serve, resolve } from "../scripts/preview.mjs";

const read = (f) => readFileSync(new URL(`../site/${f}`, import.meta.url), "utf8");
const KEYS = ["gb", "agents", "spells", "fleet", "runs", "installs", "active", "users"];

test("the page leads with the GB and the raccoon, says where the numbers come from and starts with no data", () => {
	const html = read("index.html");
	assert.match(html, /people who chose to share/);
	assert.match(html, /<html data-state="empty"/);
	for (const k of KEYS) assert.match(html, new RegExp(`data-n="${k}"`), k);
	assert.ok(html.indexOf('data-n="gb"') < html.indexOf('data-n="agents"'));
	assert.ok(html.indexOf('data-n="spells"') < html.indexOf('data-n="runs"'));
	assert.doesNotMatch(html, />\s*0\s*</);
	assert.match(read("numbers.mjs"), /products\/swarmjanitor\.json\?ref=footfall/);
});

test("no sample number and no review bar is on the site", () => {
	const files = ["index.html", "site.js", "data.js", "numbers/numbers.js", "numbers/numbers.css"];
	for (const f of files) {
		const text = read(f);
		assert.doesNotMatch(text, /_review|bar\.js|data-look|nb-panel|mock:change/, f);
		assert.doesNotMatch(text, /48\.6|\b494\b|\b212k\b|\b8\.4k\b|\b1\.3m\b|\b5\.1 GB|0\.6 GB|\b152\b/, f);
	}
	assert.doesNotMatch(readdirSync(new URL("../site", import.meta.url)).join(" "), /review/);
});

test("the page makes no claim the engine does not hold", () => {
	assert.doesNotMatch(read("index.html"), /Python caches/);
});

test("the preview serves the site and refuses a path outside it", async () => {
	assert.ok(resolve("/../package.json").includes("/site/"));
	const server = serve(0);
	await new Promise((r) => server.once("listening", r));
	const base = `http://127.0.0.1:${server.address().port}`;
	for (const f of ["/", "/style.css", "/numbers.mjs", "/numbers/numbers.js", "/art/happy.webp"]) assert.equal((await fetch(base + f)).status, 200, f);
	assert.equal((await fetch(`${base}/nope.html`)).status, 404);
	server.close();
});
