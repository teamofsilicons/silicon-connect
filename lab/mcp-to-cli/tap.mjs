#!/usr/bin/env node
// tap: use any MCP server as a plain CLI. One file, no dependencies, Node >= 20.
//
//   tap add <name> <url> [--header 'Authorization=Bearer ${TOKEN}']   register a remote server
//   tap add <name> [--env K=V] -- <command> [args...]                 register a local (stdio) server
//   <name> --help | <name> <command> --help | <name> <command> --flag value
//
// The tool list is cached at add time, so help and argument checks never touch the network.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const HOME = process.env.TAP_HOME || path.join(os.homedir(), '.tap');
// MCP has two eras. Since 2026-07-28 it is stateless: every request stands alone and carries its own metadata.
// Before that a client had to open with an initialize handshake. tap speaks both and remembers which one a server uses.
const MODERN = '2026-07-28';
const LEGACY = '2025-11-25';
const META = {
  'io.modelcontextprotocol/protocolVersion': MODERN,
  'io.modelcontextprotocol/clientInfo': { name: 'tap', version: '0.1.0' },
  'io.modelcontextprotocol/clientCapabilities': {},
};
const TIMEOUT = Number(process.env.TAP_TIMEOUT || 120) * 1000;
const RESERVED = ['add', 'rm', 'ls', 'refresh', 'skill'];

// Exit codes: 1 the tool reported an error, 2 bad usage, 3 connection, auth or protocol.
class Fail extends Error {
  constructor(message, code = 2) { super(message); this.code = code; }
}

// ---------- store ----------
const file = (name) => path.join(HOME, `${name}.json`);
function load(name) {
  try { return JSON.parse(fs.readFileSync(file(name), 'utf8')); }
  catch { throw new Fail(`unknown server "${name}". Add it: tap add ${name} <url>   or   tap add ${name} -- <command>`); }
}
function save(s) {
  fs.mkdirSync(HOME, { recursive: true, mode: 0o700 });
  fs.writeFileSync(file(s.name), JSON.stringify(s, null, 1), { mode: 0o600 });
}
// Secrets stay in the environment: "${VAR}" is stored as written and filled in on each call.
const expand = (map = {}) => Object.fromEntries(Object.entries(map).map(([k, v]) => [k, v.replace(/\$\{(\w+)\}/g, (_, n) => {
  if (process.env[n] === undefined) throw new Fail(`environment variable ${n} is not set (needed for ${k})`, 3);
  return process.env[n];
})]));

// ---------- transports ----------
function serverSaid(m) {
  const p = m.params || {};
  if (m.method === 'notifications/progress') console.error(`progress ${p.progress}${p.total ? `/${p.total}` : ''} ${p.message || ''}`.trimEnd());
  if (m.method === 'notifications/message') console.error(`[${p.level}] ${typeof p.data === 'string' ? p.data : JSON.stringify(p.data)}`);
}

function stdio(s) {
  const child = spawn(s.command[0], s.command.slice(1), {
    stdio: ['pipe', 'pipe', process.env.TAP_DEBUG ? 'inherit' : 'ignore'],
    env: { ...process.env, ...expand(s.env) },
  });
  const pending = new Map();
  const failAll = (e) => { for (const p of pending.values()) p.reject(e); pending.clear(); };
  child.on('error', (e) => failAll(Object.assign(new Fail(`cannot start "${s.command.join(' ')}": ${e.message}`, 3), { fatal: true })));
  child.on('exit', (code) => failAll(new Fail(`"${s.command.join(' ')}" exited (code ${code}) before answering. TAP_DEBUG=1 shows its stderr.`, 3)));
  child.stdin.on('error', () => {});
  let buf = '';
  child.stdout.on('data', (d) => {
    buf += d;
    for (let i; (i = buf.indexOf('\n')) >= 0;) {
      const line = buf.slice(0, i).trim();
      buf = buf.slice(i + 1);
      let m;
      try { m = JSON.parse(line); } catch { continue; } // some servers print logs on stdout
      if (m.method && m.id != null) { // a request to us: we only answer ping
        const reply = m.method === 'ping' ? { result: {} } : { error: { code: -32601, message: 'not supported by this CLI client' } };
        child.stdin.write(JSON.stringify({ jsonrpc: '2.0', id: m.id, ...reply }) + '\n');
      } else if (pending.has(m.id)) { pending.get(m.id).resolve(m); pending.delete(m.id); }
      else serverSaid(m);
    }
  });
  return {
    send(msg, timeout = TIMEOUT) {
      child.stdin.write(JSON.stringify(msg) + '\n');
      if (msg.id == null) return;
      return new Promise((resolve, reject) => {
        const timer = setTimeout(() => reject(new Fail(`no answer to ${msg.method} after ${timeout / 1000}s`, 3)), timeout);
        pending.set(msg.id, { resolve: (m) => { clearTimeout(timer); resolve(m); }, reject: (e) => { clearTimeout(timer); reject(e); } });
      });
    },
    close() { child.removeAllListeners('exit'); child.stdin.end(); child.kill(); },
  };
}

// Header values must be plain visible ASCII; anything else travels as =?base64?...?= (spec: Streamable HTTP, value encoding).
const headerValue = (v) => (/^[\x21-\x7E]([\x20-\x7E]*[\x21-\x7E])?$/.test(v) && !/^=\?base64\?.*\?=$/.test(v) ? v : `=?base64?${Buffer.from(v).toString('base64')}?=`);

function http(s) {
  return {
    async send(msg) {
      const headers = { 'content-type': 'application/json', accept: 'application/json, text/event-stream', ...expand(s.headers) };
      if (s.protocolVersion) headers['mcp-protocol-version'] = s.protocolVersion;
      if (s.sessionId) headers['mcp-session-id'] = s.sessionId; // legacy servers only
      if (msg.method) headers['mcp-method'] = msg.method;
      const target = msg.params?.name ?? msg.params?.uri;
      if (target) headers['mcp-name'] = headerValue(target);
      if (msg.method === 'tools/call') {
        // The server may ask for some inputs to be mirrored into headers so gateways can route on them.
        // shortcut: top-level inputs only; the spec also allows nested ones.
        const schema = s.tools?.find((t) => t.name === msg.params.name)?.inputSchema?.properties || {};
        for (const [k, sch] of Object.entries(schema)) {
          if (sch['x-mcp-header'] && msg.params.arguments?.[k] != null) headers[`mcp-param-${sch['x-mcp-header']}`] = headerValue(String(msg.params.arguments[k]));
        }
      }
      let res;
      try { res = await fetch(s.url, { method: 'POST', headers, body: JSON.stringify(msg), signal: AbortSignal.timeout(TIMEOUT) }); }
      catch (e) { throw Object.assign(new Fail(`cannot reach ${s.url}: ${e.cause?.message || e.message}`, 3), { fatal: true }); }
      if (res.status === 401 || res.status === 403) {
        throw Object.assign(new Fail(`${s.url} refused the call (HTTP ${res.status}). Add credentials: tap add ${s.name} ${s.url} --header 'Authorization=Bearer \${TOKEN}'`, 3), { fatal: true });
      }
      if (!res.ok) { // modern servers explain a rejection in a JSON-RPC body; legacy ones often send plain text
        const text = await res.text();
        try { const m = JSON.parse(text); if (m.error) return { ...m, status: res.status }; } catch {}
        return { error: { message: `HTTP ${res.status} from ${s.url}: ${text.slice(0, 300)}` }, status: res.status };
      }
      if (res.headers.get('mcp-session-id')) s.sessionId = res.headers.get('mcp-session-id');
      if (msg.id == null) return;
      if (!(res.headers.get('content-type') || '').includes('text/event-stream')) return res.json();
      let buf = '';
      for await (const chunk of res.body.pipeThrough(new TextDecoderStream())) {
        buf += chunk.replace(/\r\n/g, '\n');
        for (let i; (i = buf.indexOf('\n\n')) >= 0;) {
          const data = buf.slice(0, i).split('\n').filter((l) => l.startsWith('data:')).map((l) => l.slice(5).trimStart()).join('\n');
          buf = buf.slice(i + 2);
          if (!data) continue;
          const m = JSON.parse(data);
          if (m.id === msg.id && !m.method) return m;
          serverSaid(m);
        }
      }
      throw new Fail('the stream closed before the server answered', 3);
    },
    close() {},
  };
}

// ---------- client ----------
function client(s) {
  const t = s.url ? http(s) : stdio(s);
  let id = 0;
  const rpc = async (method, params = {}, timeout) => {
    if (s.era !== 'legacy') params = { ...params, _meta: META };
    const m = await t.send({ jsonrpc: '2.0', id: ++id, method, params }, timeout);
    if (m.error) throw Object.assign(new Fail(`${method} failed: ${m.error.message}`, 3), { status: m.status });
    return m.result;
  };
  const init = async () => { // legacy servers only
    delete s.sessionId;
    delete s.protocolVersion;
    const r = await rpc('initialize', { protocolVersion: LEGACY, capabilities: {}, clientInfo: META['io.modelcontextprotocol/clientInfo'] });
    Object.assign(s, { protocolVersion: r.protocolVersion, server: r.serverInfo, instructions: r.instructions });
    await t.send({ jsonrpc: '2.0', method: 'notifications/initialized' });
  };
  return { rpc, init, close: t.close };
}

async function request(s, method, params) {
  const c = client(s);
  try {
    if (s.era === 'modern') return await c.rpc(method, params); // one message, no handshake
    // shortcut: a legacy HTTP server we already initialized is called directly (1 round trip instead of 3).
    // Only HTTP 400/404 (session gone, nothing ran) falls back to a new handshake, so a tool never runs twice.
    if (s.url && s.protocolVersion) {
      try { return await c.rpc(method, params); }
      catch (e) { if (e.status !== 400 && e.status !== 404) throw e; }
    }
    await c.init();
    if (s.url) save(s);
    return await c.rpc(method, params);
  } finally { c.close(); }
}

// Runs once per `tap add` / `tap refresh`: find the server's era, then cache its tool list.
async function discover(s) {
  delete s.sessionId;
  Object.assign(s, { era: 'modern', protocolVersion: MODERN, tools: [] });
  let c = client(s);
  try {
    try { // probe, as the spec tells dual-era clients to: a modern server answers, anything else is legacy
      const d = await c.rpc('server/discover', {}, 10_000);
      if (!d?.supportedVersions?.includes(MODERN)) throw new Fail('no shared modern version', 3);
      Object.assign(s, { server: d._meta?.['io.modelcontextprotocol/serverInfo'], instructions: d.instructions });
    } catch (e) {
      if (e.fatal) throw e;
      c.close();
      s.era = 'legacy';
      c = client(s); // a new process, so the failed probe cannot confuse a stdio server
      await c.init();
    }
    for (let cursor; ;) {
      const r = await c.rpc('tools/list', cursor ? { cursor } : {});
      s.tools.push(...r.tools);
      if (!(cursor = r.nextCursor)) break;
    }
  } finally { c.close(); }
  save(s);
  const shim = path.join(HOME, 'bin', s.name); // shortcut: assumes no single quote in these paths
  fs.mkdirSync(path.dirname(shim), { recursive: true });
  fs.writeFileSync(shim, `#!/bin/sh\nTAP_HOME='${HOME}' TAP_SHIM=1 exec '${process.execPath}' '${fileURLToPath(import.meta.url)}' '${s.name}' "$@"\n`, { mode: 0o755 });
  return shim;
}

// ---------- schema → command line ----------
const kebab = (x) => x.replace(/([a-z0-9])([A-Z])/g, '$1-$2').replace(/[^A-Za-z0-9]+/g, '-').toLowerCase();
const prog = (s) => (process.env.TAP_SHIM ? s.name : `tap ${s.name}`);
const props = (tool) => tool.inputSchema?.properties || {};
const required = (tool) => tool.inputSchema?.required || [];
const typesOf = (sch) => [].concat(sch.type || (sch.enum ? 'string' : (sch.anyOf || sch.oneOf || []).flatMap((x) => x.type || [])));
const oneLine = (text = '', max = 110) => { const l = text.trim().split(/\n|(?<=\.)\s/)[0]; return l.length > max ? `${l.slice(0, max - 1)}…` : l; };

// Tool name → command name. A prefix every tool shares is dropped (linear_list_issues → list-issues).
function commands(s) {
  const names = s.tools.map((t) => kebab(t.name));
  let cut = 0;
  for (let i = 0; names.length > 1 && (i = names[0].indexOf('-', cut) + 1) > 0 && names.every((n) => n.startsWith(names[0].slice(0, i)));) cut = i;
  return new Map(s.tools.map((t, i) => [names[i].slice(cut), t]));
}

function label(sch) {
  if (sch.enum) return sch.enum.join('|');
  const t = typesOf(sch).filter((x) => x !== 'null');
  if (t[0] === 'array') return `${label(sch.items || {})}...`;
  return t.length && t[0] !== 'object' ? t.join('|') : 'json';
}

function coerce(v, sch, flag) {
  const t = typesOf(sch);
  let out;
  if (t.includes('string')) out = v;
  else if ((t.includes('number') || t.includes('integer')) && v.trim() !== '' && !Number.isNaN(Number(v))) out = Number(v);
  else if (t.includes('boolean') && /^(true|false)$/.test(v)) out = v === 'true';
  else if (t.includes('null') && v === 'null') out = null;
  else {
    try { out = JSON.parse(v); if (t.length && !t.includes('object') && !t.includes('array')) throw 0; }
    catch { if (t.length) throw new Fail(`--${flag} expects ${label(sch)}, got "${v}"`); out = v; }
  }
  if (t.includes('integer') && !t.includes('number') && typeof out === 'number' && !Number.isInteger(out)) throw new Fail(`--${flag} expects a whole number, got "${v}"`);
  if (sch.enum && !sch.enum.includes(out)) throw new Fail(`--${flag} must be one of: ${sch.enum.join(', ')} (got "${v}")`);
  return out;
}

// shortcut: a tool input literally named "json", "args" or "help" is only reachable through --args.
function parse(argv, tool, usage) {
  const p = props(tool);
  const byFlag = new Map(Object.keys(p).map((k) => [kebab(k), k]));
  const args = {};
  const opt = {};
  for (let i = 0; i < argv.length; i++) {
    if (argv[i] === '-h') { opt.help = true; continue; }
    if (!argv[i].startsWith('--')) throw new Fail(`unexpected "${argv[i]}": every value needs a flag.\n${usage}`);
    let [flag, v] = argv[i].slice(2).split(/=(.*)/s);
    if (flag === 'help' || flag === 'json') { opt[flag] = true; continue; }
    if (flag === 'args') { opt.args = v ?? argv[++i]; continue; }
    if (!byFlag.has(flag) && flag.startsWith('no-') && typesOf(p[byFlag.get(flag.slice(3))] || {}).includes('boolean')) { args[byFlag.get(flag.slice(3))] = false; continue; }
    const key = byFlag.get(flag);
    if (!key) throw new Fail(`unknown flag --${flag}. This command takes: ${[...byFlag.keys()].map((f) => `--${f}`).join(' ') || '(no flags)'}`);
    const sch = p[key];
    const t = typesOf(sch);
    if (v === undefined && t.includes('boolean') && !/^(true|false)$/.test(argv[i + 1] ?? '')) { args[key] = true; continue; }
    v ??= argv[++i];
    if (v === undefined) throw new Fail(`--${flag} needs a value (${label(sch)})`);
    if (t.includes('array') && !v.trimStart().startsWith('[')) (args[key] ??= []).push(coerce(v, sch.items || {}, flag)); // repeat the flag for each item
    else args[key] = coerce(v, sch, flag);
  }
  if (opt.args !== undefined) {
    const raw = opt.args === '-' ? fs.readFileSync(0, 'utf8') : opt.args;
    let base;
    try { base = JSON.parse(raw); } catch { throw new Fail('--args expects a JSON object'); }
    Object.assign(base, args);
    Object.assign(args, base);
  }
  if (!opt.help) {
    const missing = required(tool).filter((k) => args[k] === undefined);
    if (missing.length) throw new Fail(`missing required ${missing.map((k) => `--${kebab(k)}`).join(', ')}\n${usage}`);
  }
  return { args, opt };
}

// ---------- help ----------
const signature = (tool) => Object.entries(props(tool))
  .sort(([a], [b]) => required(tool).includes(b) - required(tool).includes(a))
  .map(([k, sch]) => { const f = typesOf(sch).includes('boolean') ? `--${kebab(k)}` : `--${kebab(k)} <${label(sch)}>`; return required(tool).includes(k) ? f : `[${f}]`; })
  .join(' ');

const usageLine = (s, name, tool) => `Usage: ${prog(s)} ${name} ${signature(tool)}`.trimEnd();

function indexHelp(s, cmds) {
  const width = Math.max(...[...cmds.keys()].map((n) => n.length));
  const from = s.url || s.command.join(' ');
  return [
    `${s.name}: ${cmds.size} commands from ${s.server?.title || s.server?.name || 'MCP server'} (${from}, ${s.era === 'modern' ? 'stateless' : 'handshake'} MCP)`,
    '',
    ...[...cmds].map(([n, t]) => `  ${n.padEnd(width)}  ${oneLine(t.description || t.title)}`),
    '',
    `${prog(s)} <command> --help    flags for one command`,
    `${prog(s)} <command> --json    machine-readable result`,
  ].join('\n');
}

function toolHelp(s, name, tool) {
  const rows = Object.entries(props(tool)).sort(([x], [y]) => required(tool).includes(y) - required(tool).includes(x)).map(([k, sch]) => {
    const bits = [required(tool).includes(k) && 'required', sch.default !== undefined && `default ${JSON.stringify(sch.default)}`, sch.description?.trim().replace(/\s+/g, ' ')].filter(Boolean);
    return [typesOf(sch).includes('boolean') ? `--${kebab(k)}` : `--${kebab(k)} <${label(sch)}>`, bits.join('. ')];
  });
  rows.push(['--json', 'print the structured result as JSON'], ['--args <json|->', 'all inputs as one JSON object (- reads stdin)']);
  const width = Math.max(...rows.map((r) => r[0].length));
  const a = tool.annotations || {};
  const hints = [a.readOnlyHint && 'read-only', a.destructiveHint && 'destructive', a.idempotentHint && 'safe to repeat'].filter(Boolean);
  return [
    usageLine(s, name, tool), '',
    (tool.description || tool.title || '').trim(), '',
    'Flags:',
    ...rows.map(([f, d]) => `  ${f.padEnd(width)}  ${d}`),
    ...(hints.length ? ['', `Server hints: ${hints.join(', ')}`] : []),
  ].join('\n');
}

// A reference an agent can load once instead of the full JSON schemas.
function skill(s) {
  const cmds = commands(s);
  return [
    '---', `name: ${s.name}`, `description: ${oneLine(s.instructions || `Command line for ${s.server?.title || s.server?.name || s.name}`, 200)}`, '---', '',
    `# ${s.name}`, '',
    `Run \`${s.name} <command> --flag value\`. Results print as plain text; add \`--json\` for structured data.`,
    `\`${s.name} <command> --help\` shows every flag. Exit code 0 means it worked, 1 the tool reported an error,`,
    '2 the command line was wrong, 3 the server could not be reached or refused the call.', '',
    '## Commands', '',
    ...[...cmds].map(([n, t]) => `- \`${n} ${signature(t)}\`: ${oneLine(t.description || t.title, 160)}`),
  ].join('\n');
}

// ---------- output ----------
function show(result, json) {
  // A modern server may pause a call to ask the user something. This client declares no such ability, so say so plainly.
  if (result.resultType === 'input_required') throw new Fail(`the server needs an answer a command line cannot give: ${JSON.stringify(result.inputRequests)}`, 3);
  const out = result.isError ? console.error : console.log;
  if (json) return out(JSON.stringify(result.structuredContent ?? result, null, 2));
  const content = result.content || [];
  if (!content.length && result.structuredContent) return out(JSON.stringify(result.structuredContent, null, 2));
  content.forEach((c, i) => {
    if (c.type === 'text') return out(c.text);
    if (c.type === 'resource_link') return out(`${c.uri}${c.name ? `  (${c.name})` : ''}`);
    const r = c.type === 'resource' ? c.resource : c;
    if (r.text !== undefined) return out(r.text);
    const blob = r.data ?? r.blob; // binary results go to a file: the path is what a shell can use
    const to = path.join(os.tmpdir(), `tap-${Date.now()}-${i}.${(r.mimeType || 'application/octet-stream').split('/')[1].split(/[+;]/)[0]}`);
    fs.writeFileSync(to, Buffer.from(blob || '', 'base64'));
    out(`[${c.type} saved to ${to}]`);
  });
}

// ---------- commands ----------
async function add([name, ...rest]) {
  if (!/^[a-z][a-z0-9-]*$/.test(name || '') || RESERVED.includes(name)) throw new Fail('usage: tap add <name> <url> [--header K=V]   or   tap add <name> [--env K=V] -- <command> [args...]\n<name> is lowercase letters, digits and dashes.');
  const s = { name };
  const cut = rest.indexOf('--');
  const head = cut < 0 ? rest : rest.slice(0, cut);
  if (cut >= 0) s.command = rest.slice(cut + 1);
  for (let i = 0; i < head.length; i++) {
    if (head[i] === '--header' || head[i] === '--env') {
      const [k, v] = (head[++i] || '').split(/=(.*)/s);
      if (!v) throw new Fail(`${head[i - 1]} expects KEY=VALUE`);
      (s[head[i - 1] === '--env' ? 'env' : 'headers'] ??= {})[k] = v;
    } else if (/^https?:\/\//.test(head[i])) s.url = head[i];
    else throw new Fail(`unexpected "${head[i]}"`);
  }
  if (!s.url === !s.command?.length) throw new Fail('give either a URL or a command after --');
  const shim = await discover(s);
  console.log(`${indexHelp(s, commands(s))}\n\nInstalled ${shim}\nPut ${path.dirname(shim)} on PATH to run it as "${name}".`);
}

// Resources and prompts: the parts of MCP that are not tools. Prefixed with ":" so they never clash with a tool.
async function extra(s, sub, [arg, ...flags]) {
  if (sub === ':resources') return (await request(s, 'resources/list', {})).resources.forEach((r) => console.log(`${r.uri}  ${r.name || ''}  ${oneLine(r.description)}`.trimEnd()));
  if (sub === ':read' && arg) return show({ content: (await request(s, 'resources/read', { uri: arg })).contents.map((resource) => ({ type: 'resource', resource })) });
  if (sub === ':prompts') return (await request(s, 'prompts/list', {})).prompts.forEach((p) => console.log(`${p.name} ${(p.arguments || []).map((a) => (a.required ? `--${a.name} <string>` : `[--${a.name} <string>]`)).join(' ')}  ${oneLine(p.description)}`.trimEnd()));
  if (sub === ':prompt' && arg) {
    const args = Object.fromEntries(flags.map((f, i) => f.startsWith('--') && [f.slice(2), flags[i + 1]]).filter(Boolean));
    return (await request(s, 'prompts/get', { name: arg, arguments: args })).messages.forEach((m) => { console.log(`${m.role}:`); show({ content: [m.content] }); });
  }
  throw new Fail(`usage: ${prog(s)} :resources | :read <uri> | :prompts | :prompt <name> [--arg value]`);
}

async function run(s, [sub, ...rest]) {
  const cmds = commands(s);
  if (!sub || sub === '--help' || sub === '-h') return console.log(indexHelp(s, cmds));
  if (sub.startsWith(':')) return extra(s, sub, rest);
  const name = cmds.has(sub) ? sub : [...cmds].find(([, t]) => t.name === sub)?.[0]; // the raw MCP tool name works too
  if (!name) {
    const close = [...cmds.keys()].filter((n) => sub.split(/[-_]/).some((w) => w.length > 2 && n.includes(w.toLowerCase())));
    throw new Fail(`unknown command "${sub}". ${close.length ? `Did you mean: ${close.join(', ')}?` : `Commands: ${[...cmds.keys()].join(', ')}`}`);
  }
  const tool = cmds.get(name);
  const { args, opt } = parse(rest, tool, usageLine(s, name, tool));
  if (opt.help) return console.log(toolHelp(s, name, tool));
  let result;
  try { result = await request(s, 'tools/call', { name: tool.name, arguments: args }); }
  catch (e) { e.message += `\nIf the server changed its tools, run: tap refresh ${s.name}`; throw e; }
  show(result, opt.json);
  if (result.isError) process.exitCode = 1;
}

async function main([cmd, ...rest]) {
  if (!cmd || cmd === '--help' || cmd === '-h' || cmd === 'ls') {
    const names = fs.existsSync(HOME) ? fs.readdirSync(HOME).filter((f) => f.endsWith('.json')).map((f) => f.slice(0, -5)) : [];
    for (const n of names) { const s = load(n); console.log(`${n.padEnd(16)} ${String(s.tools.length).padStart(3)} commands  ${s.url || s.command.join(' ')}`); }
    return console.log(`${names.length ? '\n' : ''}tap add <name> <url> [--header K=V]      add a remote MCP server\ntap add <name> -- <command> [args...]    add a local MCP server\ntap refresh <name> | tap rm <name> | tap skill <name>\n<name> --help                            what a server can do`);
  }
  if (cmd === 'add') return add(rest);
  if (cmd === 'refresh') { const s = load(rest[0]); await discover(s); return console.log(`${s.name}: ${s.tools.length} commands`); }
  if (cmd === 'rm') { load(rest[0]); fs.rmSync(file(rest[0])); return fs.rmSync(path.join(HOME, 'bin', rest[0]), { force: true }); }
  if (cmd === 'skill') return console.log(skill(load(rest[0])));
  return run(load(cmd), rest);
}

main(process.argv.slice(2)).catch((e) => {
  if (!(e instanceof Fail)) throw e;
  console.error(`error: ${e.message}`);
  process.exitCode = e.code;
});
