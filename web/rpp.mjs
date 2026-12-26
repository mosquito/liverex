import { mkdirSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { Resvg } from '@resvg/resvg-js';
import { instruments } from './instruments.mjs';
import { color, presets } from './palette.mjs';
import { timeline } from './timeline.mjs';

const quote = (text) => '"' + text.replace(/["\r\n]/g, "'") + '"';

export function writeRpp(out, raw, midi, deviceNames = []) {
  const seconds = (frame) => (frame / raw.rate).toFixed(10);
  const lines = [
    '<REAPER_PROJECT 0.1 "7.0" 0',
    '  TIMELOCKMODE 0',
    '  TEMPO 120 4 4',
    '  SAMPLERATE ' + raw.rate + ' 1 0',
  ];
  let id = 0;
  for (const { start, end } of raw.takes) {
    lines.push(
      '  MARKER ' + ++id + ' ' + seconds(start) + ' "Take ' + id + '" 1 0 1',
      '  MARKER ' + id + ' ' + seconds(end) + ' "" 1 0 1',
    );
  }
  for (const e of raw.events.filter((e) => e.kind === 'marker.add'))
    lines.push(
      '  MARKER ' + ++id + ' ' + seconds(e.frame) + ' "Marker ' + (id - raw.takes.length) + '" 0 0 1',
    );
  const changes = raw.events.filter((e) => e.kind === 'metro');
  if (changes.length) {
    lines.push('  <TEMPOENVEX', '    ACT 1 -1');
    if (changes[0].frame) lines.push('    PT 0 120 1 262148 0 1');
    for (const { frame, data } of changes) {
      const [n, d] = data.metro.signature.split('/').map(Number);
      lines.push('    PT ' + seconds(frame) + ' ' + data.bpm + ' 1 ' + (65536 * d + n) + ' 0 1');
    }
    lines.push('  >');
  }
  function item(file, start, count, mode, pan, type, skip) {
    lines.push(
      '    <ITEM',
      '      POSITION ' + seconds(start),
      '      LENGTH ' + seconds(count),
      '      LOOP 0',
      '      BEAT 0',
      '      SOFFS ' + seconds(skip),
      '      PLAYRATE 1 1 0 -1 0 0.0025',
      '      VOLPAN 1 ' + pan + ' 1 -1',
      '      CHANMODE ' + mode,
      '      <SOURCE ' + type,
      '        FILE ' + quote(file),
      '      >',
      '    >',
    );
  }
  mkdirSync(join(out, 'icons'));
  const icons = new Map();
  const plans = raw.plans ?? [raw];
  const labels = plans.map((part, index) => {
    const name = deviceNames[index] ?? part.device ?? '';
    const model = name.split(', USB Audio', 1)[0].trim() || name;
    return ['X18/XR18', 'BEHRINGER X18/XR18'].includes(model) ? 'XR18' : model;
  });
  for (const [index, part] of plans.entries()) {
    const label = labels[index];
    const device = label && labels.indexOf(label) !== labels.lastIndexOf(label) ? label + ' #' + (index + 1) : label;
    const edited = timeline(part, false);
    for (const t of part.tracks) {
      const preset = t.label.preset;
      if (!presets.includes(preset)) throw new Error('Invalid icon preset');
      const hex = color(preset).replace('var(--mint)', '#82edbf');
      const svg =
        '<svg xmlns="http://www.w3.org/2000/svg" width="96" height="96" viewBox="0 0 24 24"><path d="' +
        instruments[preset] +
        '" fill="none" stroke="' +
        hex +
        '" stroke-width="1.7" stroke-linecap="round" stroke-linejoin="round"/></svg>';
      let icon = icons.get(svg);
      if (!icon) {
        // Windows reserves the name AUX for a device.
        icon = 'icons/' + (preset === 'Aux' ? 'Aux_' : preset) + '.png';
        writeFileSync(join(out, icon), new Resvg(svg).render().asPng(), { flag: 'wx' });
        icons.set(svg, icon);
      }
      lines.push(
        '  <TRACK',
        '    NAME ' + quote(device ? device + ' ' + t.name : t.name),
        '    TRACKIMGFN ' + quote(icon),
        '    PEAKCOL ' + (0x1000000 + Buffer.from(hex.slice(1), 'hex').readUIntLE(0, 3)),
      );
      const [left, right] = t.indices;
      for (const b of edited.blocks) {
        if (!b.path) continue;
        const l = b.armed[left],
          r = b.armed[right];
        if (!l && !r) continue;
        const side = right === undefined || l === r ? 0 : l ? -1 : 1;
        const channel = l ? left : right;
        if (channel >= 128 || (l && r && right !== left + 1)) throw new Error('Unsupported channel pair');
        // REAPER groups channel modes in banks of 64 mono and 64 stereo modes.
        const mode = 3 + channel + (channel >= 64 ? 64 : 0) + (l && r ? 64 : 0);
        item(b.path.replaceAll('\\', '/'), b.start, b.count, mode, side, 'WAVPACK', b.skip);
      }
      lines.push('  >');
    }
  }
  for (const { file, port } of midi) {
    lines.push('  <TRACK', '    NAME ' + quote('MIDI ' + port));
    item(file, 0, raw.frames, 0, 0, 'MIDI', 0);
    lines.push('  >');
  }
  lines.push('>');
  writeFileSync(join(out, 'session.rpp'), lines.join('\n') + '\n', { flag: 'wx' });
}
