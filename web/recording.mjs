export const devices = [
  { name: 'XR18', offset: 0, count: 18 },
  { name: 'Zoom R16', offset: 18, count: 8 },
];

// With nearest rounding, half a step is 2 to the power of minus bits.
export const zeroLevel = (bits) => (20 * Math.log10(2 ** -bits)).toFixed(1);

export const midiPorts = [
  { id: 'usb-keys', name: 'Keyboard', type: 'USB' },
  { id: 'usb-pads', name: 'Drum pads', type: 'USB' },
  { id: 'din-1', name: 'MIDI In 1', type: 'DIN' },
  { id: 'virtual-1', name: 'Virtual bus', type: 'Virtual' },
];

export const maxBeats = 32;
export const beatUnits = [1, 2, 4, 8, 16, 32];
export function validSignature(value) {
  if (typeof value !== 'string') return false;
  const [beats, unit] = value.split('/').map(Number);
  return (
    Number.isInteger(beats) &&
    beats >= 1 &&
    beats <= maxBeats &&
    beatUnits.includes(unit) &&
    value === beats + '/' + unit
  );
}
export const outputs = { XR18: 18, 'Zoom R16': 2 };
export const clickControls = [
  ['level', 'Master level', -60, 0, -18, 'dB'],
  ['accentLevel', 'Accent', -40, 0, 0, 'dB'],
  ['beatLevel', 'Beat', -40, 0, -6, 'dB'],
  ['subLevel', 'Subdivision', -40, 0, -12, 'dB'],
];
export const gateControls = [
  ['attack', 'Attack', 0, 50, 2],
  ['hold', 'Hold', 0, 1000, 120],
  ['release', 'Release', 0, 2000, 250],
  ['hysteresis', 'Hysteresis', 0, 24, 4],
  ['preRoll', 'Pre-roll', 0, 500, 40],
];

// Average intervals before converting to BPM. Ignore double taps.
export function tapTempo(taps, now) {
  const gap = now - taps.at(-1);
  if (gap < 200) return;
  if (gap > 1750) taps.length = 0;
  taps.push(now);
  if (taps.length > 9) taps.shift();
  if (taps.length < 2) return;
  return Math.round((60000 * (taps.length - 1)) / (now - taps[0]));
}

export function metroSettings(p, outputs) {
  const { signature, accents, division, countIn, output, first, pair } = p;
  if (
    !validSignature(signature) ||
    !Array.isArray(accents) ||
    !accents.every((i) => Number.isInteger(i) && i >= 0 && i < parseInt(signature)) ||
    ![1, 2, 3, 4].includes(division) ||
    ![0, 1, 2, 4].includes(countIn) ||
    !clickControls.every(([key, , min, max]) => Number.isInteger(p[key]) && p[key] >= min && p[key] <= max) ||
    !Object.hasOwn(outputs, output) ||
    typeof output !== 'string' ||
    !Number.isInteger(first) ||
    first < 1 ||
    typeof pair !== 'boolean' ||
    first > outputs[output] ||
    (pair && (first === outputs[output] || first % 2 !== 1))
  )
    throw { code: -32602, message: 'Invalid metronome settings' };

  return {
    signature,
    accents,
    division,
    countIn,
    output,
    first,
    pair,
    ...Object.fromEntries(clickControls.map(([key]) => [key, p[key]])),
  };
}
