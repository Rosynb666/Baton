<p align="center">
  <a href="docs/assets/baton.jpg">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="docs/assets/cover-dark.jpg">
      <img src="docs/assets/cover.jpg" width="100%" alt="Baton · 本地多模型工作流画布">
    </picture>
  </a>
</p>

<p align="center">
  <strong>在一张画布上，让多个模型接力完成任务。</strong><br>
  连接模型、本机 Agent、代码检查和人工评审，逐步查看输出、耗时与费用。
</p>

<p align="center">
  <a href="https://github.com/Rosynb666/Baton/releases/download/v0.4.1/baton-v0.4.1-windows-x86_64-release.zip"><img src="docs/assets/windows.png" height="34" alt="下载 Windows x64 便携版"></a>
  <a href="https://github.com/Rosynb666/Baton/releases/download/v0.4.1/baton-v0.4.1-macos-arm64-release.zip"><img src="docs/assets/macos.png" height="34" alt="下载 macOS Apple Silicon 便携版"></a>
  <a href="#一起维护-baton"><img src="docs/assets/join.png" height="34" alt="参与维护"></a>
</p>

<p align="center">
  <a href="https://github.com/Rosynb666/Baton/releases/tag/v0.4.1">v0.4.1</a> &nbsp;·&nbsp;
  <a href="#下载与启动">启动</a> &nbsp;·&nbsp;
  <a href="#试跑产品策划示例">免密钥试跑</a> &nbsp;·&nbsp;
  <a href="https://github.com/Rosynb666/Baton/issues">反馈</a> &nbsp;·&nbsp;
  <a href="LICENSE">MIT</a>
</p>

[![Baton 工作台，内置产品策划示例的五个节点均已通过](docs/assets/workflow.jpg)](docs/assets/workflow.jpg)

<p align="center">
  <sub>产品策划示例 · 模拟运行</sub><br>
  竞品分析与需求文档并行起草，汇总后生成交互原型。评审打回时，从原型这一步接着跑。
</p>

> **正在招募共同维护者**　欢迎参与画布交互、Rust 引擎、模型接入和跨平台测试。<br>
> [查看参与方向和群二维码](#一起维护-baton)　·　项目维护 QQ 群 **375274432**

## 下载与启动

| 平台 | 便携包 | 解压到可写目录后 |
| --- | --- | --- |
| Windows 10 / 11 · x64 | [下载 Windows ZIP](https://github.com/Rosynb666/Baton/releases/download/v0.4.1/baton-v0.4.1-windows-x86_64-release.zip) | 双击 `start.bat`，或在 PowerShell 运行 `.\start.ps1` |
| macOS · Apple Silicon | [下载 macOS ZIP](https://github.com/Rosynb666/Baton/releases/download/v0.4.1/baton-v0.4.1-macos-arm64-release.zip) | 在终端进入解压后的目录，运行 `./start.sh` |

启动后浏览器会打开[本机工作台](http://127.0.0.1:3840/)。使用期间保留终端窗口，按 Ctrl+C 停止。端口冲突时，Windows 可运行 `.\start.ps1 -Port 3841`，macOS 可运行 `PORT=3841 ./start.sh`。Linux 用户可[从源码构建](#从源码构建)。

Windows 版未使用 Authenticode 签名，macOS 版使用临时签名，未经 Apple 公证。系统可能提示无法验证发布者。请从本仓库下载并核对 [SHA-256 校验值](https://github.com/Rosynb666/Baton/releases/download/v0.4.1/SHA256SUMS.txt)。

**从旧版本升级**　先停止旧服务并备份整个 `data/` 目录，把副本放到新目录再启动。等待审批的任务会保留，中断的运行会标为失败。详见[更新说明](CHANGELOG.md)。

## 试跑产品策划示例

1. 点击左上角的工作流名称，从 7 套内置示例中选择“产品策划与商业分析工作流”。保留默认模拟模型，无需 API 密钥。
2. 点击“产品构想输入”，换成自己的想法，或直接使用默认内容。点击右上角“运行工作流”。
3. 等待底部显示“已完成”和 `5 / 5`，点击“查看结果”。也可以打开“控制台”，逐个查看节点输出和耗时。
4. 试着修改原型节点的提示词，点击该节点的“续跑”，观察哪些步骤重新执行。

模拟模型用于熟悉工作流，输出是演示数据。要使用真实模型，请在“接入源”中配置服务，点击“测试并获取模型”，再为各节点选择可用模型。外部服务可能收到节点输入并产生费用。

## 一起维护 Baton

我们正在寻找愿意长期共同维护 Baton 的开发者。可以先挑一个自己常用的功能，在 [Issues](https://github.com/Rosynb666/Baton/issues) 留下复现步骤或改动思路，也可以直接提交带测试的 PR。

| 方向 | 可以先做什么 |
| --- | --- |
| 画布与交互 · React / TypeScript | 在窄窗口里试试连线、撤销和快捷键，为遇到的问题补一条交互测试 |
| 执行引擎 · Rust / SQLite | 给审批恢复、子工作流和缓存补充回归用例 |
| 模型与本机 Agent | 用模拟响应验证模型参数、超时和桌面端回填 |
| 跨平台测试与文档 | 在新环境验证启动脚本，或分享一份移除个人数据的工作流示例 |

<p align="center">
  <a href="https://qm.qq.com/q/GjtuJ21ZKK"><strong>加入项目维护 QQ 群 · 375274432</strong></a><br>
  点击上方链接、用 QQ 扫码或搜索群号。<br><br>
  <a href="docs/assets/qq-group.jpg"><img src="docs/assets/qq-group.jpg" width="224" alt="Baton 项目维护 QQ 群二维码，群号 375274432"></a>
</p>

[贡献指南](CONTRIBUTING.md) · [源码目录与打包](MAINTENANCE.md) · [测试说明](qa/README.md)

## 从源码构建

前端使用 React Flow 和 TypeScript。Rust 服务把编译后的网页嵌入可执行文件，工作流和历史记录保存在本机 SQLite 数据库中。

准备 Rust 1.89 或更新版本、Node.js 22 或 24、npm 和系统编译工具。完整测试还需要 Python 3.9 或更高版本。首次构建需要下载依赖。

<details>
<summary><strong>macOS / Linux</strong></summary>

```sh
git clone https://github.com/Rosynb666/Baton.git
cd Baton
(cd web && npm ci && npm test && npm run build)
cargo build --release --locked --bin baton
./target/release/baton serve --port 3840
```

</details>

<details>
<summary><strong>Windows 10 / 11 x64</strong></summary>

安装 Rust MSVC 工具链和 Visual Studio Build Tools 的“使用 C++ 的桌面开发”组件。以下 PowerShell 命令会运行测试、编译、检查解压后的程序并启动工作台。

```powershell
git clone https://github.com/Rosynb666/Baton.git
cd Baton
.\scripts\build-windows.ps1
.\start.ps1
```

</details>

## 进阶用法

<details>
<summary><strong>用本机 Agent 复现工作流</strong></summary>

打开工作台的 **Agent 复现** 或 **接入源**。选择“仅生成复现包”会写出 Runbook、Manifest、提示词和独立工作流快照，不会启动外部工具。使用桌面接入源的专家节点会等待用户粘贴回复。自动审稿和模型对比需要直接返回产物的接入源。命令行参数可用引号保留路径中的空格。

CLI 的模型记录区分已请求的模型与工具自行选择的模型。默认模型列表只是示例。使用前请填入目标工具支持的模型标识。

- **Antigravity / Claude / Codex**：同时探测终端 CLI（含 Windows `.cmd`/`.bat`/`.exe` shim）与本机桌面端应用（macOS `/Applications/*.app`、Windows 开始菜单 `.lnk` 与 `%LOCALAPPDATA%\Programs` / `Program Files` `.exe`）。
- **DeepSeek Harness**：桌面端专属模式（无终端 CLI），自动探测桌面端程序，生成 Runbook + Manifest + `PROMPT.txt`，复制启动提示词到系统剪贴板并拉起桌面端与复现包目录，切入窗口按 `Cmd/Ctrl + V` 即可复现。
- **自定义 CLI / 自定义桌面端**：支持任意第三方 CLI 命令模板或本机 `.app` / `.exe` / `.lnk` 应用。

</details>

<details>
<summary><strong>画布编辑、提示词、运行历史与快捷键</strong></summary>

- **编排**　从节点库选择或拖入 11 类节点。双击空白处可指定位置。在普通连线上点击加号可插入节点。审稿回线与子流边界不支持直接插入。显式引用旧节点的模板需要自行核对。
- **提示词**　在用户模板中输入 `{{` 查看上游变量。`{{ input }}` 取直接上游的合并内容，`{{ step_id.output }}` 取指定上游节点的输出。可放大编辑、保存和对照最近 12 个提示词快照。编辑器中的 Token 数按字符长度估算。
- **运行**　支持单节点运行、从指定节点续跑、缓存、人工检查点和模型对比。手动选择的竞技场每次都需要确认。并行的审批依次处理，嵌套审批请在父运行的子流节点完成。
- **历史**　切换工作流不会停止后台任务。可从对应的历史记录重新进入。带工作流快照的旧运行可在原节点被移除后继续审阅。早期没有快照的运行可能无法恢复原节点信息。
- **导出**　在工作流管理中导入或导出 JSON。在运行统计中下载交付包。Agent 复现支持先生成复现文件，再按需启动外部工具。

| 操作 | macOS 快捷键 | Windows / Linux 快捷键 |
| --- | --- | --- |
| 搜索节点、工作流和命令 | ⌘ K | Ctrl K |
| 定位节点 | ⌘ F | Ctrl F |
| 保存、运行或前往审批 | ⌘ S、⌘ Enter | Ctrl S、Ctrl Enter |
| 复制选中节点 | ⌘ D | Ctrl D |
| 撤销、重做 | ⌘ Z、⇧ ⌘ Z | Ctrl Z、Ctrl Shift Z |
| 框选多个节点并打包 | 按住 Shift 拖动 | 按住 Shift 拖动 |
| 打开快捷键说明、收起当前面板 | ?、Esc | ?、Esc |

窄窗口下，部分工具收在右上角的“更多操作”中。

</details>

## 数据和执行环境

- 默认数据目录为 `data/`，数据库为 `data/baton.db`。可通过 `BATON_DB_PATH` 或 `--db` 指定数据库。换版本时先停止旧服务，备份完整的 `data/`，再将副本放到新目录。不要让两个进程同时使用同一份数据。
- 首次初始化可能读取环境变量中的模型配置。数据库可能含接入源密钥、输入和执行记录。不要将数据库、附件、导出包或包含敏感信息的截图提交到仓库。
- 建议仅在可信本地环境中使用，保持默认监听地址 `127.0.0.1`。代码、命令、工具和本地 Agent 可以访问本机资源。运行导入的工作流前检查节点内容和外部连接。复现文件可能携带任务输入和本机路径，分享前请核对。
- Python、Node、Rust 和外部 Agent 节点需要本机安装相应工具。TS 和 TSX 节点检查语法，不进行项目级类型检查。JavaScript 片段会在本机执行。便携包需保留同目录下的 `bin/typescript.cjs` 和授权文件。

## 许可与第三方声明

Baton 采用 [MIT 许可证](LICENSE)，允许使用、修改、分发和商用。分发本软件的副本或实质性部分时，请保留版权声明和许可声明。

第三方组件遵循各自的许可证。详见 [前端依赖](web/THIRD_PARTY_NOTICES.txt)、[Rust 依赖](THIRD_PARTY_RUST.txt)和[补充署名](NOTICE.txt)。

<p align="center">
  <a href="https://github.com/Rosynb666/Baton/releases/latest">获取最新版</a> &nbsp;·&nbsp;
  <a href="https://github.com/Rosynb666/Baton/issues">提交反馈</a> &nbsp;·&nbsp;
  <a href="https://github.com/Rosynb666">维护者 Rosy</a>
</p>
