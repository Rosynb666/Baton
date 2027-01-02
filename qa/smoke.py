"""Exercise the packaged Baton CLI and embedded web app using only temporary databases."""
from contextlib import closing
from datetime import datetime, timezone
from hashlib import sha256
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import re
import sqlite3
import subprocess
import sys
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
ENV['BATON_DISABLE_KEYCHAIN'] = '1'
for name in ('OPENAI_API_KEY', 'ANTHROPIC_API_KEY', 'GEMINI_API_KEY', 'BATON_DB_PATH',
             'BATON_WEB_DIST', 'BATON_HOST', 'HOST', 'PORT', 'NODE_PATH'):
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


def post_json(port, path, payload, expected=200):
    with closing(HTTPConnection('127.0.0.1', port, timeout=10)) as client:
        client.request('POST', path, json.dumps(payload), {'Content-Type': 'application/json'})
        response = client.getresponse()
        body = response.read()
        assert response.status == expected, (path, response.status, body)
        return json.loads(body)


def wait_for_run(port, path, expected):
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        run = json.loads(get(port, path, {'application/json'}))
        if run['status'] == expected:
            return run
        assert run['status'] in ('running', 'waiting_human'), (expected, run['status'], run['node_states'])
        time.sleep(0.1)
    raise RuntimeError(f'Workflow did not reach {expected}')


def check_worktree_example(port, folder):
    demo = folder / 'worktree demo'
    setup = ROOT / 'examples/worktree-review/setup.py'
    subprocess.run([sys.executable, str(setup), str(demo)], check=True, env=ENV, timeout=20)
    checkout = demo / 'repo'
    original = (checkout / 'shipping.py').read_bytes()
    graph = json.loads((demo / 'worktree-review.baton.json').read_text(encoding='utf-8'))
    saved = post_json(port, '/api/workflows', graph)
    run = post_json(port, f"/api/workflows/{saved['id']}/runs", {}, expected=202)
    path = f"/api/runs/{run['id']}"
    paused = wait_for_run(port, path, 'waiting_human')
    nodes = paused['node_states']
    assert nodes['reproduce']['output']['structured_data']['exit_code'] == 1
    assert nodes['verify']['output']['structured_data']['stdout'] == '3/3 tests passed'
    git_diff = nodes['review']['output']['structured_data']['git_sandbox']
    assert len(git_diff['changed_files']) == 1 and '>= 5_000' in git_diff['unified_diff']
    assert (checkout / 'shipping.py').read_bytes() == original
    post_json(port, path + '/resume', {
        'node_id': 'review', 'action': 'approve', 'expected_updated_at': paused['updated_at'],
    }, expected=202)
    finished = wait_for_run(port, path, 'completed')
    assert finished['node_states']['review']['output']['structured_data']['git_sandbox']['status'] == 'applied'
    assert (checkout / 'shipping.py').read_bytes() != original
    assert not Path(git_diff['worktree_path']).exists()
    subprocess.run([sys.executable, '-B', 'test_shipping.py'], cwd=checkout, env=ENV, check=True, timeout=20)
    print('worktree review example OK')


def check_web(port):
    health = json.loads(get(port, '/api/health', {'application/json'}))
    assert health['status'] == 'ok' and health['service'] == 'baton', health
    path = '/api/workflows/wf-research-flagship'
    saved = json.loads(get(port, path, {'application/json'}))
    draft = dict(saved, name='unsaved draft', description='api_key=mockexample1234567890')
    result = post_json(port, path + '/export', draft)
    assert result['workflow']['name'] == 'unsaved draft'
    assert result['workflow']['description'] == 'api_key=${API_KEY}'
    assert result['report']['redacted_secrets'] >= 1
    assert json.loads(get(port, path, {'application/json'})) == saved
    assert json.loads(get(port, path + '/export', {'application/json'}))['workflow']['name'] == saved['name']
    print('draft and saved workflow exports OK')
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
    db = folder / 'web.db'
    env = dict(ENV, BATON_DB_PATH=str(db), PORT='0')
    if IS_WINDOWS:
        command = [str(EXE), 'serve']
    else:
        # Exercise the actual launcher with no arguments, including macOS Bash 3.2.
        command = [str(ROOT / 'start.sh')]
        if sys.platform == 'darwin':
            command.insert(0, '/bin/bash')
        # Explicit flags must override defaults without being passed to clap twice.
        probe = env.copy()
        probe.pop('BATON_NO_BROWSER')
        subprocess.run([*command, '-p0', '--host=127.0.0.1', '--open-browser', '--help'],
                       cwd=folder, env=probe, stdout=subprocess.DEVNULL, check=True, timeout=10)
    with log.open('wb') as output:
        proc = subprocess.Popen(command, cwd=folder, env=env, stdout=output, stderr=subprocess.STDOUT)
        try:
            deadline = time.monotonic() + 30
            while time.monotonic() < deadline and proc.poll() is None:
                match = re.search(rb'Baton server listening on http://127\.0\.0\.1:([0-9]+)', log.read_bytes())
                if match and int(match[1]):
                    assert db.is_file(), 'launcher ignored BATON_DB_PATH'
                    port = int(match[1])
                    check_web(port)
                    check_worktree_example(port, folder)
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
        checksums = (ROOT / 'SHA256SUMS.txt').read_text(encoding='utf-8').splitlines()
        demo_dir = 'examples/worktree-review/'
        for path in ('bin/typescript.cjs', 'bin/TypeScript-LICENSE.txt', 'bin/TypeScript-NOTICES.txt',
                     'LICENSE', 'NOTICE.txt', 'THIRD_PARTY_RUST.txt', 'web/THIRD_PARTY_NOTICES.txt',
                     'README.md', 'README_EN.md', f'bin/{BIN_NAME}',
                     demo_dir + 'README.md', demo_dir + 'README_EN.md', demo_dir + 'setup.py',
                     demo_dir + 'worktree-review.baton.json', demo_dir + 'fixture/shipping.py',
                     demo_dir + 'fixture/test_shipping.py', demo_dir + 'fixture/apply_fixture_patch.py'):
            assert (ROOT / path).is_file() and (ROOT / path).stat().st_size, f'Missing {path}'
            digest = sha256((ROOT / path).read_bytes()).hexdigest()
            assert f'{digest}  {path}' in checksums, f'Incorrect or missing checksum for {path}'
    with tempfile.TemporaryDirectory(prefix='baton verify ') as folder:
        db = Path(folder) / 'test.db'
        version = invoke(db, '--version').strip()
        print(version)
        assert version == 'baton 0.4.3'
        assert '--open-browser' in invoke(db, 'serve', '--help'), 'launcher flag unavailable'
        smoke_web(Path(folder))
        invoke(db, 'list')
        exported = json.loads(invoke(db, 'export', 'wf-research-flagship'))
        assert exported['id'] == 'wf-research-flagship'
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
