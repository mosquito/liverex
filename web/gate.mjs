export const levelDb = (v) => (v ? ((v - 255) * 100) / 254 : -Infinity);

export function autoGate(channels, banks, index) {
  const inputs = [];
  for (const { offset, count } of banks) {
    for (let i = offset; i < offset + count; i++) {
      const right = channels[i].partner ?? i;
      if (right < i || (index != null && index !== i && index !== right)) continue;
      inputs.push({ left: i, right, sum: 0, samples: 0 });
    }
  }
  const gates = channels.map((ch) => ch.gate);
  return {
    gates,
    inputs,
    add(bytes) {
      for (const input of inputs) {
        const { left, right } = input;
        const peak = Math.max(bytes[left], bytes[right]);
        if (!peak) continue;
        input.sum += levelDb(peak);
        const mean = input.sum / ++input.samples;
        gates[left] = gates[right] = Math.round(mean < -40 ? mean + 3 : mean - 40);
      }
    },
  };
}
