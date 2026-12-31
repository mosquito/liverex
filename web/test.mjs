import { existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, renameSync, rmSync, symlinkSync, writeFileSync } from 'node:fs';
import { join } from 'node:path';
import { tmpdir } from 'node:os';
import { deviceFolder, exportPlan, usbFiles } from './projects.mjs';
import { tapTempo, zeroLevel } from './recording.mjs';
import { autoGate } from './gate.mjs';
import { defaults } from './channels.mjs';
import { presets, title } from './palette.mjs';
import { instruments } from './instruments.mjs';
import test from 'node:test';
import assert from 'node:assert/strict';
import { execFileSync, spawn } from 'node:child_process';
import { on, once } from 'node:events';
import WebSocket from 'ws';

const channels = [1, 0, null].map((partner) => ({ partner, gate: -54 }));
const banks = [{ offset: 0, count: 3 }];
test('set one gate per pair and skip digital silence', () => {
  const run = autoGate(channels, banks);
  run.add([1, 64, 200]);
  run.add([0, 0, 0]);
  run.add([64, 1, 200]);
  assert.deepEqual(run.gates, [-72, -72, -62]);
  assert.deepEqual(channels.map((c) => c.gate), [-54, -54, -54]);
});
test('use the mean in dBFS for this measurement only', () => {
  const run = autoGate(channels, banks, 2);
  run.add([255, 255, 103]);
  run.add([255, 255, 128]);
  assert.deepEqual(run.gates, [-54, -54, -52]);
  const next = autoGate(channels, banks, 2);
  next.add([255, 255, 0]);
  assert.deepEqual(next.gates, [-54, -54, -54]);
  next.add([255, 255, 154]);
  assert.equal(next.gates[2], -80);
});
test('ignore inputs outside the active banks', () => {
  const run = autoGate(channels, [{ offset: 2, count: 1 }]);
  run.add([200, 200, 1]);
  assert.deepEqual(run.gates, [-54, -54, -97]);
});

test('calculate the half-step threshold for signed PCM', () => {
  assert.deepEqual([16, 17, 18, 24].map(zeroLevel), ['-96.3', '-102.4', '-108.4', '-144.5']);
});

test('plan full and joined exports without changing the source', () => {
  const project = {
    inputs: ['XR18'],
    bits: 24,
    duration: 10000,
    takes: [
      { start: 500, end: 1500 },
      { start: 5000, end: 8000 },
    ],
  };
  project.markers = [700, 3000, 5000, 8000];
  project.tempoMap = [
    { frame: 0, bpm: 120 },
    { frame: 48000 * 3, bpm: 90 },
  ];
  const options = { format: 'STEMS', target: 'disk', codec: 'WAV', raw: false };
  const [click, markers] = exportPlan(project, { ...options, metronome: true, markers: true }).midi;
  assert.deepEqual(markers.points, [200, 1000]);
  assert.deepEqual(click.changes, [
    { frame: 0, bpm: 120 },
    { frame: 48000, bpm: 90 },
  ]);
  for (const codec of ['WAV', 'FLAC']) {
    const usb = exportPlan(project, { ...options, target: 'usb', codec });
    assert.equal(usb.codec, codec);
    assert.equal(usb.duration, 4000);
  }
  assert.equal(exportPlan(project, options).duration, 4000);
  assert.equal(exportPlan(project, { ...options, raw: true }).duration, 10000);
  assert.equal(exportPlan({ ...project, takes: [] }, options), null);
  assert.equal(exportPlan({ ...project, bits: 32 }, { ...options, codec: 'FLAC' }), null);
  for (const codec of ['Opus', 'AAC']) {
    const small = exportPlan({ ...project, bits: 32 }, { ...options, codec, bitrate: 96 });
    const wav = exportPlan(project, options);
    assert.equal(small.bitrate, 96);
    assert.ok(Math.abs(wav.size / small.size - (48 * 8 * (project.bits === 32 ? 4 : 3)) / 96 / 1.2) < 1e-9);
    assert.equal(exportPlan(project, { ...options, codec }), null);
    assert.equal(exportPlan(project, { ...options, codec, bitrate: 100 }), null);
  }
  assert.equal(exportPlan(project, { format: 'RPP', target: 'disk', raw: true }), null);
  const rpp = { format: 'RPP', target: 'usb' };
  assert.equal(exportPlan(project, rpp).media, 'WavPack');
  const small = exportPlan(project, { ...rpp, media: 'Vorbis', bitrate: 96 });
  assert.equal(small.duration, 10000);
  assert.deepEqual(
    usbFiles(project, small)
      .slice(0, 2)
      .map((f) => f.path),
    ['session.rpp', 'media/Input 01.ogg'],
  );
  for (const bad of [{ media: 'MP3' }, { media: 'WAV' }, { media: 'Opus' }, { media: 'Vorbis', bitrate: 256 }])
    assert.equal(exportPlan(project, { ...rpp, ...bad }), null);
  assert.equal(exportPlan({ ...project, bits: 32 }, { ...rpp, media: 'ALAC' }), null);
  assert.equal(exportPlan(project, { format: 'Copy', target: 'disk' }), null);
});
for (const live of [false, true]) {
test('require a signed cookie and matching origin on ' + (live ? 'Rust' : 'demo'), {
  timeout: 10000,
  skip: live && !process.env.LIVEREX_TEST_INPUT && !process.env.LIVEREX_BIN,
}, async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'liverex-login-'));
  const name = '2026-01-02_10-20-30-STEMS-abc123';
  mkdirSync(join(root, 'exports', name), { recursive: true });
  writeFileSync(join(root, 'exports', name, 'a.wav'), 'sound');
  const child = spawn(live ? process.env.LIVEREX_BIN ?? '../target/release/liverex' : process.execPath,
    live ? ['serve'] : ['mock.mjs'], {
    env: {
      ...process.env,
      HOST: '127.0.0.1',
      PORT: '0',
      LIVEREX_PASSWORD: 'test',
      MOCK_RECORDINGS: root,
      RECORDINGS: root,
      EXPORTS: join(root, 'exports'),
      MOCK_NTP: '0',
    },
  });
  t.after(async () => {
    if (child.kill()) await once(child, 'exit');
    rmSync(root, { recursive: true, force: true });
  });
  const origin = String((await once(child.stdout, 'data'))[0]).trim();
  assert.equal((await fetch(origin + '/app.js?v=2')).status, 200);
  assert.equal((await fetch(origin + '/project.sqlite3')).status, 404);
  const url = origin.replace('http:', 'ws:') + '/ws';
  const login = (body) => fetch(origin + '/session', { method: 'POST', headers: { Origin: origin }, body });
  assert.equal((await fetch(origin + '/session')).status, 401);
  assert.equal((await login('wrong')).status, 401);
  assert.equal((await login('test'.padEnd(1025))).status, live ? 413 : 401);
  const page = await login('test');
  assert.equal(page.status, 204);
  const cookie = page.headers.get('set-cookie');
  assert.match(cookie, /HttpOnly; SameSite=Strict/);
  const options = { origin, headers: { Cookie: cookie.split(';')[0] } };
  assert.equal((await fetch(origin + '/session', { headers: options.headers })).status, 204);
  const forged = options.headers.Cookie.replace(/=./, '=9');
  assert.equal((await fetch(origin + '/session', { headers: { Cookie: forged } })).status, 401);
  const link = `${origin}/exports/${name}.zip`;
  assert.equal((await fetch(link)).status, 401);
  assert.equal((await fetch(link, { headers: options.headers })).status, live ? 200 : 404);
  assert.equal((await fetch(`${origin}/exports/..%2f${name}.zip`, { headers: options.headers })).status, 404);
  const project = `${origin}/projects/2000-01-01_00-00-00.zip`;
  assert.equal((await fetch(project)).status, 401);
  assert.equal((await fetch(project, { headers: options.headers })).status, 404);
  const socket = new WebSocket(url, options);
  t.after(() => socket.terminate());
  await once(socket, 'open');
  await assert.rejects(once(new WebSocket(url, { origin }), 'open'), live ? /403/ : /401/);
  await assert.rejects(once(new WebSocket(url, { ...options, origin: 'http://other' }), 'open'), live ? /403/ : /401/);
});

}

test('the demo keeps, sends and deletes a local export', { timeout: 15000 }, async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'liverex-'));
  const child = spawn(process.execPath, ['mock.mjs'], {
    env: { ...process.env, HOST: '127.0.0.1', PORT: '0', LIVEREX_PASSWORD: '', MOCK_RECORDINGS: root },
  });
  t.after(async () => {
    if (child.kill()) await once(child, 'exit');
    rmSync(root, { recursive: true, force: true });
  });
  const origin = String((await once(child.stdout, 'data'))[0]).trim();
  const socket = new WebSocket(origin.replace('http:', 'ws:') + '/ws', { origin });
  t.after(() => socket.terminate());
  await once(socket, 'open');
  const states = [];
  socket.on('message', (data, binary) => {
    if (binary) return;
    const message = JSON.parse(data);
    states.push(message.result ?? message.params ?? message.error);
  });
  const until = async (check) => {
    while (!states.some(check)) await new Promise((resolve) => setTimeout(resolve, 20));
    return states.find(check);
  };
  const send = (id, method, params) =>
    socket.send(JSON.stringify({ jsonrpc: '2.0', id, method, params }));
  send(1, 'state.get');
  const { id } = (await until((s) => s.archive)).archive.find((p) => !p.incomplete);
  send(2, 'export.start', { id, format: 'RPP', media: 'FLAC', target: 'disk' });
  const [item] = (await until((s) => s.exports?.length)).exports;
  assert.equal(item.id, id);
  assert.equal(item.media, 'FLAC');
  const response = await fetch(`${origin}/exports/${item.name}.zip`);
  assert.equal(response.status, 200);
  const names = async (response) => {
    const file = join(root, 'x.zip');
    writeFileSync(file, Buffer.from(await response.arrayBuffer()));
    execFileSync('unzip', ['-tq', file]);
    return String(execFileSync('unzip', ['-Z1', file]));
  };
  assert.match(await names(response), new RegExp(`^${item.name}/session.rpp\n${item.name}/media/Input 01.flac\n`));
  const project = await fetch(`${origin}/projects/${id}.zip`);
  assert.equal(project.status, 200);
  assert.match(await names(project), new RegExp(`^${id}/project.sqlite3\n${id}/media/`));
  assert.equal((await fetch(`${origin}/projects/2000-01-01_00-00-00.zip`)).status, 404);
  states.length = 0;
  send(3, 'export.delete', { name: item.name });
  assert.deepEqual((await until((s) => s.exports)).exports, []);
  assert.equal((await fetch(`${origin}/exports/${item.name}.zip`)).status, 404);
  send(4, 'export.delete', { name: item.name });
  assert.equal((await until((s) => s.code)).code, -32602);
  states.length = 0;
  send(5, 'project.delete', { id });
  assert.ok(!(await until((s) => s.archive)).archive.some((p) => p.id === id));
  assert.ok(!existsSync(join(root, id)));
  const [deleted] = readdirSync(join(root, '.trash'));
  assert.ok(existsSync(join(root, '.trash', deleted, 'recordings', id, 'project.sqlite3')));
});

test('the demo finds, connects and forgets a Bluetooth device', { timeout: 15000 }, async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'liverex-'));
  const child = spawn(process.execPath, ['mock.mjs'], {
    env: { ...process.env, HOST: '127.0.0.1', PORT: '0', LIVEREX_PASSWORD: '', MOCK_RECORDINGS: root },
  });
  t.after(async () => {
    if (child.kill()) await once(child, 'exit');
    rmSync(root, { recursive: true, force: true });
  });
  const origin = String((await once(child.stdout, 'data'))[0]).trim();
  const socket = new WebSocket(origin.replace('http:', 'ws:') + '/ws', { origin });
  t.after(() => socket.terminate());
  await once(socket, 'open');
  let state;
  socket.on('message', (data, binary) => {
    if (!binary) state = JSON.parse(data).result ?? JSON.parse(data).params ?? state;
  });
  const until = async (check) => {
    while (!state?.bluetooth || !check(state)) await new Promise((resolve) => setTimeout(resolve, 20));
  };
  const send = (method, params) => socket.send(JSON.stringify({ jsonrpc: '2.0', id: 1, method, params }));
  send('bluetooth.search');
  await until((s) => s.bluetooth.busy === 'search');
  await until((s) => !s.bluetooth.busy && s.bluetooth.devices.length);
  const [{ id, known }] = state.bluetooth.devices;
  assert.equal(known, false);
  const port = (s) => s.midiPorts.some((p) => p.id === id);
  assert.ok(!port(state));
  send('bluetooth.connect', { id });
  await until((s) => port(s) && s.bluetooth.devices[0].known);
  const to = state.midiOutputs[0].key;
  send('route.set', { from: id, to, channel: 17 });
  send('route.set', { from: id, to: 'nothing', channel: null });
  send('route.set', { from: id, to, channel: null });
  await until((s) => s.routes.length);
  send('route.set', { from: id, to, channel: null, velocity: 255 });
  await until((s) => s.routes[0].velocity === 255);
  send('route.set', { from: id, to, channel: 5 });
  await until((s) => s.routes[0].channel === 5);
  assert.equal(state.routes.length, 1);
  send('route.set', { from: id, to, fromChannel: 0, channel: 6 });
  send('route.set', { from: id, to, fromChannel: 2, channel: 6 });
  await until((s) => s.routes.length === 2);
  assert.deepEqual(
    state.routes.map((r) => [r.fromChannel, r.channel]),
    [
      [null, 5],
      [2, 6],
    ],
  );
  send('route.delete', { from: id, to, fromChannel: 2, channel: 6 });
  await until((s) => s.routes.length === 1);
  send('route.delete', { from: id, to, channel: 5 });
  await until((s) => !s.routes.length);
  send('route.set', { from: id, to, channel: null });
  await until((s) => s.routes.length);
  send('bluetooth.phone', {});
  await until((s) => s.bluetooth.busy === 'phone');
  send('bluetooth.phone', { on: false });
  await until((s) => !s.bluetooth.busy);
  assert.deepEqual(state.bluetooth.phones, []);
  send('bluetooth.phone', {});
  await until((s) => !s.bluetooth.busy && s.bluetooth.phones.length);
  const music = state.audioInputs.find((d) => d.label === 'Phone').key;
  send('audio.route.set', { from: music, to: 'headphones' });
  await until((s) => s.audioRoutes.some((r) => r.from === music && r.state === 'Offline'));
  send('bluetooth.rename', { id: state.bluetooth.phones[0].id, name: ' Anna ' });
  await until((s) => s.bluetooth.phones[0].name === 'Anna');
  assert.equal(state.audioInputs.find((d) => d.key === music).label, 'Anna');
  assert.equal(state.audioRoutes.find((r) => r.from === music).fromName, 'Anna');
  send('bluetooth.forget', { id: state.bluetooth.phones[0].id });
  await until((s) => !s.bluetooth.busy && !s.bluetooth.phones.length);
  assert.ok(!state.audioInputs.some((d) => d.key === music) && !state.audioRoutes.length);
  assert.ok(port(state));
  send('bluetooth.forget', { id });
  await until((s) => !port(s) && !s.bluetooth.devices.length && !s.routes.length);
  const sound = { from: state.audioInputs[0].key, to: 'headphones' };
  send('audio.route.set', { ...sound, fromChannel: 1, toChannel: 2, pair: true });
  send('audio.route.set', { ...sound, fromChannel: 17, toChannel: 1, pair: true });
  await until((s) => s.audioRoutes.length);
  assert.equal(state.audioRoutes[0].fromChannel, 17);
  send('audio.route.set', { id: state.audioRoutes[0].id, level: -12 });
  await until((s) => s.audioRoutes[0].level === -12);
  send('audio.route.set', { id: state.audioRoutes[0].id, level: 20 });
  await until((s) => s.audioRoutes[0].level === 20);
  send('audio.route.delete', { id: state.audioRoutes[0].id });
  await until((s) => !s.audioRoutes.length);
});

test('control and meter frames share one connection', { timeout: 5000 }, async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'liverex-'));
  let server, socket, messages;
  async function start() {
    server = spawn(process.execPath, ['mock.mjs'], {
      env: { ...process.env, MOCK_RECORDINGS: root, MOCK_NTP: '0', HOST: '127.0.0.1', PORT: '0' },
    });
    const origin = String((await once(server.stdout, 'data'))[0]).trim();
    socket = new WebSocket(origin.replace('http:', 'ws:') + '/ws', { origin });
    // Two messages can arrive at once, so they wait here until somebody asks.
    messages = on(socket, 'message');
    await once(socket, 'open');
  }
  async function stop() {
    socket?.terminate();
    if (server.exitCode === null) {
      server.kill();
      await once(server, 'exit');
    }
  }
  t.after(async () => {
    await stop();
    rmSync(root, { recursive: true, force: true });
  });
  await start();

  async function receive(binary) {
    for (;;) {
      const [data, isBinary] = (await messages.next()).value;
      if (isBinary === binary) return binary ? data : JSON.parse(data);
    }
  }
  async function request(id, method, params) {
    socket.send(JSON.stringify({ jsonrpc: '2.0', id, method, params }));
    const response = await receive(false);
    assert.equal(response.id, id);
    assert.equal(response.jsonrpc, '2.0');
    return response;
  }

  const configure = (params) => request(15, 'recording.set', params);
  const zoom = { inputs: ['Zoom R16'], clock: 'Zoom R16', bits: 32, midi: ['din-1', 'virtual-1'] };
  for (const bad of [
    { midi: ['din-1', 'din-1'] },
    { midi: ['unknown'] },
    { midi: null },
    { inputs: [] },
    { inputs: ['Zoom R16', 'Zoom R16'] },
    { clock: 'XR18' },
    { bits: 25 },
    { bits: 17.5 },
    { bits: 15 },
    { inputs: ['unknown'], clock: 'unknown' },
  ])
    assert.equal((await configure({ ...zoom, ...bad })).error.code, -32602);
  assert.deepEqual((await configure(zoom)).result.recording, zoom);
  const frame = await receive(true);
  assert.ok(frame.subarray(0, 18).every((v) => v === 0));
  assert.ok(frame.subarray(18).every((v) => v > 0));
  assert.deepEqual(
    (await configure({ inputs: zoom.inputs, clock: zoom.clock, bits: 24 })).result.recording.midi,
    zoom.midi,
  );
  for (const bits of [16, 17, 18, 24]) {
    const config = { inputs: ['XR18', 'Zoom R16'], clock: 'XR18', bits, midi: [] };
    assert.deepEqual((await configure(config)).result.recording, config);
  }
  assert.equal((await request(0, 'stop.lock', { locked: true })).result.stopLocked, true);
  const { result } = await request(1, 'take.start');
  assert.equal(result.channels.length, 26);
  assert.equal((await request(21, 'project.finish', { id: result.projectId })).error.code, -32602);
  const job = { id: result.archive[0].id, format: 'RPP', target: 'disk' };
  assert.equal((await request(22, 'export.start', { ...job, id: result.projectId })).error.code, -32602);
  assert.equal(
    (await request(23, 'export.start', { ...job, format: 'STEMS', target: 'usb', raw: true, codec: 'WAV' }))
      .error.code,
    -32002,
  );
  const running = (await request(24, 'export.start', job)).result;
  assert.equal(running.job.status, 'Running');
  assert.equal((await request(25, 'export.start', job)).error.code, -32602);
  const canceled = (await request(26, 'export.cancel', { start: running.job.start })).result;
  assert.equal(canceled.job.status, 'Canceled');
  assert.equal(canceled.takes[0].end, null);
  assert.equal(result.takes[0].end, null);
  assert.equal((await receive(true)).length, 26);
  assert.equal((await request(2, 'channel.set', { index: 0, arm: false })).result.channels[0].arm, false);
  assert.equal((await request(3, 'marker.add')).result.markers.length, 1);
  assert.equal((await request(6, 'take.stop')).error.code, -32001);
  const unlocked = await request(7, 'stop.lock', { locked: false });
  assert.equal(unlocked.result.takes[0].end, null);
  assert.ok((await request(4, 'take.stop')).result.takes[0].end > 0);
  assert.equal((await receive(true)).length, 26);
  assert.equal((await request(5, 'channel.set', { index: 26, arm: true })).error.code, -32602);
  assert.equal((await request(8, 'channel.set', { index: 0, gate: -100 })).result.channels[0].gate, -100);
  assert.equal((await request(9, 'channel.set', { index: 0, gate: -101 })).error.code, -32602);
  const set = async (index, params) => request(10, 'channel.set', { index, ...params });
  assert.equal(title(defaults(1)[0].label, 0), 'Audio 1');
  assert.notEqual(instruments.Audio, instruments.Mic);
  assert.deepEqual(Object.keys(instruments).sort(), [...presets].sort());
  assert.equal(title(result.channels[18].label, 18), 'Vocal 1');
  const label = { index: 7, partner: null, preset: 'Synth', suffix: 'S', custom: '' };
  const rename = (changes) => request(11, 'channel.label', { ...label, ...changes });
  for (const bad of [{ preset: 'bad' }, { suffix: 'X' }, { custom: 'x'.repeat(41) }])
    assert.equal((await rename(bad)).error.code, -32602);
  const mono = (await rename({})).result.channels[7].label;
  assert.equal(title(mono, 7), 'Synth S');
  assert.equal((await set(17, { partner: 18 })).error.code, -32602);
  assert.equal((await set(8, { partner: 7 })).result.channels[7].partner, 8);
  assert.equal((await rename({})).error.code, -32602);
  const pair = (await rename({ partner: 8, suffix: '$NUM' })).result.channels[7].pairLabel;
  assert.equal(title(pair, 7, 8), 'Synth 8–9');
  const custom = (await rename({ partner: 8, custom: '  Keys A  ' })).result.channels[7].pairLabel;
  assert.equal(title(custom, 7, 8), 'Keys A');
  const gates = Array(26).fill(-62);
  for (const bad of [[], [1, ...gates.slice(1)], gates.with(7, -61)])
    assert.equal((await request(12, 'gates.set', { gates: bad })).error.code, -32602);
  assert.equal((await request(13, 'state.get')).result.channels[0].gate, -100);
  assert.deepEqual(
    (await request(14, 'gates.set', { gates })).result.channels.map((ch) => ch.gate),
    gates,
  );
  assert.equal((await set(6, { partner: 7 })).error.code, -32602);
  assert.equal((await set(7, { gate: -36 })).result.channels[8].gate, -36);
  assert.equal((await set(8, { arm: false })).result.channels[7].arm, false);
  const split = (await set(7, { partner: null })).result.channels;
  assert.equal(split[8].partner, null);
  assert.equal(split[7].pairLabel, undefined);
  assert.deepEqual(split[7].label, mono);
  assert.deepEqual(split[8].label, result.channels[8].label);
  assert.equal((await set(8, { arm: true })).result.channels[7].arm, false);

  const closed = (await request(30, 'project.finish', { id: result.projectId })).result;
  assert.equal(closed.projectId, null);
  assert.equal(closed.archive[0].id, result.projectId);
  assert.equal(closed.archive[0].markers.length, 1);
  assert.equal(closed.archive[0].takes.length, 1);
  assert.equal((await request(31, 'take.start')).error.code, -32602);
  const opened = (await request(32, 'project.start')).result;
  assert.notEqual(opened.projectId, result.projectId);
  assert.deepEqual(opened.takes, [{ start: 0, end: null }]);
  assert.equal(opened.markers.length, 0);
  assert.equal((await request(33, 'project.start')).error.code, -32602);

  const resume = (current) => request(34, 'project.resume', { id: result.projectId, current });
  assert.equal((await resume(null)).error.code, -32602);
  assert.ok((await request(35, 'take.start')).error);
  assert.equal((await resume(opened.projectId)).error.code, -32602);
  await request(36, 'take.stop');
  await request(37, 'stop.lock', { locked: true });
  assert.equal((await resume(opened.projectId)).error.code, -32602);
  await request(38, 'stop.lock', { locked: false });
  await configure(zoom);
  await set(7, { partner: 8 });
  await set(0, { gate: -15 });
  await request(38, 'tempo.set', { bpm: 142 });
  assert.equal((await resume(opened.projectId)).error.code, -32602);
  assert.equal((await resume()).error.code, -32602);
  assert.equal((await request(34, 'state.get')).result.projectId, opened.projectId);
  await request(34, 'project.finish', { id: opened.projectId });
  const resumed = (await resume()).result;
  assert.equal(resumed.projectId, result.projectId);
  assert.equal(resumed.archive[0].id, opened.projectId);
  assert.ok(!resumed.archive.some((a) => a.id === resumed.projectId));
  const original = closed.archive[0];
  assert.equal(resumed.periods.length, 2);
  assert.deepEqual(resumed.recording, closed.recording);
  assert.deepEqual(resumed.channels, closed.channels);
  assert.equal(resumed.bpm, closed.bpm);
  assert.deepEqual(resumed.periods[1].midi, closed.recording.midi);
  assert.deepEqual(resumed.periods[1].inputs, closed.recording.inputs);
  assert.deepEqual(resumed.periods[0], original.periods[0]);
  assert.equal(resumed.periods[0].file, 'multitrack-' + result.projectId + '.wv');
  assert.equal(resumed.periods[1].start, original.duration);
  assert.notEqual(resumed.periods[1].file, resumed.periods[0].file);
  assert.deepEqual(resumed.takes, original.takes);
  assert.deepEqual(resumed.markers, original.markers);
  assert.ok(resumed.ms >= original.duration);
  assert.ok(resumed.used >= original.size);
  await request(39, 'take.start');
  await request(40, 'marker.add');
  await request(41, 'take.stop');
  const saved = (await request(42, 'project.finish', { id: result.projectId })).result.archive[0];
  assert.equal(saved.takes.length, 2);
  assert.ok(saved.takes[1].start >= original.duration);
  assert.equal(saved.markers.length, 2);
  const transfer = (await request(43, 'export.start', { ...job, id: saved.id })).result;
  assert.equal((await resume(null)).error.code, -32602);
  await request(44, 'export.cancel', { start: transfer.job.start });
  const again = (await resume(null)).result;
  assert.equal(again.takes.length, 2);
  assert.equal(new Set(again.periods.map((p) => p.file)).size, 3);
  assert.equal(again.periods[2].start, saved.duration);
  for (const local of ['2025-02-29T10:00:00', '2026-03-01T25:01:00', 'invalid'])
    assert.equal((await request(45, 'clock.set', { local })).error.code, -32602);
  await request(46, 'take.start');
  const before = (await request(47, 'marker.add')).result;
  const local = '2024-02-29T14:35:12';
  const after = (await request(48, 'clock.set', { local })).result;
  assert.ok(Math.abs(after.clock.now - new Date(local).getTime()) < 1000);
  assert.equal(after.projectId, before.projectId);
  assert.deepEqual(after.periods, before.periods);
  assert.deepEqual(after.markers, before.markers);
  assert.deepEqual(after.takes, before.takes);
  assert.ok(after.ms >= before.ms && after.ms - before.ms < 1000);
  await request(49, 'take.stop');
  await request(50, 'project.finish', { id: result.projectId });
  const restored = (await resume(null)).result;
  assert.match(restored.periods.at(-1).file, /^multitrack-2024-02-29_14-35-/);
  for (const suffix of [1, 2]) {
    await request(51, 'project.finish', { id: result.projectId });
    await request(53, 'clock.set', { local });
    const repeated = (await resume(null)).result;
    assert.equal(repeated.periods.at(-1).file, 'multitrack-2024-02-29_14-35-12_' + suffix + '.wv');
    assert.deepEqual(repeated.periods.slice(0, restored.periods.length), restored.periods);
  }
  await request(51, 'project.finish', { id: result.projectId });
  assert.match((await request(52, 'project.start')).result.projectId, /^2024-02-29_14-35-/);

  const metro = { ...result.metro, signature: '11/16', level: -30, first: 18, pair: false };
  assert.equal((await request(54, 'metro.set', { ...metro, pair: true })).error.code, -32602);
  for (const patch of [
    { signature: '0/4' },
    { signature: '33/4' },
    { signature: '11/3' },
    { signature: '11/16/2' },
    { accents: [11] },
    { bpm: 241 },
    { accentLevel: 1 },
    { beatLevel: -41 },
    { subLevel: 1 },
  ])
    assert.equal((await request(54, 'metro.set', { ...metro, ...patch })).error.code, -32602);
  const applied = (await request(55, 'metro.set', { ...metro, bpm: 150 })).result;
  assert.equal(applied.bpm, 150);
  assert.ok(!('lengthMs' in applied.metro));
  assert.deepEqual(applied.metro, metro);
  const updated = (await request(56, 'tempo.set', { bpm: 132 })).result;
  assert.deepEqual(
    updated.tempoMap.map((t) => t.signature),
    ['4/4', '11/16', '11/16'],
  );
  assert.equal(updated.tempoMap.at(-1).bpm, 132);
  assert.ok(updated.channels.every((ch) => ch.dynamics.enabled && ch.gate === -100));
  const dynamics = { ...updated.channels[0].dynamics, enabled: true, hold: 500 };
  assert.ok(
    (await request(57, 'channel.set', { index: 0, dynamics: { ...dynamics, enabled: false } })).error,
  );
  assert.equal(
    (await request(57, 'channel.set', { index: 0, dynamics: { ...dynamics, attack: -1 } })).error.code,
    -32602,
  );
  assert.deepEqual(
    (await request(58, 'channel.set', { index: 0, dynamics })).result.channels[0].dynamics,
    dynamics,
  );

  await request(59, 'recording.set', result.recording);
  assert.ok((await request(60, 'take.start')).error);
  await request(61, 'stop.lock', { locked: true });
  const port = async (name, online) => (await request(62, 'demo.port', { name, online })).result;
  assert.equal((await port('Zoom R16', false)).takes.at(-1).end, null);
  const rec = await port('Zoom R16', true);
  assert.notEqual(rec.periods.at(-1).gaps[0].file, rec.periods.at(-1).file);
  assert.equal((await port('usb-keys', false)).projectId, rec.projectId);
  const lost = await port('XR18', false);
  assert.equal(lost.projectId, null);
  assert.equal(lost.stopLocked, false);
  assert.ok(lost.archive[0].takes.at(-1).end !== null);
  assert.equal((await request(63, 'project.start')).error.code, -32004);
  await port('XR18', true);
  await request(64, 'project.start');
  const broken = (await request(65, 'demo.disk')).result.archive[0];
  assert.ok(broken.incomplete);
  assert.equal((await request(66, 'demo.recover', { id: broken.id })).result.archive[0].incomplete, false);

  const drive = 'usb1',
    folder = 'Sessions';
  const create = (name) => request(67, 'usb.mkdir', { drive, folder, name });
  assert.equal((await create('../bad')).error.code, -32602);
  assert.ok((await create('Группа')).result);
  assert.equal((await create('ГРУППА')).error.code, -32602);
  const copy = { id: broken.id, format: 'Copy', target: 'usb', drive, folder: 'Sessions/Группа' };
  assert.equal((await request(68, 'export.start', { ...copy, folder: 'Readme.txt' })).error.code, -32602);
  const active = (await request(69, 'project.start')).result;
  assert.equal((await request(70, 'export.start', copy)).result.job.folder, copy.folder);
  assert.equal((await request(71, 'usb.eject', { drive })).error.code, -32602);
  const interrupted = (await request(72, 'demo.remove', { drive })).result;
  assert.equal(interrupted.job.status, 'Interrupted');
  assert.equal(interrupted.projectId, active.projectId);
  assert.equal(interrupted.drives[0].free, active.drives[0].free);
  await request(73, 'demo.insert', { drive });
  assert.equal((await request(74, 'usb.eject', { drive })).result.drives[0].status, 'Safe to remove');
  assert.equal((await request(75, 'export.start', copy)).error.code, -32005);
  assert.equal(
    (await request(76, 'export.start', { ...copy, drive: 'usb2', folder: '', id: job.id })).error.code,
    -32005,
  );

  await set(1, { partner: 2 });
  const checkpoint = (await request(77, 'tempo.set', { bpm: 173 })).result;
  await stop();
  await start();
  const idle = (await request(78, 'state.get')).result;
  assert.equal(idle.projectId, null);
  assert.equal(idle.archive.find((p) => p.id === job.id).exportOptions.format, 'RPP');
  await port('XR18', false);
  assert.equal((await request(79, 'project.resume', { id: checkpoint.projectId })).error.code, -32004);
  await port('XR18', true);
  const reopened = (await request(80, 'project.resume', { id: checkpoint.projectId })).result;
  for (const key of ['bpm', 'metro', 'channels', 'recording'])
    assert.deepEqual(reopened[key], checkpoint[key]);
  assert.equal(reopened.periods.length, 2);
  assert.equal(reopened.tempoMap.length, checkpoint.tempoMap.length + 1);
});
test('average tap intervals and reset after a pause', () => {
  const taps = [];
  assert.deepEqual(
    [0, 450, 500, 1000, 3000, 4000].map((t) => tapTempo(taps, t)),
    [undefined, 133, undefined, 120, undefined, 60],
  );
  for (let i = 1; i <= 9; i++) assert.equal(!!tapTempo(taps, 4000 + i * 500), true);
  assert.equal(taps.length, 9);
  assert.equal(tapTempo(taps, 9000), 120);
});

test(
  'live capture continues without clients and enforces the STOP lock',
  {
    skip: !process.env.LIVEREX_TEST_INPUT,
    timeout: 30000,
  },
  async (t) => {
    const root = mkdtempSync(join(tmpdir(), 'liverex-live-'));
    const launch = () => spawn(process.env.LIVEREX_BIN ?? '../target/release/liverex', ['serve'], {
      env: {
        ...process.env,
        LIVEREX_SMB: 'smb://test/recordings',
        EXPORTS: join(root, 'exports'),
        RECORDINGS: root,
        HOST: '127.0.0.1',
        PORT: '0',
      },
      stdio: ['ignore', 'pipe', 'inherit'],
    });
    let server = launch();
    const clients = [];
    t.after(async () => {
      for (const c of clients) c.terminate();
      if (server.exitCode === null) {
        server.kill();
        await once(server, 'exit');
      }
      rmSync(root, { recursive: true, force: true });
    });
    let origin = String((await once(server.stdout, 'data'))[0]).trim();
    // The folders of deleted projects or exports.
    const trashed = (kind) =>
      readdirSync(join(root, '.trash'))
        .map((name) => join(root, '.trash', name, kind))
        .filter(existsSync)
        .flatMap((folder) => readdirSync(folder).map((name) => join(folder, name)));
    async function connect() {
      const socket = new WebSocket(origin.replace('http:', 'ws:') + '/ws', { origin });
      clients.push(socket);
      await once(socket, 'open');
      return socket;
    }
    let id = 0;
    function request(socket, method, params) {
      const requestId = ++id;
      return new Promise((resolve, reject) => {
        // A meter frame and the reply can arrive in the same read.
        function receive(data, binary) {
          if (binary) return;
          const message = JSON.parse(data);
          if (message.id !== requestId) return;
          clearTimeout(timer);
          socket.off('message', receive);
          resolve(message);
        }
        const timer = setTimeout(() => {
          socket.off('message', receive);
          reject(new Error('No reply for ' + method));
        }, 8000);
        socket.on('message', receive);
        socket.send(JSON.stringify({ jsonrpc: '2.0', id: requestId, method, params }));
      });
    }
    let a = await connect(),
      b = await connect();
    assert.ok((await request(a, 'usb.list')).result);
    assert.ok((await request(a, 'usb.eject', {})).error);
    const device = process.env.LIVEREX_TEST_INPUT;
    const midi = process.env.LIVEREX_TEST_MIDI ? [process.env.LIVEREX_TEST_MIDI] : [];
    const secondary = process.env.LIVEREX_TEST_SECONDARY ? [process.env.LIVEREX_TEST_SECONDARY] : [];
    const settings = await request(a, 'recording.set', { device, secondary, bits: 24, midi });
    assert.equal(settings.result.recording.bits, 24);
    const draft = { name: 'Draft', shape: settings.result.banks.map((b) => b.count).join('+') };
    const label = { device, index: 0, partner: null, preset: 'Bass', custom: 'Preview', suffix: '$NUM' };
    assert.equal((await request(a, 'template.label', label)).result.channels[0].label.custom, 'Preview');
    if (settings.result.banks[0].count > 1) {
      const pair = { device, index: 0, partner: 1 };
      assert.equal((await request(a, 'template.link', pair)).result.channels[1].partner, 0);
    }
    const gate = { device, index: 0, gate: -54 };
    const dynamics = { enabled: true, attack: 8, hold: 190, release: 345, hysteresis: 7, preRoll: 60 };
    assert.ok((await request(a, 'template.gate', { ...gate, gate: 1 })).error);
    assert.ok((await request(a, 'template.gate', gate)).result);
    assert.ok((await request(a, 'template.gate', { device, index: 0, dynamics })).result);
    const devices = settings.result.banks.map((bank) => bank.id);
    const all = { devices, gate: -61, hold: 590 };
    assert.ok((await request(a, 'template.gates', { ...all, hold: -1 })).error);
    const rhythm = { ...settings.result.metro, signature: '7/8', accents: [0, 4], division: 3, level: -60 };
    assert.ok((await request(a, 'metro.set', { ...rhythm, bpm: 132 })).result);
    const idle = (await request(a, 'tempo.set', { click: true })).result;
    assert.equal(idle.click, true);
    assert.equal(idle.projectId, null);
    assert.equal(idle.archive.length, 0);
    assert.ok(!('countIn' in idle.metro));
    await new Promise((resolve) => setTimeout(resolve, 120));
    const audition = { ...rhythm, bpm: 151 };
    const preview = (await request(a, 'metro.preview', audition)).result;
    assert.equal(preview.preview.bpm, 151);
    assert.ok(preview.serverTime >= 100 && preview.beatOrigin > 0);
    assert.ok(Math.abs((preview.serverTime - preview.beatOrigin) * 151 - preview.serverTime * 132) < 300);
    assert.equal(preview.bpm, 132);
    assert.equal((await request(a, 'metro.cancel')).result.preview, undefined);
    assert.ok((await request(a, 'metro.preview', { ...rhythm, bpm: 132, beatLevel: -17 })).result.preview);
    assert.ok((await request(a, 'template.save', draft)).result);
    const exit = once(server, 'exit');
    server.kill();
    await exit;
    server = launch();
    origin = String((await once(server.stdout, 'data'))[0]).trim();
    a = await connect();
    b = await connect();
    const restarted = (await request(a, 'state.get')).result;
    assert.equal(restarted.click, false);
    assert.equal(restarted.preview, undefined);
    assert.equal(restarted.bpm, 132);
    assert.deepEqual(restarted.metro, rhythm);
    assert.deepEqual(restarted.recording, settings.result.recording);
    assert.equal(restarted.channels[0].gate, -54);
    assert.deepEqual(restarted.channels[0].dynamics, dynamics);
    await request(a, 'tempo.set', { click: false, bpm: 111 });
    const updated = (await request(a, 'template.gates', all)).result.channels;
    assert.ok(updated.every((ch) => ch.gate === -61 && ch.dynamics.hold === 590));
    assert.equal(updated[0].dynamics.attack, dynamics.attack);
    if (secondary.length) assert.equal(updated.at(-1).dynamics.attack, 2);
    await request(a, 'template.gate', { ...gate, gate: -100 });
    const draftState = (await request(a, 'template.apply', draft)).result;
    assert.deepEqual(draftState.metro, rhythm);
    assert.equal(draftState.bpm, 132);
    assert.equal(draftState.click, false);
    const loaded = draftState.channels;
    for (const ch of loaded.slice(0, Math.min(2, settings.result.banks[0].count))) {
      assert.equal(ch.gate, -54);
      assert.deepEqual(ch.dynamics, dynamics);
    }
    assert.ok((await request(a, 'template.delete', draft)).result);
    const start = await request(a, 'project.start');
    const project = { id: start.result.projectId };
    assert.ok(project.id);
    assert.ok((await request(a, 'template.label', label)).error);
    assert.ok((await request(a, 'template.gates', all)).error);
    if (secondary.length) {
      const index = start.result.banks[1].offset;
      assert.ok((await request(a, 'channel.label', { ...label, index, custom: 'Late' })).result);
    }
    assert.deepEqual(start.result.takes, [{ start: 0, end: null }]);
    assert.equal(start.result.channels[0].label.preset, 'Audio');
    assert.ok(start.result.channels.every((ch) => ch.dynamics.enabled && ch.gate === -100));
    const initial = new DatabaseSync(join(root, project.id, 'project.sqlite3'), { readOnly: true });
    try {
      assert.equal(initial.prepare('SELECT start_frame FROM takes WHERE end_frame IS NULL').get().start_frame, 0);
      const first = initial
        .prepare("SELECT frame,data FROM events WHERE kind='metro' ORDER BY id LIMIT 1")
        .get();
      assert.equal(first.frame, 0);
      assert.equal(JSON.parse(first.data).click, false);
      assert.deepEqual(JSON.parse(first.data).metro, start.result.metro);
    } finally {
      initial.close();
    }
    const metro = { ...start.result.metro, signature: '11/16', accents: [0, 3, 7], bpm: 145 };
    await request(a, 'tempo.set', { click: true });
    assert.equal((await request(a, 'metro.preview', metro)).result.preview.bpm, 145);
    const savedMetro = (await request(a, 'metro.set', metro)).result;
    assert.equal(savedMetro.bpm, 145);
    assert.equal(savedMetro.preview, undefined);
    assert.equal((await request(a, 'tempo.set', { click: false })).result.click, false);
    await request(a, 'channel.label', {
      index: 0,
      preset: 'Bass',
      suffix: 'L',
      custom: 'Bass DI',
      partner: null,
    });
    assert.ok((await request(b, 'template.gate', gate)).error);
    await request(b, 'channel.set', { index: 0, gate: -68 });
    await request(b, 'channel.set', { index: 0, dynamics });
    if (secondary.length) {
      const index = start.result.banks[1].offset;
      await request(b, 'channel.set', { index, gate: -71 });
      await request(b, 'channel.set', { index, dynamics });
    }
    await request(a, 'channel.set', { index: 0, arm: false });
    await request(a, 'marker.add');
    assert.ok((await request(b, 'take.start')).error);
    await request(a, 'stop.lock', { locked: true });
    assert.ok((await request(b, 'take.stop')).error);
    assert.ok((await request(b, 'project.finish', project)).error);
    a.close();
    b.close();
    await Promise.all([once(a, 'close'), once(b, 'close')]);
    const c = await connect();
    const state = (await request(c, 'state.get')).result;
    assert.equal(state.projectId, project.id);
    assert.equal(state.stopLocked, true);
    assert.equal(state.markers.length, 1);
    assert.equal(state.channels[0].arm, false);
    assert.equal(state.takes[0].end, null);
    for (;;) {
      const [frame, binary] = await once(c, 'message');
      if (binary) {
        assert.equal(frame.length, state.recording.count);
        break;
      }
    }
    if (secondary.length) await new Promise((resolve) => setTimeout(resolve, 3000));
    await request(c, 'stop.lock', { locked: false });
    assert.ok((await request(c, 'take.stop')).result.takes[0].end > 0);
    const archive = (await request(c, 'project.finish', project)).result.archive;
    assert.equal(archive[0].periods.length, 1 + secondary.length);
    const shared = join(root, '.smb', 'recordings', project.id);
    for (let i = 0; i < 100 && !existsSync(shared); i++) await new Promise((r) => setTimeout(r, 10));
    assert(existsSync(shared));
    if (state.banks[0].count > 1) {
      const pair = await request(c, 'layout.set', { ...project, index: 0, partner: 1 });
      assert.equal(pair.result.archive[0].channels[1].arm, true);
    }
    const layout = { ...project, name: 'Band', shape: state.banks.map((b) => b.count).join('+') };
    const savedLayout = await request(c, 'template.save', { ...layout, selected: true });
    assert.equal(savedLayout.result.templates[0].selected, true);
    assert.ok((await request(c, 'template.save', layout)).error);
    assert.ok((await request(c, 'template.apply', { ...layout, shape: '0' })).error);
    if (state.banks[0].count > 1) {
      await request(c, 'layout.set', { ...project, index: 0, partner: null });
      const applied = (await request(c, 'template.apply', layout)).result.archive[0];
      assert.equal(applied.channels[0].partner, 1);
      assert.equal(applied.channels[0].arm, false);
      assert.equal(applied.channels[1].arm, true);
    }
    const restored = (await request(c, 'project.resume', project)).result;
    assert(!existsSync(shared));
    assert.deepEqual(restored.recording.midi, midi);
    assert.equal(restored.metro.signature, '11/16');
    assert.equal(restored.channels[0].label.custom, 'Bass DI');
    assert.equal(restored.channels[0].gate, -68);
    assert.equal(restored.channels[0].arm, false);
    assert.deepEqual(restored.markers, state.markers);
    if (state.banks[0].count > 1) assert.equal(restored.channels[0].partner, 1);
    assert.ok((await request(c, 'project.resume', project)).error);
    if (secondary.length) await new Promise((resolve) => setTimeout(resolve, 1500));
    const finished = (await request(c, 'project.finish', project)).result.archive[0];
    assert.equal(finished.periods.length, 2 * (1 + secondary.length));
    if (secondary.length) {
      assert.deepEqual(
        restored.banks.map((b) => b.id),
        [device, ...secondary],
      );
      const dir = join(root, project.id);
      const { plans } = loadTimeline(dir, true);
      assert.equal(plans.length, 2);
      for (const [index, plan] of plans.entries()) {
        assert.equal(plan.segments.length, 2);
        for (const [period, segment] of plan.segments.entries()) {
          const info = JSON.parse(
            execFileSync('ffprobe', [
              '-v',
              'error',
              '-show_entries',
              'stream=sample_rate,channels:frame=nb_samples',
              '-of',
              'json',
              join(dir, segment.path),
            ]),
          );
          const frames = info.frames.reduce((n, f) => n + f.nb_samples, 0);
          const clock = plans[0].segments[period];
          const offset = segment.start_frame - clock.start_frame;
          const tail = offset + frames - clock.frame_count;
          t.diagnostic(
            `Period ${period + 1}, ${info.streams[0].channels} channels, ${frames} frames, start ${offset}, end ${tail} relative to clock`,
          );
          assert.equal(info.streams[0].channels, restored.banks[index].count);
          assert.equal(Number(info.streams[0].sample_rate), plan.rate);
          assert.equal(segment.frame_count, Math.min(frames, clock.frame_count - offset));
          assert.ok(frames > plan.rate);
        }
      }
    }
    assert.equal(finished.resumed, true);
    assert.equal(archive[0].resumed, false);
    assert.match((await request(c, 'state.get')).result.journal[0].message, /^Finished /);
    assert.deepEqual(finished.takes, archive[0].takes);
    assert.ok(finished.duration > archive[0].duration);
    for (const format of ['cancel', 'RPP', 'STEMS']) {
      const opts =
        format === 'RPP'
          ? { format }
          : { format: 'STEMS', codec: 'FLAC', raw: false, markers: true, metronome: true };
      const started = await request(c, 'export.start', { ...opts, ...project, target: 'disk' });
      assert.ok(started.result, JSON.stringify(started.error));
      if (format === 'cancel') await request(c, 'export.cancel', { start: started.result.job.start });
      let job;
      do {
        await new Promise((resolve) => setTimeout(resolve, 80));
        job = (await request(c, 'state.get')).result.job;
      } while (job.status === 'Running');
      assert.equal(job.status, format === 'cancel' ? 'Canceled' : 'Completed', job.error);
      if (format === 'RPP') {
        const rpp = readFileSync(join(job.path, 'session.rpp'), 'utf8');
        assert.ok(rpp.includes('Bass'));
        if (process.env.LIVEREX_TEST_INPUT.includes('X18XR18')) assert.match(rpp, /NAME "XR18 Bass/);
      }
      if (format === 'STEMS') {
        assert.ok(readFileSync(join(job.path, 'markers.mid')).length > 22);
        const saved = (await request(c, 'state.get')).result.archive.find((a) => a.id === project.id);
        // The choice for REAPER stays next to it.
        assert.deepEqual(saved.exportOptions, { media: 'WavPack', events: true, ...opts });
      }
      if (format === 'RPP') {
        const dir = join(root, project.id);
        for (const { path } of loadTimeline(dir, true).allSegments)
          assert.ok(readFileSync(join(job.path, path)).equals(readFileSync(join(dir, path))));
        assert.ok(!readdirSync(job.path).some((name) => /\.wav$|project\.sqlite3/.test(name)));
      }
      if (secondary.length && format === 'STEMS') {
        const dir = join(root, project.id);
        const { plans, length } = loadTimeline(dir, false);
        const ext = '.flac';
        const files = readdirSync(job.path).filter((name) => name.endsWith(ext));
        assert.equal(files.length, plans[0].tracks.length + plans[1].tracks.length);
        for (const name of files) {
          const duration = execFileSync('ffprobe', [
            '-v',
            'error',
            '-show_entries',
            'stream=duration_ts',
            '-of',
            'csv=p=0',
            join(job.path, name),
          ]);
          assert.equal(Number(duration), length, name);
        }
        t.diagnostic(`${files.length} ${ext} tracks, ${length} frames each`);
        if (plans[1].channels === 1) {
          const decode = (path) =>
            execFileSync('ffmpeg', ['-v', 'error', '-i', path, '-f', 's24le', 'pipe:1'], {
              maxBuffer: 8 * 1024 * 1024,
            });
          const prefix = String(plans[1].offset + 1).padStart(2, '0') + ' ';
          const audio = decode(
            join(
              job.path,
              files.find((f) => f.startsWith(prefix)),
            ),
          );
          for (const b of plans[1].blocks) {
            const expected = b.path
              ? decode(join(dir, b.path)).subarray(3 * b.skip, 3 * (b.skip + b.count))
              : Buffer.alloc(3 * b.count);
            assert.ok(
              audio.subarray(b.offset * 3, (b.offset + b.count) * 3).equals(expected),
              'Incorrect secondary audio or gap',
            );
          }
        }
      }
    }
    // The download has the files of the export, and the removal leaves the recording.
    const { exports } = (await request(c, 'state.get')).result;
    assert.deepEqual(exports.map((e) => e.format).sort(), ['RPP', 'STEMS']);
    for (const { name } of exports) {
      const link = `${origin}/exports/${name}.zip`;
      const response = await fetch(link);
      assert.equal(response.status, 200);
      const data = Buffer.from(await response.arrayBuffer());
      assert.equal(data.length, Number(response.headers.get('content-length')));
      const out = mkdtempSync(join(tmpdir(), 'liverex-zip-'));
      writeFileSync(join(out, 'x.zip'), data);
      execFileSync('unzip', ['-q', join(out, 'x.zip'), '-d', out]);
      const folder = (await request(c, 'state.get')).result.job.path.replace(/[^/\\]+$/, name);
      const files = readdirSync(folder, { recursive: true, withFileTypes: true }).filter((f) => f.isFile());
      assert.ok(files.length);
      for (const f of files) {
        const path = join(f.parentPath, f.name);
        assert.ok(readFileSync(path).equals(readFileSync(join(out, name, path.slice(folder.length)))), path);
      }
      rmSync(out, { recursive: true });
      assert.ok((await request(c, 'export.delete', { name })).result);
      assert.equal((await fetch(link)).status, 404);
    }
    assert.deepEqual((await request(c, 'state.get')).result.exports, []);
    // The project itself comes without an export.
    {
      const response = await fetch(`${origin}/projects/${project.id}.zip`);
      assert.equal(response.status, 200);
      const out = mkdtempSync(join(tmpdir(), 'liverex-zip-'));
      writeFileSync(join(out, 'x.zip'), Buffer.from(await response.arrayBuffer()));
      execFileSync('unzip', ['-q', join(out, 'x.zip'), '-d', out]);
      const media = readdirSync(join(root, project.id, 'media'), { recursive: true, withFileTypes: true });
      for (const f of media.filter((f) => f.isFile())) {
        const path = join(f.parentPath, f.name);
        assert.ok(readFileSync(path).equals(readFileSync(join(out, path.slice(root.length)))), path);
      }
      rmSync(out, { recursive: true });
    }
    // Deleted exports are complete in the trash.
    assert.equal(trashed('exports').length, 2);
    for (const path of trashed('exports')) assert.ok(readdirSync(path).length);
    assert.ok((await request(c, 'export.delete', { name: '../' + project.id })).error);
    assert.ok(readdirSync(join(root, project.id)).includes('project.sqlite3'));
    // Project names have one-second resolution.
    await new Promise((resolve) => setTimeout(resolve, 1000));
    if (secondary.length) {
      await request(c, 'recording.set', { device, bits: 24 });
      const partial = { name: layout.name, shape: String(state.banks[0].count) };
      await request(c, 'template.apply', partial);
      assert.ok((await request(c, 'template.save', { ...partial, replace: true })).result);
    }
    await request(c, 'tempo.set', { bpm: 109 });
    const nextProject = await request(c, 'project.start');
    assert.ok(nextProject.result, JSON.stringify(nextProject.error));
    const fresh = nextProject.result;
    assert.equal(fresh.bpm, 145);
    assert.equal(fresh.metro.signature, '11/16');
    assert.equal(fresh.channels[0].label.custom, 'Bass DI');
    assert.equal(fresh.channels[0].arm, true);
    assert.equal(fresh.channels[0].gate, -68);
    assert.deepEqual(fresh.channels[0].dynamics, dynamics);
    if (state.banks[0].count > 1) {
      assert.equal(fresh.channels[0].partner, 1);
      await request(c, 'channel.set', { index: 0, partner: null });
    }
    if (secondary.length) {
      assert.equal(fresh.banks.length, 1);
      const projectId = fresh.projectId;
      await request(c, 'channel.label', { ...label, custom: 'Live' });
      const added = (await request(c, 'recording.set', { device, secondary, bits: 24, projectId })).result;
      assert.equal(added.channels[0].label.custom, 'Live');
      const late = added.channels[added.banks[1].offset];
      assert.equal(late.label.custom, 'Late');
      assert.equal(late.gate, -71);
      assert.deepEqual(late.dynamics, dynamics);
    }
    const activeLayout = { ...layout, id: fresh.projectId };
    await request(c, 'channel.set', { index: 0, gate: -63 });
    await request(c, 'tempo.set', { bpm: 119 });
    const applied = (await request(c, 'template.apply', activeLayout)).result;
    assert.equal(applied.bpm, 145);
    assert.equal(applied.channels[0].gate, -68);
    assert.deepEqual(applied.channels[0].dynamics, dynamics);
    assert.equal(applied.channels[0].partner, fresh.channels[0].partner);
    assert.ok((await request(c, 'template.save', { ...activeLayout, replace: true })).result);
    assert.ok((await request(c, 'take.stop')).result);
    assert.ok((await request(c, 'project.finish', { id: fresh.projectId })).result);
    const cleared = await request(c, 'template.default', { shape: layout.shape, name: '' });
    assert.equal(cleared.result.templates[0].selected, false);
    assert.equal((await request(c, 'template.delete', layout)).result.templates.length, 0);
    if (secondary.length) {
      assert.ok((await request(c, 'devices.list')).result);
      await request(c, 'recording.set', { device, bits: 24 });
      // Keep consecutive project timestamps distinct.
      await new Promise((resolve) => setTimeout(resolve, 1000));
      const { projectId } = (await request(c, 'project.start')).result;
      const config = async (secondary, bits, midi = []) => {
        const reply = await request(c, 'recording.set', { projectId, device, bits, secondary, midi });
        assert.ok(reply.result, JSON.stringify(reply.error));
        assert.equal(reply.result.projectId, projectId);
        assert.equal(reply.result.takes.length, 1);
        assert.equal(reply.result.takes[0].end, null);
        assert.equal(reply.result.recording.inputs.length, secondary.length + 1);
        assert.deepEqual(reply.result.recording.midi, midi);
        assert.equal(reply.result.recording.bits, bits);
        return reply.result;
      };
      const wait = () => new Promise((r) => setTimeout(r, 450));
      await request(c, 'take.start');
      await request(c, 'channel.set', { index: 0, gate: -58 });
      await wait();
      const added = await config(secondary, 24, midi);
      const index = added.banks[1].offset;
      assert.equal(added.channels[index].gate, -100);
      assert.equal(added.channels[0].gate, -58);
      await request(c, 'channel.set', { index, gate: -77 });
      await wait();
      await config([], 24);
      await wait();
      assert.equal((await config(secondary, 24, midi)).channels[index].gate, -77);
      await wait();
      await config(secondary, 32, midi);
      await wait();
      await config([], 18);
      await wait();
      await request(c, 'take.stop');
      const done = (await request(c, 'project.finish', { id: projectId })).result.archive.find(
        (a) => a.id === projectId,
      );
      assert.equal(done.resumed, false);
      assert.equal(done.bits, 32);
      assert.equal(done.currentBits, 18);
      assert.equal(done.takes.length, 1);
      const plan = loadTimeline(join(root, projectId), false);
      const [master, aux] = plan.plans;
      assert.equal(master.segments.length, 3);
      assert.equal(aux.segments.length, 3);
      assert.equal(aux.segments[1].start_frame + aux.segments[1].frame_count, aux.segments[2].start_frame);
      const mixed = await request(c, 'export.start', {
        id: projectId,
        format: 'STEMS',
        target: 'disk',
        codec: 'WAV',
        raw: false,
      });
      assert.ok(mixed.result, JSON.stringify(mixed.error));
      let exported;
      do {
        await new Promise((resolve) => setTimeout(resolve, 80));
        exported = (await request(c, 'state.get')).result.job;
      } while (exported.status === 'Running');
      assert.equal(exported.status, 'Completed', exported.error);
      for (const file of readdirSync(exported.path).filter((f) => f.endsWith('.wav'))) {
        const info = JSON.parse(
          execFileSync('ffprobe', [
            '-v',
            'error',
            '-show_entries',
            'stream=duration_ts,codec_name',
            '-of',
            'json',
            join(exported.path, file),
          ]),
        );
        assert.equal(info.streams[0].duration_ts, plan.length);
        assert.equal(info.streams[0].codec_name, 'pcm_f32le');
      }
      assert.equal(aux.blocks[0].path, null);
      assert.equal(aux.blocks.at(-1).path, null);
      assert.ok(aux.blocks.some((b) => b.path && b.armed[0]));
      assert.equal(master.length, aux.length);
      t.diagnostic('Live settings: ' + plan.length + ' frames in one take');
      const resume = (await request(c, 'project.resume', { id: projectId })).result;
      assert.equal(resume.recording.inputs.length, 1);
      assert.equal(resume.recording.bits, 18);
      assert.equal(resume.channels[index].gate, -77);
      assert.ok((await request(c, 'project.finish', { id: projectId })).result);
    }
    if (process.platform !== 'win32') {
      assert.ok((await request(c, 'project.resume', project)).result.projectId);
      assert.ok((await request(c, 'take.start')).result);
      assert.ok((await request(c, 'project.delete', { id: project.id })).error);
      const stop = async () => {
        const closed = once(server, 'exit');
        server.kill('SIGTERM');
        assert.equal((await closed)[0], 0);
      };
      await stop();
      const db = new DatabaseSync(join(root, project.id, 'project.sqlite3'), { readOnly: true });
      try {
        assert.equal(db.prepare('SELECT status FROM project').get().status, 'finished');
        assert.equal(db.prepare('SELECT count(*) AS n FROM takes WHERE end_frame IS NULL').get().n, 0);
      } finally {
        db.close();
      }
      // A deleted project comes back when somebody moves its folder back.
      const start = async () => {
        server = launch();
        origin = String((await once(server.stdout, 'data'))[0]).trim();
        return connect();
      };
      const files = () => readdirSync(join(root, project.id), { recursive: true }).sort();
      const before = files();
      const d = await start();
      assert.ok(existsSync(shared));
      const known = (s) => s.archive.some((p) => p.id === project.id);
      assert.ok(known((await request(d, 'state.get')).result));
      const gone = await request(d, 'project.delete', { id: project.id });
      assert.ok(gone.result, JSON.stringify(gone.error));
      assert.ok(!known(gone.result));
      assert.ok(!existsSync(shared) && !existsSync(join(root, project.id)));
      assert.equal((await fetch(`${origin}/projects/${project.id}.zip`)).status, 404);
      assert.ok((await request(d, 'project.delete', { id: project.id })).error);
      const [folder] = trashed('recordings');
      await stop();
      renameSync(folder, join(root, project.id));
      assert.deepEqual(files(), before);
      const e = await start();
      assert.ok(known((await request(e, 'state.get')).result));
      assert.ok(existsSync(shared));
      const options = { id: project.id, format: 'RPP', target: 'disk', codec: 'FLAC', raw: false };
      assert.ok((await request(e, 'export.start', options)).result);
      let job;
      do {
        await new Promise((resolve) => setTimeout(resolve, 80));
        job = (await request(e, 'state.get')).result.job;
      } while (job.status === 'Running');
      assert.equal(job.status, 'Completed', job.error);
    }
  },
);

import { timeline } from './timeline.mjs';
test('apply the final stereo layout to earlier takes without changing arm history', () => {
  const project = {
    channels: 2,
    frames: 18,
    segments: [
      { start_frame: 0, frame_count: 6, path: 'a' },
      { start_frame: 8, frame_count: 10, path: 'b' },
    ],
    takes: [
      { start: 1, end: 9 },
      { start: 12, end: 17 },
    ],
    events: [
      { frame: 0, kind: 'channel.arm', data: [{ arm: false }, { arm: true }] },
      { frame: 4, kind: 'channel.arm', data: [{ arm: false }, { arm: false }] },
      {
        frame: 18,
        kind: 'layout',
        data: [{ partner: 1, pairLabel: { preset: 'Bass', suffix: '$NUM' } }, { partner: 0 }],
      },
    ],
  };
  const mix = timeline(project, false);
  assert.equal(mix.length, 13);
  assert.deepEqual(mix.tracks[0].indices, [0, 1]);
  assert.deepEqual(
    mix.blocks.map((b) => [b.offset, b.path, b.skip, b.count]),
    [
      [0, 'a', 1, 3],
      [3, 'a', 4, 2],
      [5, null, 0, 2],
      [7, 'b', 0, 1],
      [8, 'b', 4, 5],
    ],
  );
  assert.ok(mix.blocks.every((b) => !b.armed[0]));
  const raw = timeline(project, true);
  assert.equal(raw.length, 18);
  assert.ok(raw.blocks.every((b) => b.armed.every(Boolean)));
});

import { mapEvents, midiFile } from './midi-export.mjs';
test('map markers at take boundaries and retain the prior tempo', () => {
  const plan = {
    spans: [
      { start: 2, end: 6, offset: 0 },
      { start: 8, end: 12, offset: 4 },
    ],
    length: 8,
    rate: 48000,
  };
  const points = mapEvents(
    plan,
    [2, 6, 8, 11, 12].map((frame) => ({ frame, kind: 'marker.add', number: frame })),
  );
  assert.deepEqual(
    points.map((e) => e.frame),
    [0, 4, 7],
  );
  const tempo = mapEvents(
    plan,
    [{ kind: 'metro', frame: 1, data: { bpm: 144, metro: { signature: '11/16' } } }],
    true,
  );
  assert.deepEqual(
    tempo.map((e) => e.frame),
    [0, 4],
  );
  const buf = midiFile(
    plan,
    [...points, ...tempo].sort((a, b) => a.frame - b.frame),
  );
  assert.equal(buf.readUInt32BE(18), buf.length - 22);
  assert.ok(buf.includes(Buffer.from([255, 88, 4, 11, 4])));
  assert.ok(buf.includes('Marker 8'));
  assert.ok(!buf.includes('Marker 6'));
});

import { writeRpp } from './rpp.mjs';
test('reference full source positions for disarmed stereo sides', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'rpp-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const data = [
    { partner: 1, arm: false, pairLabel: { preset: 'Bass', suffix: '$NUM' } },
    { partner: 0, arm: true },
  ];
  const raw = timeline(
    {
      channels: 2,
      frames: 40,
      rate: 10,
      takes: [{ start: 10, end: 30 }],
      segments: [
        { path: 'media/a/one.wv', start_frame: 5, frame_count: 10 },
        { path: 'media/a/two.wv', start_frame: 20, frame_count: 20 },
      ],
      events: [
        { kind: 'channel.set', data, frame: 0 },
        { kind: 'marker.add', frame: 12 },
      ],
    },
    true,
  );
  writeRpp(dir, raw, []);
  const text = readFileSync(join(dir, 'session.rpp'), 'utf8');
  for (const line of [
    'POSITION 1.0',
    'SOFFS 0.5',
    'LENGTH 0.5',
    'POSITION 2.0',
    'SOFFS 0.0',
    'LENGTH 1.0',
    'CHANMODE 4',
    'MARKER 2 1.2',
    '<SOURCE WAVPACK',
    'FILE "media/a/one.wv"',
    'FILE "media/a/two.wv"',
    'TRACKIMGFN "icons/Bass.png"',
    'BEAT 0',
  ])
    assert.ok(text.includes(line), line);
  assert.doesNotMatch(text, /\b(?:ICON|BEATATTACHMODE)\b/);
  assert.equal(text.match(/<ITEM/g).length, 2);
  assert.ok(readFileSync(join(dir, 'icons/Bass.png')).length > 80);
});

test('select local mono and stereo channels in each WavPack file', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'rpp-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const project = {
    frames: 40,
    rate: 10,
    takes: [{ start: 0, end: 40 }],
    events: [],
  };
  const pair = { preset: 'Bass', suffix: '$NUM' };
  const data = [
    { partner: null, arm: true, label: pair },
    { partner: 2, arm: true, pairLabel: pair },
    { partner: 1, arm: true },
  ];
  const plans = [3, 1].map((channels) =>
    timeline(
      {
        ...project,
        channels,
        segments: [{ path: 'media/' + channels + '/input.wv', start_frame: 0, frame_count: 40 }],
        events: [{ kind: 'channel.set', data: data.slice(0, channels), frame: 0 }],
      },
      true,
    ),
  );
  writeRpp(dir, { ...project, plans }, [], ['X18/XR18, USB Audio 6', 'MacBook Microphone']);
  const text = readFileSync(join(dir, 'session.rpp'), 'utf8');
  assert.deepEqual(readdirSync(join(dir, 'icons')), ['Bass.png']);
  assert.equal(text.match(/TRACKIMGFN "icons\/Bass\.png"/g).length, 3);
  assert.ok(text.includes('NAME "XR18 Bass 1"'));
  assert.ok(text.includes('NAME "MacBook Microphone Bass 1"'));
  assert.deepEqual(text.match(/CHANMODE \d+/g), ['CHANMODE 3', 'CHANMODE 68', 'CHANMODE 3']);
});

import { directory, browse, inUse } from './usb.mjs';
test('limit USB folder selection to the selected volume', (t) => {
  const path = mkdtempSync(join(tmpdir(), 'usb-'));
  t.after(() => rmSync(path, { recursive: true, force: true }));
  const drive = { path, device: 'one' };
  assert(inUse({ device: 'one' }, [drive], [tmpdir()]));
  assert(!inUse({ device: 'two' }, [drive], [tmpdir()]));
  assert.deepEqual(browse(drive, '', 'Show'), [{ path: 'Show' }]);
  assert.equal(directory(drive, 'Show'), join(path, 'Show'));
  for (const name of ['..', '../other', 'a/b', 'a\\b', 'D:', '.', ''])
    assert.throws(() => browse(drive, '', name));
  symlinkSync(tmpdir(), join(path, 'outside'), 'junction');
  assert.throws(() => directory(drive, 'outside'));
});

import { setClock, networkTime } from './clock.mjs';
test('allow only valid local times when network time is off', async () => {
  for (const [os, off, on] of [
    ['darwin', 'Network Time: Off', 'Network Time: On'],
    ['linux', 'no', 'yes'],
    ['win32', 'Stopped', 'Running'],
  ]) {
    const local = '2028-02-29T14:35:12';
    const calls = [];
    const invoke = async (cmd) => {
      calls.push(cmd);
      return off;
    };
    await assert.rejects(setClock('2027-02-29T14:35:12', os, invoke));
    await assert.rejects(setClock(local + ';x', os, invoke));
    await assert.rejects(setClock(local, os, async () => on));
    await assert.rejects(setClock(local, os, async () => 'Unknown'));
    assert.equal(
      await networkTime(os, async () => {
        throw Error();
      }),
      null,
    );
    await setClock(local, os, invoke);
    assert.equal(calls.length, 2);
    assert.ok(calls[1].join(' ').includes(os === 'darwin' ? '022914352028.12' : '2028-02-29'));
    await assert.rejects(
      setClock(local, os, async (cmd) => {
        if (cmd[0] === calls[1][0] && cmd.at(-1) === calls[1].at(-1)) throw Error();
        return off;
      }),
      { code: -32003 },
    );
  }
});

import { validMediaPath, archiveShare } from './share.mjs';
import { DatabaseSync } from 'node:sqlite';
test('use safe device folders and accept old recording paths', () => {
  const used = new Set();
  assert.equal(deviceFolder('X18/XR18', used), 'X18-XR18');
  assert.equal(deviceFolder('MacBook Air Microphone', used), 'MacBook_Air_Microphone');
  assert.equal(deviceFolder('macbook air microphone', used), 'macbook_air_microphone_2');
  assert.equal(deviceFolder('Aux', used), 'Aux_');
  const valid = (folder) => validMediaPath('media/' + folder + '/multitrack-2026-12-24_18-30-00.wv');
  assert.ok(valid('input-1') && valid('X18-XR18') && valid('MacBook_Air_Microphone'));
  assert.ok(!valid('..') && !valid('a/b') && !valid('a\\b'));
});

test('publish only closed media and revoke access before resume', async (t) => {
  const root = mkdtempSync(join(tmpdir(), 'lr-share-'));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const id = '2026-12-24_18-30-00';
  const path = 'media/input-1/multitrack-' + id + '.wv';
  const visible = join(root, '.smb', 'recordings', id);
  mkdirSync(join(root, id, 'media/input-1'), { recursive: true });
  writeFileSync(join(root, id, path), 'data');
  const db = new DatabaseSync(join(root, id, 'project.sqlite3'));
  const archive = archiveShare(root, 'smb://test/recordings', assert.fail);
  const p = { id, periods: [{ path }] };
  db.exec("CREATE TABLE project(id INTEGER,status TEXT);INSERT INTO project VALUES(1,'active')");
  await archive.publish(p);
  assert(!existsSync(visible));
  db.exec("UPDATE project SET status='finished'");
  const interrupted = archive.publish(p);
  archive.revoke(id);
  await interrupted;
  assert(!existsSync(visible));
  await archive.publish(p);
  assert.equal(readFileSync(join(visible, path), 'utf8'), 'data');
  assert.equal(p.share, 'smb://test/recordings/' + id + '/');
  archive.revoke(id);
  db.close();
  assert(!existsSync(visible));
  assert.equal(readFileSync(join(root, id, path), 'utf8'), 'data');
});

import { allowedOrigin } from './server.mjs';
test('allow the same HTTP host with a password or an explicit proxy', () => {
  for (const host of ['192.168.16.171', '[fd16::1]', 'liverex.local']) {
    assert(allowedOrigin('http://' + host, host, '', true));
    assert(!allowedOrigin('http://' + host, host, '', false));
    assert(!allowedOrigin('http://other', host, '', true));
    assert(!allowedOrigin(undefined, host, '', true));
    assert(!allowedOrigin('http://' + host, host, 'https://other', true));
  }
  assert(allowedOrigin('http://172.24.0.1', '172.24.0.1', 'http://172.24.0.1'));
  assert(!allowedOrigin('http://172.24.0.1', 'other', 'http://172.24.0.1'));
  assert(allowedOrigin('http://127.0.0.1:8790', '127.0.0.1:8790'));
  assert(!allowedOrigin('http://other', 'other'));
  assert(!allowedOrigin('https://other', 'localhost', 'https://recorder'));
  assert(allowedOrigin('https://recorder', 'recorder', 'https://recorder'));
});

import { loadTimeline } from './timeline.mjs';
test('end secondary audio at the clock boundary before resume', (t) => {
  const dir = mkdtempSync(join(tmpdir(), 'lr-boundary-'));
  t.after(() => rmSync(dir, { recursive: true, force: true }));
  const db = new DatabaseSync(join(dir, 'project.sqlite3'));
  db.exec(`CREATE TABLE project(device,channels,frames,status);
  INSERT INTO project VALUES('clock',1,20,'finished');
  CREATE TABLE segments(id INTEGER PRIMARY KEY,device,path,start_frame,frame_count);
  INSERT INTO segments VALUES(1,'clock','a',0,10),(2,'aux','b',3,15),(3,'clock','c',10,10),(4,'aux','d',12,8);
  CREATE TABLE takes(id,start_frame,end_frame);
  CREATE TABLE events(id,frame,kind,data);
  INSERT INTO events VALUES(1,0,'inputs','[["aux",1]]');`);
  db.close();
  const part = loadTimeline(dir, true).plans[1];
  assert.deepEqual(
    part.blocks.map((b) => [b.path, b.start, b.count]),
    [
      [null, 0, 3],
      ['b', 3, 7],
      [null, 10, 2],
      ['d', 12, 8],
    ],
  );
});
