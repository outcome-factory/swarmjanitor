import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, existsSync } from "node:fs";

// The old notes that start Shipsheet's feed: each names a feature from before Shipsheet and the release that brought it.
const feed = JSON.parse(readFileSync(new URL("../.shipsheet/feed.json", import.meta.url), "utf8"));
const words = s => s.trim().split(/\s+/).length;

test("the seed feed holds at least 5 notes, each with a title, a sentence and a version", () => {
  assert.ok(feed.entries.length >= 5);
  for (const e of feed.entries) {
    assert.match(e.version, /^0\.1\.\d+$/);
    assert.match(e.date, /^\d{4}-\d\d-\d\d$/);
    assert.ok(words(e.title) >= 2 && words(e.title) <= 6, e.title);
    assert.ok(words(e.sentence) <= 25 && /[.]$/.test(e.sentence), e.sentence);
  }
});

test("titles and sentences are unique, and a picture is a kept .svg of this repository", () => {
  const titles = feed.entries.map(e => e.title.toLowerCase());
  assert.equal(new Set(titles).size, titles.length);
  assert.equal(new Set(feed.entries.map(e => e.sentence)).size, feed.entries.length);
  for (const e of feed.entries.filter(x => x.picture)) {
    const file = e.picture.split("/main/")[1];
    assert.ok(file.startsWith(".github/notes/") && file.endsWith(".svg"), e.picture);
    assert.ok(existsSync(new URL(`../${file}`, import.meta.url)), file);
  }
});
