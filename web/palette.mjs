import { icons } from './instruments.mjs';
export const categories = {
  Band: [
    'Audio',
    'Vocal',
    'Guitar',
    'Bass',
    'Keys',
    'Drums',
    'Backing',
    'Acoustic',
    'Synth',
    'Kick',
    'Snare',
    'Hi-hat',
    'Toms',
    'Rhythm',
    'Perc',
    'Pads',
    'Sampler',
  ],
  Mics: ['Mic', 'Lead', 'Choir', 'OH', 'Room', 'Hall', 'Talkback', 'Boom'],
  Classic: ['Piano', 'Strings', 'Violin', 'Cello', 'Brass', 'Sax', 'Flute', 'Clarinet'],
  Live: ['Aux', 'Playback', 'Click', 'DI', 'Monitor', 'Phone', 'DJ', 'FX'],
};
export const suffixes = ['$NUM', 'L', 'R', 'M', 'S'];
export const presets = Object.values(categories).flat();
export const number = (index, live = false) => (live || index < 18 ? index + 1 : index - 17);
export function title(label, index, partner, live = false) {
  const num = partner == null ? number(index, live) : number(index, live) + '–' + number(partner, live);
  return label.custom || label.preset + ' ' + (label.suffix === '$NUM' ? num : label.suffix);
}

export function color(preset) {
  return icons[preset]?.[1] ?? '#74c1ff';
}
