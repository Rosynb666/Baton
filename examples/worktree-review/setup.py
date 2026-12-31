"""Create a disposable Git checkout and an importable Baton workflow."""

import argparse
import json
from pathlib import Path
import shutil
import subprocess
import sys


HERE = Path(__file__).resolve().parent
WORKFLOW = "worktree-review.baton.json"
AGENTS = {"codex": ("cli-codex", "Codex"), "claude": ("cli-claude-code", "Claude Code")}
CHECKOUT_FILES = ("shipping.py", "test_shipping.py")


def git(path: Path, *args: str):
    subprocess.run(["git", *args], cwd=path, check=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("directory", type=Path, help="A new directory for the example")
    parser.add_argument("--agent", choices=AGENTS, help="Use a local Agent CLI for the fix")
    args = parser.parse_args()
    if sys.version_info < (3, 9):
        parser.error("Python 3.9 or later is required")
    if shutil.which("git") is None:
        parser.error("Git must be available on PATH")

    if sys.platform == "win32":
        python_command = "py -3" if shutil.which("py") else "python"
    else:
        python_command = "python3"

    output = args.directory.resolve()
    try:
        output.mkdir()
    except FileExistsError:
        parser.error(f"Choose a new directory: {output}")
    checkout = output / "repo"
    checkout.mkdir()
    files = CHECKOUT_FILES if args.agent else (*CHECKOUT_FILES, "apply_fixture_patch.py")
    for name in files:
        contents = (HERE / "fixture" / name).read_text(encoding="utf-8")
        with (checkout / name).open("w", encoding="utf-8", newline="\n") as handle:
            handle.write(contents)

    git(checkout, "init", "-q")
    git(checkout, "config", "--local", "core.autocrlf", "false")
    git(checkout, "add", "-f", "--", *files)
    git(
        checkout, "-c", "user.name=Baton Demo", "-c", "user.email=demo@example.invalid",
        "-c", "commit.gpgSign=false", "-c", "core.hooksPath=",
        "commit", "-qm", "Add shipping example with a boundary bug",
    )

    graph = json.loads((HERE / WORKFLOW).read_text(encoding="utf-8"))
    if args.agent:
        provider_id, name = AGENTS[args.agent]
        fix = next(node for node in graph["nodes"] if node["id"] == "fix")
        graph["name"] += f" with {name}"
        graph["description"] = f"Fix the shipping boundary bug with {name}, run regression tests, and review the Diff."
        fix.update(
            label=f"Fix with {name}",
            kind="llm_expert",
            config={
                "provider_id": provider_id,
                "model": "cli-default",
                "git_sandbox_enabled": True,
                "git_repo_path": "${WORKSPACE}",
                "enable_cache": False,
                "user_template": (
                    "Fix the free shipping threshold bug in shipping.py. Orders at exactly 5,000 cents must qualify. "
                    "Edit shipping.py in this working directory. Leave test_shipping.py unchanged. "
                    "Do not commit; Baton will run the tests and ask for approval.\n\n{{ input }}"
                ),
            },
        )
    for node in graph["nodes"]:
        config = node["config"]
        for key in ("sandbox_workdir", "git_repo_path"):
            if config.get(key) == "${WORKSPACE}":
                config[key] = str(checkout)
        if "sandbox_command" in config:
            config["sandbox_command"] = config["sandbox_command"].replace("python3", python_command, 1)
    workflow_file = output / WORKFLOW
    workflow_file.write_text(json.dumps(graph, indent=2) + "\n", encoding="utf-8")
    print(f"Import this file in Baton: {workflow_file}")
    print(f"Demo checkout: {checkout}")


if __name__ == "__main__":
    main()
