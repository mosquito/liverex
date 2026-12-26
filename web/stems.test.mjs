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

test('keep the length and the start in lossy files', async (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'stems-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const length = 97234;
  const pcm = Buffer.alloc(length * 3);
  for (let i = 24000; i < 28000; i++)
    pcm.writeIntLE(Math.round(4e6 * Math.exp((24000 - i) / 2000) * Math.cos((i - 24000) / 17)), i * 3, 3);
  const input = ['-f', 's24le', '-ac', '1', '-ar', '48000', '-i', 'pipe:0', '-c:a', 'wavpack'];
  execFileSync('ffmpeg', ['-v', 'error', ...input, join(dir, 'in.wv')], { input: pcm });
  const plan = {
    channels: 1,
    rate: 48000,
    bits: 24,
    length,
    tracks: [{ indices: [0], name: 'Test' }],
    blocks: [{ path: 'in.wv', skip: 0, count: length, offset: 0, armed: [] }],
  };
  await assert.rejects(stems(dir, dir, plan, 'Opus', undefined, undefined, 100));
  for (const [codec, file] of [
    ['Opus', '01 Test.opus'],
    ['Vorbis', '01 Test.ogg'],
    ['AAC', '01 Test.m4a'],
  ]) {
    await stems(dir, dir, plan, codec, undefined, undefined, 128);
    const sound = execFileSync('ffmpeg', ['-v', 'error', '-i', join(dir, file), '-f', 's24le', 'pipe:1']);
    // Older versions of FFmpeg return the last AAC block in full.
    const tail = sound.length / 3 - length;
    assert.ok(tail >= 0 && tail < (codec === 'AAC' ? 1024 : 1), `${codec} ${tail}`);
    const match = (shift) => {
      let sum = 0;
      for (let i = 24000; i < 28000; i++) sum += pcm.readIntLE(i * 3, 3) * sound.readIntLE((i + shift) * 3, 3);
      return sum;
    };
    for (let shift = -50; shift <= 50; shift++) assert.ok(match(shift) <= match(0), `${codec} ${shift}`);
  }
});

import { readFileSync, writeFileSync } from 'node:fs';
import { timeline } from './timeline.mjs';
import { writeRpp } from './rpp.mjs';
test(
  'render the right input from the take offset in REAPER',
  { skip: !process.env.LIVEREX_TEST_REAPER },
  (t) => {
    const dir = mkdtempSync(join(tmpdir(), 'lr-reaper-'));
    t.after(() => rmSync(dir, { recursive: true, force: true }));
    const frames = 48000;
    const pcm = Buffer.alloc(frames * 6);
    for (let i = 0; i < frames; i++) {
      pcm.writeIntLE(-i * 32, 6 * i, 3);
      pcm.writeIntLE(i * 64, 6 * i + 3, 3);
    }
    execFileSync(
      'ffmpeg',
      [
        '-v',
        'error',
        '-f',
        's24le',
        '-ac',
        '2',
        '-ar',
        '48000',
        '-i',
        'pipe:0',
        '-c:a',
        'wavpack',
        join(dir, 'input.wv'),
      ],
      { input: pcm },
    );
    const data = [
      { partner: 1, arm: false, pairLabel: { preset: 'Bass', suffix: '$NUM' } },
      { partner: 0, arm: true },
    ];
    const raw = timeline(
      {
        channels: 2,
        frames,
        rate: 48000,
        takes: [{ start: 12000, end: 36000 }],
        segments: [{ path: 'input.wv', start_frame: 0, frame_count: frames }],
        events: [
          { kind: 'channel.set', data, frame: 0 },
          { kind: 'marker.add', frame: 12500 },
          { kind: 'metro', frame: 18000, data: { bpm: 145, metro: { signature: '11/16' } } },
        ],
      },
      true,
    );
    writeRpp(dir, raw, []);
    const path = join(dir, 'session.rpp'),
      ini = join(dir, 'reaper.ini');
    writeFileSync(ini, `[REAPER]\nvstpath=${dir}\nvstpath64=${dir}\nclappath=${dir}\n`);
    const rpp = readFileSync(path, 'utf8');
    for (const [name, text] of [
      ['take', rpp],
      [
        'extended',
        rpp
          .replace('POSITION 0.2500000000', 'POSITION 0')
          .replace('SOFFS 0.2500000000', 'SOFFS 0')
          .replace('LENGTH 0.5000000000', 'LENGTH 0.7500000000'),
      ],
    ]) {
      writeFileSync(
        path,
        text.replace(
          '  TIMELOCKMODE',
          `  RENDER_FILE "${dir}"\n  RENDER_PATTERN "${name}"\n  RENDER_RANGE 0 0 1 0 1000\n  RENDER_SRATE 48000\n  TIMELOCKMODE`,
        ),
      );
      execFileSync(
        process.env.LIVEREX_TEST_REAPER,
        ['-newinst', '-nosplash', '-ignoreerrors', '-cfgfile', ini, '-renderproject', path],
        { cwd: dir, timeout: 120000, maxBuffer: 1048576 },
      );
      const result = execFileSync('ffmpeg', [
        '-v',
        'error',
        '-i',
        join(dir, name + '.wav'),
        '-f',
        's24le',
        'pipe:1',
      ]);
      for (const frame of [6000, 15000, 24000, 30000]) {
        const expected = frame < 12000 && name === 'take' ? 0 : frame * 64;
        assert(Math.abs(result.readIntLE(frame * 6, 3)) < 512);
        const right = result.readIntLE(frame * 6 + 3, 3);
        assert(Math.abs(right - expected) < 512, `${name} frame ${frame}: ${right}, expected ${expected}`);
      }
    }
  },
);
