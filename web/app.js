const $ = (id) => document.getElementById(id);
const paths = {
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
  drum: 'M2 9a10 3 0 1 0 20 0a10 3 0 1 0-20 0M2 9v8a10 3 0 0 0 20 0V9M5 2l6 7M19 1l-5 8M6 12v7m6-7v8m6-9v8',
  cymbal: 'M12 3v15M3 9Q12 2 21 9Q12 12 3 9M6 21l6-4 6 4M3 13h18',
  guitar: 'M12 9c-4-3-6 1-6 3-6 1-5 8 0 9 4 1 6-1 6-4 3 0 6-3 3-6L22 4l-2-2-8 7M9 14l2 2M5 16l2 2',
  keys: 'M2 5h20v14H2zM7 5v14m5-14v14m5-14v14M6 5v7h2V5m8 0v7h2V5',
  mic: 'M9 6a3 3 0 0 1 6 0v5a3 3 0 0 1-6 0zM5 10v1a7 7 0 0 0 14 0v-1M12 18v4m-4 0h8',
  kick: 'M3 12a9 9 0 1 0 18 0a9 9 0 1 0-18 0M6 12a6 6 0 1 0 12 0a6 6 0 1 0-12 0M6 19l-2 3m14-3 2 3',
  bass: 'M3 15v-6m4-4v14m5-17v20m5-17v14m4-10v6',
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
function connect() {
  socket = new WebSocket(location.origin.replace(/^http/, 'ws') + '/ws');
  socket.binaryType = 'arraybuffer';
  socket.onopen = () => rpc('state.get');
  socket.onclose = () => {
    cancelHold();
    $('status').textContent = 'Offline';
    document.body.classList.remove('online');
    setTimeout(connect, 1500);
  };
  socket.onmessage = ({ data }) => {
    if (typeof data !== 'string') return meters(new Uint8Array(data));
    const msg = JSON.parse(data);
    if (msg.error) return show('Command failed', msg.error.message);
    const next = msg.result ?? msg.params;
    if (!next?.channels) return;
    state = next;
    received = performance.now();
    document.body.classList.add('online');
    $('status').textContent = 'Connected';
    render();
  };
}
const width = () => (innerWidth < 600 ? 4 : innerWidth < 900 ? 6 : 8);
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
  // Keep the upper 48 dB on the original scale.
  return Math.min(100, depth <= 48 ? (depth / 60) * 100 : 80 + ((depth - 48) * 20) / 32) + '%';
}
function layout() {
  if (!state) return;
  const zoom = $('device').selectedIndex;
  const count = zoom ? 8 : 18;
  const size = width();
  page = Math.max(0, Math.min(page, Math.ceil(count / size) - 1));
  const first = page * size;
  const end = Math.min(count, first + size);
  $('bank').textContent = pad(first + 1) + '–' + pad(end) + ' / ' + count;
  $('prev').disabled = first === 0;
  $('next').disabled = end === count;
  $('strips').replaceChildren();
  $('strips').style.setProperty('--count', size);
  strips = [];
  for (let n = first; n < end; n++) {
    const index = zoom * 18 + n;
    const ch = state.channels[index];
    const glyph =
      ['kick', 'drum', 'cymbal', 'drum', 'bass', 'guitar', 'keys', 'mic', 'guitar'][index] || 'mic';
    const color = ['#69bbff', '#72bbff', '#74c1ff', '#74c1ff', '#ba98ff', '#ffad75', '#f4ce69', '#6ee3bb'][
      index % 8
    ];
    const el = document.createElement('article');
    el.style.setProperty('--accent', color);
    el.innerHTML = `<button class="channel"><small>${pad(n + 1)}</small>${icon(glyph)}<b></b></button>
      <div class="meter"><div class="track"><div></div><i></i></div>
      <i class="threshold"></i>
      <div class="scale">${[0, 6, 12, 24, 36, 48, 64, 80].map((v) => `<span style="top:${position(v)}">${v ? '−' + v : 0}</span>`).join('')}</div></div>
      <button class="gate">Input Gate<span></span></button><button class="arm">ARM</button>`;
    el.querySelector('b').textContent = ch.name;
    const arm = el.querySelector('.arm');
    arm.setAttribute('aria-label', 'Hold to toggle ARM for ' + ch.name);
    arm.title = 'Hold to change ARM';
    bindHold(
      arm,
      () => state.channels[index].arm,
      (armed) => rpc('channel.set', { index, arm: !armed }),
    );
    const gate = el.querySelector('.gate');
    gate.onclick = el.querySelector('.channel').onclick = () => settings(index);
    $('strips').append(el);
    strips.push({
      index,
      arm,
      gate,
      threshold: el.querySelector('.threshold'),
      track: el.querySelector('.track'),
      cover: el.querySelector('.track div'),
      peak: el.querySelector('.track i'),
      held: 80,
    });
  }
}
const levelDb = (v) => (v ? ((v - 255) * 96) / 254 : -Infinity);
const gatePosition = (db) => Math.max(0, 100 + db * 1.25) + '%';
function meters(bytes) {
  if (bytes.length !== state?.channels.length) return;
  const input = $('panel').open && $('inputMeter');
  if (input) {
    const db = levelDb(bytes[input.dataset.channel]);
    input.style.setProperty('--level', gatePosition(db));
  }
  for (const s of strips) {
    const db = levelDb(bytes[s.index]);
    const depth = Math.min(80, -db);
    s.cover.style.height = position(depth);
    s.held = Math.min(depth, s.held + 0.35);
    s.peak.style.top = position(s.held);
    const open =
      db >=
      (input && +input.dataset.channel === s.index ? +$('threshold').value : state.channels[s.index].gate);
    s.gate.classList.toggle('open', open);
    s.track.classList.toggle('closed', !open);
  }
}
function threshold(s, db) {
  s.threshold.style.top = position(-db);
  s.track.style.setProperty('--gate', position(-db));
  s.gate.querySelector('span').textContent = db + ' dBFS';
}
const rows = () =>
  state.markers
    .map((ms, i) => `<div class="row">${icon('flag')} Marker ${pad(i + 1)}<time>${time(ms)}</time></div>`)
    .reverse()
    .join('') || '<p>No markers yet</p>';
function render() {
  if (!strips.length) layout();
  for (const s of strips) {
    s.arm.setAttribute('aria-pressed', state.channels[s.index].arm);
    threshold(s, state.channels[s.index].gate);
  }
  const active = state.takes.at(-1)?.end === null;
  $('rec').disabled = active;
  $('stop').disabled = !active || state.stopLocked;
  $('lock').setAttribute('aria-pressed', state.stopLocked);
  $('lock').innerHTML = icon(state.stopLocked ? 'locked' : 'unlocked');
  $('lock').title = state.stopLocked ? 'Hold to unlock Stop' : 'Hold to lock Stop';
  $('take').textContent = active ? 'TAKE ' + pad(state.takes.length) : 'SESSION';
  $('take').classList.toggle('live', active);
  $('bpm').textContent = state.bpm;
  $('play').innerHTML = icon(state.click ? 'stop' : 'play') + (state.click ? 'Stop' : 'Start');
  $('total').textContent = state.markers.length;
  $('markers').innerHTML = rows();
}
function show(title, html) {
  $('title').textContent = title;
  $('content').innerHTML = html;
  $('panel').showModal();
}
function settings(index) {
  const ch = state.channels[index];
  show(
    ch.name + ' · Input Gate',
    `<label for="threshold">Threshold <output id="db">${ch.gate} dBFS</output></label>
    <div id="inputMeter" data-channel="${index}" style="--limit:${gatePosition(ch.gate)}"></div>
    <input id="threshold" type="range" min="-80" max="0" value="${ch.gate}">
    <p>Gray bars show levels below the threshold. When the gate closes, the recorder writes silence.</p>`,
  );
  $('threshold').oninput = (e) => {
    $('db').value = e.target.value + ' dBFS';
    $('inputMeter').style.setProperty('--limit', gatePosition(+e.target.value));
    const strip = strips.find((s) => s.index === index);
    if (strip) threshold(strip, +e.target.value);
  };
  $('threshold').onchange = (e) => rpc('channel.set', { index, gate: +e.target.value });
}
$('close').onclick = () => $('panel').close();
$('info').onclick = () =>
  show(
    'Demo connection',
    '<p>Simulated inputs · No audio is recorded.</p><p>XR18 · 18 inputs · Clock source<br>Zoom R16 · 8 inputs</p><p>WebSocket · JSON-RPC 2.0<br>26 bytes per frame · 30 Hz<br>Levels from −96 to 0 dBFS</p>',
  );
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
    layout();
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
$('play').onclick = () => rpc('tempo.set', { click: !state.click });
const tempo = (bpm) => rpc('tempo.set', { bpm: Math.max(40, Math.min(240, bpm)) });
$('minus').onclick = () => tempo(state.bpm - 1);
$('plus').onclick = () => tempo(state.bpm + 1);
let lastTap;
$('tap').onclick = () => {
  const now = performance.now();
  if (now - lastTap <= 1500) tempo(Math.round(60000 / (now - lastTap)));
  lastTap = now;
};
setInterval(() => {
  if (!state || !connected()) return;
  const ms = state.ms + performance.now() - received;
  $('timer').textContent = time(ms);
  [...$('beats').children].forEach((el, i) =>
    el.classList.toggle('on', state.click && Math.floor((ms * state.bpm) / 60000) % 4 === i),
  );
}, 60);
connect();
