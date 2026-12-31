import { createHmac, randomBytes, timingSafeEqual } from 'node:crypto';
import { createServer } from 'node:http';
import { readFileSync } from 'node:fs';
import { WebSocketServer } from 'ws';

const files = new Map([
  ['/', 'index.html'],
  ['/palette.mjs', 'palette.mjs'],
  ['/instruments.mjs', 'instruments.mjs'],
  ['/gate.mjs', 'gate.mjs'],
  ['/recording.mjs', 'recording.mjs'],
  ['/projects.mjs', 'projects.mjs'],
  ['/app.js', 'app.js'],
  ['/style.css', 'style.css'],
]);
const password = process.env.LIVEREX_PASSWORD;
delete process.env.LIVEREX_PASSWORD;
if (process.env.LIVEREX_ORIGIN?.startsWith('http://') && !password)
  throw new Error('Set LIVEREX_PASSWORD for HTTP access');

const key = randomBytes(32);
const sign = (value) => createHmac('sha256', key).update(value).digest('base64url');
const same = (a, b) => a.length === b.length && timingSafeEqual(a, b);

function signedIn(req) {
  if (!password) return true;
  const match = req.headers.cookie?.match(
    /(?:^|;\s*)liverex_session=(\d{13}\.[a-f0-9]{32})\.([\w-]{43})(?:;|$)/,
  );
  if (!match || Number(match[1].slice(0, 13)) <= Date.now()) return false;
  return same(Buffer.from(match[2]), Buffer.from(sign(match[1])));
}

function session(req, res) {
  res.setHeader('Cache-Control', 'no-store');
  if (req.method === 'GET') return res.writeHead(signedIn(req) ? 204 : 401).end();
  if (!password || req.method !== 'POST' || !allowedOrigin(req.headers.origin, req.headers.host))
    return res.writeHead(403).end();
  const chunks = [];
  let size = 0;
  req.on('data', (chunk) => {
    size += chunk.length;
    if (size <= 1024) chunks.push(chunk);
  });
  req.on('end', () => {
    if (size > 1024 || !same(Buffer.concat(chunks), Buffer.from(password))) return res.writeHead(401).end();
    const value = Date.now() + 86400000 + '.' + randomBytes(16).toString('hex');
    const secure = process.env.LIVEREX_ORIGIN?.startsWith('https://') ? '; Secure' : '';
    res.setHeader(
      'Set-Cookie',
      'liverex_session=' +
        value +
        '.' +
        sign(value) +
        '; Path=/; Max-Age=86400; HttpOnly; SameSite=Strict' +
        secure,
    );
    res.writeHead(204).end();
  });
}

// Archives of the demo exports by name, and the way to pack a demo project.
export const archives = new Map();
export const projects = { pack: () => undefined };
export const server = createServer((req, res) => {
  if (req.url === '/session') return session(req, res);
  res.setHeader('Cache-Control', 'no-store');
  const [, kind, file] = req.url.match(/^\/(exports|projects)\/([\w-]+)\.zip$/) ?? [];
  if (file) {
    if (!signedIn(req)) return res.writeHead(401).end();
    const archive = kind === 'exports' ? archives.get(file) : projects.pack(file);
    if (!archive) return res.writeHead(404).end();
    res.writeHead(200, {
      'Content-Type': 'application/zip',
      'Content-Length': archive.length,
      'Content-Disposition': `attachment; filename="${file}.zip"`,
    });
    return res.end(archive);
  }
  const name = files.get(req.url.split('?')[0]);
  if (!name) return res.writeHead(404).end();
  res.setHeader(
    'Content-Type',
    name.endsWith('js') ? 'text/javascript' : name.endsWith('css') ? 'text/css' : 'text/html',
  );
  res.end(readFileSync(new URL(name, import.meta.url)));
});
export function allowedOrigin(
  origin,
  host,
  proxy = process.env.LIVEREX_ORIGIN,
  protectedAccess = !!password,
) {
  if (!proxy && protectedAccess && host && origin === 'http://' + host) return true;
  if (proxy && origin === proxy && (proxy === 'https://' + host || proxy === 'http://' + host)) return true;
  return /^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/.test(host) && origin === 'http://' + host;
}
export const ws = new WebSocketServer({
  server,
  path: '/ws',
  maxPayload: 4096,
  verifyClient: ({ origin, req }) => allowedOrigin(origin, req.headers.host) && signedIn(req),
});
