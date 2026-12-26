import { spawn } from 'node:child_process';
import { join } from 'node:path';
import { once } from 'node:events';
import { extension, validCodec } from './projects.mjs';

function run(args, signal) {
  const child = spawn('ffmpeg', ['-nostdin', '-v', 'error', '-xerror', '-n', ...args], {
    signal,
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  child.stdin.on('error', () => {});
  const done = once(child, 'close').then(([code]) => {
    if (code !== 0) throw new Error('FFmpeg failed. Check source audio and disk space.');
  });
  done.catch(() => {});
  return { child, done };
}

export async function stems(dir, out, plan, codec, signal, progress = () => {}, bitrate = 128) {
  if (!plan.length || !validCodec(codec, plan.bits, bitrate))
    throw new Error('Invalid STEMS format or empty selection');
  const bytes = plan.bits === 32 ? 4 : 3,
    stride = bytes * plan.channels;
  const format = bytes === 4 ? 'f32le' : 's24le';
  const args = ['-f', format, '-ar', String(plan.rate), '-ac', String(plan.channels), '-i', 'pipe:0'];
  for (const [i, t] of plan.tracks.entries()) {
    const name =
      String(i + 1 + (plan.offset ?? 0)).padStart(2, '0') +
      ' ' +
      t.name.replace(/[\\/:*?"<>|\x00-\x1f]/g, '_');
    t.file = name + '.' + extension(codec);
    const [a, b] = t.indices;
    args.push(
      '-map',
      '0:a',
      '-af',
      b === undefined ? 'pan=mono|c0=c' + a : 'pan=stereo|c0=c' + a + '|c1=c' + b,
      '-c:a',
    );
    const rate = bitrate * t.indices.length + 'k';
    if (codec === 'WAV') args.push('pcm_' + format, '-rf64', 'auto');
    else if (codec === 'Opus') args.push('libopus', '-vbr', 'on', '-ar', '48000', '-b:a', rate);
    else if (codec === 'Vorbis')
      args.push('libvorbis', '-ar', plan.rate === 44100 ? '44100' : '48000', '-b:a', rate);
    else if (codec === 'ALAC') args.push('alac');
    else if (codec === 'AAC') args.push('aac', '-ar', String(Math.min(plan.rate, 96000)), '-b:a', rate);
    else args.push('flac', '-frame_size', '4096');
    args.push(join(out, t.file));
  }
  const encoder = run(args, signal);
  let reader,
    path,
    chunk = Buffer.alloc(0),
    frame = 0;
  async function close() {
    if (!reader) return;
    while (!(await reader.iterator.next()).done) {}
    await reader.done;
    reader = null;
  }
  try {
    for (const block of plan.blocks) {
      if (block.path && block.path !== path) {
        await close();
        path = block.path;
        reader = run(['-i', join(dir, path), '-map', '0:a', '-f', format, 'pipe:1'], signal);
        reader.iterator = reader.child.stdout[Symbol.asyncIterator]();
        frame = 0;
        chunk = Buffer.alloc(0);
      }
      let pos = 0;
      const mute = block.armed.flatMap((on, i) => (on ? [] : [i]));
      while (pos < block.count) {
        signal?.throwIfAborted();
        let count = Math.min(4096, block.count - pos),
          buf;
        if (!block.path) buf = Buffer.alloc(count * stride);
        else {
          while (chunk.length < stride) {
            const next = await reader.iterator.next();
            if (next.done) throw new Error('Segment is shorter than its frame count');
            chunk = chunk.length ? Buffer.concat([chunk, next.value]) : next.value;
          }
          const available = Math.floor(chunk.length / stride);
          if (frame < block.skip) {
            const skip = Math.min(block.skip - frame, available);
            chunk = chunk.subarray(skip * stride);
            frame += skip;
            continue;
          }
          count = Math.min(count, available);
          buf = chunk.subarray(0, count * stride);
          chunk = chunk.subarray(buf.length);
          frame += count;
          for (const channel of mute)
            for (let p = channel * bytes; p < buf.length; p += stride) buf.fill(0, p, p + bytes);
        }
        const sink = encoder.child.stdin;
        if (sink.destroyed) throw new Error('Encoder stopped');
        if (!sink.write(buf)) await once(sink, 'drain', { signal });
        pos += count;
        progress((block.offset + pos) / plan.length);
      }
    }
    encoder.child.stdin.end();
    await encoder.done;
    await close();
  } finally {
    reader?.child.stdout.destroy();
    reader?.child.kill('SIGKILL');
    if (encoder.child.exitCode === null) encoder.child.kill();
  }
}
