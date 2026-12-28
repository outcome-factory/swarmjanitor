// The README is the page a new visitor reads. It leads with what the tool does and never touches, every link in it and
// in the guides resolves, and it no longer tells the move from the two archived tools.

import assert from "node:assert/strict";
import { existsSync, readFileSync, readdirSync } from "node:fs";
import { dirname, join } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { draw } from "../scripts/readme-judge.mjs";

const root = fileURLToPath(new URL("..", import.meta.url));
const read = (p) => readFileSync(join(root, p), "utf8");
const pages = ["README.md", "AGENTS.md", ".github/CONTRIBUTING.md", ...readdirSync(join(root, "docs")).filter((f) => f.endsWith(".md")).map((f) => `docs/${f}`)];

// GitHub's anchor for a heading: lower case, punctuation gone, spaces to hyphens.
const slug = (h) => h.trim().toLowerCase().replace(/[^\p{L}\p{N} _-]/gu, "").replace(/ /g, "-");
const anchorsOf = (text) => new Set([...text.matchAll(/^#{1,6} (.+)$/gm)].map((m) => slug(m[1])));

test("the README opens with the tagline, picture, features, fit and security, in readmerlin's order", () => {
	const readme = read("README.md");
	const headings = [...readme.matchAll(/^## (.+)$/gm)].map((m) => m[1]);
	assert.deepEqual(headings, ["Features", "Fit", "Security and limits"]);
	assert.match(readme.split("## ")[0], /Keeps a Mac fast and its disk free while many coding agents work/);
	assert.match(readme.split("## ")[0], /assets\/readme\/window-light\.png/);
	assert.ok(!existsSync(join(root, "docs/images/menu-bar-window.png")), "the drawn window picture is gone");
});

test("the judge picture in the rules guide is the one its spec draws", () => {
	assert.equal(draw(JSON.parse(read("docs/images/judge.json"))), read("docs/images/judge.svg"));
});

test("the README names no archived tool", () => {
	const readme = read("README.md");
	for (const word of ["Virama", "Trash Panda", "trash-panda"]) assert.ok(!readme.includes(word), word);
});

test("every relative link and anchor in the README, AGENTS.md and the guides resolves", () => {
	for (const page of pages) {
		const text = read(page);
		for (const m of text.matchAll(/\]\((?!https?:|mailto:)([^)\s]+)\)|(?:src|href)="(?!https?:)([^"#]+)"/g)) {
			const [target, anchor] = (m[1] ?? m[2]).split("#");
			const file = target ? join(root, dirname(page), target) : join(root, page);
			assert.ok(existsSync(file), `${page} links to ${target}, which is missing`);
			if (anchor && file.endsWith(".md")) assert.ok(anchorsOf(readFileSync(file, "utf8")).has(anchor), `${page} links to #${anchor}, which is no heading of ${target || page}`);
		}
	}
});
