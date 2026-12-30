"""Exercise the packaged Baton CLI and embedded web app using only temporary databases."""
from contextlib import closing
from datetime import datetime, timezone
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import tempfile
import time

IS_WINDOWS = os.name == 'nt'
BIN_NAME = 'baton.exe' if IS_WINDOWS else 'baton'
ROOT = Path(__file__).resolve().parents[1]
EXE = ROOT / 'bin' / BIN_NAME
if not EXE.is_file():
    EXE = ROOT / 'target' / 'release' / BIN_NAME
ENV = os.environ.copy()
ENV['PYTHONUTF8'] = '1'
ENV['PYTHONIOENCODING'] = 'utf-8'
ENV['RUST_LOG'] = 'info'
ENV['BATON_NO_BROWSER'] = '1'
for name in ('OPENAI_API_KEY', 'ANTHROPIC_API_KEY', 'GEMINI_API_KEY', 'BATON_DB_PATH',
             'BATON_WEB_DIST', 'PORT', 'NODE_PATH'):
    ENV.pop(name, None)


def invoke(db, *args, failed=False):
    result = subprocess.run([str(EXE), '--db', str(db), *(str(a) for a in args)], cwd=db.parent, env=ENV,
                            text=True, encoding='utf-8', errors='replace', capture_output=True, timeout=90)
    if result.returncode != int(failed):
        raise RuntimeError(f'{args} returned {result.returncode}\n{result.stdout}\n{result.stderr}')
    return result.stdout


def read_run(db, wf):
    with closing(sqlite3.connect(db)) as con:
        row = con.execute("SELECT payload FROM runs WHERE workflow_id=? ORDER BY updated_at DESC LIMIT 1", (wf,)).fetchone()
    assert row, wf
    data = json.loads(row[0])
    assert data['workflow_snapshot']['id'] == wf
    return data


def get(port, path, types):
    # Direct loopback HTTP, independent of system proxy settings.
    with closing(HTTPConnection('127.0.0.1', port, timeout=10)) as client:
        client.request('GET', path)
        response = client.getresponse()
        body = response.read()
        mime = response.headers.get_content_type()
        assert response.status == 200 and (types is None or mime in types) and body, (path, response.status, mime)
        return body


def check_web(port):
    health = json.loads(get(port, '/api/health', {'application/json'}))
    assert health['status'] == 'ok' and health['service'] == 'baton', health
    html = get(port, '/', {'text/html'})
    assert b'id="root"' in html and b'Baton' in html, 'unexpected index.html'
    files = {'index.html': html}
    assets = set(re.findall(r'(?:src|href)="/(assets/[^"]+)"', html.decode('utf-8')))
    types = {'.js': {'application/javascript', 'text/javascript'}, '.css': {'text/css'}}
    for suffix, accepted in types.items():
        matches = sorted(path for path in assets if path.endswith(suffix))
        assert matches, f'index.html does not reference {suffix} assets'
        for path in matches:
            files[path] = get(port, '/' + path, accepted)
    # A portable release embeds all files. A source checkout can additionally
    # compare what the browser receives to its freshly built Vite output.
    dist = ROOT / 'web/dist'
    if dist.is_dir():
        for path, body in files.items():
            assert (dist / path).read_bytes() == body, f'{path} is missing or stale'
        for asset in dist.rglob('*'):
            if asset.is_file() and asset.relative_to(dist).as_posix() not in files:
                path = '/' + asset.relative_to(dist).as_posix()
                assert get(port, path, None) == asset.read_bytes(), f'{path} is missing or stale'
    print('embedded HTTP assets OK:', ', '.join(sorted(files)))


def smoke_web(folder):
    # Let the OS choose a free port. Only read the URL after Baton has bound it.
    log = folder / 'server.log'
    command = [str(EXE), '--db', str(folder / 'web.db'), 'serve', '--port', '0']
    with log.open('wb') as output:
        proc = subprocess.Popen(command, cwd=folder, env=ENV, stdout=output, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline and proc.poll() is None:
                match = re.search(rb'Baton server listening on http://127\.0\.0\.1:([0-9]+)', log.read_bytes())
                if match and int(match[1]):
                    check_web(int(match[1]))
                    return
                time.sleep(0.1)
            raise RuntimeError('Baton failed to start\n' + log.read_text(encoding='utf-8', errors='replace'))
        finally:
            if proc.poll() is None:
                proc.terminate()
                try:
                    proc.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    proc.kill()
                    proc.wait()


def main():
    if not __debug__:
        raise RuntimeError('Smoke checks require Python assertions. Disable -O and PYTHONOPTIMIZE.')
    assert EXE.is_file(), f'Missing binary: {EXE}'
    if IS_WINDOWS:
        assert (ROOT / 'start.bat').is_file() and (ROOT / 'start.ps1').is_file()
    else:
        assert os.access(EXE, os.X_OK) and os.access(ROOT / 'start.sh', os.X_OK)
    if not (ROOT / 'Cargo.toml').exists():
        for path in ('bin/typescript.cjs', 'bin/TypeScript-LICENSE.txt', 'bin/TypeScript-NOTICES.txt',
                     'LICENSE', 'NOTICE.txt', 'THIRD_PARTY_RUST.txt', 'web/THIRD_PARTY_NOTICES.txt'):
            assert (ROOT / path).is_file() and (ROOT / path).stat().st_size, f'Missing {path}'
    with tempfile.TemporaryDirectory(prefix='baton verify ') as folder:
        db = Path(folder) / 'test.db'
        version = invoke(db, '--version').strip()
        print(version)
        assert version == 'baton 0.4.1'
        assert '--open-browser' in invoke(db, 'serve', '--help'), 'launcher flag unavailable'
        smoke_web(Path(folder))
        invoke(db, 'list')
        with closing(sqlite3.connect(db)) as con:
            workflows = [row[0] for row in con.execute("SELECT id FROM workflows ORDER BY id")]
        assert len(workflows) == 7
        for wf in workflows:
            invoke(db, 'run', wf, '--force')
            run = read_run(db, wf)
            expected = 'waiting_human' if wf == 'wf-research-flagship' else 'completed'
            print(wf, run['status'], 'cache hits', run['cache_hits'])
            assert run['status'] == expected and run['cache_hits'] == 0
            if expected == 'waiting_human':
                assert run['node_states']['human_gate']['status'] == 'waiting_human'
        for wf, code, fails, marker in [
            ('valid-ts', 'const title: string = "x"', False, 'TS syntax checked'),
            ('bad-ts', 'const title: string = ;', True, 'TS1109'),
            ('valid-tsx', 'const Title = () => <span>ok</span>', False, 'TSX syntax checked'),
            ('bad-tsx', 'const Title = () => <span>ok</div>', True, 'TS17002'),
            ('valid-js', 'console.log(7 * 6)', False, '42'),
        ]:
            now = datetime.now(timezone.utc).isoformat()
            example = dict(id=wf, name=wf, created_at=now, updated_at=now, edges=[], nodes=[dict(
                id='check', label='check', position=dict(x=0, y=0), kind='code_sandbox',
                config=dict(sandbox_mode='node_ts_check', code_template=code))])
            sample = db.parent / f'{wf}.json'
            sample.write_text(json.dumps(example), encoding='utf-8')
            invoke(db, 'run', sample, '--force', failed=fails)
            run = read_run(db, wf)
            assert run['status'] == ('failed' if fails else 'completed')
            state = run['node_states']['check']
            actual = state['error'] if fails else state['output']['structured_data']['stdout']
            assert marker in actual, actual
            print(wf, run['status'], marker, 'OK')
    print('CLI smoke tests passed')


if __name__ == '__main__':
    main()
