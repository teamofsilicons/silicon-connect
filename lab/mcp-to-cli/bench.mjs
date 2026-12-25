// node bench.mjs: what an agent has to read, MCP schema versus the CLI's own help. Tokens are estimated as characters / 4.
import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';

const home = process.env.TAP_HOME || path.join(os.homedir(), '.tap');
const tap = (...a) => execFileSync(process.execPath, [new URL('tap.mjs', import.meta.url).pathname, ...a], { encoding: 'utf8' });
const tok = (text) => Math.round(text.length / 4);
const ms = (fn, n = 5) => { const t = []; for (let i = 0; i < n; i++) { const s = performance.now(); fn(); t.push(performance.now() - s); } return Math.round(t.sort((a, b) => a - b)[n >> 1]); };

console.log('server      tools  schema-tok  index-tok  skill-tok  help-ms');
for (const f of fs.readdirSync(home).filter((x) => x.endsWith('.json'))) {
  const s = JSON.parse(fs.readFileSync(path.join(home, f), 'utf8'));
  const row = [s.tools.length, tok(JSON.stringify(s.tools)), tok(tap(s.name)), tok(tap('skill', s.name)), ms(() => tap(s.name))];
  console.log(s.name.padEnd(12) + row.map((v) => String(v).padStart(9)).join(' '));
}
