"""Build release and maintenance archives from an already compiled release. Requires Python 3.9+."""
import argparse
from hashlib import sha256
import io
import json
import stat
import tarfile
import time
from pathlib import Path
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]


def verify_binary(platform: str, binary: bytes, parser: argparse.ArgumentParser) -> None:
    if platform.startswith('windows'):
        pos = int.from_bytes(binary[60:64], 'little')
        if not binary.startswith(b'MZ') or binary[pos:pos + 6] != b'PE\0\0\x64\x86':
            parser.error('Expected Windows x86_64 PE')
    elif platform == 'macos-arm64':
        if not binary.startswith(bytes.fromhex('cffaedfe0c000001')):
            parser.error('Expected macOS arm64 Mach-O')
    elif platform.startswith('linux-'):
        if not binary.startswith(b'\x7fELF') or len(binary) < 20 or binary[4] != 2:
            parser.error('Expected 64-bit Linux ELF binary')
        machine = int.from_bytes(binary[18:20], 'little')
        expected_machine = 0x3E if platform == 'linux-x86_64' else 0xB7
        if machine != expected_machine:
            parser.error(f'Unexpected ELF machine 0x{machine:x} for {platform}')


def write_zip_archive(target: Path, stem: str, files: set[str], exe: str, stamp: tuple) -> None:
    temp = target.with_suffix('.zip.tmp')
    with ZipFile(temp, 'w', compression=ZIP_DEFLATED, compresslevel=9) as z:
        sums = []
        for name in sorted(files):
            data = read_checked_file(name)
            info = ZipInfo(stem + '/' + name, stamp)
            info.create_system = 3
            mode = 0o755 if name == exe or name.endswith('.sh') else 0o644
            info.external_attr = (stat.S_IFREG | mode) << 16
            z.writestr(info, data, compress_type=ZIP_DEFLATED, compresslevel=9)
            sums.append(sha256(data).hexdigest() + '  ' + name)
        info = ZipInfo(stem + '/SHA256SUMS.txt', stamp)
        info.create_system = 3
        info.external_attr = (stat.S_IFREG | 0o644) << 16
        z.writestr(info, '\n'.join(sums) + '\n', compress_type=ZIP_DEFLATED)
    with ZipFile(temp) as check:
        if check.testzip() is not None:
            raise RuntimeError('Archive verification failed')
    temp.replace(target)


def write_tar_gz_archive(target: Path, stem: str, files: set[str], exe: str, mtime: int) -> None:
    temp = target.with_suffix('.tar.gz.tmp')
    with tarfile.open(temp, 'w:gz', compresslevel=9) as tar:
        sums = []
        for name in sorted(files):
            data = read_checked_file(name)
            if name.endswith('.sh') and b'\r\n' in data:
                raise ValueError('CRLF line endings detected in ' + name)
            info = tarfile.TarInfo(stem + '/' + name)
            info.size = len(data)
            info.mtime = mtime
            info.mode = 0o755 if name == exe or name.endswith('.sh') else 0o644
            tar.addfile(info, io.BytesIO(data))
            sums.append(sha256(data).hexdigest() + '  ' + name)
        sums_bytes = ('\n'.join(sums) + '\n').encode('utf-8')
        info = tarfile.TarInfo(stem + '/SHA256SUMS.txt')
        info.size = len(sums_bytes)
        info.mtime = mtime
        info.mode = 0o644
        tar.addfile(info, io.BytesIO(sums_bytes))
    with tarfile.open(temp, 'r:gz') as check:
        members = {m.name: m for m in check.getmembers()}
        for req_exec in (stem + '/' + exe, stem + '/start.sh'):
            if req_exec in members and not (members[req_exec].mode & 0o111):
                raise RuntimeError('Executable permission missing for ' + req_exec)
    temp.replace(target)


def read_checked_file(name: str) -> bytes:
    src = ROOT / name
    if src.is_symlink() or ROOT not in src.resolve().parents:
        raise ValueError('Unexpected symlink in ' + name)
    data = src.read_bytes()
    if not data or (len(str(Path.home())) > 5 and str(Path.home()).encode() in data):
        raise ValueError('Empty file or local build path in ' + name)
    return data


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('platform', choices=['macos-arm64', 'windows-x86_64', 'linux-x86_64', 'linux-arm64'])
    parser.add_argument('--output', type=Path, default=ROOT / 'dist')
    args = parser.parse_args()
    version = json.loads((ROOT / 'web/package.json').read_text(encoding='utf-8'))['version']
    windows = args.platform.startswith('windows')
    linux = args.platform.startswith('linux-')
    exe = 'bin/baton.exe' if windows else 'bin/baton'
    files = {exe, 'bin/typescript.cjs', 'bin/TypeScript-LICENSE.txt', 'bin/TypeScript-NOTICES.txt',
             'README.md', 'README_EN.md', 'CONTRIBUTING.md', 'CHANGELOG.md', 'THIRD_PARTY_RUST.txt',
             'web/THIRD_PARTY_NOTICES.txt', 'qa/README.md', 'qa/smoke.py'}
    files.update(['start.bat', 'start.ps1'] if windows else ['start.sh'])
    files.update(['LICENSE', 'NOTICE.txt'])
    files.update('examples/worktree-review/' + name for name in (
        'README.md', 'README_EN.md', 'setup.py', 'worktree-review.baton.json',
        'fixture/shipping.py', 'fixture/test_shipping.py', 'fixture/apply_fixture_patch.py',
    ))
    binary = (ROOT / exe).read_bytes()
    verify_binary(args.platform, binary, parser)
    assets = [p for p in (ROOT / 'web/dist').rglob('*') if p.is_file() and p.name != '.DS_Store']
    if not (ROOT / 'web/dist/index.html').is_file() or any(p.read_bytes() not in binary for p in assets):
        parser.error('Build web/dist and recompile the matching binary first.')
    ts = ROOT / 'web/node_modules/typescript'
    for src, dest in [('lib/typescript.js', 'typescript.cjs'), ('LICENSE.txt', 'TypeScript-LICENSE.txt'),
                      ('ThirdPartyNoticeText.txt', 'TypeScript-NOTICES.txt')]:
        if (ts / src).read_bytes() != (ROOT / 'bin' / dest).read_bytes():
            parser.error('Refresh bin/' + dest + ' from the locked TypeScript package.')
    args.output.mkdir(parents=True, exist_ok=True)
    stamp = time.localtime()[:6]
    mtime = int(time.time())
    for variant in ['release', 'maintenance']:
        if variant == 'maintenance':
            files.update(['Cargo.toml', 'Cargo.lock', '.editorconfig', '.gitignore', '.gitattributes', '.dockerignore',
                          'Dockerfile', 'MAINTENANCE.md', 'web/package.json', 'web/package-lock.json', 'web/index.html',
                          'web/tsconfig.json', 'web/vite.config.ts', 'start.sh', 'start.bat', 'start.ps1',
                          '.github/workflows/ci-release.yml', 'qa/transport-test-only.diff',
                          'qa/run_checks.py', 'qa/rust_notices.py', 'scripts/package.py',
                          'scripts/build-windows.ps1', 'scripts/build-macos.sh', 'scripts/build-linux.sh'])
            for folder, suffixes in [('crates', {'.toml', '.rs', '.cjs'}), ('web/src', {'.tsx', '.ts', '.css', '.svg'}),
                                     ('web/scripts', {'.cjs'}), ('web/tests', {'.cjs'})]:
                files.update(p.relative_to(ROOT).as_posix() for p in (ROOT / folder).rglob('*')
                             if p.is_file() and p.suffix in suffixes)
        stem = f'baton-v{version}-{args.platform}-{variant}'
        if linux:
            target = args.output / (stem + '.tar.gz')
            write_tar_gz_archive(target, stem, files, exe, mtime)
        else:
            target = args.output / (stem + '.zip')
            write_zip_archive(target, stem, files, exe, stamp)
        print(sha256(target.read_bytes()).hexdigest(), target.name, len(files) + 1, 'files')


if __name__ == '__main__':
    main()
