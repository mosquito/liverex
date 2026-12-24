export const levelDb = (v) => (v ? ((v - 255) * 100) / 254 : -Infinity);

export class GateHistory {
  frames = [];

  add(bytes, now) {
    const frames = this.frames;
    if (now - frames.at(-1)?.time > 500) frames.length = 0;
    frames.push({ bytes, time: now });
    while (frames.length > 1800 || now - frames[0].time >= 60000) frames.shift();
  }

  measure(channels, index) {
    const gates = channels.map((ch) => ch.gate);
    const estimates = [];
    channels.forEach(({ partner }, i) => {
      if (index != null && i !== index) return;
      if (partner != null && partner < i) return;
      const result = estimate(this.frames, i, partner ?? i);
      estimates[i] = result;
      if (channels[i].dynamics?.enabled === false || result.confidence !== 'high') return;
      gates[i] = gates[partner ?? i] = result.db;
    });
    return { gates, estimates };
  }
}

function estimate(frames, left, right) {
  const windows = [];
  let floor = Infinity;
  for (let i = 0; i + 8 <= frames.length; i += 8) {
    const levels = [];
    for (let j = i; j < i + 8; j++) {
      const { bytes } = frames[j];
      levels.push(levelDb(Math.max(bytes[left], bytes[right])));
    }
    levels.sort((a, b) => a - b);
    const median = (levels[3] + levels[4]) / 2;
    const quiet = median <= -60 && levels[7] - levels[0] <= 4;
    const prev = windows.at(-1);
    if (quiet && prev?.quiet && Math.abs(prev.median - median) <= 3)
      floor = Math.min(floor, median, prev.median);
    windows.push({ levels, median, quiet });
  }
  if (!Number.isFinite(floor)) return { confidence: 'low' };

  // Count a new pause only after a louder interval.
  const noise = [];
  let run = 0,
    pauses = 0,
    separated = true;
  for (const [i, w] of windows.entries()) {
    if (!w.quiet || Math.abs(w.median - floor) > 3) {
      run = 0;
      if (w.median >= floor + 10) separated = true;
      continue;
    }
    run++;
    if (run === 2) {
      if (separated) pauses++;
      separated = false;
      noise.push(...windows[i - 1].levels);
    }
    if (run >= 2) noise.push(...w.levels);
  }
  noise.sort((a, b) => a - b);
  const p95 = noise[Math.ceil(noise.length * 0.95) - 1];
  return { confidence: pauses >= 2 ? 'high' : 'medium', db: Math.round(p95 + 2) };
}
