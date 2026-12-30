import test from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const html = readFileSync(new URL('../site/index.html', import.meta.url), 'utf8');
const js = readFileSync(new URL('../site/site.js', import.meta.url), 'utf8');
const tags = (s) => s.match(/<img\b[^>]*>/g) || [];

test('every site image has an alt attribute', () => {
  for (const t of [...tags(html), ...tags(js)]) assert.match(t, /\balt="/, t);
});

test('an image with an empty alt is marked decorative', () => {
  for (const t of [...tags(html), ...tags(js)]) {
    if (/\balt=""/.test(t)) assert.match(t, /role="presentation"/, t);
  }
});
