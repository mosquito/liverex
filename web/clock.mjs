import { execFile } from 'node:child_process';
import { promisify } from 'node:util';

const execute = promisify(execFile);
const ps = ['powershell.exe', '-NoProfile', '-NonInteractive', '-Command'];
async function run([cmd, ...args]) {
  return (await execute(cmd, args, { timeout: 5000 })).stdout.trim();
}

export async function networkTime(platform = process.platform, invoke = run) {
  try {
    let value;
    if (platform === 'linux') value = await invoke(['timedatectl', 'show', '-p', 'NTP', '--value']);
    else if (platform === 'darwin')
      value = (await invoke(['/usr/sbin/systemsetup', '-getusingnetworktime'])).split(': ').at(-1);
    else if (platform === 'win32')
      value = await invoke([...ps, '(Get-Service W32Time -ErrorAction Stop).Status.ToString()']);
    if (/^(yes|on|running)$/i.test(value)) return true;
    if (/^(no|off|stopped)$/i.test(value)) return false;
  } catch {
    /* The service may have no access to the clock. */
  }
  return null;
}

export async function setClock(local, platform = process.platform, invoke = run) {
  const fail = (message) => {
    throw { code: -32003, message };
  };
  const parts = typeof local === 'string' && /^(20\d\d)-(\d\d)-(\d\d)T(\d\d):(\d\d):(\d\d)$/.exec(local);
  if (!parts) fail('Invalid date or time');
  const d = new Date(local);
  if (
    ![d.getFullYear(), d.getMonth() + 1, d.getDate(), d.getHours(), d.getMinutes(), d.getSeconds()].every(
      (n, i) => n === Number(parts[i + 1]),
    )
  )
    fail('Invalid date or time');
  if ((await networkTime(platform, invoke)) !== false) fail('Check that network time is off');
  const [, y, m, day, h, min, sec] = parts;
  const command =
    platform === 'linux'
      ? ['timedatectl', '--no-ask-password', 'set-time', local.replace('T', ' ')]
      : platform === 'darwin'
        ? ['/bin/date', m + day + h + min + y + '.' + sec]
        : [
            ...ps,
            "$ErrorActionPreference='Stop'; Set-Date -Date ([DateTime]::ParseExact('" +
              local +
              "','yyyy-MM-ddTHH:mm:ss',[cultureinfo]::InvariantCulture))",
          ];
  try {
    await invoke(command);
  } catch {
    fail('Cannot set the recorder time. Check permissions.');
  }
}
