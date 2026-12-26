import { DatabaseSync } from 'node:sqlite';
import { join } from 'node:path';
import { defaults } from './channels.mjs';
import { title } from './palette.mjs';

export function loadTimeline(dir, raw) {
  const db = new DatabaseSync(join(dir, 'project.sqlite3'), { readOnly: true });
  try {
    db.exec('BEGIN');
    const project = db.prepare("SELECT * FROM project WHERE status='finished'").get();
    if (!project) throw new Error('Finish the project before export');
    const segments = db.prepare('SELECT * FROM segments ORDER BY id').all();
    const takes = db.prepare('SELECT start_frame AS start,end_frame AS end FROM takes ORDER BY id').all();
    const events = db.prepare("SELECT 1 FROM sqlite_master WHERE name='events'").get()
      ? db
          .prepare('SELECT * FROM events ORDER BY frame,id')
          .all()
          .map((e) => ({ ...e, data: JSON.parse(e.data) }))
          // Older recordings marked an overrun by a marker with a count.
          .map((e) => (e.kind === 'marker.add' && e.data?.dropout ? { ...e, kind: 'gap' } : e))
      : [];
    for (const e of events)
      if (e.kind === 'capture.start' || e.kind === 'precision') project.bits = Math.max(project.bits, e.data);
    // A precision change splits files without a break in capture.
    const rotations = new Set(events.filter((e) => e.kind === 'precision').map((e) => e.segment));
    let end = project.frames;
    for (let i = segments.length - 1; i >= 0; i--) {
      const segment = segments[i];
      if (segment.device === project.device) {
        if (!rotations.has(segment.id)) end = segment.start_frame;
      } else segment.frame_count = Math.max(0, Math.min(segment.frame_count, end - segment.start_frame));
    }
    const extra = events.findLast((e) => e.kind === 'inputs')?.data ?? [];
    let offset = 0;
    const plans = [[project.device, project.channels], ...extra].map(([device, channels]) => {
      const changes = events.map((e) => {
        if (!['channel.set', 'channel.arm', 'channel.label', 'layout', 'gates.set'].includes(e.kind))
          return e;
        return {
          ...e,
          data: e.data
            .slice(offset, offset + channels)
            .map((ch) => ({ ...ch, partner: ch.partner == null ? null : ch.partner - offset })),
        };
      });
      const plan = timeline(
        {
          ...project,
          device,
          channels,
          offset,
          segments: segments.filter((s) => s.device === device),
          takes,
          events: changes,
        },
        raw,
      );
      offset += channels;
      return plan;
    });
    return { ...plans[0], plans, allSegments: segments };
  } finally {
    db.close();
  }
}

export function timeline(project, raw) {
  const { frames, takes, events, segments } = project;
  let layout = defaults(project.channels);
  const changes = [];
  for (const e of events) {
    if (['channel.set', 'channel.arm', 'channel.label', 'layout', 'gates.set'].includes(e.kind)) {
      if (!e.data.length) continue;
      layout = e.data;
      if (e.kind === 'channel.arm' || e.kind === 'channel.set') changes.push(e);
    }
  }
  const tracks = [];
  for (const [i, ch] of layout.entries()) {
    if (ch.partner !== null && ch.partner < i) continue;
    const label = ch.pairLabel ?? ch.label;
    tracks.push({
      indices: ch.partner === null ? [i] : [i, ch.partner],
      name: title(label, i, ch.partner, true),
      label,
    });
  }
  const spans = [],
    blocks = [];
  let length = 0,
    change = 0,
    segment = 0,
    armed = Array(project.channels).fill(true);
  for (const { start, end } of raw ? [{ start: 0, end: frames }] : takes) {
    if (start === end) continue;
    if (start < 0 || end > frames || end < start || start < (spans.at(-1)?.end ?? 0))
      throw new Error('Invalid take');
    spans.push({ start, end, offset: length });
    let pos = start;
    while (pos < end) {
      while (changes[change]?.frame <= pos) {
        const { data } = changes[change++];
        if (!raw) armed = data.map((ch) => ch.arm);
      }
      while (
        segment < segments.length &&
        segments[segment].start_frame + segments[segment].frame_count <= pos
      )
        segment++;
      const file = segments[segment];
      const present = file && file.start_frame <= pos;
      const limit = Math.min(
        end,
        changes[change]?.frame ?? end,
        present ? file.start_frame + file.frame_count : (file?.start_frame ?? end),
      );
      blocks.push({
        start: pos,
        offset: length,
        count: limit - pos,
        armed,
        path: present ? file.path : null,
        skip: present ? pos - file.start_frame : 0,
      });
      length += limit - pos;
      pos = limit;
    }
  }
  return { ...project, tracks, spans, blocks, length };
}
