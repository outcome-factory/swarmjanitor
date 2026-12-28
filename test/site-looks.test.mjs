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
