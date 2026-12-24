import { DatabaseSync } from 'node:sqlite';
import { writeFileSync } from 'node:fs';
import { join } from 'node:path';

function variable(n) {
  if (n < 0 || n > 0xfffffff) throw new Error('Invalid MIDI interval');
  const bytes = [n & 127];
  while ((n >>>= 7)) bytes.unshift(128 | (n & 127));
  return bytes;
}

export function mapEvents(plan, events, carry = false) {
  const result = [];
  let i = 0;
  for (const { start, end, offset } of plan.spans) {
    while (events[i]?.frame < start) i++;
    if (carry && i && events[i]?.frame !== start) result.push({ ...events[i - 1], frame: offset });
    while (events[i]?.frame < end) {
      const e = events[i++];
      result.push({ ...e, frame: offset + e.frame - start });
    }
  }
  return result;
}

export function midiFile(plan, events) {
  const ppq = 9600;
  let previous = 0,
    ticks = 0,
    written = 0,
    tempo = 500000;
  const chunks = [];
  function append(tick, bytes) {
    let delta = tick - written;
    while (delta > 0xfffffff) {
      chunks.push(Buffer.from([255, 255, 255, 127, 255, 1, 0]));
      delta -= 0xfffffff;
    }
    chunks.push(Buffer.from(variable(delta)), Buffer.from(bytes));
    written = tick;
  }
  for (const e of [...events, { frame: plan.length, end: true }]) {
    ticks += ((e.frame - previous) * ppq * 1e6) / (plan.rate * tempo);
    previous = e.frame;
    const tick = Math.round(ticks);
    if (e.end) append(tick, [255, 47, 0]);
    else if (e.kind === 'metro') {
      const [beats, unit] = e.data.metro.signature.split('/').map(Number);
      tempo = Math.round(6e7 / e.data.bpm);
      append(tick, [255, 81, 3, tempo >> 16, tempo >> 8, tempo]);
      append(tick, [255, 88, 4, beats, Math.log2(unit), 24, 8]);
      const text = Buffer.from(e.data.click ? 'Click on' : 'Click off');
      append(tick, [255, 1, ...variable(text.length), ...text]);
    } else if (e.kind === 'marker.add') {
      const text = Buffer.from('Marker ' + e.number);
      append(tick, [255, 6, ...variable(text.length), ...text]);
    } else if (e.message?.length) {
      const m = e.message;
      if (m[0] < 240) append(tick, m);
      else if (m[0] === 240) append(tick, [240, ...variable(m.length - 1), ...m.slice(1)]);
      else append(tick, [247, ...variable(m.length), ...m]);
    }
  }
  const header = Buffer.from('4d546864000000060000000100004d54726b00000000', 'hex');
  header.writeUInt16BE(ppq, 12);
  const track = Buffer.concat(chunks);
  header.writeUInt32BE(track.length, 18);
  return Buffer.concat([header, track]);
}

export function exportMidi(dir, out, plan, options) {
  const db = new DatabaseSync(join(dir, 'project.sqlite3'), { readOnly: true });
  const files = [];
  try {
    const tempo = mapEvents(
      plan,
      plan.events.filter((e) => e.kind === 'metro'),
      true,
    );
    function save(file, events) {
      writeFileSync(
        join(out, file),
        midiFile(
          plan,
          [...tempo, ...events].sort((a, b) => a.frame - b.frame),
        ),
        { flag: 'wx' },
      );
    }
    if (options.metronome) save('metronome.mid', []);
    if (options.markers) {
      const points = plan.events
        .filter((e) => e.kind === 'marker.add')
        .map((e, i) => ({ ...e, number: i + 1 }));
      save('markers.mid', mapEvents(plan, points));
    }
    if (db.prepare("SELECT 1 FROM sqlite_master WHERE name='midi'").get()) {
      const ports = db.prepare('SELECT DISTINCT port FROM midi ORDER BY port').all();
      for (const { port } of ports) {
        const events = db.prepare('SELECT frame,message FROM midi WHERE port=? ORDER BY frame,id').all(port);
        const file = 'MIDI ' + String(files.length + 1).padStart(2, '0') + '.mid';
        save(file, mapEvents(plan, events));
        files.push({ file, port });
      }
    }
    return files;
  } finally {
    db.close();
  }
}
