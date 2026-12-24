import { timingSafeEqual } from 'node:crypto';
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

export function authorized(header, secret = password) {
  if (!secret) return true;
  if (!header?.startsWith('Basic ')) return false;
  const supplied = Buffer.from(header.slice(6), 'base64');
  const expected = Buffer.from('liverex:' + secret);
  return supplied.length === expected.length && timingSafeEqual(supplied, expected);
}

export const server = createServer((req, res) => {
  if (!authorized(req.headers.authorization))
    return res.writeHead(401, { 'WWW-Authenticate': 'Basic realm="LiveRex", charset="UTF-8"' }).end();
  const name = files.get(req.url);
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
  verifyClient: ({ origin, req }) =>
    authorized(req.headers.authorization) && allowedOrigin(origin, req.headers.host),
});
