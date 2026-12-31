import { devices } from './recording.mjs';

export const channelCount = (inputs) =>
  devices.reduce((sum, d) => sum + (inputs.includes(d.name) ? d.count : 0), 0);

// Estimate storage for the demo. The recorder must use the actual write rate.
export const gigabytesPerHour = ({ inputs, bits }) =>
  ((channelCount(inputs) * 48000 * 3600 * bits) / 8 / 1e9) * 0.55;

// What a lossy file may take for each of its channels, in kbit/s.
export const bitrates = [64, 96, 128, 192, 256];
export const codecs = ['WAV', 'FLAC', 'ALAC', 'Opus', 'Vorbis', 'AAC'];
// What a REAPER project may contain. WavPack stands for the recorded files.
export const medias = ['WavPack', 'FLAC', 'ALAC', 'Opus', 'Vorbis'];
export const lossy = (codec) => ['Opus', 'Vorbis', 'AAC'].includes(codec);
// Bytes per millisecond. The bitrate is an average, and loud music takes more.
const packedRate = (bitrate) => (bitrate * 1.2) / 8;
export const extension = (codec) => ({ AAC: 'm4a', ALAC: 'm4a', Vorbis: 'ogg' })[codec] ?? codec.toLowerCase();
export const validCodec = (codec, bits, bitrate) =>
  lossy(codec)
    ? bitrates.includes(bitrate) && (codec !== 'Vorbis' || bitrate < 256)
    : codecs.includes(codec) && (codec === 'WAV' || bits !== 32);

function mediaSize(project, codec, bitrate, duration) {
  const plain = 48 * (project.bits === 32 ? 4 : 3) * (codec === 'WAV' ? 1 : 0.65);
  return (channelCount(project.inputs) * duration * (lossy(codec) ? packedRate(bitrate) : plain)) / 1e9;
}

export function exportPlan(project, options) {
  const { format, raw, codec, media = 'WavPack', bitrate, target } = options;
  const { metronome = false, markers = true, events = true } = options;
  if (
    typeof metronome !== 'boolean' ||
    typeof markers !== 'boolean' ||
    typeof events !== 'boolean' ||
    (format !== 'STEMS' && metronome)
  )
    return null;
  const encoded = format === 'STEMS' ? codec : format === 'RPP' && media !== 'WavPack' ? media : null;
  if (format === 'RPP' && !medias.includes(media)) return null;
  if (encoded !== null && !validCodec(encoded, project?.bits, bitrate)) return null;
  const extra = { events, markers, ...(lossy(encoded) ? { bitrate } : {}) };
  if (project?.channels && project.rate) {
    if (!['disk', 'usb'].includes(target)) return null;
    const count = project.channels.length;
    const bytes = project.bits === 32 ? 4 : 3;
    if (format === 'Copy' && target === 'usb')
      return { format, target, size: project.size, duration: project.duration };
    const duration =
      raw || format === 'RPP' ? project.duration : project.takes.reduce((sum, t) => sum + t.end - t.start, 0);
    if (!duration || !['RPP', 'STEMS'].includes(format)) return null;
    if (format === 'STEMS' && typeof raw !== 'boolean') return null;
    const packed = lossy(encoded);
    return {
      duration,
      size: (packed ? duration * packedRate(bitrate) * count : (duration / 1000) * project.rate * count * bytes) / 1e9,
      format,
      target,
      ...(format === 'STEMS' ? { raw, codec, metronome } : { media }),
      ...extra,
    };
  }
  if (!project || !['disk', 'usb'].includes(target)) return null;
  if (format === 'Copy' || format === 'RPP') {
    if ((format === 'Copy' && target !== 'usb') || raw !== undefined || codec !== undefined) return null;
    const { duration, size } = project;
    if (format === 'Copy') return { duration, size, format, target };
    return { duration, size: encoded ? mediaSize(project, encoded, bitrate, duration) : size, format, target, media, ...extra };
  }
  if (format !== 'STEMS' || typeof raw !== 'boolean') return null;
  const duration = raw ? project.duration : project.takes.reduce((ms, t) => ms + t.end - t.start, 0);
  if (!duration) return null;
  const size = mediaSize(project, codec, bitrate, duration);
  const midi = [];
  if (metronome || markers) {
    const changes = [],
      points = [];
    let offset = 0;
    const map = project.tempoMap ?? [];
    for (const { start, end } of raw ? [{ start: 0, end: duration }] : project.takes) {
      if (markers)
        for (const ms of project.markers) if (ms >= start && ms < end) points.push(offset + (ms - start));
      if (metronome) {
        const initial = map.findLast((t) => t.frame <= start * 48);
        if (initial) changes.push({ ...initial, frame: Math.round(offset * 48) });
        for (const t of map)
          if (t.frame > start * 48 && t.frame < end * 48)
            changes.push({ ...t, frame: t.frame + Math.round((offset - start) * 48) });
      }
      offset += end - start;
    }
    if (metronome) midi.push({ name: 'metronome.mid', changes });
    if (markers) midi.push({ name: 'markers.mid', points });
  }
  return { format, target, raw, codec, ...extra, duration, size, midi };
}

export function deviceFolder(name, used) {
  let base =
    [...name.trim()]
      .slice(0, 48)
      .join('')
      .replace(/[/\\]/g, '-')
      .replace(/[^\p{L}\p{M}\p{N}_-]/gu, '_') || 'Device';
  if (/^(AUX|CON|PRN|NUL|COM.|LPT.)$/iu.test(base)) base += '_';
  let folder = base;
  for (let n = 2; used.has(folder.toLowerCase()); n++) folder = base + '_' + n;
  used.add(folder.toLowerCase());
  return folder;
}

// Estimate file sizes for the demo. Check actual file sizes on the recorder.
export function usbFiles(project, plan) {
  const files = [];
  const add = (path, size = 0) => files.push({ path, size });
  const encoded = plan.codec ?? (plan.media !== 'WavPack' && plan.media);
  if (encoded) {
    const count = channelCount(project.inputs);
    const folder = plan.format === 'RPP' ? 'media/' : '';
    if (folder) add('session.rpp');
    for (let i = 1; i <= count; i++)
      add(folder + 'Input ' + String(i).padStart(2, '0') + '.' + extension(encoded), plan.size / count);
    for (const item of plan.midi ?? []) add(item.name);
  } else {
    add(plan.format === 'Copy' ? 'project.sqlite3' : 'session.rpp');
    const used = new Set();
    const folders = new Map();
    for (const [i, p] of project.periods.entries()) {
      const end = project.periods[i + 1]?.start ?? project.duration;
      for (const name of p.inputs) {
        if (!folders.has(name)) folders.set(name, deviceFolder(name, used));
        const gaps = (p.gaps ?? []).filter((g) => g.name === name);
        let start = p.start,
          file = p.file;
        for (const gap of [...gaps, { start: end }]) {
          if (file)
            add(
              'media/' + folders.get(name) + '/' + file,
              (((plan.size * (gap.start - start)) / project.duration) * channelCount([name])) /
                channelCount(p.inputs),
            );
          start = gap.end;
          file = gap.file;
        }
      }
    }
  }
  return files;
}
export function usbError(drive, files) {
  if (drive.status !== 'Mounted') return 'Mount the drive first.';
  if (drive.fs === 'FAT32' && files.some((f) => f.size * 1e9 >= 2 ** 32))
    return 'A file exceeds the FAT32 limit. Select another drive.';
}
