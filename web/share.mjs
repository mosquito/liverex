import { DatabaseSync, backup } from 'node:sqlite';
import { dirname, join, resolve } from 'node:path';
import {
  writeFileSync,
  readFileSync,
  linkSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
} from 'node:fs';

export const validMediaPath = (path) =>
  /^media\/[\p{L}\p{M}\p{N}_-]+\/multitrack-\d{4}-\d\d-\d\d_\d\d-\d\d-\d\d(_\d+)?\.wv$/u.test(path);

// Only the recordings subdirectory is visible to SMB clients.
export function archiveShare(root, url, report) {
  const base = join(realpathSync(root), '.smb');
  const visible = join(base, 'recordings');
  const pending = new Map();
  function revoke(id) {
    pending.delete(id);
    const dir = join(visible, id);
    if (!statSync(dir, { throwIfNoEntry: false })) return;
    try {
      const staging = mkdtempSync(join(base, 'old-'));
      try {
        renameSync(dir, join(staging, 'snapshot'));
      } catch (e) {
        if (e.code !== 'ENOENT') throw e;
      }
      rmSync(staging, { recursive: true });
    } catch (e) {
      report('Cannot remove the archive from SMB');
      throw e;
    }
  }
  if (!url && !statSync(base, { throwIfNoEntry: false })) return;
  if (url && !/^smb:\/\/[a-z0-9._-]+\/recordings$/i.test(url)) throw Error('Invalid SMB address');
  const marker = join(base, 'owner');
  if (!statSync(base, { throwIfNoEntry: false })) {
    mkdirSync(base);
    writeFileSync(marker, 'LiveRex', { flag: 'wx' });
  }
  if (realpathSync(base) !== base || readFileSync(marker, 'utf8') !== 'LiveRex')
    throw Error('Reserved SMB directory');
  mkdirSync(visible, { recursive: true });
  if (realpathSync(visible) !== visible) throw Error('Invalid share directory');
  for (const id of readdirSync(visible)) if (/^\d{4}-\d\d-\d\d_\d\d-\d\d-\d\d$/.test(id)) revoke(id);
  if (!url) return;
  async function publish(project) {
    const { id, incomplete, periods } = project;
    if (incomplete || pending.has(id) || project.share) return;
    const token = Symbol();
    pending.set(id, token);
    let staging, db;
    try {
      const dir = resolve(realpathSync(root), id);
      staging = mkdtempSync(join(base, 'new-'));
      const file = join(dir, 'project.sqlite3');
      if (realpathSync(file) !== file) throw Error('Invalid database path');
      db = new DatabaseSync(file, { readOnly: true });
      if (db.prepare('SELECT status FROM project WHERE id=1').get()?.status !== 'finished') return;
      await backup(db, join(staging, 'project.sqlite3'));
      if (pending.get(id) !== token) return;
      for (const { path } of periods) {
        if (!validMediaPath(path)) throw Error('Invalid media path');
        const src = join(dir, path);
        if (realpathSync(src) !== src || !statSync(src).isFile()) throw Error('Invalid media path');
        mkdirSync(dirname(join(staging, path)), { recursive: true });
        linkSync(src, join(staging, path));
      }
      renameSync(staging, join(visible, id));
      staging = null;
      project.share = url + '/' + id + '/';
    } finally {
      if (pending.get(id) === token) pending.delete(id);
      db?.close();
      if (staging) rmSync(staging, { recursive: true, force: true });
    }
  }
  return { publish, revoke };
}
