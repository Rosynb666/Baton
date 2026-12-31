# Baton 维护说明

仓库包含各平台共用的源码、自动化测试和构建脚本。预编译程序请从 [GitHub Releases](https://github.com/Rosynb666/Baton/releases) 下载。以下目录中，`bin/` 和 `dist/` 由构建过程生成。

## 目录与维护方式

- `bin/` 含本平台程序、TypeScript 编译器与声明。启动脚本优先使用此处的程序。手动执行 Cargo 构建后要同步更新这里的程序，或直接测试构建目录中的新版本。
- `crates/` 为六个 Rust 包，入口在 `baton-server/src/main.rs`。工作流执行与复现在 `baton-engine`，模型接入在 `baton-providers`，持久化和迁移逻辑在 `baton-server/src/storage.rs`。
- `web/src/` 是前端源文件，`web/tests/` 包含编辑器和面板交互测试。前端构建产物内嵌在程序中。修改前端后先构建网页，再构建 Rust。
- `qa/` 含解压自测、源码回归与模拟传输测试。详见 [复测说明](qa/README.md)。`SHA256SUMS.txt` 记录本次包中其他文件的初始摘要，修改源码后应重新打包生成。
- 源码仓库应排除 `data/`、`bin/`、`target/`、`web/node_modules/`、`web/dist/`、临时日志、个人配置和数据库。维护包不含用户运行数据或已下载的依赖，第一次构建需要下载依赖。保留两份依赖锁文件。

## 在原生系统重建

macOS Apple Silicon 需 Rust 稳定版、Xcode Command Line Tools、Node.js 22 或 24、npm 和 Python 3.9+。在根目录执行以下命令。输出到 `dist/`。重建会更新 `bin/` 下同名程序。

```sh
./scripts/build-macos.sh
```

Windows 10/11 x64 使用 Rust MSVC、Visual Studio Build Tools 的 C++ 桌面开发组件、Node.js 22 或 24 和 Python 3.9+。在项目根目录运行以下 PowerShell 命令。第一步执行原生构建、回归及解压验证。第二步根据同一构建整理出带 release 和 maintenance 后缀的两个文件。

```powershell
.\scripts\build-windows.ps1
py -3 .\scripts\package.py windows-x86_64
```

`scripts/package.py` 按文件清单打包。它会核对程序格式、内嵌页面、TypeScript 三份文件、本机构建路径和压缩包 CRC。维护包包含已构建的本机程序、全部应用源文件和构建入口。公开发布前在干净的目标系统解压，运行 `qa/smoke.py`，再检查启动脚本、审批历史和多行 CLI 输入。

## v0.4.1 构建与验证记录

- 发布的 macOS 程序在 Apple Silicon 上原生构建。Windows 程序由 Rust 目标 `x86_64-pc-windows-gnu` 和 MinGW-w64 交叉构建。Windows 原生脚本默认使用 MSVC，重新构建的二进制哈希可能不同。两端均使用 Cargo.lock，已对构建路径做映射。
- macOS 上的工作区测试覆盖 54 个独立 Rust 用例，另有 31 个前端用例和 2 个模拟模型传输用例。服务集成测试重复载入的单元测试只统计一次。未使用真实模型进行计费测试。
- 额外验证覆盖失败启动不缓存、桌面回填和子流回填、空白提交拒绝、两种 CLI 模型参数、端口与路由回放、过期快照拒绝、重启保留待审批任务。使用临时数据库和替身命令。
- v0.4.1 的 Windows x64 便携包已完成 Windows 实机验证。后续版本回归时请覆盖双击启动、PowerShell、带空格目录、npm 的 `.cmd` 入口、浏览器打开和退出后的临时文件清理。
- macOS 程序采用链接器临时签名。Windows 版本没有内嵌 Authenticode。本次未使用发行证书或提交公证。

## 版本升级与发布

1. 备份个人数据前先关闭旧实例。只在单独副本上试升级。不要把数据备份加入 Git。CLI 执行和 Web 服务使用同库时会争用执行锁，默认锁文件为 `data/baton.db.baton-lock`。进程结束后系统会释放锁，磁盘上的空文件可保留。
2. 本次升级仅迁移仍匹配内置模板的 CLI 配置。首次新版本服务启动时，遗留的运行中记录会标为失败，已完成和等待人工处理的记录保留。不会自动执行中断任务。
3. 发布新版本时更新工作区版本、前端版本、两份锁文件、烟测期望、Windows 默认版本、CI 版本、下载链接和更新说明。[GitHub Actions](.github/workflows/ci-release.yml) 在主分支和 PR 上构建并复测四种便携包。确认目标提交通过后，创建并推送与 CI 版本一致的标签，例如 `v0.4.2`。标签运行会重新构建四种便携包，全部通过解压复测后自动发布，并附上 `SHA256SUMS.txt`。v0.4.1 保留原先人工验证发布的两个 ZIP。
4. Baton 采用 [MIT 许可证](LICENSE)。源码、便携包和维护包应包含原始 `LICENSE` 和第三方补充署名 `NOTICE.txt`。v0.4.1 的原始 ZIP 在确定许可前已打包，分发该版时请附上[发布页提供的许可证](https://github.com/Rosynb666/Baton/releases/download/v0.4.1/LICENSE.txt)。检查 `THIRD_PARTY_RUST.txt` 顶部的 3 项说明。此次两个目标的常规依赖树均含 eventsource-stream 0.2.3，未在同一口径中看到 r-efi 或 valuable。前者声明 MIT OR Apache-2.0，注册表副本未附独立许可文件，分发前应核对上游条款与署名。
