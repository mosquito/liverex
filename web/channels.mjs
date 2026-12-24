import { presets, suffixes, color } from './palette.mjs';
import { gateControls } from './recording.mjs';

export function defaults(count) {
  return Array.from({ length: count }, () => ({
    label: { preset: 'Mic', suffix: '$NUM', custom: '', color: color('Mic') },
    arm: true,
    partner: null,
    gate: -54,
    dynamics: { enabled: false, ...Object.fromEntries(gateControls.map(([key, , , , v]) => [key, v])) },
  }));
}

export function updateChannels(channels, method, p, sameDevice = () => true) {
  const invalid = { code: -32602, message: 'Invalid parameters' };
  switch (method) {
    case 'channel.label': {
      const { index, preset, suffix, custom, partner } = p;
      const ch = channels[index];
      if (
        !Number.isInteger(index) ||
        !ch ||
        partner !== ch.partner ||
        (partner !== null && partner < index) ||
        !presets.includes(preset) ||
        !suffixes.includes(suffix) ||
        typeof custom !== 'string' ||
        custom.length > 40 ||
        /[\x00-\x1f]/.test(custom)
      )
        throw invalid;
      const label = { preset, suffix, custom: custom.trim() };
      if (partner === null) ch.label = label;
      else ch.pairLabel = label;
      break;
    }
    case 'gates.set': {
      const { gates } = p;
      if (
        !Array.isArray(gates) ||
        gates.length !== channels.length ||
        gates.some(
          (db, i) => !Number.isInteger(db) || db < -100 || db > 0 || db !== gates[channels[i].partner ?? i],
        )
      )
        throw invalid;
      channels.forEach((ch, i) => (ch.gate = gates[i]));
      break;
    }
    case 'channel.set': {
      const ch = channels[p.index];
      if (!Number.isInteger(p.index) || !ch) throw invalid;
      const other = channels[ch.partner] ?? ch;
      if (typeof p.arm === 'boolean') ch.arm = other.arm = p.arm;
      else if (Number.isInteger(p.gate) && p.gate >= -100 && p.gate <= 0) ch.gate = other.gate = p.gate;
      else if (p.dynamics) {
        const { enabled } = p.dynamics;
        if (
          typeof enabled !== 'boolean' ||
          !gateControls.every(
            ([key, , min, max]) =>
              Number.isInteger(p.dynamics[key]) && p.dynamics[key] >= min && p.dynamics[key] <= max,
          )
        )
          throw invalid;
        ch.dynamics = other.dynamics = {
          enabled,
          ...Object.fromEntries(gateControls.map(([key]) => [key, p.dynamics[key]])),
        };
      } else if (p.partner === null) {
        ch.partner = other.partner = null;
        delete ch.pairLabel;
        delete other.pairLabel;
      } else if (
        Number.isInteger(p.partner) &&
        Math.abs(p.partner - p.index) === 1 &&
        sameDevice(p.index, p.partner) &&
        ch.partner === null &&
        channels[p.partner]?.partner === null
      ) {
        const partner = channels[p.partner];
        ch.partner = p.partner;
        partner.partner = p.index;
        const left = channels[Math.min(p.index, p.partner)];
        left.pairLabel = { preset: left.label.preset, suffix: '$NUM', custom: '' };
        partner.arm = ch.arm;
        partner.gate = ch.gate;
        partner.dynamics = ch.dynamics;
      } else throw invalid;
      break;
    }
    default:
      throw invalid;
  }
}
