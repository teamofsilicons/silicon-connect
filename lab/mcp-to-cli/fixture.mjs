// A tiny MCP server for tests: stdio by default, Streamable HTTP with `--http`.
// Legacy (handshake) by default and strict about sessions; `--modern` makes it a stateless 2026-07-28 server
// that rejects the handshake and checks the per-request metadata and headers.
import http from 'node:http';
import readline from 'node:readline';

const tools = [
  {
    name: 'demo_echo_text',
    description: 'Echo text back. Second sentence that the index should drop.',
    annotations: { readOnlyHint: true },
    inputSchema: {
      type: 'object',
      required: ['text'],
      properties: {
        text: { type: 'string', description: 'What to say' },
        times: { type: 'integer', default: 1 },
        shout: { type: 'boolean' },
        mode: { enum: ['plain', 'fancy'] },
        tags: { type: 'array', items: { type: 'string' } },
        meta: { type: 'object' },
        region: { type: 'string', 'x-mcp-header': 'Region' },
      },
    },
  },
  { name: 'demo_fail', description: 'Always reports a tool error.', inputSchema: { type: 'object' } },
  { name: 'demo_slow', description: 'Sends progress, then answers.', inputSchema: { type: 'object' } },
  { name: 'demo_stats', description: 'How many handshakes this server has seen.', inputSchema: { type: 'object' } },
];

const modern = process.argv.includes('--modern');
let handshakes = 0;
function handle(m) {
  if (modern) {
    if (m.method === 'initialize') throw new Error('unknown method initialize');
    if (m.params?._meta?.['io.modelcontextprotocol/protocolVersion'] !== '2026-07-28') throw new Error('missing protocol version');
    if (m.method === 'server/discover') return { supportedVersions: ['2026-07-28'], capabilities: { tools: {} }, _meta: { 'io.modelcontextprotocol/serverInfo': { name: 'fixture', version: '2' } } };
  }
  if (m.method === 'initialize') {
    handshakes++;
    return { protocolVersion: m.params.protocolVersion, capabilities: { tools: {} }, serverInfo: { name: 'fixture', version: '1' } };
  }
  if (m.method === 'tools/list') return m.params?.cursor ? { tools: tools.slice(2) } : { tools: tools.slice(0, 2), nextCursor: 'page2' };
  if (m.method === 'tools/call') {
    const a = m.params.arguments;
    if (m.params.name === 'demo_echo_text') return { content: [{ type: 'text', text: JSON.stringify(a) }], structuredContent: a };
    if (m.params.name === 'demo_fail') return { isError: true, content: [{ type: 'text', text: 'it broke' }] };
    if (m.params.name === 'demo_stats') return { content: [{ type: 'text', text: String(handshakes) }] };
    if (m.params.name === 'demo_slow') return { content: [{ type: 'text', text: 'done' }] };
  }
  throw new Error(`no such method ${m.method}`);
}
const answer = (m) => {
  try { return { jsonrpc: '2.0', id: m.id, result: handle(m) }; }
  catch (e) { return { jsonrpc: '2.0', id: m.id, error: { code: -32601, message: e.message } }; }
};

if (process.argv.includes('--http')) {
  const sessions = new Set();
  http.createServer((req, res) => {
    let body = '';
    req.on('data', (d) => (body += d));
    req.on('end', () => {
      const m = JSON.parse(body);
      const sid = req.headers['mcp-session-id'];
      if (modern) {
        const decode = (v = '') => (/^=\?base64\?(.*)\?=$/.exec(v) ? Buffer.from(/^=\?base64\?(.*)\?=$/.exec(v)[1], 'base64').toString() : v);
        const ok = req.headers['mcp-method'] === m.method && req.headers['mcp-protocol-version'] === '2026-07-28'
          && (m.method !== 'tools/call' || (decode(req.headers['mcp-name']) === m.params.name && decode(req.headers['mcp-param-region']) === (m.params.arguments.region ?? '')));
        if (!ok) return res.writeHead(400, { 'content-type': 'application/json' }).end(JSON.stringify({ jsonrpc: '2.0', id: m.id, error: { code: -32020, message: 'Header mismatch' } }));
      } else if (m.method !== 'initialize' && !sessions.has(sid)) return res.writeHead(sid ? 404 : 400).end('no session');
      if (m.id == null) return res.writeHead(202).end();
      const headers = {};
      if (m.method === 'initialize' && !modern) { headers['mcp-session-id'] = `s${sessions.size + 1}`; sessions.add(headers['mcp-session-id']); }
      if (m.params?.name === 'demo_slow') { // answer as an event stream with a progress notification first
        res.writeHead(200, { 'content-type': 'text/event-stream' });
        res.write(`event: message\ndata: ${JSON.stringify({ jsonrpc: '2.0', method: 'notifications/progress', params: { progress: 1, total: 2 } })}\n\n`);
        return res.end(`event: message\ndata: ${JSON.stringify(answer(m))}\n\n`);
      }
      res.writeHead(200, { 'content-type': 'application/json', ...headers }).end(JSON.stringify(answer(m)));
    });
  }).listen(0, '127.0.0.1', function () { console.log(this.address().port); });
} else {
  readline.createInterface({ input: process.stdin }).on('line', (line) => {
    const m = JSON.parse(line);
    if (m.id != null) process.stdout.write(JSON.stringify(answer(m)) + '\n');
  });
}
