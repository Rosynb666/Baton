"""在临时目录运行 Baton 诊断。不会修改传入的项目或接入现有数据库。"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('project', type=Path, help='解压出的 baton 项目目录')
    parser.add_argument('--suite', choices=['rust', 'models', 'ui', 'all'], default='all')
    parser.add_argument('--offline', action='store_true', help='仅使用已有的 Cargo 依赖')
    args = parser.parse_args()
    src = args.project.resolve()
    if not (src / 'crates/baton-server/src/main.rs').exists():
        parser.error('未找到 baton-server，请传入包含 Cargo.toml 和 crates 的项目目录')
    failures = []
    with tempfile.TemporaryDirectory(prefix='baton-qa-') as d:
        dst = Path(d)
        if args.suite != 'ui':
            for f in ('Cargo.toml', 'Cargo.lock'):
                shutil.copyfile(src / f, dst / f)
            shutil.copytree(src / 'crates', dst / 'crates')
            shutil.copytree(src / 'web/dist', dst / 'web/dist')
            compiler = src / 'bin/typescript.cjs'
            if not compiler.is_file():
                compiler = src / 'web/node_modules/typescript/lib/typescript.js'
            if not compiler.is_file():
                parser.error('缺少 TypeScript 编译器，请先在 web 目录执行 npm ci')
            (dst / 'bin').mkdir()
            shutil.copyfile(compiler, dst / 'bin/typescript.cjs')
        for case in ('rust', 'models', 'ui'):
            if args.suite not in (case, 'all'):
                continue
            print(f'\n===== {case} =====', flush=True)
            cwd = dst
            cmd = ['cargo', 'test', '--locked']
            if args.offline:
                cmd.append('--offline')
            try:
                if case == 'rust':
                    # Use the maintained integration suite from the copied source.
                    cmd += ['-p', 'baton-server', '--test', 'baton_regression']
                elif case == 'models':
                    # 仅替换临时测试副本里的 HTTP 传输，并插入两个观察请求的测试。
                    diff = (HERE / 'transport-test-only.diff').read_bytes()
                    subprocess.run(['patch', '-p1', '-f'], input=diff, cwd=dst, check=True)
                    cmd += ['-p', 'baton-engine', '--lib', 'probe_m', '--',
                            '--nocapture', '--test-threads=1']
                else:
                    cwd = src / 'web'
                    cmd = ['npm.cmd' if sys.platform == 'win32' else 'npm', 'test']
                env = dict(os.environ)
                for key in ('BATON_DB_PATH', 'OPENAI_API_KEY', 'ANTHROPIC_API_KEY', 'GEMINI_API_KEY'):
                    env.pop(key, None)
                env.pop('NODE_ENV', None)
                if case != 'ui':
                    env['CARGO_TARGET_DIR'] = str(dst / 'target')
                subprocess.run(cmd, cwd=cwd, env=env, check=True)
            except (OSError, subprocess.CalledProcessError) as exc:
                print(f'{case} 未通过，详见上方输出。{exc}', file=sys.stderr)
                failures.append(case)
    print('未通过的测试组为 ' + ', '.join(failures) if failures else '所有选定测试均通过')
    return int(bool(failures))


if __name__ == '__main__':
    sys.exit(main())
