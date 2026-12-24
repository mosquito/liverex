import { promisify } from 'node:util';
import { execFile, execFileSync } from 'node:child_process';
import { join } from 'node:path';
import { statSync, lstatSync, mkdirSync, statfsSync, readdirSync } from 'node:fs';

const execute = promisify(execFile);
const run = async (bin, ...args) => (await execute(bin, args, { encoding: 'utf8', timeout: 12000 })).stdout;
async function mac(...args) {
  const { stdout: input } = await execute('diskutil', args, { encoding: 'buffer', timeout: 12000 });
  return JSON.parse(execFileSync('plutil', ['-convert', 'json', '-o', '-', '--', '-'], { input }));
}
const powershell = (script) =>
  run(
    'powershell.exe',
    '-NoProfile',
    '-NonInteractive',
    '-Command',
    "$ErrorActionPreference='Stop'; " + script,
  );

async function volumes() {
  if (process.platform === 'darwin') {
    const disks = await mac('list', '-plist', 'external', 'physical');
    const found = [];
    for (const d of disks.AllDisksAndPartitions) {
      for (const p of d.Partitions?.length ? d.Partitions : [d]) {
        if (p.Content === 'EFI') continue;
        const info = await mac('info', '-plist', p.DeviceIdentifier);
        if (info.Internal || info.BusProtocol !== 'USB') continue;
        found.push({
          id: p.DeviceIdentifier,
          name: info.VolumeName,
          path: info.MountPoint,
          fs: info.FilesystemName,
          device: d.DeviceIdentifier,
        });
      }
    }
    return found;
  }
  if (process.platform === 'linux') {
    const { blockdevices } = JSON.parse(
      await run('lsblk', '-J', '--tree', '-o', 'PATH,TYPE,TRAN,FSTYPE,LABEL,MOUNTPOINT'),
    );
    return blockdevices
      .filter((d) => d.tran === 'usb')
      .flatMap((d) =>
        (d.children ?? [d])
          .filter((p) => p.fstype && !['/', '/home', '/boot'].includes(p.mountpoint))
          .map((p) => ({
            id: p.path,
            name: p.label,
            path: p.mountpoint,
            fs: p.fstype,
            device: d.path,
          })),
      );
  }
  if (process.platform === 'win32') {
    return JSON.parse(
      await powershell(`$v=@(Get-Disk | Where-Object { $_.BusType -eq 'USB' -and !$_.IsSystem -and !$_.IsBoot } | Get-Partition | ForEach-Object {
      $p=$_; $vol=$p | Get-Volume; if($vol.FileSystem){[pscustomobject]@{id="$($p.DiskNumber)-$($p.PartitionNumber)";name=$vol.FileSystemLabel;path=if($vol.DriveLetter){"$($vol.DriveLetter):\\"};fs=$vol.FileSystem;device=$p.DiskNumber}}
    }); ConvertTo-Json -Compress -InputObject $v`),
    );
  }
  return [];
}

export async function drives() {
  return (await volumes()).map((d) => {
    let free = 0;
    if (d.path) {
      const stat = statfsSync(d.path);
      free = (stat.bavail * stat.bsize) / 1e9;
    }
    return {
      ...d,
      name: d.name || d.id,
      free,
      status: d.path ? 'Mounted' : 'Unmounted',
      entries: [],
      fs: /^(vfat|fat32|ms-dos)/i.test(d.fs) ? 'FAT32' : d.fs,
    };
  });
}
function component(name) {
  if (
    typeof name !== 'string' ||
    !name.trim() ||
    name.length > 255 ||
    /[\\/:\x00-\x1f]/.test(name) ||
    /[. ]$/.test(name)
  )
    throw new Error('Invalid folder name');
  return name;
}
export function directory(d, path = '') {
  if (!d?.path || typeof path !== 'string') throw new Error('Select a mounted drive');
  let result = d.path;
  for (const name of path ? path.split('/') : []) {
    result = join(result, component(name));
    if (!lstatSync(result).isDirectory()) throw new Error('Select a directory on the drive');
  }
  return result;
}

export function browse(d, path, name) {
  const folder = directory(d, path);
  if (name !== undefined) mkdirSync(join(folder, component(name)));
  return readdirSync(folder, { withFileTypes: true })
    .filter((e) => e.isDirectory() && !e.name.startsWith('.'))
    .map((e) => ({ path: path ? path + '/' + e.name : e.name }));
}
export function inUse(d, volumes, paths) {
  const devices = paths.map((path) => statSync(path, { bigint: true }).dev);
  return volumes.some(
    (v) => v.device === d.device && v.path && devices.includes(statSync(v.path, { bigint: true }).dev),
  );
}
export async function mount(d, eject) {
  if (!d || !!d.path !== eject) throw new Error('Drive state changed');
  if (process.platform === 'darwin')
    await run('diskutil', eject ? 'eject' : 'mount', eject ? d.device : d.id);
  if (process.platform === 'linux')
    await run(
      'udisksctl',
      eject ? 'unmount' : 'mount',
      '--no-user-interaction',
      '-b',
      d.id,
      ...(eject ? [] : ['--options', 'noexec,nosymfollow']),
    );
  if (process.platform === 'win32') {
    const [disk, part] = d.id.split('-').map(Number);
    if (eject) {
      if (!/^[A-Z]:\\$/i.test(d.path)) throw new Error('Invalid drive letter');
      await powershell(
        `(New-Object -ComObject Shell.Application).Namespace(17).ParseName('${d.path.slice(0, 2)}').InvokeVerb('Eject')`,
      );
    } else
      await powershell(
        `Add-PartitionAccessPath -DiskNumber ${disk} -PartitionNumber ${part} -AssignDriveLetter`,
      );
  }
}
