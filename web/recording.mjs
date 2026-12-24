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
