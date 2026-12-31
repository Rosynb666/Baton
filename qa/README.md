# Baton v0.4.2 复测

## 发布包与维护包

解压到可写目录，用终端进入带有 `bin` 和 `qa` 的目录。完整自测需要 Git、Python 3.9 或更高版本，以及 Node.js 22 或 24。所有检查均使用新临时数据库和示例仓库。脚本自行申请本机随机端口，不会打开浏览器。

macOS 或 Linux 运行以下命令。

```sh
python3 qa/smoke.py
```

Windows PowerShell 运行以下命令。

```powershell
py -3 .\qa\smoke.py
```

成功时最后一行为 `CLI smoke tests passed`。脚本检查版本、启动入口、内嵌页面、7 套内置工作流和 5 个代码片段，还会运行 [Git worktree 示例](../examples/worktree-review/README.md)，验证审批前后的文件内容与测试结果。科研旗舰示例会在人工检查点等待。两个预期失败的 TS 和 TSX 用例分别报告 TS1109 和 TS17002。解压便携包后，脚本还会检查程序、许可文件和示例文件的 SHA256。若源码树已有 `web/dist`，脚本会逐文件比较网页内容。每次重新编译后请同步更新 `bin`，避免误测旧程序。

## 源码回归

维护包内可运行以下命令。请先根据维护说明安装 Rust 和系统构建工具。

```sh
(cd web && npm ci && npm test && npm run build)
cargo test --workspace --locked
python3 qa/run_checks.py .
```

最后一个命令在临时副本中运行服务集成测试与两个模拟传输场景，再运行前端测试。检查模型传输需要系统提供 `patch`，仅对临时副本应用 `transport-test-only.diff`。可追加 `--suite rust`、`--suite ui` 或 `--suite models` 分组运行。本地 Cargo 缓存齐备时可追加 `--offline`。模拟传输不会向模型服务发送请求。
