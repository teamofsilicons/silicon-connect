// node --test lab/mcp-to-cli/test.mjs
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { after, before, test } from 'node:test';
import { fileURLToPath } from 'node:url';

const dir = path.dirname(fileURLToPath(import.meta.url));
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'tap-test-'));
const tap = (...args) => {
  const r = spawnSync(process.execPath, [path.join(dir, 'tap.mjs'), ...args], { encoding: 'utf8', env: { ...process.env, TAP_HOME: home }, input: '{"text":"from stdin"}' });
  return { code: r.status, out: r.stdout.trim(), err: r.stderr.trim() };
};

// local/remote are legacy (handshake) servers over stdio/HTTP; mlocal/mremote are stateless 2026-07-28 ones.
const fixture = path.join(dir, 'fixture.mjs');
const servers = [];
let server;
async function serve(...flags) {
  const p = spawn(process.execPath, [fixture, '--http', ...flags], { stdio: ['ignore', 'pipe', 'inherit'] });
  servers.push(p);
  return [p, `http://127.0.0.1:${await new Promise((resolve) => p.stdout.once('data', (d) => resolve(String(d).trim())))}`];
}
before(async () => {
  let url;
  [server, url] = await serve();
  assert.equal(tap('add', 'local', '--', process.execPath, fixture).code, 0);
  assert.equal(tap('add', 'remote', url).code, 0);
  assert.equal(tap('add', 'mlocal', '--', process.execPath, fixture, '--modern').code, 0);
  assert.equal(tap('add', 'mremote', (await serve('--modern'))[1]).code, 0);
});
after(() => { servers.forEach((p) => p.kill()); fs.rmSync(home, { recursive: true }); });

test('each server is recognised as stateless or handshake', () => {
  assert.match(tap('local').out, /handshake MCP/);
  assert.match(tap('remote').out, /handshake MCP/);
  assert.match(tap('mlocal').out, /stateless MCP/);
  assert.match(tap('mremote').out, /stateless MCP/);
});

test('stateless servers are called with one message and no handshake', () => {
  assert.equal(tap('mlocal', 'stats').out, '0');
  assert.equal(tap('mremote', 'stats').out, '0');
  assert.equal(tap('mremote', 'slow').out, 'done');
});

test('stateless http: marked inputs are mirrored into headers, encoded when not plain ASCII', () => {
  for (const region of ['us-west1', 'Zürich 世界']) {
    const r = tap('mremote', 'echo-text', '--text', 'x', '--region', region, '--json');
    assert.equal(r.code, 0, r.err);
    assert.equal(JSON.parse(r.out).region, region);
  }
});

test('index help: paged tool list, shared prefix dropped, first sentence only', () => {
  const { out } = tap('local');
  assert.match(out, /local: 4 commands/);
  assert.match(out, /^ {2}echo-text {2}Echo text back\.$/m);
  assert.doesNotMatch(out, /demo|Second sentence/);
});

test('command help lists flags from the schema', () => {
  const { out } = tap('local', 'echo-text', '--help');
  assert.match(out, /Usage: tap local echo-text --text <string> \[--times <integer>\] \[--shout\] \[--mode <plain\|fancy>\] \[--tags <string\.\.\.>\] \[--meta <json>\] \[--region <string>\]/);
  assert.match(out, /--text <string>\s+required\. What to say/);
  assert.match(out, /Server hints: read-only/);
});

test('flags become typed arguments', () => {
  const { out, code } = tap('local', 'echo-text', '--text', 'hi', '--times=3', '--shout', '--mode', 'fancy', '--tags', 'a', '--tags', 'b', '--meta', '{"k":1}', '--json');
  assert.equal(code, 0);
  assert.deepEqual(JSON.parse(out), { text: 'hi', times: 3, shout: true, mode: 'fancy', tags: ['a', 'b'], meta: { k: 1 } });
});

test('--no-flag, JSON arrays, --args from stdin with flags on top', () => {
  assert.deepEqual(JSON.parse(tap('local', 'echo-text', '--text', 'x', '--no-shout', '--tags', '["a","b"]').out), { text: 'x', shout: false, tags: ['a', 'b'] });
  assert.deepEqual(JSON.parse(tap('local', 'echo-text', '--args', '-', '--times', '2').out), { text: 'from stdin', times: 2 });
});

test('bad input is caught locally with exit code 2', () => {
  for (const [args, message] of [
    [['echo-text'], /missing required --text\nUsage:/],
    [['echo-text', '--text', 'x', '--times', 'two'], /--times expects integer/],
    [['echo-text', '--text', 'x', '--times', '1.5'], /whole number/],
    [['echo-text', '--text', 'x', '--mode', 'loud'], /must be one of: plain, fancy/],
    [['echo-text', '--text', 'x', '--nope', '1'], /unknown flag --nope\. This command takes: --text --times/],
    [['echo'], /Did you mean: echo-text\?/],
  ]) {
    const r = tap('local', ...args);
    assert.equal(r.code, 2, args.join(' '));
    assert.match(r.err, message);
  }
});

test('a tool error goes to stderr with exit code 1', () => {
  assert.deepEqual(tap('local', 'fail'), { code: 1, out: '', err: 'it broke' });
});

test('http: the session is reused, so later calls skip the handshake', () => {
  tap('remote', 'echo-text', '--text', 'a');
  tap('remote', 'echo-text', '--text', 'b');
  assert.equal(tap('remote', 'stats').out, '1');
});

test('http: a lost session is recovered with one new handshake', () => {
  const f = path.join(home, 'remote.json');
  fs.writeFileSync(f, JSON.stringify({ ...JSON.parse(fs.readFileSync(f, 'utf8')), sessionId: 'gone' }));
  assert.equal(tap('remote', 'stats').out, '2');
});

test('http: event-stream answers work and progress goes to stderr', () => {
  assert.deepEqual(tap('remote', 'slow'), { code: 0, out: 'done', err: 'progress 1/2' });
});

test('the installed shim runs as a command of its own', () => {
  const r = spawnSync(path.join(home, 'bin', 'local'), ['echo-text', '--help'], { encoding: 'utf8' });
  assert.match(r.stdout, /^Usage: local echo-text --text <string>/);
});

test('skill reference names every command', () => {
  const { out } = tap('skill', 'local');
  assert.match(out, /^name: local$/m);
  assert.match(out, /- `echo-text --text <string> \[--times <integer>\]/);
});

test('unreachable server exits 3', () => {
  server.kill();
  const r = tap('remote', 'stats');
  assert.equal(r.code, 3);
  assert.match(r.err, /cannot reach/);
});
