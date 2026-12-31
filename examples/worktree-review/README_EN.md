# Try Git worktree review

[简体中文](README.md)

This sample shop offers free shipping at $50, but a `>` comparison charges shipping on orders of exactly $50. Baton reproduces the failure, applies a prepared one-line patch in an isolated Git worktree, runs three real tests, and pauses for diff review.

## Run the example

Install Baton, Git, and Python 3.9 or later. From the extracted Baton directory or the source checkout, run:

```sh
python3 examples/worktree-review/setup.py baton-demo
```

On Windows, use `py -3 examples/worktree-review/setup.py baton-demo`. Choose a directory that does not exist yet. The script initializes a disposable Git repository and writes an importable workflow next to it.

1. In Baton, open workflow management (**工作流管理**) and choose **导入 JSON**. Select `baton-demo/worktree-review.baton.json` and start the workflow with **运行工作流**.
2. Check **Reproduce the bug** for the failing $50 test. Baton follows the exit-code condition into the repair step. **Run regression tests** should report `3/3 tests passed`.
3. Open **Review & apply** and check the change from `>` to `>=` in `shipping.py`. Click **通过并应用到主工作区** to apply it, or **拒绝并回滚** to discard the patch.

Run `git -C baton-demo/repo diff -- shipping.py` to inspect the original checkout. It stays clean until approval, when the one-line change appears. To repeat the full demo, run setup with a new directory.

## Use a local agent

The prepared patch requires no model service. To let your installed, signed-in Codex or Claude Code do the fix, pass `--agent codex` or `--agent claude` with a new directory.

```sh
python3 examples/worktree-review/setup.py baton-codex --agent codex
```

In providers (**接入源**), check that the built-in CLI for your agent is enabled and available. The CLI needs write access in its current working directory. If its defaults are read-only, set the argument template (**参数模板**) for that provider.

| Agent | Argument template |
| --- | --- |
| Codex | `exec --sandbox workspace-write -` |
| Claude Code | `-p --permission-mode acceptEdits` |

Import the new JSON. Baton gives the agent the repair task and the failing test output. This mode uses your agent's model service and may incur charges.
