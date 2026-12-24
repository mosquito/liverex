import { fork, execFile, execFileSync, spawn } from 'node:child_process';
import { existsSync, readFileSync, mkdirSync, readdirSync, statfsSync, statSync } from 'node:fs';
import { join, resolve } from 'node:path';
import { createInterface } from 'node:readline';
import { DatabaseSync } from 'node:sqlite';
import { networkTime, setClock } from './clock.mjs';
let ntp = await networkTime();
const clock = () => ({ now: Date.now(), zone: Intl.DateTimeFormat().resolvedOptions().timeZone, ntp });
setInterval(async () => {
  const next = await networkTime();
  if (next !== ntp) {
    ntp = next;
    notify('state.changed', snapshot());
  }
}, 30000).unref();
import { server, ws } from './server.mjs';

import { archiveShare } from './share.mjs';
import { defaults, restoreGates, updateChannels } from './channels.mjs';
import { color } from './palette.mjs';
const schema = readFileSync(new URL('../src/events.sql', import.meta.url), 'utf8');

import { metroSettings } from './recording.mjs';
import { exportPlan } from './projects.mjs';
import { promisify } from 'node:util';
const execute = promisify(execFile);
let job, worker;
const exportsDir = resolve(process.env.EXPORTS || join(import.meta.dirname, '../exports'));
import { drives as scanDrives, browse, directory, mount, inUse } from './usb.mjs';
let drives = [];
let usbBusy = false;
try {
  drives = await scanDrives();
} catch (e) {
  console.error(e.message);
}
const root = resolve(process.env.RECORDINGS || join(import.meta.dirname, '../recordings'));
const exe = join(
  import.meta.dirname,
  '../target/release/liverex' + (process.platform === 'win32' ? '.exe' : ''),
);
mkdirSync(root, { recursive: true });
const parseList = (text) =>
  text
    .split(/\r?\n/)
    .filter(Boolean)
    .map((s) => JSON.parse(s));
function audioInputs(text) {
  const list = parseList(text);
  for (const [i, d] of list.entries())
    if (list.some((other, j) => i !== j && other.name === d.name)) d.name += ' ' + (i + 1);
  return list;
}
let inputs = audioInputs(execFileSync(exe, ['inputs'], { encoding: 'utf8' }));
let midiPorts = parseList(execFileSync(exe, ['midi'], { encoding: 'utf8' }));
let midi = [],
  offline = [];
let extra = [],
  levels = Buffer.alloc(0),
  absent = [];
function banks(master, secondary) {
  if (!master) return [];
  let offset = master.count;
  return [
    { ...master, offset: 0 },
    ...secondary.map(([id, count]) => {
      const item = { id, count, offset, name: inputs.find((d) => d.id === id)?.name ?? id };
      offset += count;
      return item;
    }),
  ];
}
function sameBank(list) {
  return (a, b) =>
    list.some((d) => a >= d.offset && b >= d.offset && a < d.offset + d.count && b < d.offset + d.count);
}
let source = inputs[0],
  bits = 18,
  child,
  current,
  pending,
  stopLocked = false,
  fault = '';
const journal = [];
function logEvent(message) {
  journal.unshift({ at: Date.now(), message });
  journal.length = Math.min(50, journal.length);
}
const outputs = execFileSync(exe, ['outputs'], { encoding: 'utf8' })
  .split(/\r?\n/)
  .filter(Boolean)
  .map((s) => JSON.parse(s));
const samples = resolve(process.env.LIVEREX_SAMPLES || join(import.meta.dirname, '../samples'));
const canPlay = ['accent', 'beat', 'sub'].every((k) => existsSync(join(samples, k + '.wav')));
const out = outputs.find((o) => o.id === source?.id) ?? outputs[0];
const destinations = Object.fromEntries(outputs.map((o) => [o.name, o.count]));
if (!outputs.length) destinations.Visual = 2;
let tempo = {
    bpm: 120,
    click: false,
    metro: {
      signature: '4/4',
      division: 1,
      accents: [0],
      countIn: 0,
      level: -18,
      accentLevel: 0,
      beatLevel: -6,
      subLevel: -12,
      output: out?.name ?? 'Visual',
      first: out?.count === 18 ? 17 : 1,
      pair: out?.count !== 1,
    },
  },
  beatOrigin = 0;
let archive = [];
const share = archiveShare(root, process.env.LIVEREX_SMB, logEvent);
function publish(project) {
  if (!share || project.incomplete || project.share) return;
  share
    .publish(project)
    .catch(() => logEvent('Cannot publish ' + project.id))
    .finally(() => notify('state.changed', snapshot()));
}
const valid = /^\d{4}-\d\d-\d\d_\d\d-\d\d-\d\d$/;

function readProject(id) {
  const dir = join(root, id);
  const db = new DatabaseSync(join(dir, 'project.sqlite3'), { readOnly: true });
  try {
    const p = db.prepare('SELECT * FROM project WHERE id=1').get();
    const device = inputs.find((d) => d.id === p.device);
    const periods = db.prepare('SELECT started AS timestamp,path,device FROM segments ORDER BY id').all();
    if (
      !periods.length ||
      periods.some(
        (s) => !/^media\/input-\d+\/multitrack-\d{4}-\d\d-\d\d_\d\d-\d\d-\d\d(_\d+)?\.wv$/.test(s.path),
      )
    )
      throw new Error('Invalid segment path');
    const takes = db.prepare('SELECT start_frame AS start,end_frame AS end FROM takes ORDER BY id').all();
    const ms = (frames) => Math.round((frames * 1000) / p.rate);
    let exportOptions = {},
      inactive = [],
      maxBits = p.bits,
      rotations = 0,
      savedTempo,
      secondary = [];
    let ports = [],
      channels = defaults(p.channels),
      markers = [];
    if (db.prepare("SELECT 1 FROM sqlite_master WHERE type='table' AND name='events'").get()) {
      exportOptions = JSON.parse(
        db.prepare("SELECT data FROM events WHERE kind='export.options' ORDER BY id DESC LIMIT 1").get()
          ?.data ?? '{}',
      );
      inactive = JSON.parse(
        db.prepare("SELECT data FROM events WHERE kind='inactive' ORDER BY id DESC LIMIT 1").get()?.data ??
          '[]',
      );
      const precision = db
        .prepare(
          "SELECT max(CAST(data AS INTEGER)) AS bits,sum(kind='precision') AS rotations FROM events WHERE kind IN ('capture.start','precision')",
        )
        .get();
      maxBits = Math.max(p.bits, precision.bits);
      rotations = precision.rotations ?? 0;
      secondary = JSON.parse(
        db.prepare("SELECT data FROM events WHERE kind='inputs' ORDER BY id DESC LIMIT 1").get()?.data ??
          '[]',
      );
      channels = defaults(p.channels + secondary.reduce((s, d) => s + d[1], 0));
      savedTempo = JSON.parse(
        db.prepare("SELECT data FROM events WHERE kind='metro' ORDER BY id DESC LIMIT 1").get()?.data ??
          'null',
      );
      ports = JSON.parse(
        db.prepare("SELECT data FROM events WHERE kind='midi.ports' ORDER BY id DESC LIMIT 1").get()?.data ??
          '[]',
      );
      const layout = db
        .prepare(
          "SELECT data FROM events WHERE kind IN ('channel.label','channel.set','channel.arm','gates.set','layout') ORDER BY id DESC LIMIT 1",
        )
        .get();
      if (layout) channels = restoreGates(JSON.parse(layout.data));
      markers = db
        .prepare("SELECT frame FROM events WHERE kind='marker.add' ORDER BY id")
        .all()
        .map((row) => ms(row.frame));
    }
    const sizes = [
      statSync(join(dir, 'project.sqlite3')).size,
      ...periods.map((s) => statSync(join(dir, s.path), { throwIfNoEntry: false })?.size ?? 0),
    ];
    const list = banks(device ?? { id: p.device, name: p.device, count: p.channels }, secondary);
    return {
      secondary,
      exportOptions,
      inactive,
      banks: list,
      savedTempo,
      midi: ports,
      channels,
      markers,
      id,
      device: p.device,
      inputs: list.map((d) => d.name),
      bits: maxBits,
      currentBits: p.bits,
      rate: p.rate,
      maxFile: Math.max(...sizes),
      periods,
      resumed: periods.filter((s) => s.device === p.device).length > 1 + rotations,
      duration: ms(p.frames),
      reason: p.error,
      incomplete: p.status !== 'finished',
      available: device?.rate === p.rate && device.count === p.channels,
      takes: takes.map((t) => ({ start: ms(t.start), end: t.end === null ? null : ms(t.end) })),
      size: sizes.reduce((a, b) => a + b, 0) / 1e9,
    };
  } finally {
    db.close();
  }
}
function saveArchiveEvent(project, kind, data) {
  const db = new DatabaseSync(join(root, project.id, 'project.sqlite3'));
  try {
    db.exec('BEGIN IMMEDIATE');
    db.exec(schema);
    const row = db.prepare("SELECT frames FROM project WHERE status='finished'").get();
    check(row, 'Project is open');
    db.prepare('INSERT INTO events(frame,kind,data) VALUES(?,?,?)').run(
      row.frames,
      kind,
      JSON.stringify(data),
    );
    db.exec('COMMIT');
  } finally {
    db.close();
  }
  if (share) {
    share.revoke(project.id);
    delete project.share;
    publish(project);
  }
  Object.assign(project, readProject(project.id));
}

function scan() {
  const previous = archive;
  archive = [];
  for (const dir of readdirSync(root, { withFileTypes: true })) {
    if (!dir.isDirectory() || !valid.test(dir.name)) continue;
    try {
      const project = readProject(dir.name);
      const old = previous.find((p) => p.id === dir.name);
      if (old && !project.incomplete && !old.incomplete) archive.push(old);
      else {
        archive.push(project);
        publish(project);
      }
    } catch (e) {
      console.error(dir.name, e.message);
    }
  }
  archive.sort((a, b) => b.id.localeCompare(a.id));
}
scan();

function disk() {
  const { bavail, blocks, bsize } = statfsSync(root);
  return { disk: (bavail * bsize) / 1e9, total: Math.round((blocks * bsize) / 1e9) };
}
function snapshot() {
  return {
    live: true,
    clock: clock(),
    job,
    drives,
    ...tempo,
    beatOrigin,
    serverTime: current?.duration ?? 0,
    outputs: destinations,
    canPlay,
    midiPorts,
    devices: inputs,
    banks: banks(source, extra),
    projectId: current?.id ?? null,
    recording: {
      inputs: banks(source, extra)
        .filter((d) => !current?.inactive.includes(d.id))
        .map((d) => d.name),
      clock: source?.name,
      bits,
      midi,
      rate: source?.rate,
      count: banks(source, extra).reduce((s, d) => s + d.count, 0),
    },
    stopLocked,
    fault,
    journal,
    resumed: current?.resumed,
    archive,
    storage: { ...disk(), gbPerHour: current?.gbPerHour },
    used: current?.size ?? 0,
    periods: current?.periods.filter((s) => s.device === current.device) ?? [],
    takes: current?.takes ?? [],
    ms: current?.duration ?? 0,
    offline: [...offline, ...absent],
    markers: current?.markers ?? [],
    channels: current?.channels ?? [],
  };
}
function send(socket, value) {
  if (socket.readyState === 1) socket.send(JSON.stringify({ jsonrpc: '2.0', ...value }));
}
function notify(method, params, except) {
  for (const client of ws.clients) if (client !== except) send(client, { method, params });
}
function check(ok, message = 'Invalid parameters', code = -32602) {
  if (!ok) throw { code, message };
}
function acknowledge(event) {
  return new Promise((resolve, reject) => {
    pending = { event, resolve, reject };
  });
}
function start(project) {
  const args = project ? ['resume', join(root, project.id)] : ['new', root, source.id, String(bits)];
  if (project) midi = project.midi;
  child = spawn(exe, args, {
    detached: process.platform !== 'win32',
    env: {
      ...process.env,
      LIVEREX_METERS: '1',
      LIVEREX_METRO: JSON.stringify({ ...(project?.savedTempo ?? tempo), click: false }),
      LIVEREX_INACTIVE: JSON.stringify(project?.inactive ?? []),
      LIVEREX_INPUTS: JSON.stringify(project?.secondary ?? extra),
      LIVEREX_SAMPLES: samples,
      LIVEREX_MIDI: JSON.stringify(midi),
    },
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  child.on('error', console.error);
  child.stdin.on('error', console.error);
  const lines = createInterface({ input: child.stdout });
  lines.on('line', (line) => {
    const [event, value, data] = line.split(' ');
    if (event === 'CLICK_ERROR') {
      fault = 'Click output unavailable';
      logEvent(fault);
      notify('state.changed', snapshot());
    }
    if (event === 'PORTS') {
      const connected = JSON.parse(line.slice(6));
      const next = midi.filter((id) => !connected.includes(id));
      if (next.join() !== offline.join()) {
        for (const id of midi)
          if (offline.includes(id) !== next.includes(id))
            logEvent(
              (midiPorts.find((p) => p.id === id)?.name ?? id) +
                (next.includes(id) ? ' offline' : ' connected'),
            );
        offline = next;
        if (current) notify('state.changed', snapshot());
      }
    }
    if (event === 'MIDI_LOSS') {
      fault = 'MIDI queue full';
      logEvent(fault);
      notify('state.changed', snapshot());
    }
    if (event === 'MIDI') notify('midi.activity', JSON.parse(line.slice(5)));
    if (event === 'SOURCE' && current) {
      const bank = current.banks.find((d) => d.offset === Number(value));
      if (bank && absent.includes(bank.name) === (data === 'true')) {
        logEvent(bank.name + (data === 'false' ? ' offline' : ' connected'));
        absent = absent.filter((name) => name !== bank.name);
        if (data === 'false') {
          absent.push(bank.name);
          levels.fill(0, bank.offset, bank.offset + bank.count);
        }
        notify('state.changed', snapshot());
      }
    }
    if (event === 'AUX' && current) Buffer.from(JSON.parse(data)).copy(levels, Number(value));
    if (event === 'LEVEL' && current) {
      current.duration = Math.round((Number(value) * 1000) / source.rate);
      Buffer.from(JSON.parse(data)).copy(levels);
      for (const c of ws.clients) if (c.readyState === 1 && c.bufferedAmount < 4096) c.send(levels);
    }
    if (pending?.event !== event) return;
    if (event === 'READY') {
      if (!valid.test(value)) return;
      try {
        current = readProject(value);
      } catch (e) {
        console.error(e);
        child.stdin.end();
        return;
      }
      archive = archive.filter((p) => p.id !== value);
      source = inputs.find((d) => d.id === current.device);
      extra = current.secondary;
      levels = Buffer.alloc(current.channels.length);
      bits = current.currentBits;
      if (current.savedTempo) tempo = { ...current.savedTempo, click: false };
      logEvent((current.resumed ? 'Resumed ' : 'Started ') + value);
      current.baseSize = current.size;
      current.baseMs = current.duration;
      fault = '';
    } else if (event === 'REC' || event === 'STOP') {
      const ms = Math.round((Number(value) * 1000) / source.rate);
      if (event === 'REC') current.takes.push({ start: ms, end: null });
      else current.takes.at(-1).end = ms;
    }
    pending.resolve(Number(value));
    pending = null;
  });
  child.once('close', (code) => {
    const finished = code === 0 && (stopping || pending?.event === 'finish');
    const id = current?.id;
    if (current) extra = extra.filter(([id]) => !current.inactive.includes(id));
    child = current = null;
    scan();
    tempo.click = false;
    offline = [];
    absent = [];
    stopLocked = false;
    if (finished) {
      logEvent('Finished ' + id);
      pending?.resolve();
    } else {
      fault = archive.find((p) => p.id === id)?.reason || 'Capture failed. Check the input and disk.';
      logEvent(fault);
      pending?.reject({ code: -32001, message: fault });
    }
    pending = null;
    if (!finished) notify('state.changed', snapshot());
  });
  return acknowledge('READY');
}
async function control(method, p) {
  if (method === 'state.get') return;
  check(!pending, 'Recorder busy', -32002);
  if (['usb.list', 'usb.mount', 'usb.eject', 'usb.mkdir', 'export.start'].includes(method)) {
    check(!usbBusy, 'Wait for the drive operation');
    usbBusy = true;
    try {
      if (method !== 'export.start' || p.target === 'usb') drives = await scanDrives();
      check(!pending && !stopping, 'Recorder busy');
      return await handle(method, p);
    } finally {
      usbBusy = false;
    }
  }
  return handle(method, p);
}
async function handle(method, p) {
  const active = current?.takes.at(-1)?.end === null;
  if (['layout.set', 'project.resume'].includes(method)) check(!worker || p.id !== job.id, 'Wait for export');
  switch (method) {
    case 'clock.set':
      await setClock(p.local);
      logEvent('Recorder time changed');
      return;
    case 'project.recover': {
      const project = archive.find((a) => a.id === p.id);
      check(project?.incomplete, 'Select an incomplete project');
      try {
        await execute(exe, ['recover', join(root, p.id)]);
      } catch {
        check(false, 'Recovery failed. Check free space and complete audio blocks.');
      }
      const recovered = readProject(p.id);
      archive[archive.indexOf(project)] = recovered;
      publish(recovered);
      return;
    }
    case 'usb.list':
    case 'usb.mkdir':
    case 'usb.mount':
    case 'usb.eject': {
      const drive =
        drives.find((d) => d.id === p.drive) ?? (!p.drive && method === 'usb.list' ? drives[0] : null);
      if (!drive && method === 'usb.list') return;
      check(drive, 'Drive unavailable');
      if (['usb.mount', 'usb.eject'].includes(method)) {
        check(!worker || drive.device !== job.device, 'Wait for export');
        if (method === 'usb.eject')
          check(
            !inUse(drive, drives, worker && job.target === 'disk' ? [root, exportsDir] : [root]),
            'The recorder uses this drive',
          );
        await mount(drive, method === 'usb.eject');
        drives = await scanDrives();
      } else if (drive.path)
        drive.entries = browse(drive, p.folder ?? '', method === 'usb.mkdir' ? p.name : undefined);
      return;
    }
    case 'export.cancel':
      check(worker && p.start === job.start, 'No matching export');
      worker.send({ cancel: true });
      return;
    case 'export.start': {
      const project = archive.find((a) => a.id === p.id);
      check(!worker && project && !project.incomplete, 'Project unavailable or export busy');
      const plan = exportPlan(project, p);
      check(plan);
      let dest = exportsDir;
      if (plan.target === 'usb') {
        const drive = drives.find((d) => d.id === p.drive);
        check(drive?.path, 'Select a mounted USB drive');
        dest = directory(drive, p.folder);
        const maxFile =
          plan.format !== 'STEMS'
            ? project.maxFile
            : (plan.size * 1e9 * (project.channels.some((c) => c.partner !== null) ? 2 : 1)) /
                project.channels.length +
              4096;
        check(drive.fs !== 'FAT32' || maxFile < 2 ** 32, 'A file exceeds the FAT32 limit');
        Object.assign(plan, { drive: drive.id, device: drive.device, folder: p.folder });
      } else mkdirSync(dest, { recursive: true });
      const space = statfsSync(dest);
      check(plan.size * 1e9 + 1048576 < space.bavail * space.bsize, 'Not enough disk space');
      if (plan.format !== 'Copy') {
        const { format, codec, raw, markers, metronome } = plan;
        const options = { ...project.exportOptions, format };
        if (format === 'STEMS') Object.assign(options, { codec, raw, markers, metronome });
        if (JSON.stringify(options) !== JSON.stringify(project.exportOptions))
          saveArchiveEvent(project, 'export.options', options);
      }
      job = { ...plan, id: p.id, start: Date.now(), status: 'Running', progress: 0 };
      worker = fork(new URL('./export-worker.mjs', import.meta.url));
      worker.on('error', (e) => {
        job.error = e.message;
      });
      let finalStatus = 'Failed';
      worker.on('message', ({ status, ...update }) => {
        if (status) finalStatus = status;
        Object.assign(job, update);
        if (update.progress !== undefined) notify('export.progress', update);
      });
      worker.on('close', () => {
        job.status = finalStatus;
        worker = null;
        notify('state.changed', snapshot());
      });
      worker.send({ dir: join(root, p.id), dest, job, deviceNames: project.inputs });
      return;
    }
    case 'metro.set':
    case 'tempo.set': {
      check(current, 'Start a project first');
      const bpm = p.bpm ?? tempo.bpm;
      check(Number.isInteger(bpm) && bpm >= 40 && bpm <= 240);
      const metro = method === 'metro.set' ? metroSettings(p, destinations) : tempo.metro;
      const click = method === 'tempo.set' ? (p.click ?? tempo.click) : tempo.click;
      check(typeof click === 'boolean');
      const device = canPlay ? (outputs.find((o) => o.name === metro.output)?.id ?? null) : null;
      const next = { bpm, metro, click, device };
      child.stdin.write('EVENT metro ' + JSON.stringify(next) + '\n');
      beatOrigin = ((await acknowledge('EVENT')) * 1000) / source.rate;
      tempo = next;
      return;
    }
    case 'marker.add':
    case 'channel.label':
    case 'channel.set':
    case 'gates.set': {
      check(current, 'No active project');
      const channels = structuredClone(current.channels);
      if (method !== 'marker.add') {
        updateChannels(channels, method, p, sameBank(current.banks));
        for (const ch of channels) {
          const label = ch.pairLabel ?? ch.label;
          label.color = color(label.preset);
        }
      }
      const kind = method === 'channel.set' && typeof p.arm === 'boolean' ? 'channel.arm' : method;
      child.stdin.write(
        'EVENT ' + kind + ' ' + JSON.stringify(method === 'marker.add' ? null : channels) + '\n',
      );
      const frame = await acknowledge('EVENT');
      if (method === 'marker.add') current.markers.push(Math.round((frame * 1000) / source.rate));
      else current.channels = channels;
      return;
    }
    case 'layout.set': {
      const project = archive.find((a) => a.id === p.id);
      check(project && !project.incomplete);
      const channels = structuredClone(project.channels);
      updateChannels(
        channels,
        'channel.set',
        { index: p.index, partner: p.partner },
        sameBank(project.banks),
      );
      for (const [i, ch] of channels.entries()) {
        ch.arm = project.channels[i].arm;
        ch.gate = project.channels[i].gate;
        ch.dynamics = project.channels[i].dynamics;
        if (ch.pairLabel) ch.pairLabel.color = color(ch.pairLabel.preset);
      }
      saveArchiveEvent(project, 'layout', channels);
      return;
    }
    case 'devices.list': {
      const [audio, ports] = await Promise.all(
        ['inputs', 'midi'].map((cmd) => execute(exe, [cmd], { timeout: 5000 })),
      );
      const found = audioInputs(audio.stdout);
      const connected = parseList(ports.stdout);
      for (const bank of current?.banks ?? []) if (!found.some((d) => d.id === bank.id)) found.push(bank);
      for (const port of midiPorts)
        if (midi.includes(port.id) && !connected.some((d) => d.id === port.id)) connected.push(port);
      inputs = found;
      midiPorts = connected;
      if (!child) {
        source = inputs.find((d) => d.id === source?.id) ?? inputs[0];
        extra = extra.filter(([id]) => id !== source?.id && inputs.some((d) => d.id === id));
      }
      return;
    }
    case 'recording.set': {
      const device = inputs.find((d) => d.id === p.device);
      check(device && Number.isInteger(p.bits) && (p.bits === 32 || (p.bits >= 16 && p.bits <= 24)));
      const ports = p.midi ?? [];
      check(
        Array.isArray(ports) &&
          new Set(ports).size === ports.length &&
          ports.every((id) => midiPorts.some((m) => m.id === id)),
      );
      const more = p.secondary ?? [];
      check(
        Array.isArray(more) &&
          !more.includes(device.id) &&
          new Set(more).size === more.length &&
          more.every((id) => inputs.some((d) => d.id === id)),
      );
      const selected = more.map((id) => [id, inputs.find((d) => d.id === id).count]);
      if (current) {
        check(p.projectId === current.id, 'Reload the active project');
        check(device.id === source.id, 'The clock source is fixed during capture');
        const all = [...extra, ...selected.filter(([id]) => !extra.some(([old]) => old === id))];
        const inactive = all.map(([id]) => id).filter((id) => !more.includes(id));
        const activeProject = current;
        child.stdin.write('CONFIG ' + JSON.stringify([p.bits, all, inactive, ports]) + '\n');
        await acknowledge('CONFIG');
        check(current === activeProject, 'Capture ended');
        extra = all;
        current.secondary = all;
        current.inactive = inactive;
        current.banks = banks(source, all);
        const count = current.banks.reduce((sum, d) => sum + d.count, 0);
        current.channels.push(...defaults(count - current.channels.length));
        const previous = levels;
        levels = Buffer.alloc(count);
        previous.copy(levels);
        absent = absent.filter((name) =>
          current.banks.some((d) => d.name === name && !inactive.includes(d.id)),
        );
        offline = offline.filter((id) => ports.includes(id));
        logEvent('Recording settings updated');
      } else {
        check(!p.projectId, 'Capture ended');
        extra = selected;
      }
      midi = ports;
      source = device;
      bits = p.bits;
      return;
    }
    case 'project.start':
    case 'project.resume': {
      check(!child && source && disk().disk > 0.3, 'Check the active project, input and disk');
      if (method === 'project.start') return start();
      const project = archive.find((a) => a.id === p.id);
      check(project?.available && !project.incomplete, 'Cannot resume this project');
      share?.revoke(p.id);
      delete project.share;
      return start(project);
    }
    case 'stop.lock':
      check(current && typeof p.locked === 'boolean');
      stopLocked = p.locked;
      return;
    case 'project.finish':
    case 'take.start':
    case 'take.stop': {
      check(current, 'No active project');
      if (method === 'project.finish')
        check(p.id === current.id && !active && !stopLocked, 'Stop and unlock first');
      if (method === 'take.start') check(!active, 'Take already active');
      if (method === 'take.stop') check(active && !stopLocked, 'STOP is locked or no take is active');
      const cmd = method === 'project.finish' ? 'finish' : method === 'take.start' ? 'REC' : 'STOP';
      child.stdin.write(cmd + '\n');
      return acknowledge(cmd);
    }
    default:
      check(false, 'Method not found', -32601);
  }
}
ws.on('connection', (socket) =>
  socket.on('error', console.error).on('message', async (data, binary) => {
    let id = null;
    try {
      check(!binary, 'Invalid request', -32600);
      const req = JSON.parse(data.toString());
      check(
        req?.jsonrpc === '2.0' &&
          typeof req.method === 'string' &&
          (req.id == null || ['number', 'string'].includes(typeof req.id)),
        'Invalid request',
        -32600,
      );
      id = req.id;
      const params = req.params === undefined ? {} : req.params;
      check(params && typeof params === 'object' && !Array.isArray(params));
      await control(req.method, params);
      const result = snapshot();
      if (id !== undefined) send(socket, { id, result });
      if (req.method !== 'state.get') notify('state.changed', result, id === undefined ? null : socket);
    } catch (e) {
      const error =
        e instanceof SyntaxError
          ? { code: -32700, message: 'Parse error' }
          : Number.isInteger(e.code)
            ? e
            : { code: -32603, message: 'Recorder error' };
      if (id !== undefined) send(socket, { id, error });
    }
  }),
);
setInterval(() => {
  if (!current) return;

  try {
    current.size = readProject(current.id).size;
    const storage = disk();
    const elapsed = current.duration - current.baseMs;
    if (elapsed > 5000 && current.size > current.baseSize)
      current.gbPerHour = storage.gbPerHour = ((current.size - current.baseSize) * 3600000) / elapsed;
    notify('storage.changed', { clock: clock(), storage, used: current.size, ms: current.duration });
  } catch (e) {
    console.error(e.message);
  }
}, 2000).unref();
let stopping = false;
function shutdown() {
  if (stopping) return;
  stopping = true;
  server.close();
  for (const client of ws.clients) client.terminate();
  if (worker?.connected) worker.send({ cancel: true });
  // EOF lets the recorder drain its queues and close the active take.
  if (child && !child.stdin.writableEnded) child.stdin.end();
}
process.on('SIGINT', shutdown);
process.on('SIGTERM', shutdown);
server.listen(Number(process.env.PORT ?? 8790), process.env.HOST ?? '127.0.0.1', () => {
  console.log('http://' + server.address().address + ':' + server.address().port);
});
