# 试跑 Git worktree 审批

[English](README_EN.md)

这家示例商店的订单满 50 美元应免运费，但代码用了 `>`，导致金额恰好为 50 美元时仍收运费。Baton 复现失败，在独立 Git worktree 应用固定的一行补丁，重新执行三项真实测试，然后等待你审阅 Diff。

## 运行示例

准备 Baton、Git 和 Python 3.9 或更高版本。在解压后的 Baton 目录或源码根目录运行以下命令。

```sh
python3 examples/worktree-review/setup.py baton-demo
```

在 Windows 上使用 `py -3 examples/worktree-review/setup.py baton-demo`。`baton-demo` 应是一个还不存在的目录。脚本会在其中初始化一个独立 Git 仓库并生成可导入的工作流。

1. 启动 Baton，在「工作流管理 → 导入 JSON」选择 `baton-demo/worktree-review.baton.json`，点击「运行工作流」。
2. 查看 **Reproduce the bug** 的产出，确认 50 美元边界用例失败。Baton 根据退出码 1 继续执行修复节点。**Run regression tests** 的产出应显示 `3/3 tests passed`。
3. 打开 **Review & apply**，检查 `shipping.py` 的 `>` 变为 `>=`。选择「通过并应用到主工作区」写入改动，或选择「拒绝并回滚」保留原文件。

审批前后都可运行 `git -C baton-demo/repo diff -- shipping.py` 查看主工作区。审批前应为空，审批通过后应出现那一行变更。如需重跑完整流程，请用新的目录名重新生成测试仓库。

## 换成本机 Agent

固定补丁版本无需模型服务。要让已安装、已登录的 Codex 或 Claude Code 自行修复，重新运行设置脚本，加上 `--agent codex` 或 `--agent claude`，并使用新目录。

```sh
python3 examples/worktree-review/setup.py baton-codex --agent codex
```

在「接入源」确认对应的内置 CLI 已启用并可执行。CLI 需要允许在当前工作区编辑。若默认参数处于只读模式，可在相应接入源的「参数模板」中使用以下设置。

| Agent | 参数模板 |
| --- | --- |
| Codex | `exec --sandbox workspace-write -` |
| Claude Code | `-p --permission-mode acceptEdits` |

导入新生成的 JSON。Agent 会收到示例代码修复任务及失败测试的产出。运行需要对应模型服务，可能产生费用。
