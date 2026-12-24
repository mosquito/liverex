export const categories = {
  Band: [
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
export const number = (index) => (index < 18 ? index + 1 : index - 17);
export function title(label, index, partner) {
  const num = partner == null ? number(index) : number(index) + '–' + number(partner);
  return label.custom || label.preset + ' ' + (label.suffix === '$NUM' ? num : label.suffix);
}
