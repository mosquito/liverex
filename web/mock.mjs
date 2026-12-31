import { randomBytes } from 'node:crypto';
import { loadProjects, saveProject, trashProject } from './store.mjs';
import { usbError, usbFiles, exportPlan, gigabytesPerHour } from './projects.mjs';
import { metroSettings, outputs, clickControls, devices, midiPorts } from './recording.mjs';
import { defaults, restoreGates, updateChannels } from './channels.mjs';
import { WebSocket } from 'ws';
import { archives, projects, server, ws } from './server.mjs';
let started = performance.now();
const elapsed = () => Math.floor(performance.now() - started);
const names = [
  'Kick',
  'Snare',
  'Hi-hat',
  'Toms',
  'Bass',
  'Guitar',
  'Keys',
  'Vocal',
  'Guitar',
  'Backing',
  'OH L',
  'OH R',
  'Room L',
  'Room R',
  'Piano L',
  'Piano R',
  'Aux L',
  'Aux R',
  'Vocal',
  'DI',
  'Brass',
  'Strings',
  'Perc',
  'Perc',
  'Hall L',
  'Hall R',
];
const PHONE = 'pipewire:bluez_input.AA_11_22_33_44_55';
const state = {
  exportOptions: {},
  offline: [],
  events: [],
  journal: [],
  overruns: 0,
  fault: '',
  recording: {
    inputs: devices.map((d) => d.name),
    clock: devices[0].name,
    bits: 18,
    midi: ['usb-keys', 'usb-pads'],
  },
  channels: names.map((name, i) => {
    const [preset, suffix = '$NUM'] = name.split(' ');
    return {
      ...defaults(1)[0],
      label: { preset, suffix, custom: '' },
      arm: i % 8 !== 3,
      partner: null,
    };
  }),
  bpm: 120,
  beatOrigin: Date.now(),
  metro: {
    signature: '4/4',
    accents: [0],
    division: 1,
    ...Object.fromEntries(clickControls.map(([key, , , , value]) => [key, value])),
    output: 'XR18',
    first: 17,
    pair: true,
  },
  click: false,
  stopLocked: false,
  markers: [],
  takes: [],
  midiPorts,
  midiOutputs: [
    { key: 'synth', label: 'Synthesizer' },
    { key: 'usb-keys', label: 'Keyboard' },
  ],
  routes: [],
  sound: { system: 'pipewire' },
  audioInputs: devices.map((d) => ({ key: d.name, label: d.name, count: d.count })),
  audioOutputs: [
    ...devices.map((d) => ({ key: d.name, label: d.name, count: d.count })),
    { key: 'headphones', label: 'Headphones', count: 2 },
  ],
  audioRoutes: [],
  bluetooth: { busy: null, devices: [], phones: [], error: '' },
  sound: { system: 'pipewire', fallback: process.env.MOCK_ALSA === '1' },
};
const ntp = process.env.MOCK_NTP === '1';
const zone = Intl.DateTimeFormat().resolvedOptions().timeZone;
let clockOffset = 0;
const exportList = [];
const recorderNow = () => new Date(Date.now() + clockOffset);
function stamp(date) {
  const local = new Date(date - date.getTimezoneOffset() * 60000);
  return local.toISOString().slice(0, 19).replace('T', '_').replaceAll(':', '-');
}
function period(timestamp, start, inputs, previous = []) {
  const names = new Set(previous.flatMap((p) => [p.file, ...(p.gaps ?? []).map((g) => g.file)]));
  const base = 'multitrack-' + timestamp;
  let file = base + '.wv';
  for (let n = 1; names.has(file); n++) file = base + '_' + n + '.wv';
  return {
    timestamp,
    start,
    inputs: [...inputs],
    midi: [...state.recording.midi],
    file,
  };
}
function projectSettings() {
  const { recording, channels, bpm, metro, exportOptions } = state;
  return structuredClone({ recording, channels, bpm, metro, exportOptions });
}
function demoProject(days, hour, minutes, inputs) {
  const date = new Date();
  date.setDate(date.getDate() - days);
  date.setHours(hour, 30, 0, 0);
  const duration = minutes * 60000;
  const settings = projectSettings();
  settings.recording.inputs = inputs;
  settings.recording.clock = inputs[0];
  const recording = { inputs, bits: 18 };
  return {
    id: stamp(date),
    ...recording,
    settings,
    savedAt: date.getTime(),
    periods: [period(stamp(date), 0, inputs)],
    duration,
    tempoMap: [{ frame: 0, bpm: 120, signature: '4/4', click: true, accents: [0], division: 1 }],
    size: (duration / 3600000) * gigabytesPerHour(recording),
    takes: [
      { start: 60000, end: 660000 },
      { start: 720000, end: duration - 30000 },
    ],
    markers: [90000, 740000, duration - 90000],
  };
}
const archive = loadProjects();
const firstRun = !archive.length;
if (firstRun) {
  archive.push(
    demoProject(1, 19, 104, ['XR18', 'Zoom R16']),
    demoProject(3, 14, 34, ['Zoom R16']),
    demoProject(6, 18, 159, ['XR18']),
    demoProject(10, 20, 76, ['XR18', 'Zoom R16']),
  );
  for (const project of archive) saveProject(project);
}
let projectId = firstRun ? stamp(recorderNow()) : null;
let periods = projectId ? [period(projectId, 0, state.recording.inputs)] : [];
let projectBits = state.recording.bits;
function tempo(frame) {
  const { signature, accents, division } = state.metro;
  return { frame, bpm: state.bpm, signature, accents, division, click: state.click };
}
let tempoMap = projectId ? [tempo(0)] : [];
let used = 0,
  measuredAt = 0;
const storage = { total: 256, disk: 138.2 };
const drives = [
  { id: 'usb1', name: 'Studio', fs: 'exFAT', total: 64, free: 16 },
  { id: 'usb2', name: 'Backup', fs: 'FAT32', total: 128, free: 105 },
].map((d) => ({
  ...d,
  status: 'Mounted',
  entries: [{ path: 'Sessions' }, { path: 'Sessions/Live' }, { path: 'Readme.txt', size: 0.00001 }],
}));
function isFolder(d, path) {
  return path === '' || d.entries.some((e) => e.path === path && e.size === undefined);
}
function exists(d, path) {
  return d.entries.some((e) => e.path.toLowerCase() === path.toLowerCase());
}
let job, jobTimer, pendingFiles;
function account() {
  const ms = elapsed();
  if (projectId) {
    const size = ((ms - measuredAt) * gigabytesPerHour(state.recording)) / 3600000;
    used += size;
    storage.disk = Math.max(0, storage.disk - size);
  }
  measuredAt = ms;
}
function snapshot() {
  account();
  return {
    ...state,
    serverTime: Date.now(),
    problems: state.offline.map((name) => ({
      id: 0,
      at: state.journal.find((e) => e.message === name + ' disconnected')?.at ?? Date.now(),
      until: null,
      level: 'warning',
      message: name + ' is offline',
      reason: 'Disconnected in the demo',
    })),
    clock: { ntp, zone, now: recorderNow().getTime() },
    ms: projectId ? measuredAt : 0,
    projectId,
    periods,
    tempoMap,
    used,
    archive: archive.map(({ settings, ...project }) => ({
      ...project,
      recording: settings.recording,
      bpm: settings.bpm,
      signature: settings.metro.signature,
      exportOptions: settings.exportOptions,
    })),
    storage,
    drives,
    exports: exportList,
    job,
  };
}
// The demo has no sound, so its archives contain the right names and empty files.
function emptyZip(folder, files) {
  const heads = [];
  const directory = [];
  let offset = 0;
  for (const file of files) {
    const name = Buffer.from(folder + '/' + file.path);
    // Version, flags for UTF-8, method, time, date, checksum, sizes, lengths.
    const common = Buffer.alloc(26);
    common.writeUInt16LE(20, 0);
    common.writeUInt16LE(1 << 11, 2);
    common.writeUInt16LE((1 << 5) | 1, 8);
    common.writeUInt16LE(name.length, 22);
    const head = Buffer.concat([Buffer.from('PK\x03\x04'), common, name]);
    const rest = Buffer.alloc(14);
    rest.writeUInt32LE(offset, 10);
    directory.push(Buffer.from('PK\x01\x02\x14\0'), common, rest, name);
    heads.push(head);
    offset += head.length;
  }
  const list = Buffer.concat(directory);
  const end = Buffer.alloc(18);
  end.writeUInt16LE(files.length, 4);
  end.writeUInt16LE(files.length, 6);
  end.writeUInt32LE(list.length, 8);
  end.writeUInt32LE(offset, 12);
  return Buffer.concat([...heads, list, Buffer.from('PK\x05\x06'), end]);
}
projects.pack = (id) => {
  const project = archive.find((p) => p.id === id && !p.incomplete);
  return project && emptyZip(id, usbFiles(project, { format: 'Copy', size: project.size }));
};
function keepExport() {
  const name = `${job.id}-${job.format}-${randomBytes(3).toString('hex')}`;
  const files = usbFiles(archive.find((a) => a.id === job.id), job);
  const media = { ALAC: 'M4A', AAC: 'M4A', Vorbis: 'OGG', WavPack: 'WV' };
  const codec = job.codec ?? job.media ?? 'WavPack';
  archives.set(name, emptyZip(name, files));
  exportList.unshift({
    name,
    id: job.id,
    format: job.format,
    media: media[codec] ?? codec.toUpperCase(),
    size: job.size,
    timestamp: stamp(recorderNow()),
  });
}
function completeJob() {
  account();
  const drive = drives.find((d) => d.id === job.drive);
  if (drive) {
    const base = job.folder ? job.folder + '/' : '';
    let dir = base + job.id + ' ' + job.format;
    for (let i = 1; exists(drive, dir); i++) dir = base + job.id + ' ' + job.format + '_' + i;
    for (const file of pendingFiles) {
      let path = dir;
      for (const part of file.path.split('/')) {
        if (!isFolder(drive, path)) drive.entries.push({ path });
        path += '/' + part;
      }
      drive.entries.push({ path, size: file.size });
    }
    drive.free -= job.size;
    job.path = dir;
    job.status = 'Complete';
  } else if (storage.disk < job.size) job.status = 'No space';
  else {
    storage.disk -= job.size;
    job.status = 'Complete';
    keepExport();
  }
  log(job.format + ' · ' + job.status);
  broadcast(JSON.stringify({ jsonrpc: '2.0', method: 'state.changed', params: snapshot() }));
}

function log(message) {
  state.events.unshift(stamp(recorderNow()).slice(11).replaceAll('-', ':') + ' · ' + message);
  state.events.length = Math.min(60, state.events.length);
  const id = (state.journal[0]?.id ?? 0) + 1;
  state.journal = [{ id, at: recorderNow().getTime(), message, level: 'notice', project: projectId }, ...state.journal].slice(0, 100);
}
function checkpoint(reason = 'Interrupted') {
  account();
  const project = {
    id: projectId,
    settings: projectSettings(),
    savedAt: Date.now(),
    reason,
    incomplete: reason === 'Disk write error',
    inputs: [...new Set(periods.flatMap((p) => p.inputs))],
    periods,
    tempoMap,
    bits: projectBits,
    duration: measuredAt,
    size: used,
    takes: state.takes.map((t) => ({ ...t, end: t.end ?? measuredAt })),
    markers: state.markers,
  };
  saveProject(project);
  return project;
}
if (projectId) checkpoint();
function finishProject(reason = '') {
  archive.unshift(checkpoint(reason));
  state.stopLocked = false;
  state.fault = reason;
  log(reason || 'Capture finished');
  projectId = null;
  periods = [];
  tempoMap = [];
  state.takes = [];
  state.markers = [];
}
const invalid = { code: -32602, message: 'Invalid parameters' };
function setBpm(bpm, preview = false) {
  if (!Number.isInteger(bpm) || bpm < 40 || bpm > 240) throw invalid;
  const now = Date.now();
  state.beatOrigin = now - ((now - state.beatOrigin) * (state.preview?.bpm ?? state.bpm)) / bpm;
  if (!preview) {
    state.bpm = bpm;
    delete state.preview;
  }
}
function command(method, p) {
  if (!projectId && ['take.start', 'marker.add', 'stop.lock'].includes(method)) throw invalid;
  if (method === 'project.start' && state.recording.inputs.some((name) => state.offline.includes(name)))
    throw { code: -32004, message: 'Reconnect offline audio devices or remove them in Settings.' };
  switch (method) {
    case 'demo.port': {
      const { name, online } = p;
      const audio = devices.some((d) => d.name === name);
      if (
        (!audio && !midiPorts.some((m) => m.id === name)) ||
        typeof online !== 'boolean' ||
        online !== state.offline.includes(name)
      )
        throw invalid;
      account();
      if (online) state.offline.splice(state.offline.indexOf(name), 1);
      else state.offline.push(name);
      log(name + (online ? ' connected' : ' disconnected'));
      if (!online && state.metro.output === name) state.click = false;
      if (!projectId) break;
      if (!online && name === state.recording.clock) {
        finishProject('Clock lost · ' + name);
        break;
      }
      const gaps = (periods.at(-1).gaps ??= []);
      const gap = gaps.find((g) => g.name === name && g.end == null);
      if (online && gap) {
        gap.end = measuredAt;
        if (audio && state.recording.inputs.includes(name)) {
          gap.file = period(stamp(recorderNow()), measuredAt, [name], periods).file;
          log(name + ' · ' + gap.file);
        }
      } else if (!online && (state.recording.inputs.includes(name) || state.recording.midi.includes(name)))
        gaps.push({ name, start: measuredAt });
      break;
    }
    case 'demo.overrun':
      if (!projectId) throw invalid;
      state.overruns++;
      log('Buffer overrun · 256 frames lost');
      break;
    case 'demo.disk':
      if (!projectId) throw invalid;
      finishProject('Disk write error');
      break;
    case 'demo.recover': {
      const source = archive.find((a) => a.id === p.id);
      if (!source?.incomplete) throw invalid;
      saveProject({ ...source, incomplete: false, reason: 'Recovered' });
      source.incomplete = false;
      source.reason = 'Recovered';
      if (state.fault === 'Disk write error') state.fault = '';
      log('Recovered ' + p.id);
      break;
    }
    case 'state.get':
      return;
    case 'clock.set': {
      if (typeof p.local !== 'string' || !/^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}$/.test(p.local))
        throw invalid;
      const date = new Date(p.local);
      if (
        !Number.isFinite(date.getTime()) ||
        date.getFullYear() < 1 ||
        stamp(date) !== p.local.replace('T', '_').replaceAll(':', '-')
      )
        throw { code: -32602, message: 'Select a valid local date and time.' };
      clockOffset = date.getTime() - Date.now();
      break;
    }
    case 'project.finish': {
      if (!projectId || p.id !== projectId || state.stopLocked || state.takes.at(-1)?.end === null)
        throw invalid;
      finishProject();
      break;
    }
    case 'project.delete': {
      const index = archive.findIndex((a) => a.id === p.id);
      if (index < 0 || archive[index].incomplete || (job?.status === 'Running' && job.id === p.id)) throw invalid;
      trashProject(p.id, stamp(recorderNow()));
      archive.splice(index, 1);
      log(p.id + ' moved to the trash');
      break;
    }
    case 'project.resume': {
      const project = archive.find((item) => item.id === p.id);
      if (
        !project ||
        project.incomplete ||
        projectId !== null ||
        p.current != null ||
        (job?.status === 'Running' && job.id === p.id)
      )
        throw invalid;
      account();
      if (storage.disk <= 0) throw { code: -32002, message: 'Not enough free space.' };
      const settings = project.settings;
      if (settings.recording.inputs.some((name) => state.offline.includes(name)))
        throw { code: -32004, message: 'Reconnect the saved audio interfaces before you resume.' };
      Object.assign(state, settings);
      restoreGates(state.channels);
      state.click = false;
      state.beatOrigin = Date.now();
      archive.splice(archive.indexOf(project), 1);
      state.fault = '';
      log('Resumed ' + project.id);
      projectId = project.id;
      periods = project.periods;
      periods.push(period(stamp(recorderNow()), project.duration, state.recording.inputs, periods));
      tempoMap = project.tempoMap ?? [];
      tempoMap.push(tempo(Math.round(project.duration * 48)));
      projectBits = Math.max(project.bits, state.recording.bits);
      state.takes = project.takes;
      state.markers = project.markers;
      used = project.size;
      measuredAt = project.duration;
      started = performance.now() - measuredAt;
      break;
    }
    case 'project.start': {
      if (projectId || storage.disk <= 0) throw invalid;
      const date = recorderNow();
      while (archive.some((a) => a.id === stamp(date))) date.setSeconds(date.getSeconds() + 1);
      state.fault = '';
      state.exportOptions = {};
      state.takes = [{ start: 0, end: null }];
      for (const ch of state.channels) ch.gate = -100;
      log('Capture started');
      projectId = stamp(date);
      periods = [period(projectId, 0, state.recording.inputs)];
      projectBits = state.recording.bits;
      started = performance.now();
      tempoMap = [tempo(0)];
      used = measuredAt = 0;
      break;
    }
    case 'usb.mkdir':
    case 'usb.eject':
    case 'usb.mount':
    case 'demo.remove':
    case 'demo.insert': {
      const d = drives.find((d) => d.id === p.drive);
      if (!d) throw invalid;
      const busy = job?.status === 'Running' && job.drive === d.id;
      if (method === 'usb.mkdir') {
        if (
          d.status !== 'Mounted' ||
          !isFolder(d, p.folder) ||
          typeof p.name !== 'string' ||
          !/^([\p{L}\p{N}_ -]){1,48}$/u.test(p.name) ||
          !p.name.trim() ||
          p.name !== p.name.trim()
        )
          throw invalid;
        const path = (p.folder ? p.folder + '/' : '') + p.name;
        if (exists(d, path) || path.length > 240)
          throw { code: -32602, message: 'Select a shorter or different folder name.' };
        d.entries.push({ path });
        break;
      }
      if (method === 'demo.remove' && d.status !== 'Disconnected') {
        if (busy) {
          clearTimeout(jobTimer);
          job.status = 'Interrupted';
        }
        d.status = 'Disconnected';
      } else if (method === 'demo.insert' && d.status === 'Disconnected') d.status = 'Mounted';
      else if (method === 'usb.eject' && !busy && d.status === 'Mounted') {
        d.status = 'Safe to remove';
        if (job?.drive === d.id && job.status === 'Complete') job.ejected = true;
      }
      else if (method === 'usb.mount' && d.status === 'Safe to remove') d.status = 'Mounted';
      else throw invalid;
      log(d.name + ' · ' + d.status);
      break;
    }
    case 'export.start': {
      if (job?.status === 'Running') throw invalid;
      const source = archive.find((a) => a.id === p.id);
      const plan = exportPlan(source, p);
      if (!plan || source.incomplete) throw invalid;
      account();
      let free = storage.disk;
      if (plan.target === 'usb') {
        const drive = drives.find((d) => d.id === (p.drive ?? 'usb1'));
        const folder = p.folder ?? '';
        if (!drive || !isFolder(drive, folder)) throw invalid;
        pendingFiles = usbFiles(source, plan);
        const message = usbError(drive, pendingFiles);
        if (message) throw { code: -32005, message };
        free = drive.free;
        Object.assign(plan, { drive: drive.id, folder });
      }
      if (plan.size > free) throw { code: -32002, message: 'Not enough free space.' };
      if (plan.format !== 'Copy') {
        const exportOptions = { ...source.settings.exportOptions, format: plan.format };
        if (plan.format === 'STEMS')
          Object.assign(exportOptions, {
            codec: plan.codec,
            raw: plan.raw,
            metronome: !!p.metronome,
          });
        Object.assign(exportOptions, { events: plan.events, markers: plan.markers });
        if (plan.media) exportOptions.media = plan.media;
        if (plan.bitrate) exportOptions.bitrate = plan.bitrate;
        const settings = { ...source.settings, exportOptions };
        saveProject({ ...source, settings });
        source.settings = settings;
      }
      job = { ...plan, id: p.id, status: 'Running', start: Date.now(), length: 6000 };
      jobTimer = setTimeout(completeJob, job.length);
      break;
    }
    case 'export.delete': {
      const index = exportList.findIndex((e) => e.name === p.name);
      if (index < 0) throw invalid;
      account();
      const [gone] = exportList.splice(index, 1);
      archives.delete(gone.name);
      break;
    }
    case 'export.cancel':
      if (job?.status !== 'Running' || job.start !== p.start) throw invalid;
      clearTimeout(jobTimer);
      job.status = 'Canceled';
      break;
    case 'recording.set': {
      const { inputs, clock, bits, midi = state.recording.midi } = p;
      if (
        !Array.isArray(midi) ||
        new Set(midi).size !== midi.length ||
        !midi.every((id) => midiPorts.some((port) => port.id === id)) ||
        !Array.isArray(inputs) ||
        !inputs.includes(clock) ||
        state.offline.includes(clock) ||
        new Set(inputs).size !== inputs.length ||
        !inputs.every((name) => devices.some((d) => d.name === name)) ||
        !(bits === 32 || (Number.isInteger(bits) && bits >= 16 && bits <= 24))
      )
        throw invalid;
      account();
      if (projectId) {
        const period = periods.at(-1);
        for (const name of inputs) if (!period.inputs.includes(name)) period.inputs.push(name);
        for (const id of midi) if (!period.midi.includes(id)) period.midi.push(id);
        projectBits = Math.max(projectBits, bits);
      }
      state.recording = { inputs, clock, bits, midi };
      break;
    }
    case 'route.set':
    case 'route.delete': {
      const { from, to, fromChannel = null, channel, velocity = 127 } = p;
      const index = state.routes.findIndex(
        (r) => r.from === from && r.to === to && (r.fromChannel ?? null) === fromChannel,
      );
      const input = midiPorts.find((port) => port.id === from);
      const output = state.midiOutputs.find((port) => port.key === to);
      for (const n of [fromChannel, channel])
        if (n !== null && !(Number.isInteger(n) && n >= 1 && n <= 16)) throw invalid;
      if (method === 'route.delete') {
        if (index < 0) throw invalid;
        state.routes.splice(index, 1);
      } else if (!(velocity >= 1 && velocity <= 255)) throw invalid;
      else if (index >= 0) Object.assign(state.routes[index], { channel, velocity: p.velocity ?? state.routes[index].velocity });
      else {
        if (!input || !output) throw invalid;
        state.routes.push({ from, to, fromChannel, channel, velocity, fromName: input.name, toName: output.label, state: 'Active' });
      }
      break;
    }
    case 'audio.route.set': {
      if (p.id !== undefined) {
        const route = state.audioRoutes.find((r) => r.id === p.id);
        if (!route || !(p.level >= -60 && p.level <= 20)) throw invalid;
        route.level = p.level;
        break;
      }
      const { from, to, fromChannel = 1, toChannel = 1, pair = true, level = 0 } = p;
      const input = state.audioInputs.find((d) => d.key === from);
      const output = state.audioOutputs.find((d) => d.key === to);
      const fits = (d, first) => Number.isInteger(first) && first >= 1 && first + (pair ? 1 : 0) <= d.count;
      if (!input || !output || !fits(input, fromChannel) || !fits(output, toChannel))
        throw invalid;
      const id = Math.max(0, ...state.audioRoutes.map((r) => r.id)) + 1;
      const names = { fromName: input.label, toName: output.label };
      state.audioRoutes.push({
        id,
        from,
        to,
        fromChannel,
        toChannel,
        pair,
        level,
        ...names,
        state: from === PHONE ? 'Offline' : 'Active',
      });
      break;
    }
    case 'audio.route.delete': {
      const index = state.audioRoutes.findIndex((r) => r.id === p.id);
      if (index < 0) throw invalid;
      state.audioRoutes.splice(index, 1);
      break;
    }
    case 'bluetooth.phone': {
      const { bluetooth } = state;
      const done = () => {
        if (bluetooth.busy !== 'phone') return;
        bluetooth.busy = null;
        broadcast(JSON.stringify({ jsonrpc: '2.0', method: 'state.changed', params: snapshot() }));
      };
      if (p.on === false) {
        done();
        break;
      }
      if (bluetooth.busy) throw invalid;
      bluetooth.busy = 'phone';
      setTimeout(() => {
        if (bluetooth.busy === 'phone' && !bluetooth.phones.length) {
          bluetooth.phones = [{ id: 'bluetooth:AA:11:22:33:44:55', name: 'Phone', connected: true }];
          state.audioInputs.push({ key: PHONE, label: 'Phone', count: 2 });
        }
        done();
      }, 1500);
      break;
    }
    case 'bluetooth.rename': {
      const { bluetooth } = state;
      const device = [...bluetooth.phones, ...bluetooth.devices].find((d) => d.id === p.id);
      if (!device || typeof p.name !== 'string' || p.name.length > 40) throw invalid;
      device.name = p.name.trim() || (device.id === bluetooth.phones[0]?.id ? 'Phone' : 'Wireless keys');
      const key = device.id === bluetooth.phones[0]?.id ? PHONE : device.id;
      for (const input of state.audioInputs) if (input.key === key) input.label = device.name;
      for (const port of midiPorts) if (port.id === key) port.name = device.name;
      for (const r of [...state.routes, ...state.audioRoutes]) if (r.from === key) r.fromName = device.name;
      break;
    }
    case 'bluetooth.search':
    case 'bluetooth.connect':
    case 'bluetooth.forget': {
      const { bluetooth } = state;
      const phone = method === 'bluetooth.forget' && bluetooth.phones.find((d) => d.id === p.id);
      const device = phone || bluetooth.devices.find((d) => d.id === p.id);
      if (bluetooth.busy || (method !== 'bluetooth.search' && !device)) throw invalid;
      bluetooth.busy = device?.id ?? 'search';
      setTimeout(() => {
        bluetooth.busy = null;
        if (method === 'bluetooth.search') {
          if (!bluetooth.devices.length)
            bluetooth.devices = [{ id: 'bluetooth:C0:11:22:33:44:55', name: 'Wireless keys', known: false }];
        } else if (method === 'bluetooth.connect') {
          device.known = true;
          midiPorts.push({ id: device.id, name: device.name, type: 'Bluetooth' });
        } else if (phone) {
          bluetooth.phones = [];
          state.audioInputs = state.audioInputs.filter((d) => d.key !== PHONE);
          state.audioRoutes = state.audioRoutes.filter((r) => r.from !== PHONE);
        } else {
          bluetooth.devices = [];
          midiPorts.splice(
            midiPorts.findIndex((port) => port.id === device.id),
            1,
          );
          state.recording.midi = state.recording.midi.filter((id) => id !== device.id);
          state.routes = state.routes.filter((r) => r.from !== device.id);
        }
        broadcast(JSON.stringify({ jsonrpc: '2.0', method: 'state.changed', params: snapshot() }));
      }, 700);
      break;
    }
    case 'take.start':
      if (state.takes.at(-1)?.end === null) throw invalid;
      state.takes.push({ start: elapsed(), end: null });
      break;
    case 'stop.lock':
      if (typeof p.locked !== 'boolean') throw invalid;
      state.stopLocked = p.locked;
      break;
    case 'take.stop':
      if (state.stopLocked) throw { code: -32001, message: 'Stop is locked' };
      if (state.takes.at(-1)?.end !== null) throw invalid;
      state.takes.at(-1).end = elapsed();
      break;
    case 'marker.add':
      state.markers.push(elapsed());
      break;
    case 'channel.label':
    case 'channel.set':
    case 'gates.set':
      updateChannels(state.channels, method, p, (a, b) => a < 18 === b < 18);
      break;
    case 'metro.cancel':
      if (state.preview) setBpm(state.bpm);
      break;
    case 'metro.preview':
    case 'metro.set': {
      if (state.offline.includes(p.output)) throw invalid;
      const next = metroSettings(p, outputs);
      if (method === 'metro.preview') {
        if (state.click) {
          setBpm(p.bpm, true);
          state.preview = { metro: next, bpm: p.bpm };
        }
        break;
      }
      if (p.bpm !== undefined || state.preview) setBpm(p.bpm ?? state.bpm);
      state.metro = next;
      break;
    }
    case 'tempo.set':
      if (p.bpm !== undefined || state.preview) setBpm(p.bpm ?? state.bpm);
      if (typeof p.click === 'boolean') {
        if (!state.click && p.click) state.beatOrigin = Date.now();
        if (p.click && state.offline.includes(state.metro.output)) throw invalid;
        state.click = p.click;
      } else if (p.bpm === undefined) throw invalid;
      break;
    default:
      throw { code: -32601, message: 'Method not found' };
  }
}
function broadcast(data, except) {
  for (const client of ws.clients) {
    if (client !== except && client.readyState === WebSocket.OPEN) {
      if (client.bufferedAmount > 65536) client.terminate();
      else client.send(data);
    }
  }
}
ws.on('connection', (socket) => {
  socket.on('error', console.warn);
  socket.on('message', (data, binary) => {
    let id = null;
    try {
      const req = JSON.parse(data.toString());
      if (binary || req?.jsonrpc !== '2.0' || typeof req.method !== 'string')
        throw { code: -32600, message: 'Invalid request' };
      id = req.id;
      const before = tempo(0);
      const previousId = projectId;
      command(req.method, req.params ?? {});
      if (
        projectId &&
        previousId === projectId &&
        (before.bpm !== state.bpm ||
          before.signature !== state.metro.signature ||
          before.click !== state.click ||
          before.division !== state.metro.division ||
          before.accents.join() !== state.metro.accents.join())
      )
        tempoMap.push(tempo(Math.round(elapsed() * 48)));
      if (
        projectId &&
        [
          'project.start',
          'project.resume',
          'recording.set',
          'channel.set',
          'channel.label',
          'gates.set',
          'metro.set',
          'tempo.set',
          'marker.add',
          'take.start',
          'take.stop',
          'demo.port',
        ].includes(req.method)
      )
        checkpoint();
      const result = snapshot();
      if (id !== undefined) socket.send(JSON.stringify({ jsonrpc: '2.0', id, result }));
      if (req.method !== 'state.get')
        broadcast(JSON.stringify({ jsonrpc: '2.0', method: 'state.changed', params: result }), socket);
    } catch (e) {
      const error =
        e instanceof SyntaxError
          ? { code: -32700, message: 'Parse error' }
          : e instanceof Error
            ? { code: -32603, message: 'The recorder could not complete the command.' }
            : e;
      if (e instanceof Error && !(e instanceof SyntaxError)) console.error(e);
      if (id !== undefined) socket.send(JSON.stringify({ jsonrpc: '2.0', id, error }));
    }
  });
});

// One byte per input. Zero means silence. Values 1 to 255 span -100 to 0 dBFS.
function* meterFrames() {
  const frame = new Uint8Array(names.length);
  const levels = names.map(() => 0);
  while (true) {
    const t = performance.now() / 1000;
    for (let i = 0; i < frame.length; i++) {
      const pulse = (t * (i % 3 === 2 ? 3 : 1.5) + i * 0.43) % 1;
      const db =
        (t + i * 1.5) % 12 < 4
          ? -98 + Math.random() * 3
          : -24 + 11 * Math.sin(t * 2 + i * 7) - 16 * pulse + Math.random() * 9;
      levels[i] = Math.max(levels[i] - 4, db);
      frame[i] = 1 + Math.round(((100 + levels[i]) * 254) / 100);
    }
    for (const { name, offset, count } of devices)
      if (state.offline.includes(name) || !state.recording.inputs.includes(name))
        frame.fill(0, offset, offset + count);
    yield frame.slice();
  }
}
const meters = meterFrames();
setInterval(() => {
  if (ws.clients.size) broadcast(meters.next().value);
}, 1000 / 30);
for (const signal of ['SIGINT', 'SIGTERM'])
  process.once(signal, () => {
    if (projectId) checkpoint();
    process.exit(0);
  });
server.listen(Number(process.env.PORT ?? 8787), process.env.HOST ?? '127.0.0.1', () => {
  const { address, port } = server.address();
  console.log('http://' + address + ':' + port);
});
