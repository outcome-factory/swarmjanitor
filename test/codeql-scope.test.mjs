import { test } from 'node:test';
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const yml = readFileSync(new URL('../.github/workflows/codeql.yml', import.meta.url), 'utf8');

test('codeql runs weekly and on every pull request', () => {
  assert.match(yml, /^on:\n {2}pull_request:\n {2}schedule:\n {4}- cron:/m);
});

test('swift is picked only for mac/, its workflow or a non pull request run', () => {
  assert.match(yml, /\[ "\$EVENT" != pull_request \]/);
  assert.match(yml, /\^\(mac\/\|\\\.github\/workflows\/codeql\\\.yml\$\)/);
});

test('the matrix is built by the scope job and holds javascript and rust always', () => {
  assert.match(yml, /matrix: \$\{\{ fromJSON\(needs\.scope\.outputs\.matrix\) \}\}/);
  assert.doesNotMatch(yml, /- \{language: swift/);
  assert.match(yml, /javascript-typescript[^]*"language":"rust"/);
});
