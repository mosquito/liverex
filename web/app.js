import { usbFiles, usbError, exportPlan, gigabytesPerHour, bitrates, codecs, medias, lossy, validCodec } from './projects.mjs';
import {
  tapTempo,
  beatUnits,
  maxBeats,
  outputs,
  clickControls,
  gateControls,
  devices,
  midiPorts,
  zeroLevel,
} from './recording.mjs';
import { levelDb, autoGate } from './gate.mjs';
import { color, categories, suffixes, number, title } from './palette.mjs';
import { instruments } from './instruments.mjs';

const $ = (id) => document.getElementById(id);
const paths = {
  layouts: 'M3 3h18v13H3zM9 3v13m6-13v13M3 21h18',
  wave: 'M2 10v4m4-8v12M10 2v20m4-15v10m4-13v16m4-10v4',
  left: 'M15 5l-7 7 7 7',
  right: 'M9 5l7 7-7 7',
  settings: 'M3 6h4m4 0h10M3 18h10m4 0h4M7 3h4v6H7zM13 15h4v6h-4z',
  flag: 'M5 22V3h8l1 2h7v10h-8l-1-2H5',
  metro: 'M4 21l5-18h5l5 18zM11 17L21 5M7 17h10',
  expand: 'M14 4h6v6m0-6-7 7M4 14v6h6m-6 0 7-7',
  rec: 'M12 4a8 8 0 1 1 0 16a8 8 0 1 1 0-16',
  stop: 'M5 5h14v14H5z',
  locked: 'M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0v3M12 14v3',
  unlocked: 'M5 10h14v11H5zM8 10V7a4 4 0 0 1 8 0M12 14v3',
  play: 'M6 4l13 8-13 8z',
  ...instruments,
};
const icon = (name) => `<svg aria-hidden="true" viewBox="0 0 24 24"><path d="${paths[name]}"/></svg>`;
document.querySelectorAll('[data-icon]').forEach((i) => (i.innerHTML = icon(i.dataset.icon)));
const pad = (n) => String(n).padStart(2, '0');
const time = (ms) =>
  [ms / 3600000, (ms / 60000) % 60, (ms / 1000) % 60].map((n) => pad(Math.floor(n))).join(':');
let socket,
  state,
  received,
  id = 0,
  page = 0,
  strips = [];
const connected = () => socket?.readyState === WebSocket.OPEN;
function rpc(method, params = {}) {
  if (connected()) socket.send(JSON.stringify({ jsonrpc: '2.0', id: ++id, method, params }));
}
$('login').oncancel = (event) => event.preventDefault();
$('loginForm').onsubmit = (event) => {
  event.preventDefault();
  connect($('password').value);
  $('password').value = '';
};
function storedPassword(value) {
  const key = 'liverex.password';
  try {
    if (value === undefined) return localStorage.getItem(key);
    if (value) localStorage.setItem(key, value);
    else localStorage.removeItem(key);
  } catch {
    // Permit manual sign-in when the browser blocks storage.
    return null;
  }
}
function session(password) {
  return fetch('/session', {
    signal: AbortSignal.timeout(3000),
    cache: 'no-store',
    redirect: 'error',
    ...(password ? { method: 'POST', body: password } : {}),
  });
}
let retry;
function retryConnection(reason) {
  $('status').textContent = reason + ' · Retrying';
  retry = setTimeout(connect, 1000);
}
window.addEventListener('online', () => {
  if (retry) connect();
});
async function connect(password) {
  clearTimeout(retry);
  retry = undefined;
  $('status').textContent = 'Signing in';
  const button = $('loginForm').querySelector('button');
  button.disabled = true;
  try {
    let response = await session(password);
    if (response.status === 401 && !password) {
      password = storedPassword();
      if (password) response = await session(password);
    }
    if (response.status === 401) {
      if (password) storedPassword(null);
      $('loginError').textContent = password ? 'Incorrect password' : '';
      if (!$('login').open) $('login').showModal();
      $('password').focus();
      return;
    }
    if (response.status !== 204) throw new Error('Connection failed');
    if (password) storedPassword(password);
  } catch {
    if ($('login').open) $('loginError').textContent = 'Connection failed. Try again.';
    else retryConnection('Session failed');
    return;
  } finally {
    button.disabled = false;
  }
  $('login').close();
  openSocket(true);
}
function openSocket(firstAttempt) {
  $('status').textContent = 'Opening WebSocket';
  const client = new WebSocket(location.origin.replace(/^http/, 'ws') + '/ws');
  socket = client;
  let stage = 'WebSocket failed';
  // WebKit can stall on the first connection to a local IP address.
  let timeout = setTimeout(disconnect, firstAttempt ? 500 : 4000);
  client.binaryType = 'arraybuffer';
  client.onopen = () => {
    clearTimeout(timeout);
    timeout = setTimeout(disconnect, 4000);
    stage = 'No recorder state';
    $('status').textContent = 'Loading projects';
    rpc('state.get');
  };
  function disconnect() {
    clearTimeout(timeout);
    client.onopen = client.onclose = client.onmessage = null;
    socket = undefined;
    if ($('metroForm')) $('panel').close();
    ejectRequest = null;
    client.close();
    if (firstAttempt && stage === 'WebSocket failed') {
      openSocket(false);
      return;
    }
    cancelHold();
    finishAuto();
    document.body.classList.remove('online');
    retryConnection(stage);
  }
  client.onclose = disconnect;
  client.onmessage = ({ data }) => {
    if (typeof data !== 'string') return meters(new Uint8Array(data));
    const msg = JSON.parse(data);
    if (msg.method === 'export.progress') {
      if (state?.job?.status === 'Running' && state.job.start === msg.params.start) {
        Object.assign(state.job, msg.params);
        drawProgress(state.job);
      }
      return;
    }
    if (msg.method === 'midi.activity') {
      for (const row of $('midiMonitor').children) {
        const mask = msg.params[row.dataset.port] ?? 0;
        row.querySelectorAll('.channels span').forEach((cell, i) => {
          if (mask & (1 << i)) {
            cell.classList.add('active');
            clearTimeout(cell.expiry);
            cell.expiry = setTimeout(() => cell.classList.remove('active'), 180);
          }
        });
      }
      return;
    }
    if (msg.method === 'storage.changed') {
      if (state?.projectId) {
        const low = state.storage.disk < 5;
        const starts = JSON.stringify([state.periods, state.resumes]);
        Object.assign(state, msg.params);
        if (starts !== JSON.stringify([state.periods, state.resumes])) render();
        const nowLow = state.storage.disk < 5;
        if (low !== nowLow) rpc('state.get');
        received = performance.now();
        drawStorage(state.ms);
      }
      return;
    }
    if (msg.error) {
      if (msg.id === ejectRequest) {
        ejectRequest = null;
        drawProjects();
      }
      finishAuto();
      $('usbPicker').close();
      return show('Command failed', escapeText(msg.error.message));
    }
    const next = msg.result ?? msg.params;
    if (!next?.channels) return;
    const { inputs, bits, rate } = next.recording;
    document.body.classList.toggle('legacy', !!next.live && !next.markers);
    if (!state) {
      const badge = document.querySelector('.badge');
      badge.textContent = next.live ? 'LIVE' : 'DEMO';
      badge.hidden = false;
    }
    if (next.live && !state) {
      document.body.classList.add('recorder');

      $('deviceFilter').replaceChildren(
        new Option('All devices', ''),
        ...next.devices.map((d) => new Option(d.name, d.name)),
      );
    }
    if (state && next.projectId !== state.projectId) {
      finishAuto();
      taps.length = 0;
      if ($('panel').open && ($('inputMeter') || $('picker') || $('metroForm') || $('bulkGates'))) $('panel').close();
      if (selectedProject === next.projectId) {
        selectedProject = undefined;
        $('projectsView').scrollTop = 0;
      }
    }
    const sourcesChanged =
      !state ||
      state.projectId !== next.projectId ||
      state.channels.length !== next.channels.length ||
      state.offline.join() !== next.offline.join() ||
      inputs.join() !== state.recording.inputs.join();
    $('rate').textContent =
      (rate ? rate / 1000 + ' kHz / ' : next.live ? '' : '48 kHz / ') +
      (bits === 32 ? '32-bit float' : bits + ' bit');
    if (sourcesChanged) {
      const current = $('device').value;
      $('device').replaceChildren(
        ...inputs.map((name) => new Option(name + (next.offline.includes(name) ? ' · Offline' : ''), name)),
      );
      if (inputs.includes(current)) $('device').value = current;
      else page = 0;
      $('device').disabled = inputs.length === 1;
    }
    const changed = sourcesChanged || next.channels.some((ch, i) => ch.partner !== state.channels[i].partner);
    if (calibration && (changed || next.channels.some((ch, i) => ch.gate !== state.channels[i].gate)))
      finishAuto();
    const midiChanged = sourcesChanged || next.recording.midi.join() !== state.recording.midi.join();
    const settingsChanged =
      !state ||
      state.projectId !== next.projectId ||
      state.sound?.fallback !== next.sound?.fallback ||
      JSON.stringify(state.devices) !== JSON.stringify(next.devices) ||
      JSON.stringify(state.midiPorts) !== JSON.stringify(next.midiPorts) ||
      JSON.stringify(state.recording) !== JSON.stringify(next.recording);
    const previousTemplates = state?.templates;
    state = next;
    if (next.live && (changed || (editing() && JSON.stringify(next.templates) !== JSON.stringify(previousTemplates)))) {
      strips = [];
      $('strips').replaceChildren();
    }
    if (settingsChanged && $('recording')) recordingSettings();
    else {
      drawBluetooth();
      drawRoutes();
    }
    if (midiChanged) drawMidi();
    if (changed) {
      const selected = $('panel').open && ($('inputMeter') || $('picker'));
      if (selected) $('panel').close();
      layout(sourcesChanged ? undefined : selected ? +selected.dataset.channel : strips[0]?.index);
    }
    received = performance.now();
    drawClock();
    clearTimeout(timeout);
    stage = 'Connection lost';
    document.body.classList.add('online');
    syncGate();
    const [problem, ...others] = state.problems ?? [];
    const warning =
      (problem && problem.message + (others.length ? ` +${others.length}` : '')) ||
      state.fault ||
      (state.offline.length
        ? 'Device offline'
        : state.storage.disk < 5
          ? 'Low disk space'
          : state.overruns
            ? 'Frames lost'
            : state.sound?.fallback
              ? 'No PipeWire'
              : '');
    $('status').textContent =
      warning || (state.projectId ? (state.live ? 'Capturing' : 'Demo capture') : 'Idle');
    $('status').classList.toggle('warn', !!warning);
    $('status').classList.toggle('error', problem?.level === 'error');
    if ($('panel').open && $('health')) health();
    drawEvents();
    if ($('usbPicker').open) refreshDrive();
    if ($('panel').open && $('exportForm')) $('exportForm').onchange();
    render();
  };
}
let cancelHold = () => {};
window.addEventListener('blur', () => cancelHold());
document.addEventListener('visibilitychange', () => cancelHold());

function bindHold(button, read, commit) {
  button.classList.add('hold');
  let pointer, frame;
  function cancel() {
    cancelAnimationFrame(frame);
    button.style.removeProperty('--progress');
    pointer = undefined;
  }
  function start(input) {
    cancelHold();
    cancelHold = cancel;
    pointer = input;
    if (!state || button.disabled || !connected()) return;
    const initial = read();
    const startTime = performance.now();
    function tick() {
      if (!button.isConnected || button.disabled || read() !== initial) return cancel();
      const progress = (performance.now() - startTime) / 800;
      if (progress >= 1) {
        cancel();
        commit(initial);
        return;
      }
      button.style.setProperty('--progress', progress * 360 + 'deg');
      frame = requestAnimationFrame(tick);
    }
    tick();
  }
  button.oncontextmenu = (e) => e.preventDefault();
  button.onpointerdown = (e) => {
    if (!e.isPrimary || e.button !== 0) return;
    button.setPointerCapture(e.pointerId);
    start(e.pointerId);
  };
  button.onpointermove = (e) => {
    if (pointer !== e.pointerId) return;
    const r = button.getBoundingClientRect();
    if (e.clientX < r.left || e.clientX > r.right || e.clientY < r.top || e.clientY > r.bottom) cancel();
  };
  button.onpointerup =
    button.onpointercancel =
    button.onlostpointercapture =
      (e) => {
        if (pointer === e.pointerId) cancel();
      };
  button.onkeydown = (e) => {
    if (e.key === 'Escape') cancel();
    if (e.key !== ' ' && e.key !== 'Enter') return;
    e.preventDefault();
    if (!e.repeat) start(e.key);
  };
  button.onkeyup = (e) => {
    if (pointer === e.key) cancel();
  };
  button.onblur = cancel;
}
function position(depth) {
  return (depth <= 36 ? depth * 1.5 : 54 + ((depth - 36) * 46) / 64) + '%';
}
const editing = () => state.live && !state.projectId;
function layout(anchor) {
  if (!state || $('strips').hidden) return;
  const { count, offset } = state.live
    ? (state.banks?.find((d) => d.name === $('device').value) ?? { count: state.channels.length, offset: 0 })
    : devices.find((d) => d.name === $('device').value);
  const draft = editing();
  document.body.classList.toggle('editing', draft);
  $('audioTitle').textContent = draft ? 'Template' : 'Inputs';
  if (draft) {
    $('allGates').disabled = $('saveDraft').disabled = !count;
    const list = $('draftList');
    const previous = list.value;
    const layouts = templateOptions(list, layoutShape(state), false);
    if (layouts.some((t) => t.name === previous)) list.value = previous;
    list.hidden = $('loadDraft').hidden = !layouts.length;
    if (!count) {
      $('strips').textContent = 'Select audio inputs in Settings.';
      return;
    }
  }
  const available = draft ? Infinity : $('strips').clientWidth;

  const banks = [0];
  const mono = available < 400 ? 78 : 90;
  const pair = mono + 42;
  let used = 0;
  for (let n = 0; n < count;) {
    const stereo = state.channels[offset + n].partner != null;
    const width = stereo ? pair : mono;
    if (used && used + width > available) {
      // Fit the last input if the controls still have room.
      if (n === count - 1 && (used + width) * 0.9 <= available) break;
      banks.push(n);
      used = 0;
    }
    used += width;
    n += stereo ? 2 : 1;
  }
  if (anchor !== undefined) page = banks.findLastIndex((first) => first <= anchor - offset);
  page = Math.max(0, Math.min(page, banks.length - 1));
  const first = banks[page];
  const end = banks[page + 1] ?? count;
  const range = end === first + 1 ? pad(end) : pad(first + 1) + '–' + pad(end);
  $('bank').textContent = range + ' / ' + count;
  $('prev').disabled = first === 0;
  $('next').disabled = end === count;
  $('strips').replaceChildren();
  strips = [];
  for (let n = first; n < end; n++) {
    const index = offset + n;
    const ch = state.channels[index];
    const stereo = ch.partner != null;
    const el = document.createElement('article');
    el.style.flexBasis = (stereo ? pair : mono) + 'px';
    const track = '<div class="track"><div></div><i></i></div>';
    el.classList.toggle('stereo', stereo);
    el.innerHTML = `<button class="channel"><small>${pad(n + 1)}${stereo ? '–' + pad(n + 2) + ' · STEREO' : ''}</small>${icon(labelFor(index).preset)}<b></b></button>
      <div class="meter">${track}${stereo ? track : ''}
      <i class="threshold"></i>
      <div class="scale">${[0, 6, 12, 24, 36, 48, 64, 80, 90, 100].map((v) => `<span style="top:${position(v)}">${v ? '−' + v : 0}</span>`).join('')}</div></div>
      <button class="gate">Input Gate<span></span></button><button class="arm">REC</button>`;
    const channel = el.querySelector('.channel');
    channel.onclick = () => pick(index);
    if (draft) {
      el.replaceChildren(channel);
      const link = document.createElement('button');
      link.textContent = stereo ? 'Split' : 'Link →';
      link.disabled = !stereo && (n + 1 === count || state.channels[index + 1].partner != null);
      link.onclick = () => rpc('template.link', {
        index, partner: stereo ? null : index + 1, device: state.banks.find((b) => b.offset === offset).id,
      });
      const gate = document.createElement('button');
      gate.className = 'draftGate';
      gate.onclick = () => settings(index);
      el.append(gate, link);
      $('strips').append(el);
      strips.push({ index, channel, gate, tracks: [] });
      if (stereo) n++;
      continue;
    }
    const arm = el.querySelector('.arm');
    arm.title = 'Hold to change REC';
    bindHold(
      arm,
      () => state.channels[index].arm,
      (armed) => rpc('channel.set', { index, arm: !armed }),
    );
    const gate = el.querySelector('.gate');
    gate.onclick = () => settings(index);
    channel.disabled = state.live && !state.markers;
    $('strips').append(el);
    strips.push({
      index,
      channel,
      arm,
      gate,
      threshold: el.querySelector('.threshold'),
      tracks: [...el.querySelectorAll('.track')].map((track) => ({
        track,
        cover: track.firstElementChild,
        peak: track.lastElementChild,
        held: 100,
      })),
    });
    if (stereo) n++;
  }
}
function labelFor(index) {
  const ch = state.channels[index];
  return ch.pairLabel ?? ch.label;
}
function inputNumber(index) {
  return state.live
    ? index - (state.banks?.find((d) => index >= d.offset && index < d.offset + d.count)?.offset ?? 0)
    : index;
}
function channelName(index) {
  return title(
    labelFor(index),
    inputNumber(index),
    state.channels[index].partner == null ? null : inputNumber(state.channels[index].partner),
    state.live,
  );
}
let calibration, summaryTimer;
function startAuto(index) {
  const all = index == null;
  const duration = all ? 8000 : 5000;
  const now = performance.now();
  const banks = (state.live ? state.banks : devices).filter(
    (d) => state.recording.inputs.includes(d.name) && !state.offline.includes(d.name),
  );
  calibration = {
    ...autoGate(state.channels, banks, index),
    index,
    next: now,
    end: now + duration,
    last: now,
    timer: setTimeout(() => finishAuto(true), duration),
  };
  $('gateSummary').hidden = true;
  $('gateResult').textContent = '';
  if (all) {
    $('panel').close();
    $('cancelAll').hidden = false;
    $('cancelAll').textContent = 'Auto Gate · 8 s · Cancel';
  } else {
    $('threshold').disabled = $('autoAll').disabled = true;
    $('autoGate').hidden = true;
    $('cancelGate').hidden = false;
    $('cancelGate').textContent = 'Auto · 5 s · Cancel';
  }
}
function finishAuto(apply = false) {
  if (!calibration) return;
  const { index, last, timer, gates, inputs } = calibration;
  clearTimeout(timer);
  calibration = null;
  const valid = apply && performance.now() - last < 500 && connected();

  if (index == null) {
    $('cancelAll').hidden = true;
    if (valid) {
      const changed = inputs.filter(({ left }) => gates[left] !== state.channels[left].gate).length;
      if (changed) rpc('gates.set', { gates });
      const total = inputs.length;
      const summary = $('gateSummary');
      summary.textContent = 'Auto Gate · ' + changed + ' adjusted · ' + (total - changed) + ' unchanged';
      summary.hidden = false;
      clearTimeout(summaryTimer);
      summaryTimer = setTimeout(() => (summary.hidden = true), 5000);
    }
  } else if ($('autoGate')) {
    $('threshold').disabled = $('autoAll').disabled = false;
    $('cancelGate').hidden = true;
    $('autoGate').hidden = false;
    const db = valid ? gates[index] : state.channels[index].gate;
    $('threshold').value = db;
    $('threshold').oninput();
    if (db !== state.channels[index].gate) rpc('channel.set', { index, gate: db });
    if (valid)
      $('gateResult').textContent = inputs[0]?.samples
        ? 'Auto Gate · ' + db + ' dBFS'
        : 'No signal · Unchanged';
  }
  render();
}
function updateAuto(now) {
  const c = calibration;
  if (now - c.last > 500) return finishAuto();
  c.last = now;
  if (now < c.next) return;
  c.next = now + 250;
  const { gates } = c;
  const remaining = Math.max(0, Math.ceil((c.end - now) / 1000)) + ' s · Cancel';
  if (c.index == null) {
    $('cancelAll').textContent = 'Auto Gate · ' + remaining;
    for (const s of strips) threshold(s, gates[s.index]);
  } else {
    const estimate = c.inputs[0]?.samples ? gates[c.index] + ' dBFS' : 'Listening';
    $('cancelGate').textContent = 'Auto · ' + estimate + ' · ' + remaining;
    $('threshold').value = gates[c.index];
    $('threshold').oninput();
  }
}
$('cancelAll').onclick = () => finishAuto();
$('panel').addEventListener('close', () => {
  if (calibration?.index != null) finishAuto();
});
document.addEventListener('visibilitychange', () => {
  if (document.hidden) finishAuto();
});
const gatePosition = (db) => Math.max(0, 100 + db) + '%';
function meters(bytes) {
  if (bytes.length !== state?.channels.length || editing()) return;
  const now = performance.now();
  calibration?.add(bytes);
  if (calibration) updateAuto(now);
  const input = $('panel').open && $('inputMeter');
  if (input)
    for (const bar of input.children)
      bar.style.setProperty('--level', gatePosition(levelDb(bytes[bar.dataset.channel])));
  for (const s of strips) {
    let db = -Infinity;
    for (const [i, t] of s.tracks.entries()) {
      const level = levelDb(bytes[s.index + i]);
      db = Math.max(db, level);
      const depth = Math.min(100, -level);
      t.cover.style.height = position(depth);
      t.held = Math.min(depth, t.held + 0.35);
      t.peak.style.top = position(t.held);
    }
    const dynamics = state.channels[s.index].dynamics;
    const limit =
      input && +input.dataset.channel === s.index
        ? +$('threshold').value
        : (calibration?.gates?.[s.index] ?? state.channels[s.index].gate);
    if (db >= limit || (s.until >= now && db >= limit - dynamics.hysteresis)) s.until = now + dynamics.hold;
    const open = s.until >= now;
    s.gate.classList.toggle('open', open);
    for (const t of s.tracks) t.track.classList.toggle('closed', !open);
  }
}
function threshold(s, db) {
  if (!s.threshold) {
    s.gate.textContent = 'Gate ' + db + ' dBFS';
    return;
  }
  s.threshold.style.top = position(-db);
  for (const t of s.tracks) t.track.style.setProperty('--gate', position(-db));
  s.gate.querySelector('span').textContent = db + ' dBFS';
}
// The recorder marks each resume itself. Its marks do not count as yours.
function markerRows({ markers, resumes, periods = [] }) {
  if (!state.live) resumes = periods.slice(1).map((p) => ({ at: p.start, timestamp: p.timestamp }));
  return [
    ...(resumes ?? []).map(({ at, timestamp }) => ({ at, name: 'Resumed · ' + projectLabel(timestamp) })),
    ...(markers ?? []).map((at, i) => ({ at, name: 'Marker ' + pad(i + 1) })),
  ]
    .sort((a, b) => a.at - b.at)
    .map(({ at, name }) => `<div class="row">${icon('flag')} ${name}<time>${time(at)}</time></div>`);
}
const rows = () => markerRows(state).reverse().join('') || '<p>No markers yet</p>';
function render() {
  if (!strips.length) layout();
  for (const s of strips) {
    const { preset } = labelFor(s.index);
    const name = channelName(s.index);
    s.channel.querySelector('path').setAttribute('d', instruments[preset]);
    s.channel.style.setProperty('--accent', color(preset));
    s.channel.querySelector('b').textContent = name;
    s.channel.title = state.live ? name : 'Edit icon and name for ' + name;
    threshold(s, calibration?.gates?.[s.index] ?? state.channels[s.index].gate);
    if (!s.arm) continue;
    s.arm.setAttribute('aria-label', 'Hold to toggle REC for ' + name);
    s.arm.setAttribute('aria-pressed', state.channels[s.index].arm);
    s.gate.disabled =
      state.offline.includes($('device').value) || (!!calibration && calibration.index == null);
  }
  const active = state.takes.at(-1)?.end === null;
  drawProjects();
  $('rec').disabled = active || !state.projectId;
  $('mark').disabled = $('lock').disabled = !state.projectId;
  $('stop').disabled = !active || state.stopLocked;
  $('lock').setAttribute('aria-pressed', state.stopLocked);
  $('lock').innerHTML = icon(state.stopLocked ? 'locked' : 'unlocked');
  $('lock').title = state.stopLocked ? 'Hold to unlock Stop' : 'Hold to lock Stop';
  $('take').textContent = active ? 'TAKE ' + pad(state.takes.length) : state.projectId ? 'SESSION' : 'IDLE';
  $('take').classList.toggle('live', active);
  if (state.live && !state.markers) return;
  $('total').textContent = state.markers.length;
  $('markers').innerHTML = rows();
  if (state.live && !state.metro) return;
  $('bpm').textContent = state.bpm;
  $('beats').innerHTML = Array.from({ length: parseInt(state.metro.signature) }, (_, i) =>
    state.metro.accents.includes(i) ? '<i class="accent"></i>' : '<i></i>',
  ).join('');
  $('play').disabled = !state.click && state.offline.includes(state.metro.output);
  $('play').innerHTML =
    icon(state.click ? 'stop' : 'play') +
    (state.click ? 'Stop' : state.live && !state.canPlay ? 'Visual only' : 'Start');
}
function show(title, html) {
  if ($('metroForm') && $('panel').open) $('panel').close();
  $('title').textContent = title;
  $('content').innerHTML = html;
  $('panel').showModal();
}
function pick(index) {
  const { partner } = state.channels[index];
  const draft = { ...labelFor(index) };
  const input =
    pad(number(inputNumber(index), state.live)) +
    (partner == null ? '' : '–' + pad(number(inputNumber(partner), state.live)));
  show(
    $('device').value + ' · Input ' + input,
    `
    <div id="picker" data-channel="${index}">
      <div id="preview"><strong aria-live="polite"></strong><button id="manual">Custom name</button></div>
      <input id="custom" aria-label="Custom name" maxlength="40" autocomplete="off" hidden>
      <div id="groups" aria-label="Category" role="group"></div>
      <div id="tiles" aria-label="Instrument" role="group"></div>
      <div id="suffix" aria-label="Suffix" role="group"></div>
      <div id="actions"><button id="link">Gate &amp; Stereo Link</button><button id="apply">Apply</button></div>
    </div>`,
  );
  const custom = $('custom');
  custom.value = draft.custom;
  function preview() {
    draft.custom = custom.value.trim();
    const name = $('preview').firstElementChild;
    name.textContent = title(
      draft,
      inputNumber(index),
      partner == null ? null : inputNumber(partner),
      state.live,
    );
    name.insertAdjacentHTML('afterbegin', icon(draft.preset));
    name.style.color = color(draft.preset);
    $('manual').textContent = custom.hidden ? 'Custom name' : 'Auto name';
    for (const button of $('tiles').children)
      button.setAttribute('aria-pressed', button.value === draft.preset);
    for (const button of $('suffix').children)
      button.setAttribute('aria-pressed', !draft.custom && button.value === draft.suffix);
  }
  function choices(id, values, select) {
    $(id).replaceChildren(
      ...values.map((value) => {
        const button = document.createElement('button');
        button.value = value;
        button.textContent = value;
        button.onclick = () => select(value);
        if (id === 'tiles') {
          button.insertAdjacentHTML('afterbegin', icon(value));
          button.style.setProperty('--accent', color(value));
        }
        return button;
      }),
    );
  }
  function auto() {
    custom.hidden = true;
    custom.value = '';
    preview();
  }
  function group(category) {
    for (const button of $('groups').children) button.setAttribute('aria-pressed', button.value === category);
    choices('tiles', categories[category], (preset) => {
      draft.preset = preset;
      auto();
    });
    preview();
  }
  const groups = Object.keys(categories);
  choices('groups', groups, group);
  choices('suffix', suffixes, (suffix) => {
    draft.suffix = suffix;
    auto();
  });
  group(groups.find((key) => categories[key].includes(draft.preset)));
  $('manual').onclick = () => {
    if (!custom.hidden) return auto();
    custom.hidden = false;
    custom.placeholder = title(
      { ...draft, custom: '' },
      inputNumber(index),
      partner == null ? null : inputNumber(partner),
      state.live,
    );
    custom.focus();
    preview();
  };
  custom.oninput = preview;
  $('apply').onclick = () => {
    const device = state.banks?.find((b) => b.name === $('device').value)?.id;
    rpc(editing() ? 'template.label' : 'channel.label', { index, partner, ...draft, device });
    $('panel').close();
  };
  if (editing()) $('link').style.display = 'none';
  $('link').disabled = !!calibration;
  $('link').onclick = () => settings(index);
}
function syncGate() {
  if (!$('panel').open || !$('inputMeter') || calibration) return;
  const ch = state.channels[+$('inputMeter').dataset.channel];
  $('autoGate').disabled = state.offline.includes($('device').value);
  $('db').value = ch.gate + ' dBFS';
  if (document.activeElement !== $('threshold')) {
    $('threshold').value = ch.gate;
    $('inputMeter').style.setProperty('--limit', gatePosition(ch.gate));
  }
  for (const [key] of gateControls)
    if (document.activeElement !== $(key)) {
      $(key).value = ch.dynamics[key];
      $(key).oninput();
    }
}
$('allGates').onclick = () => {
  const devices = state.banks.map((bank) => bank.id);
  const fields = [['gate', 'Threshold', -100, 0], ...gateControls];
  show('All input gates', `
    <div class="controls" id="bulkGates">
      <small>Apply selected settings to ${state.channels.length} inputs on all selected devices.</small>
      ${fields.map(([key, label, min, max]) => {
        const value = (ch) => key === 'gate' ? ch.gate : ch.dynamics[key];
        const first = value(state.channels[0]);
        const mixed = state.channels.some((ch) => value(ch) !== first);
        const unit = key === 'gate' ? 'dBFS' : key === 'hysteresis' ? 'dB' : 'ms';
        return `<div>
          <label class="switch"><input type="checkbox" id="use-${key}">${label}
            <output id="out-${key}">${mixed ? 'Mixed' : first + ' ' + unit}</output>
          </label>
          <input type="range" id="all-${key}" aria-label="${label}" min="${min}" max="${max}" value="${first}" data-unit="${unit}">
        </div>`;
      }).join('')}
      <button class="primary" id="applyGates" disabled>Hold to apply to all inputs</button>
    </div>`);
  const changes = () => Object.fromEntries(fields.flatMap(([key]) =>
    $('use-' + key).checked ? [[key, +$('all-' + key).value]] : []));
  for (const [key] of fields) {
    const input = $('all-' + key);
    const check = $('use-' + key);
    const output = $('out-' + key);
    const initial = output.value;
    check.onchange = () => {
      output.value = check.checked ? input.value + ' ' + input.dataset.unit : initial;
      $('applyGates').disabled = !Object.keys(changes()).length;
    };
    input.oninput = () => {
      check.checked = true;
      check.onchange();
    };
  }
  bindHold($('applyGates'), () => JSON.stringify(changes()), () => {
    rpc('template.gates', { devices, ...changes() });
    $('panel').close();
  });
};
function settings(index) {
  if (calibration) return;
  const ch = state.channels[index];
  const stereo = ch.partner != null;
  const adjacent = [index - 1, index + 1].filter(
    (i) =>
      (state.live
        ? state.banks?.some(
            (d) => i >= d.offset && i < d.offset + d.count && index >= d.offset && index < d.offset + d.count,
          )
        : i < 18 === index < 18) && state.channels[i]?.partner === null,
  );
  show(
    channelName(index) + ' · Input Gate',
    `<label for="threshold">Threshold <output id="db">${ch.gate} dBFS</output></label>
    <div id="inputMeter" data-channel="${index}" style="--limit:${gatePosition(ch.gate)}">
      <div data-channel="${index}"></div>${stereo ? `<div data-channel="${ch.partner}"></div>` : ''}
    </div>
    <input id="threshold" type="range" min="-100" max="0" value="${ch.gate}">
    <button id="autoGate">Hold for Auto · 5 s</button>
    <button id="cancelGate" hidden></button>
    <button id="autoAll">Hold for Auto Gate · All channels · 8 s</button>
    <div class="gate-message">
      <div id="gateResult" role="status"></div>
      <p>Gray bars show levels below the threshold. When the gate closes, the recorder writes silence.</p>
    </div>
    <details id="dynamics"><summary>Advanced gate settings</summary>
      <div class="controls">${gateControls.map(([key, label, min, max]) => slider(key, label, min, max, ch.dynamics[key], key === 'hysteresis' ? 'dB' : 'ms')).join('')}</div>
    </details>
    ${editing() ? '' : '<h3>Stereo Link</h3><div id="links"></div>'}`,
  );
  sliders();
  const draft = editing();
  const device = state.banks?.find((b) => b.name === $('device').value)?.id;
  const setGate = (params) => rpc(draft ? 'template.gate' : 'channel.set', { index, ...params, device });
  if (draft) $('dynamics').open = true;
  function sendDynamics() {
    const dynamics = { enabled: true };
    for (const [key] of gateControls) dynamics[key] = +$(key).value;
    setGate({ dynamics });
  }
  $('dynamics').onchange = sendDynamics;
  syncGate();
  $('threshold').oninput = () => {
    const value = $('threshold').value;
    $('db').value = value + ' dBFS';
    $('inputMeter').style.setProperty('--limit', gatePosition(+value));
    const strip = strips.find((s) => s.index === index);
    if (strip) threshold(strip, +value);
  };
  $('threshold').onchange = (e) => {
    $('gateResult').textContent = '';
    setGate({ gate: +e.target.value });
  };
  if (draft) return;
  const links = $('links');
  for (const partner of stereo ? [null] : adjacent) {
    const button = document.createElement('button');
    button.textContent = stereo ? 'Split into mono channels' : 'Link with ' + channelName(partner);
    button.onclick = () => rpc('channel.set', { index, partner });
    links.append(button);
  }
  links.insertAdjacentText(
    'beforeend',
    stereo
      ? 'Either input opens both gates.'
      : adjacent.length
        ? 'Both inputs will use this channel’s REC and gate settings.'
        : 'No adjacent input is available.',
  );
  // Prevent a tap on the control that replaces the button after a hold.
  for (const button of [$('autoGate'), $('autoAll')])
    button.addEventListener('touchstart', (e) => e.preventDefault(), { passive: false });
  const ready = () => $('panel').open && !calibration;
  bindHold($('autoGate'), ready, (active) => {
    if (active) startAuto(index);
  });
  bindHold($('autoAll'), ready, (active) => {
    if (!active) return;
    startAuto();
    render();
  });
  $('cancelGate').onclick = () => finishAuto();
}
$('close').onclick = () => $('panel').close();
function drawMidi() {
  const ports = (state.midiPorts ?? midiPorts).filter((port) => state.recording.midi.includes(port.id));
  $('midiMonitor').innerHTML =
    ports
      .map(
        (port) => `
    <div class="port">
      <div><strong>${escapeText(port.name)}</strong> <span>${state.offline.includes(port.id) ? 'Offline' : port.type}</span></div>
      <div class="channels" ${state.offline.includes(port.id) ? 'hidden' : ''} aria-label="MIDI channels">
        ${Array.from({ length: 16 }, (_, i) => `<span>${i + 1}</span>`).join('')}
      </div>
    </div>`,
      )
      .join('') || '<p>No MIDI inputs selected. Tap Sources to select a port.</p>';
  ports.forEach((port, i) => ($('midiMonitor').children[i].dataset.port = port.id));
}
const sizeLabel = (size) => (size < 1 ? Math.ceil(size * 1000) + ' MB' : Math.round(size) + ' GB');
// Only an overrun is measured by the clock, everything else is counted.
function gapLength(gap) {
  if (gap.length == null) return 'length unknown';
  return (gap.estimated ? '~' : '') + gap.length + ' ms';
}
function escapeText(value) {
  const span = document.createElement('span');
  span.textContent = value;
  return span.innerHTML;
}
const projectLabel = (id) => id.replace('_', ' · ').replace(/-(\d\d)-(\d\d)$/, ':$1:$2');
let selectedProject;
for (const device of devices) $('deviceFilter').add(new Option(device.name, device.name));
function openProject(id) {
  selectedProject = id;
  selectView('projects');
  $('projectsView').scrollTop = 0;
}
$('deviceFilter').onchange = () => openProject();
$('backList').onclick = () => openProject();
$('disk').onclick = () => openProject();
$('monitor').onclick = () => selectView('audio');
$('newProject').onclick = () => rpc('project.start');
bindHold(
  $('finish'),
  () => state.projectId,
  (id) => rpc('project.finish', { id }),
);
$('cancelJob').onclick = () => rpc('export.cancel', { start: state.job.start });
let ejectRequest = null;
$('ejectJob').onclick = () => {
  if (!connected()) return;
  rpc('usb.eject', { drive: state.job.drive, start: state.job.start });
  ejectRequest = id;
  drawProjects();
};

function drawStorage(ms) {
  const { storage, recording, projectId, used } = state;
  const rate = state.live
    ? storage.gbPerHour || (recording.rate * recording.count * (recording.bits === 32 ? 4 : 3) * 3600) / 1e9
    : gigabytesPerHour(recording);
  const added = state.live ? 0 : (rate * (ms - state.ms)) / 3600000;
  const free = Math.max(0, storage.disk - added);
  $('disk').textContent = sizeLabel(free) + ' free';
  $('disk').setAttribute('aria-label', 'Open projects · ' + sizeLabel(free) + ' free');
  $('available').textContent = sizeLabel(free) + ' free';
  $('diskUse').max = storage.total;
  $('diskUse').value = storage.total - free;
  const hours = free / rate;
  $('remaining').textContent = !rate
    ? 'No input available'
    : (state.live && !storage.gbPerHour ? 'At PCM size · ' : '≈ ') +
      Math.floor(hours) +
      ' h ' +
      Math.floor((hours % 1) * 60) +
      ' min left · ' +
      sizeLabel(storage.total) +
      ' total';
  $('liveStats').textContent = projectId
    ? time(ms) + ' · ' + sizeLabel(used + added)
    : state.live
      ? 'New project starts REC. Capture continues between takes.'
      : 'Start a new session to capture inputs.';
}
const layoutShape = (project) => project.banks?.map((b) => b.count).join('+');
function templateOptions(select, shape, blank) {
  const layouts = (state.templates ?? []).filter((t) => t.shape === 'devices' || (!blank && t.shape === shape));
  select.replaceChildren(...(blank ? [new Option('None', '')] : []));
  for (const t of layouts) {
    const legacy = t.shape !== 'devices';
    const option = new Option(t.name + (legacy ? ' (legacy)' : ''), t.name, false, !legacy && t.selected);
    if (legacy) option.dataset.legacy = 'true';
    select.add(option);
  }
  return layouts;
}
function templates(project) {
  const shape = layoutShape(project);
  const id = project.projectId ?? project.id;
  show('Channel templates', `
    <div class="controls" id="templates">
      <strong>${escapeText(project.banks.map((b) => b.name + ' · ' + b.count).join(' + '))}</strong>
      <p>Templates save the metronome, names, icons, stereo links and all input gate settings. REC stays with the project.</p>
      <form class="controls" id="saveLayout">
        <input id="templateName" placeholder="Template name" aria-label="Template name" maxlength="40" required>
        <label class="switch">Use by default for new projects<input type="checkbox" id="makeDefault"></label>
        <button class="primary">Save new template</button>
      </form>
      <div class="controls" id="savedLayouts">
        <strong>Saved templates</strong>
        <select id="templateList" aria-label="Saved templates"></select>
        <button id="applyLayout">${project.projectId ? 'Hold to apply template' : id ? 'Apply to this project' : 'Load template'}</button>
        <div class="projectActions"><button id="replaceLayout">Hold to replace</button><button id="deleteLayout">Hold to delete</button></div>
      </div>
    </div>`);
  const list = $('templateList');
  const layouts = templateOptions(list, shape, false);
  $('savedLayouts').hidden = !layouts.length;
  const send = (method, name, extra = {}) => {
    const legacy = method !== 'save' && !!list.selectedOptions[0]?.dataset.legacy;
    rpc('template.' + method, { id, shape, name, legacy, ...extra });
    $('panel').close();
  };
  const input = $('templateName');
  $('saveLayout').onsubmit = (e) => {
    e.preventDefault();
    const name = input.value.trim();
    if (!name || layouts.some((t) => t.name === name)) {
      input.setCustomValidity(name ? 'This name is in use. Select it below to replace it.' : 'Enter a name.');
      return input.reportValidity();
    }
    send('save', name, { selected: $('makeDefault').checked });
  };
  input.oninput = () => input.setCustomValidity('');
  list.onchange = () => { $('replaceLayout').disabled = !!list.selectedOptions[0]?.dataset.legacy; };
  list.onchange();
  if (project.projectId) bindHold($('applyLayout'), () => list.value, (name) => send('apply', name));
  else $('applyLayout').onclick = () => send('apply', list.value);
  bindHold($('replaceLayout'), () => list.value, (name) => send('save', name, { replace: true }));
  bindHold($('deleteLayout'), () => list.value, (name) => send('delete', name));
}
$('saveDraft').onclick = $('layouts').onclick = () => templates(state);
$('loadDraft').onclick = () => {
  const list = $('draftList');
  rpc('template.apply', { shape: layoutShape(state), name: list.value, legacy: !!list.selectedOptions[0]?.dataset.legacy });
};
$('defaultLayout').onchange = (e) =>
  rpc('template.default', { shape: layoutShape(state), name: e.target.value });
function drawProgress({ progress, eta }) {
  $('jobProgress').value = progress;
  const label = eta == null ? 'Estimating…' : eta === 0 ? 'Finalizing…' : '≈ ' + time(eta * 1000) + ' left';
  const text = Math.floor(progress) + '% · ' + label;
  if ($('jobEta').textContent !== text) $('jobEta').textContent = text;
}
// The list stays as it is until something changes, so a button can be held.
let shownExports = null;
function drawExports() {
  const list = state.exports ?? [];
  const box = $('exportList');
  box.hidden = !!selectedProject || !list.length;
  const key = JSON.stringify(list);
  if (key === shownExports) return;
  shownExports = key;
  const names = { WV: 'WavPack', OPUS: 'Opus', OGG: 'Vorbis' };
  box.innerHTML = `<h3>Local exports · ${list.length}</h3>`;
  for (const item of list) {
    const row = document.createElement('div');
    const title = projectLabel(item.id);
    const kind = item.format + (item.media ? ' / ' + (names[item.media] ?? item.media) : '');
    row.innerHTML = `<span><strong>${escapeText(title)}</strong><small>${escapeText(kind)} · ${sizeLabel(item.size)} · Exported ${escapeText(projectLabel(item.timestamp))}</small></span>
      <a download>Download</a><button class="hold">Hold to delete</button>`;
    const link = row.querySelector('a');
    link.href = '/exports/' + encodeURIComponent(item.name) + '.zip';
    link.setAttribute('aria-label', 'Download ' + kind + ' of ' + title);
    const remove = row.querySelector('button');
    remove.setAttribute('aria-label', 'Hold to delete ' + kind + ' of ' + title);
    bindHold(
      remove,
      () => item.name,
      (name) => rpc('export.delete', { name }),
    );
    box.append(row);
  }
}
// The recording itself, packed while it is sent. It needs no export first.
const downloadLink = (project) =>
  project.incomplete ? '' : `<a download href="/projects/${project.id}.zip">Download</a>`;
function drawProjects() {
  const { projectId, archive, recording, job } = state;
  const project = archive.find((p) => p.id === selectedProject);
  // Somebody may have deleted it on another screen.
  if (!project) selectedProject = undefined;
  const running = job?.status === 'Running';
  drawStorage(state.ms);
  if ($('projectsView').hidden) return;

  $('projectsTitle').hidden = $('deviceFilter').hidden = !!project;
  $('backList').hidden = !project;
  $('projectList').hidden = !!project;
  drawExports();
  $('projectDetail').hidden = !project;
  document.querySelector('.overview').hidden = !!project;
  $('captureState').textContent = !projectId
    ? 'Idle'
    : (state.resumed ?? state.periods.length > 1)
      ? 'Resumed · ' + projectLabel(state.periods.at(-1).timestamp)
      : state.live
        ? 'Continuous capture'
        : 'Simulated capture';
  $('currentId').textContent = projectId ? projectLabel(projectId) : 'No active project';
  $('currentInputs').textContent = recording.inputs.join(' + ') + ' · Clock ' + recording.clock;
  if (!recording.inputs.length) $('currentInputs').textContent = 'No input available';
  $('layoutDefault').hidden = !!projectId || !templateOptions($('defaultLayout'), layoutShape(state), true).length;
  $('newProject').hidden = !!projectId;
  $('newProject').disabled = !recording.inputs.length || state.storage.disk <= 0;
  $('monitor').hidden = $('finish').hidden = !projectId;
  $('finish').disabled = state.stopLocked || state.takes.at(-1)?.end === null;
  $('finish').textContent = state.stopLocked
    ? 'STOP locked'
    : $('finish').disabled
      ? 'Take active'
      : 'Hold to finish';
  $('finish').title = $('finish').disabled
    ? 'Unlock and stop the take before finishing the project'
    : 'Finish the project and stop capture';
  $('transfer').hidden = !job;
  if (job) {
    $('jobTitle').textContent =
      (state.live ? '' : 'Demo · ') +
      job.format +
      (job.codec || job.media ? ' / ' + (job.codec ?? job.media) + (job.bitrate ? ' ' + job.bitrate : '') + (job.raw ? ' RAW' : '') : '') +
      ' · ' +
      job.status;
    $('jobInfo').textContent =
      projectLabel(job.id) +
      ' · ' +
      (job.target === 'usb'
        ? state.drives.find((d) => d.id === job.drive)?.name + ' / ' + (job.path ?? job.folder)
        : 'Disk') +
      ' · ' +
      sizeLabel(job.size);
    if (state.live) {
      if (running) drawProgress(job);
      $('jobInfo').textContent = job.error || job.path || projectLabel(job.id);
    }
    $('cancelJob').hidden = !running;
    const eject = $('ejectJob');
    const mounted = state.drives.some((d) => d.id === job.drive && d.status === 'Mounted');
    eject.hidden = job.target !== 'usb' || !['Completed', 'Complete'].includes(job.status);
    if (!mounted || job.ejected || eject.hidden) ejectRequest = null;
    eject.disabled = !mounted || job.ejected || ejectRequest !== null;
    eject.textContent = job.ejected
      ? 'Done'
      : ejectRequest !== null
        ? 'Ejecting…'
        : mounted ? 'Safe eject drive' : 'Unavailable';
    $('jobEta').hidden = $('jobProgress').hidden = !running;
  }
  if (!project) {
    const projects = archive.filter(
      (p) => !$('deviceFilter').value || p.inputs.includes($('deviceFilter').value),
    );
    $('projectList').innerHTML =
      (state.live ? '<h3>Archive · ' : '<h3>Completed · ') +
      projects.length +
      '</h3>' +
      projects
        .map(
          (p) => `
      <button value="${p.id}"><span><strong>${projectLabel(p.id)}</strong><small>${escapeText(p.inputs.join(' + '))}${p.incomplete ? ' · Incomplete' : (p.resumed ?? p.periods.length > 1) ? ' · Resumed' : ''}</small></span>
      <span>${time(p.duration)}<small>${sizeLabel(p.size)}</small></span>${icon('right')}</button>`,
        )
        .join('');
    for (const button of $('projectList').querySelectorAll('button'))
      button.onclick = () => openProject(button.value);
    return;
  }
  $('projectDetail').innerHTML = state.live
    ? `
    <h2>${projectLabel(project.id)}</h2>
    <p>${escapeText(project.inputs.join(' + '))} · ${project.rate / 1000} kHz · ${project.bits} bit · ${time(project.duration)} · ${sizeLabel(project.size)}</p>
    <button id="resumeProject"></button><p id="resumeHint"></p>
    <div class="projectActions"><button id="exportProject">Export</button><button id="exportUsb">Export to USB</button>${downloadLink(project)}<button id="deleteProject">Hold to delete</button></div>
    ${project.share ? `<details class="period"><summary>SMB</summary><code>${escapeText(project.share)}</code></details>` : ''}
    <p>${escapeText(project.reason ?? '')}</p>
    ${project.incomplete ? '<button id="recover">Recover complete audio blocks</button>' : ''}
    <h3>Markers · ${project.markers?.length ?? 0}</h3>
    ${markerRows(project).join('')}
    ${project.gaps?.length ? `<h3>Dropouts · ${project.gaps.length}</h3>` + project.gaps.map((g) => `<div class="row">${escapeText((g.source ?? 'Input') + ' · ' + g.cause)}<time>${time(g.start)} · ${gapLength(g)}</time></div>`).join('') : ''}
    <div class="row"><h3>Export layout</h3><button id="archiveTemplates">Templates</button></div><div id="archivePairs"></div>
    <h3>Recording periods · ${project.periods.length}</h3>
    ${project.periods.map((p) => `<div class="period"><code>${escapeText(p.path)}</code></div>`).join('')}
    <h3>Takes · ${project.takes.length}</h3>
    ${project.takes.map((t, i) => `<div class="row">Take ${pad(i + 1)}<time>${time(t.start)} – ${t.end === null ? 'Interrupted' : time(t.end)}</time></div>`).join('')}`
    : `
    <h2>${projectLabel(project.id)}</h2>
    <p>${project.inputs.join(' + ')} · ${project.bits} bit · ${time(project.duration)} · ${sizeLabel(project.size)}</p>
    <details class="period"><summary>Saved settings</summary>
      <p>${project.recording.inputs.join(' + ')} · Clock ${project.recording.clock} · ${project.recording.bits === 32 ? '32-bit float' : project.recording.bits + ' bit'}</p>
      <p>MIDI · ${
        (state.midiPorts ?? midiPorts)
          .filter((port) => project.recording.midi.includes(port.id))
          .map((port) => port.name)
          .join(', ') || 'No ports'
      }</p>
      <p>Metronome · ${project.bpm} BPM · ${project.signature}</p>
    </details>
    <p>${project.reason || ''}</p>
    ${project.incomplete ? '' : `<details class="period"><summary>Samba · Demo</summary><code>smb://liverex/recordings/${project.id}/</code></details>`}
    ${project.incomplete ? '<button id="recover">Recover project · Demo</button>' : ''}
    <button id="resumeProject"></button>
    <p id="resumeHint"></p>
    <div class="projectActions"><button id="exportProject">Export</button><button id="exportUsb">Export to USB</button>${downloadLink(project)}<button id="deleteProject">Hold to delete</button></div>
    <h3>Recording periods · ${project.periods.length}</h3>
    ${project.periods
      .map(
        (period, i) => `<details class="period">
      <summary>${i ? 'Resumed' : 'Started'} · ${projectLabel(period.timestamp)}</summary>
      <p>Project time · ${time(period.start)} – ${time(project.periods[i + 1]?.start ?? project.duration)}</p>
      ${period.inputs.map((name) => `<code>${name} / ${period.file}</code>`).join('')}
      ${(period.gaps ?? []).map((g) => `<p>${g.name} offline · ${time(g.start)} – ${time(g.end ?? project.duration)}</p>${g.file ? `<code>${g.name} / ${g.file}</code>` : ''}`).join('')}
      <p>MIDI · ${
        (state.midiPorts ?? midiPorts)
          .filter((port) => period.midi.includes(port.id))
          .map((port) => port.name)
          .join(', ') || 'No ports'
      }</p>
    </details>`,
      )
      .join('')}
    <details class="period"><summary>Tempo map · ${project.tempoMap?.length ?? 0}</summary>
    ${project.tempoMap?.map((t) => `<p>${time(t.frame / 48)} · Frame ${t.frame} · ${t.bpm} BPM · ${t.signature}</p>`).join('') || 'No tempo data'}</details>
    <h3>Takes · ${project.takes.length}</h3>
    ${project.takes.map((t, i) => `<div class="row">Take ${pad(i + 1)}<time>${time(t.start)} – ${time(t.end)}</time></div>`).join('') || '<p>No takes</p>'}
    <h3>Markers · ${project.markers.length}</h3>
    ${markerRows(project).join('') || '<p>No markers</p>'}`;
  if ($('recover'))
    $('recover').onclick = () => rpc(state.live ? 'project.recover' : 'demo.recover', { id: project.id });
  const resume = $('resumeProject');
  const blocked = projectId
    ? 'Finish active project before resume'
    : project.incomplete
      ? 'Recover the project first.'
      : running && job.id === project.id
        ? 'Wait for the transfer to finish.'
        : state.storage.disk <= 0
          ? 'Not enough free space.'
          : '';
  const missing = state.live
    ? project.available
      ? []
      : project.inputs
    : project.recording.inputs.filter((name) => state.offline.includes(name));
  resume.disabled = !!blocked || missing.length > 0;
  resume.textContent = projectId ? blocked : 'Hold to resume';
  $('resumeHint').hidden = !!projectId;
  $('resumeHint').textContent =
    blocked ||
    (missing.length ? 'Reconnect ' + missing.join(' + ') + ' to resume.' : '') ||
    'Continue at ' +
      time(project.duration) +
      ' with ' +
      project.inputs.join(' + ') +
      ' and the saved project settings.';
  resume.addEventListener('touchstart', (e) => e.preventDefault(), { passive: false });
  bindHold(
    resume,
    () => state.projectId,
    () => rpc('project.resume', { id: project.id }),
  );
  if (state.live) {
    $('archiveTemplates').disabled = !!project.incomplete;
    $('archiveTemplates').onclick = () => templates(project);
    for (const [index, ch] of (project.channels ?? []).entries()) {
      if (ch.partner !== null && ch.partner < index) continue;
      const row = document.createElement('div');
      row.className = 'row';
      row.textContent = title(ch.pairLabel ?? ch.label, index, ch.partner, true);
      if (
        !project.incomplete &&
        (ch.partner !== null ||
          (project.channels[index + 1]?.partner === null &&
            !project.banks?.some((d) => d.offset === index + 1)))
      ) {
        const button = document.createElement('button');
        const partner = ch.partner === null ? index + 1 : null;
        button.textContent = partner === null ? 'Split into mono' : 'Link ' + (index + 1) + '–' + (index + 2);
        button.onclick = () => rpc('layout.set', { id: project.id, index, partner });
        row.append(button);
      }
      $('archivePairs').append(row);
    }
  }
  $('exportProject').disabled = $('exportUsb').disabled = running || project.incomplete;
  const remove = $('deleteProject');
  remove.disabled = !!project.incomplete || (running && job.id === project.id);
  remove.setAttribute('aria-label', 'Hold to delete ' + projectLabel(project.id));
  bindHold(
    remove,
    () => project.id,
    (id) => rpc('project.delete', { id }),
  );
  $('exportProject').onclick = () => exportDialog(project, false);
  $('exportUsb').onclick = () => exportDialog(project, true);
}

function exportDialog(project, toUsb) {
  show(
    'Export project',
    `
    <div id="exportForm">
      <strong>${projectLabel(project.id)}</strong>
      <label>Destination<select id="target"><option value="disk">Local exports</option><option value="usb">USB drive</option></select></label>
      <button id="destination" hidden></button>
      <div id="formatsOut" role="group" aria-label="Export format">
        <button value="RPP">RPP</button><button value="STEMS">STEMS</button><button value="Copy" id="nativeCopy">LiveRex</button>
      </div>
      <label id="codecRow">Audio format<select id="codec"></select></label>
      <label id="bitrateRow">Bitrate<select id="bitrate">${bitrates.map((n) => `<option value="${n}">${n} kbit/s per channel</option>`).join('')}</select></label>
      <label id="rawRow"><input id="raw" type="checkbox" checked>RAW Export</label>
      <div id="midiStems">
        <label id="metroRow"><input id="metroStem" type="checkbox">Metronome · metronome.mid</label>
        <label><input id="withMarkers" type="checkbox" checked><span id="markersTo"></span></label>
        <label><input id="withEvents" type="checkbox" checked><span id="eventsTo"></span></label>
      </div>
      <div id="explain"></div>
      <div id="capacity"></div>
      <strong id="estimate" role="status"></strong>
      <button id="sendJob"></button>
      <small>${state.live ? 'Each export creates a new folder.' : 'Demo only. No media files will be written.'}</small>
    </div>`,
  );
  $('target').value = toUsb ? 'usb' : 'disk';
  const saved = project.exportOptions ?? {};
  let format = saved.format ?? 'RPP';
  $('bitrate').value = saved.bitrate ?? 128;
  // Each format remembers its own choice.
  const chosen = { RPP: saved.media ?? 'WavPack', STEMS: saved.codec ?? 'WAV' };
  function chooseCodec() {
    const list = (format === 'RPP' ? medias : codecs).filter(
      (c) => c === 'WavPack' || validCodec(c, project.bits, 64),
    );
    if ($('codec').dataset.format === format) chosen[format] = $('codec').value;
    $('codec').dataset.format = format;
    $('codec').innerHTML = list.map((c) => `<option>${c}</option>`).join('');
    $('codec').value = list.includes(chosen[format]) ? chosen[format] : list[0];
    const vorbis = $('codec').value === 'Vorbis';
    $('bitrate').lastElementChild.hidden = $('bitrate').lastElementChild.disabled = vorbis;
    if (vorbis && $('bitrate').value === '256') $('bitrate').value = 192;
  }
  if (saved.codec) {
    $('raw').checked = saved.raw;
    $('metroStem').checked = saved.metronome;
  }
  // Before there was a choice of events, markers were off unless asked for.
  if (saved.events !== undefined) {
    $('withEvents').checked = saved.events;
    $('withMarkers').checked = saved.markers;
  }
  function preview() {
    const usb = $('target').value === 'usb';
    if (!usb && format === 'Copy') format = saved.format ?? 'RPP';
    const copy = format === 'Copy';
    const stems = format === 'STEMS';
    const options = { id: project.id, target: $('target').value, format };
    $('nativeCopy').hidden = !usb;
    $('sendJob').textContent = (copy ? 'Copy project' : 'Export') + (state.live ? '' : ' · Demo');
    $('metroRow').hidden = $('rawRow').hidden = !stems;
    $('midiStems').hidden = copy;
    $('markersTo').textContent = 'Markers' + (stems ? ' · markers.mid' : '');
    $('eventsTo').textContent = 'Events · ' + (stems ? 'events.txt' : 'track and project notes');
    $('codecRow').hidden = copy;
    if (!copy) chooseCodec();
    for (const b of $('formatsOut').children) b.setAttribute('aria-pressed', b.value === format);
    if (stems)
      Object.assign(options, {
        metronome: $('metroStem').checked,
        raw: $('raw').checked,
        codec: $('codec').value,
      });
    else if (!copy) options.media = $('codec').value;
    if (!copy) Object.assign(options, { events: $('withEvents').checked, markers: $('withMarkers').checked });
    if (!copy && lossy($('codec').value)) options.bitrate = +$('bitrate').value;
    $('bitrateRow').hidden = !options.bitrate;
    $('explain').textContent = copy
      ? 'Copy the full LiveRex project, including audio between takes.'
      : !stems
        ? `REAPER project with ${options.media === 'WavPack' ? 'original WavPack files' : 'one ' + options.media + ' file for each track'}, MIDI and icons. Includes audio between takes.`
        : options.raw
          ? 'Full session, including disarmed inputs and audio between takes.'
          : 'Join takes without pauses. Use silence for disarmed inputs.';
    if (options.bitrate)
      $('explain').textContent += ' Small files to listen and rehearse. Use WAV or FLAC to mix.';
    const plan = exportPlan(project, options);
    $('destination').hidden = !usb;
    const drive = currentDrive() ?? { name: 'No USB drive', free: 0, status: 'Disconnected' };
    $('destination').textContent = drive.name + ' /' + folder + '  ›';
    if (usb) Object.assign(options, { drive: drive.id, folder });
    const warning =
      usb &&
      plan &&
      usbError(
        drive,
        state.live
          ? [
              {
                size:
                  !plan.codec && (plan.media ?? 'WavPack') === 'WavPack'
                    ? project.maxFile / 1e9
                    : (plan.size * (project.channels.some((c) => c.partner !== null) ? 2 : 1)) /
                      project.channels.length,
              },
            ]
          : usbFiles(project, plan),
      );
    const free = usb ? drive.free : state.storage.disk;
    const fits = plan && plan.size <= free;
    $('capacity').textContent =
      sizeLabel(free) + ' free · ' + (plan ? '≈ ' + sizeLabel(plan.size) + ' required' : 'No marked takes');
    $('estimate').textContent = fits
      ? time(plan.duration) + ' · ' + format + (plan.midi?.length ? ' + ' + plan.midi.length + ' MIDI' : '')
      : plan
        ? 'Not enough space'
        : 'Select RAW Export to include the full session.';
    if (warning) $('estimate').textContent = warning;
    $('sendJob').disabled = !!warning || !fits || state.job?.status === 'Running';
    $('sendJob').onclick = () => {
      rpc('export.start', options);
      $('panel').close();
      $('projectsView').scrollTop = 0;
    };
  }
  for (const b of $('formatsOut').children)
    b.onclick = () => {
      format = b.value;
      preview();
    };
  $('exportForm').onchange = preview;
  $('destination').onclick = browse;
  preview();
}
let lastMonitor = 'projects';
function selectView(view) {
  if (!state || !connected()) return;
  for (const button of document.querySelectorAll('nav button'))
    button.setAttribute('aria-pressed', button.value === view);
  document.body.classList.toggle('editing', view === 'audio' && editing());
  $('layouts').hidden = view !== 'audio' || !state.templates;
  for (const id of ['audioTitle', 'device', 'prev', 'bank', 'next', 'strips'])
    $(id).hidden = view !== 'audio';
  for (const id of ['midiTitle', 'midiSetup', 'midiMonitor']) $(id).hidden = view !== 'midi';
  for (const id of ['settingsTitle', 'settingsView', 'saveSettings']) $(id).hidden = view !== 'settings';
  for (const id of ['projectsTitle', 'usb', 'deviceFilter', 'projectsView', 'backList'])
    $(id).hidden = view !== 'projects';
  if (view === 'projects') {
    lastMonitor = view;
    drawProjects();
    return;
  }
  if (view === 'settings') {
    if (state.live) rpc('devices.list');
    if (!$('recording')) recordingSettings();
    else drawClock();
    return;
  }
  lastMonitor = view;
  if (view === 'audio') {
    layout();
    render();
  }
}
for (const button of document.querySelectorAll('nav button')) button.onclick = () => selectView(button.value);
$('midiSetup').onclick = () => {
  selectView('settings');
  $('settingsView').scrollTop = $('midiSettings').offsetTop - $('audioSettings').offsetTop;
};
// Simulate channel activity for the demo.
setInterval(() => {
  if (state?.live || $('midiMonitor').hidden || !connected()) return;
  for (const channels of document.querySelectorAll('.channels:not([hidden])')) {
    for (const cell of channels.children) cell.classList.remove('active');
    if (Math.random() < 0.8)
      channels.children[Math.random() < 0.6 ? 0 : Math.floor(Math.random() * 16)].classList.add('active');
  }
}, 450);
function localClock(ms) {
  const values = new Intl.DateTimeFormat('en-GB', {
    timeZone: state.clock.zone,
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    second: '2-digit',
    hourCycle: 'h23',
  }).formatToParts(ms);
  const parts = Object.fromEntries(values.map((p) => [p.type, p.value]));
  return `${parts.year.padStart(4, '0')}-${parts.month}-${parts.day} ${parts.hour}:${parts.minute}:${parts.second}`;
}
function recorderTime() {
  return localClock(state.clock.now + performance.now() - received);
}
function drawClock() {
  if (!state.clock || !$('clockReadout') || $('settingsView').hidden) return;
  $('clockReadout').textContent = recorderTime();
  $('clockStatus').textContent =
    state.clock.zone +
    ' · ' +
    (state.clock.ntp == null ? 'NTP status unknown' : state.clock.ntp ? 'NTP on' : 'NTP off');
}
function editClock() {
  show(
    'Recorder date and time',
    `
    <form id="clockForm">
      <strong id="zone"></strong>
      <label>Date <input id="systemDate" type="date" required></label>
      <label>Time <input id="systemTime" type="time" step="1" required></label>
      <button type="button" id="browserTime">Use this device’s time</button>
      <p>${state.live ? 'This changes the recorder clock.' : 'Demo only.'} New projects use this time. A running recording goes on and only corrects its start time.${state.clock.ntp ? ' Once it is online, network time corrects the clock again.' : ''}</p>
      <button id="setTime">Set date and time</button>
    </form>`,
  );
  $('zone').textContent = state.clock.zone;
  function fill(local) {
    const [date, time] = local.split(' ');
    $('systemDate').value = date;
    $('systemTime').value = time;
  }
  fill(recorderTime());
  let useDevice = false;
  $('browserTime').onclick = () => {
    useDevice = true;
    fill(localClock(Date.now()));
  };
  $('clockForm').oninput = () => (useDevice = false);
  $('clockForm').onsubmit = (e) => {
    e.preventDefault();
    if (!connected()) return;
    if (useDevice) fill(localClock(Date.now()));
    const time = $('systemTime').value;
    rpc('clock.set', { local: $('systemDate').value + 'T' + time + (time.length === 5 ? ':00' : '') });
    $('panel').close();
  };
}
// Drawn apart from the other settings, which may have changes that are not applied yet.
let shownBluetooth;
function drawBluetooth() {
  const box = $('bluetooth');
  const key = JSON.stringify(state.bluetooth ?? null);
  // Nobody takes the field away while somebody types.
  if (!box || key === shownBluetooth || box.querySelector('form')) return;
  shownBluetooth = key;
  box.hidden = !state.bluetooth;
  if (box.hidden) return;
  const { busy, devices, phones, error } = state.bluetooth;
  box.innerHTML = `<strong>Bluetooth MIDI</strong><div></div>
    <button id="searchBluetooth">${busy === 'search' ? 'Searching…' : 'Search'}</button>
    <p role="status"></p>
    ${
      phones
        ? `<strong>Music from a phone</strong><div id="phones"></div>
    <button id="addPhone">${busy === 'phone' ? 'Stop waiting' : 'Connect a phone'}</button><p></p>`
        : ''
    }`;
  const renameButton = (row, id, name) => {
    const button = document.createElement('button');
    button.textContent = 'Rename';
    button.setAttribute('aria-label', 'Rename ' + name);
    button.disabled = !!busy;
    button.onclick = () => {
      const form = document.createElement('form');
      form.innerHTML = `<input maxlength="40" aria-label="Name" placeholder="Its own name">
        <button>Save</button><button type="button">Cancel</button>`;
      const field = form.querySelector('input');
      field.value = name;
      const close = () => {
        form.remove();
        shownBluetooth = null;
        drawBluetooth();
      };
      form.onsubmit = (e) => {
        e.preventDefault();
        rpc('bluetooth.rename', { id, name: field.value });
        close();
      };
      form.lastElementChild.onclick = close;
      field.onkeydown = (e) => {
        if (e.key !== 'Escape') return;
        e.preventDefault();
        e.stopPropagation();
        close();
      };
      row.replaceChildren(form);
      field.select();
    };
    row.querySelector('span').after(button);
  };
  for (const { id, name, connected: here } of phones ?? []) {
    const row = document.createElement('div');
    row.innerHTML = `<span>${escapeText(name)}<small>${here ? 'Connected' : 'Not connected'}</small></span>
      <button>${busy === id ? 'Forgetting…' : 'Hold to forget'}</button>`;
    const button = row.querySelector('button');
    button.setAttribute('aria-label', button.textContent + ' ' + name);
    button.disabled = !!busy;
    bindHold(
      button,
      () => id,
      (id) => rpc('bluetooth.forget', { id }),
    );
    renameButton(row, id, name);
    $('phones').append(row);
  }
  if (phones) {
    $('addPhone').disabled = busy && busy !== 'phone';
    $('addPhone').onclick = () => rpc('bluetooth.phone', { on: busy !== 'phone' });
    box.querySelector('p:last-child').textContent =
      busy === 'phone'
        ? 'Choose the recorder in the Bluetooth settings of the phone. It can be seen for two minutes.'
        : phones.length
          ? 'A connected phone is an audio input. Make a route to hear it.'
          : 'The phone plays to the recorder like to a Bluetooth speaker.';
  }
  for (const { id, name, known } of devices) {
    const row = document.createElement('div');
    const button = document.createElement('button');
    row.innerHTML = `<span>${escapeText(name)}</span>`;
    button.textContent = busy === id ? (known ? 'Forgetting…' : 'Connecting…') : known ? 'Hold to forget' : 'Connect';
    button.setAttribute('aria-label', button.textContent + ' ' + name);
    button.disabled = !!busy;
    if (known)
      bindHold(
        button,
        () => id,
        (id) => rpc('bluetooth.forget', { id }),
      );
    else button.onclick = () => rpc('bluetooth.connect', { id });
    row.append(button);
    if (known) renameButton(row, id, name);
    box.querySelector('div').append(row);
  }
  $('searchBluetooth').disabled = !!busy;
  $('searchBluetooth').onclick = () => rpc('bluetooth.search');
  box.querySelector('p').textContent =
    error ||
    (devices.some((d) => d.known)
      ? 'A connected device is one of the MIDI input ports above.'
      : 'Switch the device on, hold it near the recorder and press Search.');
}
// Works at once and does not wait for Apply.
let shownRoutes;
const portKey = (port) => port.key ?? port.id;
const portLabel = (port) => port.label ?? port.name;
// The stereo pairs of a device, and the channel that is left over.
const audioEnds = (devices) =>
  devices.flatMap(({ key, label, count }) =>
    Array.from({ length: Math.ceil(count / 2) }, (_, i) => {
      const channel = i * 2 + 1;
      const pair = channel < count;
      return { name: channelsLabel(label, channel, pair), value: JSON.stringify([key, channel, pair]) };
    }),
  );
const channelsLabel = (name, channel, pair) => `${name} · ${channel}${pair ? '–' + (channel + 1) : ''}`;
/** The place of the mark on the sliders. The panel of the recorder has the same curves. */
const MARK = 0.75;
const volumes = {
  level: {
    limits: [-60, 0, 20],
    text: (v) => (v > 0 ? '+' : '') + v + ' dB',
    value: (p) => (p < MARK ? -60 * ((MARK - p) / MARK) ** 1.5 : (20 * (p - MARK)) / (1 - MARK)),
    place: (v) => (v < 0 ? MARK * (1 - (v / -60) ** (1 / 1.5)) : MARK + ((1 - MARK) * v) / 20),
  },
  velocity: {
    limits: [1, 127, 255],
    text: String,
    value: (p) => (p < MARK ? 127 * (p / MARK) ** 1.5 : 127 + (128 * (p - MARK)) / (1 - MARK)),
    place: (v) => (v < 127 ? MARK * (v / 127) ** (1 / 1.5) : MARK + ((1 - MARK) * (v - 127)) / 128),
  },
};
/** The volume of a route. It follows the slider while it moves, but not with every pixel.
 * At the mark the sound stays as it is, and after it the sound gets louder. */
function volumeSlider(id, name, kind, level, change) {
  const { limits, text, value, place } = volumes[kind];
  const [min, zero, max] = limits;
  const label = document.createElement('label');
  label.innerHTML = `Volume <span class="volume"><input type="range" id="${id}" min="0" max="1"
    step="any"></span><output></output>`;
  label.querySelector('span').style.setProperty('--mark', MARK);
  const slider = label.querySelector('input');
  slider.setAttribute('aria-label', 'Volume of ' + name);
  const write = (next) => {
    level = next;
    slider.setAttribute('aria-valuetext', text(level));
    label.querySelector('output').value = text(level);
    label.classList.toggle('boost', level > zero);
  };
  let pending, settled, moving = false;
  const send = () => {
    clearTimeout(pending);
    pending = null;
    change(level);
  };
  const move = (next) => {
    clearTimeout(settled);
    moving = true;
    write(Math.min(max, Math.max(min, Math.round(next))));
    pending ??= setTimeout(send, 100);
  };
  const stop = () => {
    send();
    // The answers to the last steps are still on their way.
    settled = setTimeout(() => (moving = false), 500);
  };
  slider.oninput = () => {
    // The finger finds the mark.
    if (Math.abs(slider.value - MARK) < 0.02) slider.value = MARK;
    move(value(+slider.value));
  };
  slider.onchange = stop;
  slider.onkeydown = (e) => {
    const steps = { ArrowUp: 1, ArrowRight: 1, ArrowDown: -1, ArrowLeft: -1, PageUp: 10, PageDown: -10 };
    if (!steps[e.key]) return;
    e.preventDefault();
    move(level + steps[e.key]);
    slider.value = place(level);
    stop();
  };
  // Somebody else can move a volume too. The one under the finger stays.
  slider.show = (next) => {
    if (moving) return;
    write(next);
    slider.value = place(next);
  };
  slider.show(level);
  return label;
}
function drawRoutes() {
  const box = $('routes');
  const { routes = [], midiOutputs = [], midiPorts: inputs = [], audioInputs, audioOutputs = [] } = state;
  const { audioRoutes = [], sound } = state;
  const phones = state.bluetooth?.phones ?? [];
  const fixed = [...routes, ...audioRoutes].map((r) => ({ ...r, level: 0, velocity: 0 }));
  const key = JSON.stringify([midiOutputs, inputs, fixed, audioInputs, audioOutputs, sound, phones]);
  if (!box) return;
  if (key === shownRoutes) {
    for (const { id, level } of audioRoutes) $('routeLevel-' + id).show(level);
    for (const [i, { velocity = 127 }] of routes.entries()) $('routeVelocity-' + i).show(velocity);
    return;
  }
  const fields = ['routeType', 'routeFrom', 'routeFromChannel', 'routeTo', 'routeChannel'];
  const chosen = fields.map((id) => $(id)?.value);
  shownRoutes = key;
  box.innerHTML = `<strong>Routes</strong><div></div>
    <form><label ${audioInputs ? '' : 'hidden'}>Type <select id="routeType">
      <option value="midi">MIDI</option><option value="audio">Audio</option></select></label>
    <label>From <select id="routeFrom"></select></label>
    <label>Channel <select id="routeFromChannel" aria-label="From channel"></select></label>
    <label>To <select id="routeTo"></select></label>
    <label>Channel <select id="routeChannel" aria-label="To channel"></select></label>
    <button>Add route</button></form><p></p>`;
  const channels = (select, value, any = 'As played') => {
    select.add(new Option(any, ''));
    for (let n = 1; n <= 16; n++) select.add(new Option(n, n));
    select.value = value ?? '';
  };
  const number = (select) => (select.value ? +select.value : null);
  const addRow = (name, now, id, remove) => {
    const row = document.createElement('div');
    const notes = {
      Offline: 'Not connected',
      Silent: 'Waiting for music',
      Loop: 'Stopped: the notes came back in a loop',
    };
    const note = notes[now] ?? '';
    row.innerHTML = `<span>${escapeText(name)}<small>${note}</small></span><button>Hold to remove</button>`;
    const button = row.querySelector('button');
    button.setAttribute('aria-label', 'Hold to remove ' + name);
    bindHold(button, () => id, remove);
    box.querySelector('div').append(row);
    return button;
  };
  for (const [i, saved] of routes.entries()) {
    const { from, to, fromChannel = null, channel, velocity = 127, fromName, toName, state: now } = saved;
    const name = fromName + (fromChannel ? ' · channel ' + fromChannel : '') + ' → ' + toName;
    const route = { from, to, fromChannel };
    const button = addRow(name, now, JSON.stringify(route), () => rpc('route.delete', { ...route, channel }));
    const select = document.createElement('select');
    button.before(select);
    channels(select, channel);
    select.setAttribute('aria-label', 'Channel of ' + name);
    select.onchange = () => rpc('route.set', { ...route, channel: number(select) });
    const change = (velocity) => rpc('route.set', { ...route, channel: number(select), velocity });
    button.after(volumeSlider('routeVelocity-' + i, name, 'velocity', velocity, change));
  }
  for (const { id, from, to, fromChannel, toChannel, pair, level, fromName, toName, state: now } of audioRoutes) {
    const name = channelsLabel(fromName, fromChannel, pair) + ' → ' + channelsLabel(toName, toChannel, pair);
    // The sound of a phone is there only while it plays.
    const phone = phones.find((p) => from.endsWith('.' + p.id.replace('bluetooth:', '').replaceAll(':', '_')));
    const waits = now === 'Offline' && phone?.connected && audioOutputs.some((d) => d.key === to);
    const button = addRow(name, waits ? 'Silent' : now, id, () => rpc('audio.route.delete', { id }));
    const change = (level) => rpc('audio.route.set', { id, level });
    button.after(volumeSlider('routeLevel-' + id, name, 'level', level, change));
  }
  channels($('routeFromChannel'), null, 'All');
  channels($('routeChannel'));
  const choose = (i) => {
    const select = $(fields[i]);
    if ([...select.options].some((o) => o.value === chosen[i])) select.value = chosen[i];
  };
  const form = box.querySelector('form');
  const ends = () => ['routeFrom', 'routeTo'].map((id) => JSON.parse($(id).value));
  function check() {
    // The same route twice would only be louder.
    const known =
      $('routeType').value === 'audio' &&
      $('routeTo').value &&
      $('routeFrom').value &&
      audioRoutes.some((r) => {
        const [[from, fromChannel], [to, toChannel]] = ends();
        return r.from === from && r.fromChannel === fromChannel && r.to === to && r.toChannel === toChannel;
      });
    const button = form.querySelector('button');
    button.disabled = !$('routeFrom').value || !$('routeTo').value || known;
    button.textContent = known ? 'This route exists' : 'Add route';
  }
  function fill() {
    const audio = $('routeType').value === 'audio';
    const midi = (port) => ({ name: portLabel(port), value: portKey(port) });
    const lists = audio
      ? [audioEnds(audioInputs), audioEnds(audioOutputs)]
      : [inputs.map(midi), midiOutputs.map(midi)];
    ['routeFrom', 'routeTo'].forEach((id, i) =>
      $(id).replaceChildren(...lists[i].map(({ name, value }) => new Option(name, value))),
    );
    // Sound that goes back where it came from is rarely wanted.
    if (audio && lists.every((list) => list.length)) {
      const other = lists[1].find(({ value }) => JSON.parse(value)[0] !== ends()[0][0]);
      if (other) $('routeTo').value = other.value;
    }
    for (const id of ['routeFromChannel', 'routeChannel']) $(id).parentElement.hidden = audio;
    const ready = lists.every((list) => list.length);
    form.hidden = !ready && !audioInputs;
    box.querySelector('p').textContent = ready
      ? audio
        ? 'You hear the inputs on the outputs, also without a recording. Routes work at once.'
        : 'What you play on one device sounds on the other, also without a recording. Routes work at once.'
      : audio
        ? sound && sound.system !== 'pipewire'
          ? 'Audio routes need PipeWire.'
          : 'Connect an audio input and an audio output to hear one on the other.'
        : 'Connect a MIDI input and a MIDI output to play one from the other.';
    check();
  }
  choose(0);
  fill();
  for (const i of [1, 2, 3, 4]) choose(i);
  check();
  $('routeType').onchange = fill;
  $('routeFrom').onchange = $('routeTo').onchange = check;
  form.onsubmit = (e) => {
    e.preventDefault();
    if ($('routeType').value === 'audio') {
      const [[from, fromChannel, wide], [to, toChannel, both]] = ends();
      rpc('audio.route.set', { from, to, fromChannel, toChannel, pair: wide && both });
    } else
      rpc('route.set', {
        from: $('routeFrom').value,
        to: $('routeTo').value,
        fromChannel: number($('routeFromChannel')),
        channel: number($('routeChannel')),
      });
  };
}
function recordingSettings() {
  const { inputs, clock, bits, midi } = state.recording;
  const sourcesList = state.live ? state.devices : devices;
  $('settingsView').innerHTML = `
    <div id="recording">
      <div id="audioSettings">
      <strong>Audio interfaces</strong>
      ${
        state.sound?.fallback
          ? '<p id="soundHint" role="status">PipeWire is not running. LiveRex uses ALSA and has the interfaces for itself. Start PipeWire, then restart LiveRex. To stay with ALSA, start LiveRex with <code>--backend=alsa</code>.</p>'
          : ''
      }
      <div class="options" id="sources">${sourcesList
        .map(
          (d) => `
        <button aria-pressed="${inputs.includes(d.name)}">${escapeText(d.name)}<span>${d.count} input${d.count === 1 ? '' : 's'}${d.phone ? ' · Phone' : d.rate ? ' · ' + d.rate / 1000 + ' kHz' : ''}</span></button>`,
        )
        .join('')}
      </div>
      <label for="clock">Clock Source <select id="clock"></select></label>
      ${state.live ? '<p id="inputHint"></p></div><div id="formatSettings">' : ''}
      <strong>Sample format</strong>
      <div class="options" id="formats">
        <button value="32">32-bit float</button><button value="24">24-bit PCM</button>
      </div>
      <label for="depth">Quantization <output id="precision"></output></label>
      <div id="steps">
        <button id="less" aria-label="Reduce precision">−</button>
        <input id="depth" type="range" min="16" max="24" value="${bits === 32 ? 24 : bits}">
        <button id="more" aria-label="Increase precision">+</button>
      </div>
      <div id="loss" role="status"></div>
      </div>
      ${
        state.live
          ? '<div id="midiSettings"><strong>MIDI input ports</strong><div id="ports"></div></div>'
          : `<div id="midiSettings">
        <strong>MIDI input ports</strong>
        <div id="ports">${(state.midiPorts ?? midiPorts)
          .map(
            (port) => `
          <button value="${port.id}" aria-pressed="${midi.includes(port.id)}">${port.name}<span>${state.offline.includes(port.id) ? 'Offline' : port.type}</span></button>`,
          )
          .join('')}
        </div>
        <p>Each port has 16 independent channels. Select any number of ports, or leave all ports off.</p>
      </div>
      <details><summary>Demo connection · 48 kHz</summary>
      <p>Simulated inputs. No audio is recorded. WebSocket · JSON-RPC 2.0 · 26 bytes per frame · 30 Hz · −100 to 0 dBFS.</p></details>`
      }
    </div>`;
  if (state.live) {
    for (const port of state.midiPorts ?? []) {
      const button = document.createElement('button');
      button.value = port.id;
      button.textContent = port.name;
      button.setAttribute('aria-pressed', midi.includes(port.id));
      $('ports').append(button);
    }
    if (!$('ports').children.length) $('ports').textContent = 'No MIDI inputs available';
    $('inputHint').textContent = state.projectId
      ? 'Change inputs and precision during capture. The clock source stays active. A precision change starts new files.'
      : 'Select inputs and a clock source. Its clock sets the recording rate. Resume uses the saved project settings.';
    $('saveSettings').disabled = !sourcesList.length;
  }
  $('midiSettings').insertAdjacentHTML(
    'beforeend',
    `        <div id="bluetooth"></div>
        <div id="routes"></div>
        <div id="systemClock">
          <strong>Date and time</strong>
          <div id="clockReadout"></div>
          <div id="clockStatus"></div>
          <button id="editClock">Set manually</button>
        </div>
`,
  );
  $('editClock').onclick = editClock;
  shownBluetooth = shownRoutes = undefined;
  drawBluetooth();
  drawRoutes();
  drawClock();
  const ports = [...$('ports').children];
  for (const b of ports)
    b.onclick = () => b.setAttribute('aria-pressed', b.getAttribute('aria-pressed') !== 'true');
  const sources = [...$('sources').children];
  for (const [i, b] of sources.entries()) b.value = sourcesList[i].name;
  const selected = (buttons = sources) =>
    buttons.filter((b) => b.getAttribute('aria-pressed') === 'true').map((b) => b.value);
  function updateClock(preferred) {
    // The music of a phone ends, and the recording must not.
    const names = selected().filter((name) => !sourcesList.find((d) => d.name === name)?.phone);
    $('clock').replaceChildren(...names.map((name) => new Option(name, name)));
    if (names.includes(preferred)) $('clock').value = preferred;
    const fixed = state.live && state.projectId;
    $('clock').disabled = !!fixed || names.length === 1;
    for (const b of sources)
      b.disabled = fixed ? b.value === clock : names.length === 1 && names.includes(b.value);
  }
  for (const b of sources)
    b.onclick = () => {
      b.setAttribute('aria-pressed', !selected().includes(b.value));
      updateClock($('clock').value);
    };
  updateClock(clock);
  const depth = $('depth');
  let floating = bits === 32;
  function preview() {
    const n = +depth.value;
    for (const b of $('formats').children) b.setAttribute('aria-pressed', (b.value === '32') === floating);
    depth.disabled = floating;
    $('less').disabled = floating || n === 16;
    $('more').disabled = floating || n === 24;
    $('precision').value = floating ? 'No PCM rounding' : n === 24 ? 'Full 24 bits' : n + ' effective bits';
    $('loss').innerHTML = floating
      ? '<b>No fixed PCM step</b>The step gets smaller for quieter samples. Float cannot restore audio lost at the input.'
      : '<b>' +
        zeroLevel(n) +
        ' dBFS</b>Individual samples below this level round to zero without dither.' +
        (state.live ? '' : ' Input Gate can remove louder signals.');
  }
  for (const b of $('formats').children)
    b.onclick = () => {
      floating = b.value === '32';
      preview();
    };
  depth.oninput = preview;
  $('less').onclick = () => {
    depth.stepDown();
    preview();
  };
  $('more').onclick = () => {
    depth.stepUp();
    preview();
  };
  preview();
  $('saveSettings').onclick = () => {
    if (state.live) {
      rpc('recording.set', {
        projectId: state.projectId,
        midi: selected(ports),
        device: sourcesList.find((d) => d.name === $('clock').value).id,
        secondary: sourcesList
          .filter((d) => d.name !== $('clock').value && selected().includes(d.name))
          .map((d) => d.id),
        bits: floating ? 32 : +depth.value,
      });
      selectView(state.projectId ? 'audio' : 'projects');
      return;
    }
    rpc('recording.set', {
      inputs: selected(),
      midi: selected(ports),
      clock: $('clock').value,
      bits: floating ? 32 : +depth.value,
    });
    selectView(lastMonitor);
  };
}
$('expand').onclick = () =>
  show(
    'Session log',
    '<h3>Takes</h3>' +
      (state.takes
        .map(
          (t, i) =>
            `<div class="row">Take ${pad(i + 1)}<time>${time(t.start)} – ${t.end === null ? 'Active' : time(t.end)}</time></div>`,
        )
        .join('') || '<p>No takes yet</p>') +
      '<h3>Markers</h3>' +
      rows(),
  );
$('prev').onclick = () => {
  page--;
  layout();
  render();
};
$('next').onclick = () => {
  page++;
  layout();
  render();
};
$('device').onchange = () => {
  page = 0;
  layout();
  render();
};
window.onresize = () => {
  if (state) {
    layout(strips.find((s) => s.tracks.length === 2)?.index ?? strips[0]?.index);
    render();
  }
};
$('rec').onclick = () => rpc('take.start');
bindHold(
  $('stop'),
  () => state.takes.length,
  () => rpc('take.stop'),
);
bindHold(
  $('lock'),
  () => state.stopLocked,
  (locked) => rpc('stop.lock', { locked: !locked }),
);
$('mark').onclick = () => rpc('marker.add');
function options(values, selected) {
  return values.map((v) => `<option ${v === selected ? 'selected' : ''}>${v}</option>`).join('');
}
function slider(id, label, min, max, value, unit) {
  return `<label class="tune">${label}<output id="${id}Value">${value} ${unit}</output>
    <input type="range" id="${id}" min="${min}" max="${max}" value="${value}" data-unit="${unit}"></label>`;
}
function sliders() {
  for (const input of document.querySelectorAll('#content [data-unit]'))
    input.oninput = () => ($(input.id + 'Value').value = input.value + ' ' + input.dataset.unit);
}
let moveHead;
function drawClickPreview() {
  const canvas = $('clickPreview');
  if (!$('panel').open || !$('metroForm')) return;
  const scale = window.devicePixelRatio || 1;
  const steps = +$('division').value;
  const beats = [...$('accents').children];
  const count = steps * beats.length;
  const signature = $('signature').value;
  canvas.style.minWidth = Math.ceil(72 + (count * 4) / scale) + 'px';
  const width = (canvas.width = Math.round(canvas.clientWidth * scale));
  const height = (canvas.height = Math.round(canvas.clientHeight * scale));
  canvas.setAttribute('aria-label', `Two bars of ${signature}, ${steps} steps per beat`);
  const ctx = canvas.getContext('2d');
  const space = width / 2 - 36 * scale;
  const bar = Math.max(1, Math.floor(Math.min(14 * scale, (space / count) * 0.65)));
  const slot = (space - bar / 2) / count;
  const center = (measure, step) =>
    (measure * width) / 2 + (measure ? 30 : 6) * scale + bar / 2 + step * slot;
  const head = $('clickHead');
  head.hidden = !state.click;
  moveHead = (position) => {
    head.hidden = !state.click;
    if (head.hidden) return;
    const phase = Math.max(0, position) % (2 * beats.length);
    const x = center(Number(phase >= beats.length), (phase % beats.length) * steps) / scale;
    head.style.transform = 'translateX(' + x + 'px)';
    const view = canvas.parentElement;
    if (x < view.scrollLeft || x >= view.scrollLeft + view.clientWidth)
      view.scrollLeft = Math.max(0, x - 6);
  };
  const levels = ['accentLevel', 'beatLevel', 'subLevel'].map((id) => {
    const db = +$('clickLevel').value + +$(id).value;
    return {
      color: getComputedStyle($(id)).accentColor,
      height: Math.max(1, (height - 10 * scale) * (1 - parseFloat(position(-db)) / 100)),
    };
  });
  ctx.fillStyle = '#505865';
  ctx.fillRect(Math.floor(width / 2), 4 * scale, scale, height - 8 * scale);
  ctx.fillStyle = '#1b1e24';
  ctx.fillRect(width / 2 - 26 * scale, height / 2 - 11 * scale, 52 * scale, 22 * scale);
  ctx.fillStyle = '#e2e8f0';
  ctx.font = `600 ${14 * scale}px system-ui`;
  ctx.textAlign = 'center';
  ctx.textBaseline = 'middle';
  ctx.fillText(signature, width / 2, height / 2);
  for (let measure = 0; measure < 2; measure++) {
    for (let i = 0; i < count; i++) {
      const beat = beats[Math.floor(i / steps)];
      const level = levels[i % steps ? 2 : beat.getAttribute('aria-pressed') === 'true' ? 0 : 1];
      const x = center(measure, i);
      ctx.fillStyle = level.color;
      ctx.fillRect(Math.round(x - bar / 2), height - 5 * scale - level.height, bar, level.height);
    }
  }
}
new ResizeObserver(drawClickPreview).observe($('clickPreview'));
$('meterConfig').onclick = () => {
  const m = state.metro;
  const available = state.outputs ?? outputs;
  const [numerator, denominator] = m.signature.split('/').map(Number);
  const initialBpm = state.bpm;
  const draftTaps = [];
  show(
    'Metronome settings',
    `
  <div id="metroForm">
   <div class="controls">
    <strong>Rhythm</strong>
    <label>Tempo (BPM)<input id="editBpm" type="number" inputmode="numeric" min="40" max="240" required value="${initialBpm}"></label>
    <button id="tapDraft">Tap tempo</button>
    <div class="accentBar">Time signature<output id="signature" for="beatCount beatUnit"></output></div>
    <div class="meterSliders">
      <label>Beats per bar<input id="beatCount" type="range" min="1" max="${maxBeats}" value="${numerator}"></label>
      <label>Beat unit<input id="beatUnit" type="range" min="0" max="${beatUnits.length - 1}" value="${beatUnits.indexOf(denominator)}"></label>
    </div>
    <div class="accentBar">Accented beats<button id="noAccents">None</button></div>
    <div id="accents"></div>
    <label>Steps per beat<select id="division">${options([1, 2, 3, 4], m.division)}</select></label>
    <small>One step turns subdivisions off.</small>
   </div>
   <div class="controls">
    <strong>Click</strong>
    ${clickControls.map(([key, label, min, max, , unit]) => slider(key === 'level' ? 'clickLevel' : key, label, min, max, m[key], unit)).join('')}
    <small>Each click uses a separate sample. Levels are relative to the master level.</small>
    <label>USB interface<select id="output"></select></label>
    <div id="outputMode" role="group" aria-label="USB output mode">
      <button id="monoOut">Mono</button><button id="stereoOut">Stereo</button>
    </div>
    <label>USB output<select id="outPair"></select></label>
   </div>
  </div>
  <div class="projectActions"><button id="cancelMetro">Cancel</button><button class="primary" id="applyMetro">Apply</button></div>`,
  );
  sliders();
  $('output').replaceChildren(
    ...Object.keys(available).map((key) => new Option(key, key, false, key === m.output)),
  );
  const bpm = $('editBpm');
  bpm.oninput = () => {
    draftTaps.length = 0;
    $('tapDraft').textContent = 'Tap tempo';
  };
  $('tapDraft').onclick = (e) => {
    const value = tapTempo(draftTaps, e.timeStamp);
    if (value) {
      bpm.value = Math.max(40, Math.min(240, value));
      preview();
    }
    $('tapDraft').textContent = value ? 'Tap tempo · ' + bpm.value + ' BPM' : 'Tap again';
  };
  $('cancelMetro').onclick = () => $('panel').close();
  const accented = new Set(m.accents);
  function syncLevels() {
    $('subLevel').disabled = $('division').value === '1';
    $('accentLevel').disabled = !$('accents').querySelector('[aria-pressed=true]');
    drawClickPreview();
  }
  $('metroForm').oninput = (e) => {
    if (e.target.dataset.unit === 'dB') drawClickPreview();
  };
  $('division').onchange = syncLevels;
  $('noAccents').onclick = () => {
    accented.clear();
    beats();
  };
  function beats() {
    const count = +$('beatCount').value;
    const unit = beatUnits[+$('beatUnit').value];
    $('beatUnit').setAttribute('aria-valuetext', '1/' + unit);
    $('signature').value = count + '/' + unit;
    $('accents').innerHTML = Array.from(
      { length: count },
      (_, i) => `<button aria-pressed="${accented.has(i)}">${i + 1}</button>`,
    ).join('');
    for (const [i, b] of [...$('accents').children].entries())
      b.onclick = () => {
        if (accented.has(i)) accented.delete(i);
        else accented.add(i);
        b.setAttribute('aria-pressed', accented.has(i));
        syncLevels();
      };
    syncLevels();
  }
  let pair = m.pair;
  const channels = { [m.output]: m.first };
  const output = $('outPair');
  function drawOutputs(stereo) {
    const device = $('output').value;
    $('stereoOut').disabled = available[device] < 2;
    pair = stereo && !$('stereoOut').disabled;
    $('monoOut').setAttribute('aria-pressed', !pair);
    $('stereoOut').setAttribute('aria-pressed', pair);
    const channel = channels[device] ?? (available[device] === 18 ? 17 : 1);
    const first = pair && channel % 2 === 0 ? channel - 1 : channel;
    output.replaceChildren();
    for (let i = 1; i + Number(pair) <= available[device]; i += pair ? 2 : 1) {
      output.add(new Option(pair ? i + '–' + (i + 1) : String(i), i, false, i === first));
    }
  }
  $('monoOut').onclick = () => drawOutputs(false);
  $('stereoOut').onclick = () => drawOutputs(true);
  output.onchange = () => (channels[$('output').value] = +output.value);
  $('beatCount').oninput = $('beatUnit').oninput = beats;
  $('output').onchange = () => drawOutputs(pair);
  beats();
  drawOutputs(pair);
  function settings() {
    return {
      bpm: +bpm.value,
      signature: $('signature').value,
      accents: [...$('accents').children].flatMap((b, i) =>
        b.getAttribute('aria-pressed') === 'true' ? [i] : [],
      ),
      ...Object.fromEntries(
        clickControls.map(([key]) => [key, +$(key === 'level' ? 'clickLevel' : key).value]),
      ),
      division: +$('division').value,
      output: $('output').value,
      first: +output.value,
      pair,
    };
  }
  let pending, audition = false;
  function preview() {
    if (!state.click || pending) return;
    pending = setTimeout(() => {
      pending = null;
      if (!$('panel').open || !$('metroForm') || !state.click || !bpm.checkValidity()) return;
      audition = true;
      rpc('metro.preview', settings());
    }, 75);
  }
  $('metroForm').addEventListener('input', preview);
  $('metroForm').onclick = (e) => {
    if (e.target.closest('button:not(#tapDraft)')) preview();
  };
  $('panel').addEventListener('close', () => {
    clearTimeout(pending);
    moveHead = null;
    $('clickHead').hidden = true;
    if (audition) rpc('metro.cancel');
  }, { once: true });
  $('applyMetro').onclick = () => {
    if (!bpm.reportValidity()) return;
    if (+bpm.value !== initialBpm) taps.length = 0;
    rpc('metro.set', settings());
    audition = false;
    $('panel').close();
  };
};
function showBeat(now) {
  const { click, beatOrigin } = state;
  const { metro: m, bpm } = state.preview ?? state;
  const count = parseInt(m.signature);
  const beatMs = (60000 / bpm) * (4 / Number(m.signature.split('/')[1]));
  const position = (now - beatOrigin) / beatMs;
  moveHead?.(position);
  const beat = Math.floor(position);
  $('meterValue').textContent = m.signature;
  const step = position * m.division;
  const stepMs = beatMs / m.division;
  const sub = Math.floor(step) % m.division !== 0;
  const trim = sub ? m.subLevel : m.accents.includes(beat % count) ? m.accentLevel : m.beatLevel;
  const brightness = 0.4 + 0.6 * 10 ** ((m.level + trim) / 40);
  const elapsedMs = (step % 1) * stepMs;
  for (const [i, bar] of [...$('beats').children].entries()) {
    bar.classList.toggle('on', click && beat % count === i);
    bar.style.opacity =
      click && beat % count === i ? brightness * (0.55 + 0.45 * Math.exp(-elapsedMs / 75)) : 1;
  }
}
$('play').onclick = () => rpc('tempo.set', { click: !state.click });
const tempo = (bpm) => rpc('tempo.set', { bpm: Math.max(40, Math.min(240, bpm)) });
$('minus').onclick = () => {
  taps.length = 0;
  tempo(state.bpm - 1);
};
$('plus').onclick = () => {
  taps.length = 0;
  tempo(state.bpm + 1);
};
setInterval(() => {
  if (connected() && state) drawClock();
  if (connected() && state?.projectId) drawStorage(state.ms + performance.now() - received);
}, 1000);
const taps = [];
$('tap').onclick = (event) => {
  const bpm = tapTempo(taps, event.timeStamp);
  if (bpm && bpm !== state.bpm) tempo(bpm);
};
setInterval(() => {
  if (!state || !connected()) return;
  const ms = state.projectId ? state.ms + performance.now() - received : 0;
  if (!state.live && state.job?.status === 'Running') {
    const elapsed = state.serverTime + performance.now() - received - state.job.start;
    const remaining = Math.max(0, state.job.length - elapsed);
    drawProgress({ progress: Math.min(99, (100 * elapsed) / state.job.length), eta: Math.ceil(remaining / 1000) });
  }
  $('timer').textContent = time(ms);
  if (state.metro) showBeat((state.live && state.projectId ? state.ms : state.serverTime) + performance.now() - received);
}, 40);
connect();
// The date only when it is another day.
function eventTime(at, near) {
  const date = new Date(at);
  return date.toDateString() === new Date(near).toDateString() ? date.toLocaleTimeString() : date.toLocaleString();
}
function eventRow(e) {
  const at = eventTime(e.at, Date.now());
  const when =
    e.until === undefined
      ? at
      : e.until === null
        ? 'since ' + at
        : at + ' – ' + (e.until ? eventTime(e.until, e.at) : 'restart');
  const project = e.project && !e.message.includes(e.project) ? 'Project ' + projectLabel(e.project) : '';
  return `<div class="row ${e.level}"><div>${escapeText(e.message)}
    ${[e.reason, project]
      .filter(Boolean)
      .map((line) => `<small>${escapeText(line)}</small>`)
      .join('')}</div><time>${when}</time></div>`;
}
// The last event that was looked at. A reload does not make it new again.
let seenEvent;
function seeEvent(id) {
  const key = 'liverex.event';
  try {
    if (id === undefined) return +localStorage.getItem(key);
    localStorage.setItem(key, id);
  } catch {
    // Without storage it is remembered until the page is closed.
  }
  return id ?? 0;
}
function drawEvents() {
  const { journal, problems } = state;
  const button = $('events');
  button.hidden = !problems;
  if (!problems) return;
  const list = $('panel').open && $('eventList');
  const newest = journal[0]?.id ?? 0;
  seenEvent ??= seeEvent();
  if (list && seenEvent !== newest) seenEvent = seeEvent(newest);
  // The recorder may have begun to count anew.
  const fresh = journal.filter((e) => e.level !== 'notice' && e.id > (seenEvent > newest ? 0 : seenEvent));
  button.classList.toggle('new', fresh.length > 0);
  button.classList.toggle('warn', problems.length > 0 || fresh.length > 0);
  button.classList.toggle(
    'error',
    [...problems, ...fresh].some((e) => e.level === 'error'),
  );
  if (!list) return;
  const html = `<h3>Now</h3>${problems.map(eventRow).join('') || '<p>Nothing is wrong</p>'}
    <h3>Earlier</h3>${journal
      .filter((e) => e.until !== null || e.level === 'notice')
      .map(eventRow)
      .join('')}`;
  if (list.shown !== html) list.innerHTML = list.shown = html;
}
$('events').onclick = () => {
  if (!connected() || !state) return;
  show('Events', '<div id="eventList"></div>');
  drawEvents();
  // A MIDI device may be back under another number.
  if (state.live && state.problems.length) rpc('devices.list');
};
$('status').onclick = () => {
  if (!connected() || !state) return;
  show('System status', '<div id="health" class="controls"></div>');
  health();
};
function health() {
  const { recording, offline, overruns, projectId, storage } = state;
  if (state.live) {
    const panel = $('health');
    panel.textContent = [
      state.fault || (projectId ? 'Continuous capture' : 'Idle'),
      recording.clock,
      sizeLabel(storage.disk) + ' free',
    ]
      .filter(Boolean)
      .join(' · ');
    for (const name of [...recording.inputs, ...recording.midi]) {
      const row = document.createElement('div');
      row.textContent =
        (state.midiPorts.find((p) => p.id === name)?.name ?? name) +
        ' · ' +
        (offline.includes(name)
          ? 'Offline'
          : !projectId
            ? 'Selected'
            : name === recording.clock
              ? 'Clock source'
              : 'Active');
      panel.append(row);
    }
    if (projectId && state.dropouts) {
      const row = document.createElement('div');
      row.textContent = `Dropouts · ${state.dropouts}`;
      panel.append(row);
    }
    return;
  }
  const ports = [
    ...devices.map((d) => [
      d.name,
      d.name,
      recording.inputs.includes(d.name)
        ? d.name === recording.clock
          ? 'Clock source'
          : 'Sync · +12 ppm'
        : 'Inactive',
    ]),
    ...(state.midiPorts ?? midiPorts).map((m) => [m.id, m.name, recording.midi.includes(m.id) ? m.type : 'Inactive']),
  ];
  $('health').innerHTML = `
 <strong>${state.fault || (projectId ? 'Capture active' : 'Idle')} · Demo</strong>
 <span>Disk · ${sizeLabel(storage.disk)} free · Buffer · ${projectId ? '12 s' : 'Idle'}</span>
 <span>${overruns} overruns · ${overruns * 256} frames lost</span>
 <h3>Simulate device changes</h3>
 ${ports.map(([name, label, status]) => `<label>${label} · ${offline.includes(name) ? 'Offline' : status}<button data-port="${name}">${offline.includes(name) ? 'Connect' : 'Disconnect'}</button></label>`).join('')}
 <small>Loss of the clock source or a disk error stops capture, even when STOP is locked.</small>
 ${projectId ? '<button id="overrun">Simulate overrun</button><button id="diskError">Simulate disk error</button>' : ''}
 ${state.drives.map((d) => `<label>${d.name} · USB<button data-drive="${d.id}">${d.status === 'Disconnected' ? 'Connect' : 'Disconnect'}</button></label>`).join('')}
 <h3>Event log</h3><div class="events">${state.events.map((e) => `<p>${e}</p>`).join('') || 'No events'}</div>`;
  for (const button of $('health').querySelectorAll('[data-drive]')) {
    const drive = button.dataset.drive;
    const removed = state.drives.find((d) => d.id === drive).status === 'Disconnected';
    button.onclick = () => rpc(removed ? 'demo.insert' : 'demo.remove', { drive });
  }
  for (const button of $('health').querySelectorAll('[data-port]')) {
    const name = button.dataset.port;
    button.onclick = () => rpc('demo.port', { name, online: offline.includes(name) });
  }
  if (projectId) {
    $('overrun').onclick = () => rpc('demo.overrun');
    $('diskError').onclick = () => rpc('demo.disk');
  }
}
let driveId,
  folder = '',
  draftDrive,
  draftFolder,
  listed = [];
const currentDrive = (id = driveId) => state.drives.find((d) => d.id === id) ?? state.drives[0];
$('usb').onclick = browse;
$('refreshDrives').onclick = () => {
  if (state.live) rpc('usb.list', { drive: draftDrive, folder: draftFolder });
  else rpc('state.get');
};
$('cancelDir').onclick = () => $('usbPicker').close();
$('selectDir').onclick = () => {
  driveId = draftDrive;
  folder = draftFolder;
  $('usbPicker').close();
  if ($('panel').open && $('exportForm')) $('exportForm').onchange();
};
function browse() {
  draftDrive = currentDrive()?.id;
  openFolder(draftDrive === driveId ? folder : '');
  $('usbPicker').showModal();
}
function openFolder(path) {
  draftFolder = path;
  listed = [];
  if (state.live) rpc('usb.list', { drive: draftDrive, folder: path });
  $('newFolder').value = '';
  $('entries').scrollTop = 0;
  refreshDrive();
}
function refreshDrive() {
  const drive = currentDrive(draftDrive);
  if (!drive) {
    draftDrive = undefined;
    draftFolder = '';
    $('drives').textContent = 'No USB drives';
    $('entries').textContent = '';
    $('usbPath').textContent = 'Connect a drive and tap Refresh.';
    $('mount').hidden = true;
    for (const id of ['selectDir', 'createDir', 'newFolder', 'upDir']) $(id).disabled = true;
    return;
  }
  if (draftDrive && draftDrive !== drive.id) {
    draftDrive = drive.id;
    return openFolder('');
  }
  draftDrive = drive.id;
  const mounted = drive.status === 'Mounted';
  $('drives').replaceChildren();
  for (const d of state.drives) {
    const button = document.createElement('button');
    button.setAttribute('aria-pressed', d === drive);
    const detail = document.createElement('small');
    detail.textContent =
      d.status === 'Mounted' ? d.fs + '\n' + sizeLabel(d.free).replace(' ', '\u00a0') + ' free' : d.status;
    button.append(d.name, detail);
    button.onclick = () => {
      draftDrive = d.id;
      openFolder('');
    };
    $('drives').append(button);
  }
  $('mount').hidden = drive.status === 'Disconnected';
  $('mount').disabled = state.job?.status === 'Running' && state.job.drive === drive.id;
  $('mount').textContent = mounted ? 'Eject' : 'Mount';
  $('mount').onclick = () => rpc(mounted ? 'usb.eject' : 'usb.mount', { drive: drive.id });
  $('selectDir').disabled = $('createDir').disabled = $('newFolder').disabled = !mounted;
  $('upDir').disabled = !mounted || !draftFolder;
  $('upDir').onclick = () => openFolder(draftFolder.split('/').slice(0, -1).join('/'));
  $('usbPath').textContent = mounted ? '/' + draftFolder : drive.status;
  $('usbPath').scrollTop = $('usbPath').scrollHeight;
  $('entries').replaceChildren();
  if (!mounted) {
    listed = [];
    return;
  }
  const prefix = draftFolder ? draftFolder + '/' : '';
  // Another client may look into another folder; then the entries are of that one.
  if (!state.live || drive.folder === draftFolder) listed = drive.entries;
  for (const entry of listed) {
    const name = entry.path.slice(prefix.length);
    if (entry.size !== undefined || !entry.path.startsWith(prefix) || name.includes('/')) continue;
    const row = document.createElement('button');
    row.textContent = name;
    row.onclick = () => openFolder(entry.path);
    $('entries').append(row);
  }
  if (!$('entries').childElementCount) $('entries').textContent = 'No subfolders';
  $('createDir').onclick = () => {
    const name = $('newFolder').value.trim();
    if (!name) return $('newFolder').focus();
    rpc('usb.mkdir', { drive: drive.id, folder: draftFolder, name });
    $('newFolder').value = '';
  };
}
