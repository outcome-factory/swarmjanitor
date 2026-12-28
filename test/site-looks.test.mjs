import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { serve, resolve } from "../scripts/preview.mjs";

const looks = ["look-ledger.html", "look-tiles.html", "look-sentence.html"];
const read = (f) => readFileSync(new URL(`../site/${f}`, import.meta.url), "utf8");

test("each look marks its numbers as sample and shows the empty state", () => {
	for (const f of looks) {
		const html = read(f);
		assert.match(html, /Sample numbers[^<]*not real/, f);
		assert.match(html, /not enough data yet/, f);
		assert.match(html, /people who chose to share/, f);
	}
});

test("the preview serves the index and refuses a path outside the site", async () => {
	assert.ok(resolve("/../package.json").includes("/site/"));
	const server = serve(0);
	await new Promise((r) => server.once("listening", r));
	const base = `http://127.0.0.1:${server.address().port}`;
	for (const f of ["/", ...looks.map((l) => `/${l}`)]) assert.equal((await fetch(base + f)).status, 200, f);
	assert.equal((await fetch(`${base}/nope.html`)).status, 404);
	server.close();
});

test("the grouped ledger look shortens numbers and keeps the sample and empty states", () => {
	const html = read("look-ledger-v2.html");
	assert.match(html, /Sample numbers[^<]*not real/);
	assert.match(html, /not enough data yet/);
	assert.match(html, /people who chose to share/);
	for (const g of ["Reach", "Activity", "Scale"]) assert.match(html, new RegExp(`<h2[^>]*>${g}<`));
	assert.match(html, />1\.2k</);
	assert.match(html, />45\.7k</);
	assert.match(html, />1\.3M</);
	assert.doesNotMatch(html, /\d,\d{3}/);
});
