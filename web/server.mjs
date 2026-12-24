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
export const server = createServer((req, res) => {
  const name = files.get(req.url);
  if (!name) return res.writeHead(404).end();
  res.setHeader(
    'Content-Type',
    name.endsWith('js') ? 'text/javascript' : name.endsWith('css') ? 'text/css' : 'text/html',
  );
  res.end(readFileSync(new URL(name, import.meta.url)));
});
export function allowedOrigin(origin, host, proxy = process.env.LIVEREX_ORIGIN) {
  if (proxy && proxy.startsWith('https://') && origin === proxy && host === proxy.slice(8)) return true;
  return /^(localhost|127\.0\.0\.1|\[::1\])(:\d+)?$/.test(host) && origin === 'http://' + host;
}
export const ws = new WebSocketServer({
  server,
  path: '/ws',
  maxPayload: 4096,
  verifyClient: ({ origin, req }) => allowedOrigin(origin, req.headers.host),
});
