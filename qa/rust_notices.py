"""Offline Rust notice inventory. Requires Python 3.11+ and a local Cargo cache."""
from pathlib import Path
from collections import Counter, defaultdict
import re
import sys
import os
import tomllib

project = Path(__file__).resolve().parents[1]
registry = Path(os.environ.get('CARGO_HOME', Path.home()/'.cargo')) / 'registry/src'
packages = sorted(
    (p for p in tomllib.loads((project/'Cargo.lock').read_text())['package'] if p.get('source')),
    key=lambda p: (p['name'], p['version'])
)
pattern = re.compile(r'^(licen[sc]es?|copyright|copying|notice[s]?|unlicen[sc]e|patents|authors)(?:[^a-z]|$)', re.I)
ids = {}
sources = defaultdict(list)
index = []
review = []
counts = Counter()
for pkg in packages:
    name, version = pkg['name'], pkg['version']
    key = f'{name} {version}'
    roots = list(registry.glob(f'*/{name}-{version}'))
    if len(roots) != 1:
        review.append(f'{key} | Cannot uniquely locate the local package.')
        index.append(f'{key} | UNKNOWN | MANUAL REVIEW')
        continue
    root = roots[0]
    meta = tomllib.loads((root/'Cargo.toml').read_text())['package']
    assert (meta['name'], meta['version']) == (name, version)
    expr = meta.get('license')
    counts[expr] += 1
    found = set(f for f in root.rglob('*') if f.is_file() and pattern.match(f.name))
    if meta.get('license-file') and (root / meta['license-file']).is_file():
        found.add(root / meta['license-file'])
    refs = []
    for file in sorted(found):
        raw = file.read_bytes()
        raw.decode('utf-8')
        label = ids.setdefault(raw, f'T{len(ids)+1:03d}')
        source = file.relative_to(root).as_posix()
        sources[label].append(f'{key} / {source}')
        refs.append(label)
    if not expr or not any(
        file.parent == root and file.name.lower().startswith(('license', 'licence', 'copying', 'unlicense'))
        for file in found
    ):
        msg = 'No standalone license file found.' if expr else 'Missing license expression.'
        if key == 'r-efi 7.2.0' and (root/'AUTHORS') in found:
            msg = 'AUTHORS includes MIT text and Apache/LGPL notices. Full Apache/LGPL terms absent.'
        review.append(f'{key} | {expr or "UNKNOWN"} | {msg}')
        refs.append('MANUAL REVIEW')
    index.append(f'{key} | {expr or "UNKNOWN"} | {", ".join(refs)}')

lines = [
    'Baton | Rust third-party notices',
    '',
    f'Inventory of {len(packages)} external packages in Cargo.lock across all platforms.',
    'A package listed here may be optional, build-only, or target-specific.',
    'This inventory does not establish which packages are linked into any binary.',
    '',
    'License expressions are copied from the package.license field in local',
    'Cargo.toml files without choosing among alternatives. T numbers identify',
    'verbatim upstream license, notice, copyright and attribution files from',
    'the local Cargo registry, including notices for bundled components.',
    'Byte-identical files share an entry. Standalone file collection cannot',
    'guarantee complete coverage of source headers or other embedded notices.',
    'This document makes no licensing decision for Baton and is not legal advice.',
    '',
    f'MANUAL REVIEW REQUIRED / 需人工复核 ({len(review)})',
    'Obtain and verify any missing license texts before redistribution.',
    *review,
    '',
    'INDEX | Package version | Declared license expression | Text references',
    *index,
    '',
    f'UPSTREAM FILES | {sum(map(len, sources.values()))} files, {len(ids)} distinct texts',
]
body = bytearray(('\n'.join(lines) + '\n').encode())
for raw, label in ids.items():
    prelude = ['', '='*76, label, *sources[label], '-'*76, '']
    body.extend('\n'.join(prelude).encode())
    body.extend(raw)
    body.extend(b'\n')
target = project / 'THIRD_PARTY_RUST.txt'
if '--check' in sys.argv:
    assert target.read_bytes() == body
else:
    target.write_bytes(body)
print(len(packages), 'packages,', sum(map(len, sources.values())), 'files,', len(ids), 'distinct notices,', len(counts), 'expressions')
print(*review, sep='\n')
