"""Build both ZIP variants from an already compiled release. Requires Python 3.9+."""
import argparse
from hashlib import sha256
import json
import time
from pathlib import Path
import stat
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

ROOT = Path(__file__).resolve().parents[1]

def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('platform', choices=['macos-arm64', 'windows-x86_64'])
    parser.add_argument('--output', type=Path, default=ROOT/'dist')
    args = parser.parse_args()
    version = json.loads((ROOT/'web/package.json').read_text(encoding='utf-8'))['version']
    windows = args.platform.startswith('windows')
    exe = 'bin/baton.exe' if windows else 'bin/baton'
    files = {exe, 'bin/typescript.cjs', 'bin/TypeScript-LICENSE.txt', 'bin/TypeScript-NOTICES.txt',
             'README.md', 'CONTRIBUTING.md', 'CHANGELOG.md', 'THIRD_PARTY_RUST.txt',
             'web/THIRD_PARTY_NOTICES.txt', 'qa/README.md', 'qa/smoke.py'}
    files.update(['start.bat', 'start.ps1'] if windows else ['start.sh'])
    for name in ['LICENSE', 'LICENSE.md', 'LICENSE.txt', 'NOTICE', 'NOTICE.txt']:
        if (ROOT/name).is_file():
            files.add(name)
    binary = (ROOT/exe).read_bytes()
    if windows:
        pos = int.from_bytes(binary[60:64], 'little')
        if not binary.startswith(b'MZ') or binary[pos:pos+6] != b'PE\0\0\x64\x86':
            parser.error('Expected Windows x86_64 PE')
    elif not binary.startswith(bytes.fromhex('cffaedfe0c000001')):
        parser.error('Expected macOS arm64 Mach-O')
    assets = [p for p in (ROOT/'web/dist').rglob('*') if p.is_file() and p.name != '.DS_Store']
    if not (ROOT/'web/dist/index.html').is_file() or any(p.read_bytes() not in binary for p in assets):
        parser.error('Build web/dist and recompile the matching binary first.')
    ts = ROOT/'web/node_modules/typescript'
    for src, dest in [('lib/typescript.js', 'typescript.cjs'), ('LICENSE.txt', 'TypeScript-LICENSE.txt'),
                      ('ThirdPartyNoticeText.txt', 'TypeScript-NOTICES.txt')]:
        if (ts/src).read_bytes() != (ROOT/'bin'/dest).read_bytes():
            parser.error('Refresh bin/'+dest+' from the locked TypeScript package.')
    args.output.mkdir(parents=True, exist_ok=True)
    stamp = time.localtime()[:6]
    for variant in ['release', 'maintenance']:
        if variant == 'maintenance':
            files.update(['Cargo.toml','Cargo.lock','.editorconfig','.gitignore','.gitattributes','.dockerignore',
                          'Dockerfile','MAINTENANCE.md','web/package.json','web/package-lock.json','web/index.html',
                          'web/tsconfig.json','web/vite.config.ts','start.sh','start.bat','start.ps1',
                          '.github/workflows/ci-release.yml','qa/transport-test-only.diff',
                          'qa/run_checks.py','qa/rust_notices.py','scripts/package.py',
                          'scripts/build-windows.ps1','scripts/build-macos.sh'])
            for folder, suffixes in [('crates',{'.toml','.rs','.cjs'}),('web/src',{'.tsx','.ts','.css','.svg'}),
                                     ('web/scripts',{'.cjs'}),('web/tests',{'.cjs'})]:
                files.update(p.relative_to(ROOT).as_posix() for p in (ROOT/folder).rglob('*')
                             if p.is_file() and p.suffix in suffixes)
        stem = f'baton-v{version}-{args.platform}-{variant}'
        target = args.output/(stem+'.zip')
        temp = target.with_suffix('.zip.tmp')
        with ZipFile(temp, 'w', compression=ZIP_DEFLATED, compresslevel=9) as z:
            sums = []
            for name in sorted(files):
                src = ROOT/name
                if src.is_symlink() or ROOT not in src.resolve().parents:
                    raise ValueError('Unexpected symlink in '+name)
                data = src.read_bytes()
                if not data or (len(str(Path.home()))>5 and str(Path.home()).encode() in data):
                    raise ValueError('Empty file or local build path in '+name)
                info = ZipInfo(stem+'/'+name, stamp)
                info.create_system = 3
                mode = 0o755 if name == exe or name.endswith('.sh') else 0o644
                info.external_attr = (stat.S_IFREG | mode) << 16
                z.writestr(info, data, compress_type=ZIP_DEFLATED, compresslevel=9)
                sums.append(sha256(data).hexdigest()+'  '+name)
            info = ZipInfo(stem+'/SHA256SUMS.txt',stamp)
            info.create_system = 3
            info.external_attr = (stat.S_IFREG|0o644)<<16
            z.writestr(info, '\n'.join(sums)+'\n', compress_type=ZIP_DEFLATED)
        with ZipFile(temp) as check:
            if check.testzip() is not None:
                raise RuntimeError('Archive verification failed')
        temp.replace(target)
        print(sha256(target.read_bytes()).hexdigest(),target.name,len(files)+1,'files')

if __name__=='__main__':
    main()
