import {
  createReadStream,
  createWriteStream,
  mkdirSync,
  mkdtempSync,
  openSync,
  closeSync,
  fsyncSync,
  statSync,
  readdirSync,
} from 'node:fs';
import { dirname, join } from 'node:path';
import { pipeline } from 'node:stream/promises';
import { stems } from './stems.mjs';
import { loadTimeline } from './timeline.mjs';
import { exportMidi } from './midi-export.mjs';
import { deviceFolder } from './projects.mjs';
import { writeRpp } from './rpp.mjs';

const controller = new AbortController();
const { signal } = controller;
process.on('disconnect', () => controller.abort());
let last = -1;
function progress(fraction) {
  const percent = Math.floor(fraction * 100);
  if (percent > last && process.connected) process.send({ progress: (last = percent) });
}
async function run({ dir, dest, job, deviceNames }) {
  const plan = loadTimeline(dir, job.format === 'RPP' || job.raw);
  const out = mkdtempSync(join(dest, job.id + '-' + job.format + '-'));
  if (job.format !== 'STEMS') {
    const files = plan.allSegments.map((s) => s.path);
    const targets = new Map();
    if (job.format === 'Copy') files.unshift('project.sqlite3');
    else {
      // Old projects use numbered folders. Keep the original paths for reads.
      const used = new Set(files.map((file) => file.split('/')[1].toLowerCase()));
      for (const [i, part] of plan.plans.entries()) {
        const name = deviceNames[i];
        if (!name || name === part.device || !/^media\/input-\d+\//.test(part.segments[0]?.path)) continue;
        const folder = deviceFolder(name, used);
        for (const segment of part.segments) {
          const target = 'media/' + folder + '/' + segment.path.split('/')[2];
          targets.set(segment.path, target);
          segment.path = target;
        }
      }
    }
    const total = files.reduce((sum, f) => sum + statSync(join(dir, f)).size, 0);
    let bytes = 0;
    for (const file of files) {
      const target = join(out, targets.get(file) ?? file);
      mkdirSync(dirname(target), { recursive: true });
      const src = createReadStream(join(dir, file));
      src.on('data', (data) => progress((bytes += data.length) / total));
      await pipeline(src, createWriteStream(target, { flags: 'wx', flush: true }), { signal });
    }
  } else {
    for (const [i, part] of plan.plans.entries())
      await stems(dir, out, part, job.codec ?? 'WAV', signal, (f) => progress((i + f) / plan.plans.length));
  }
  if (job.format !== 'Copy') {
    const ports = exportMidi(dir, out, plan, job);
    if (job.format === 'RPP') writeRpp(out, plan, ports, deviceNames);
    for (const file of readdirSync(out, { recursive: true, withFileTypes: true })) {
      signal.throwIfAborted();
      if (!file.isFile()) continue;
      const fd = openSync(join(file.parentPath, file.name), 'r+');
      try {
        fsyncSync(fd);
      } finally {
        closeSync(fd);
      }
    }
  }
  return out;
}
process.on('message', async (msg) => {
  if (msg.cancel) {
    controller.abort();
    return;
  }
  try {
    const path = await run(msg);
    process.send({ path, status: 'Completed' });
  } catch (e) {
    console.error(e.message);
    if (process.connected) process.send({ status: signal.aborted ? 'Canceled' : 'Failed', error: e.message });
  } finally {
    if (process.connected) process.disconnect();
  }
});
