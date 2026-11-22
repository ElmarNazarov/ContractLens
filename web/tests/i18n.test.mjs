import { test } from "node:test";
import assert from "node:assert/strict";
import { readFileSync, readdirSync, statSync } from "node:fs";
import { join } from "node:path";

const messages = JSON.parse(readFileSync(new URL("../lib/messages.json", import.meta.url)));

test("en and ru catalogues have the same keys", () => {
  assert.deepEqual(Object.keys(messages.en).sort(), Object.keys(messages.ru).sort());
  for (const [k, v] of Object.entries(messages.ru)) assert.ok(v.trim().length > 0, k);
});

test("every t() key used in the app exists", () => {
  const files = [];
  const walk = (d) => { for (const f of readdirSync(d)) { const p = join(d, f); statSync(p).isDirectory() ? walk(p) : /\.tsx?$/.test(p) && files.push(p); } };
  walk(new URL("../app", import.meta.url).pathname.replace(/^\/([A-Za-z]:)/, "$1"));
  for (const f of files) {
    for (const m of readFileSync(f, "utf8").matchAll(/\bt\("([a-zA-Z.]+)"\)/g)) assert.ok(m[1] in messages.en, `${f}: ${m[1]}`);
  }
});
