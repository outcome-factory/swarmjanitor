import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync } from "node:fs";
import { serve, resolve } from "../scripts/preview.mjs";

const read = (f) => readFileSync(new URL(`../site/${f}`, import.meta.url), "utf8");

test("the page groups impact first, says where the numbers come from and starts in the empty state", () => {
	const html = read("index.html");
	assert.match(html, /people who chose to share/);
	assert.ok(html.indexOf("GB cleared") < html.indexOf("<h2>Reach</h2>"));
	for (const g of ["Reach", "Activity", "Scale"]) assert.match(html, new RegExp(`<h2>${g}<`));
	for (const k of ["gb", "agents", "spells", "installs", "users", "runs", "fleet"]) assert.match(html, new RegExp(`data-n="${k}"`));
	assert.doesNotMatch(html, />\s*0\s*</);
	assert.match(read("numbers.mjs"), /products\/swarmjanitor\.json\?ref=footfall/);
});

test("the preview serves the site and refuses a path outside it", async () => {
	assert.ok(resolve("/../package.json").includes("/site/"));
	const server = serve(0);
	await new Promise((r) => server.once("listening", r));
	const base = `http://127.0.0.1:${server.address().port}`;
	for (const f of ["/", "/style.css", "/numbers.mjs", "/mark.webp"]) assert.equal((await fetch(base + f)).status, 200, f);
	assert.equal((await fetch(`${base}/nope.html`)).status, 404);
	server.close();
});
