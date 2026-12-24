import { test } from 'node:test';
import assert from 'node:assert/strict';
import { mkdtempSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { execFileSync } from 'node:child_process';
import { stems } from './stems.mjs';

test('preserve PCM frames, cuts, gaps and per-channel silence', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'stems-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const pcm = Buffer.alloc(18 * 3 * 4096);
  for (let i = 0; i < pcm.length / 3; i++) pcm.writeIntLE(i + 1, i * 3, 3);
  execFileSync(
    'ffmpeg',
    [
      '-v',
      'error',
      '-f',
      's24le',
      '-ac',
      '18',
      '-ar',
      '48000',
      '-i',
      'pipe:0',
      '-c:a',
      'wavpack',
      join(dir, 'in.wv'),
    ],
    { input: pcm },
  );
  const plan = {
    channels: 18,
    rate: 48000,
    bits: 24,
    length: 5,
    tracks: [
      { indices: [0, 1], name: 'Test' },
      { indices: [17], name: 'Last' },
    ],
    blocks: [
      { path: 'in.wv', skip: 1, count: 2, offset: 0, armed: [true, false] },
      { path: null, count: 1, offset: 2, armed: [] },
      { path: 'in.wv', skip: 8, count: 2, offset: 3, armed: [] },
    ],
  };
  for (const codec of ['WAV', 'FLAC']) {
    await stems(dir, dir, plan, codec);
    const read = (i) => {
      const buf = execFileSync('ffmpeg', [
        '-v',
        'error',
        '-i',
        join(dir, plan.tracks[i].file),
        '-f',
        's24le',
        'pipe:1',
      ]);
      return Array.from({ length: buf.length / 3 }, (_, n) => buf.readIntLE(3 * n, 3));
    };
    assert.deepEqual(read(0), [19, 0, 37, 0, 0, 0, 145, 146, 163, 164]);
    assert.deepEqual(read(1), [36, 54, 0, 162, 180]);
  }
});
