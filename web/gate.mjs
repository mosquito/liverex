export const levelDb = (v) => (v ? ((v - 255) * 100) / 254 : -Infinity);

export function gateEstimate(meanPower) {
  const db = 10 * Math.log10(meanPower);
  return Math.max(-100, Math.round(db < -40 ? db + 6 : db - 40));
}

export function measureGates(channels, index) {
  const power = channels.map(() => 0);
  const gates = channels.map((ch) => ch.gate);
  let count = 0;
  return (bytes) => {
    count++;
    channels.forEach(({ partner }, i) => {
      if (index != null && i !== index) return;
      if (partner != null && partner < i) return;
      const peak = Math.max(bytes[i], bytes[partner ?? i]);
      power[i] += 10 ** (levelDb(peak) / 10);
      gates[i] = gateEstimate(power[i] / count);
      if (partner != null) gates[partner] = gates[i];
    });
    return gates;
  };
}
