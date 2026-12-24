import { devices } from './recording.mjs';

export const channelCount = (inputs) =>
  devices.reduce((sum, d) => sum + (inputs.includes(d.name) ? d.count : 0), 0);

// Estimate storage for the demo. The recorder must use the actual write rate.
export const gigabytesPerHour = ({ inputs, bits }) =>
  ((channelCount(inputs) * 48000 * 3600 * bits) / 8 / 1e9) * 0.55;

export function exportPlan(project, options) {
  const { format, raw, codec, target } = options;
  if (!project || !['disk', 'usb'].includes(target)) return null;
  if (format === 'Copy' || format === 'RPP') {
    if ((format === 'Copy' && target !== 'usb') || raw !== undefined || codec !== undefined) return null;
    return { duration: project.duration, size: project.size, format, target };
  }
  if (format !== 'STEMS' || typeof raw !== 'boolean' || !['WAV', 'FLAC'].includes(codec)) return null;
  const duration = raw ? project.duration : project.takes.reduce((ms, t) => ms + t.end - t.start, 0);
  const bytes = project.bits === 32 ? 4 : 3;
  if (!duration || (bytes === 4 && codec === 'FLAC')) return null;
  const size = ((channelCount(project.inputs) * duration * 48 * bytes) / 1e9) * (codec === 'FLAC' ? 0.65 : 1);
  return { format, target, raw, codec, duration, size };
}
