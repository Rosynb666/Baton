# 本地开发与贡献

欢迎一起维护 Baton。可以先在 [Issues](https://github.com/Rosynb666/Baton/issues) 说明想修的问题或计划改动的模块，也可以加入[项目维护 QQ 群 375274432](https://github.com/Rosynb666/Baton#一起维护-baton)。首次提交可以从复现一个问题、补充一条测试或完善一个示例开始。

## 启动开发环境

在项目根目录先构建一次前端，再启动 Rust 服务。开发用数据库与日常工作台分开。

```sh
(cd web && npm ci && npm run build)
cargo run --locked --bin baton -- --db ./data/dev.db serve --port 3840
```

另开一个终端，在同一项目根目录执行以下命令。

```sh
cd web
npm run dev
```

打开 Vite 显示的本机页面，默认地址为 [http://127.0.0.1:5173](http://127.0.0.1:5173)。开发服务器把 `/api` 请求转给 3840 端口。使用前确认该端口上的服务连接的是开发数据库。发布前先运行 `npm run build`，然后重新执行 Rust 发布构建。静态页面嵌入在发布程序中。

## 从哪里开始

| 目录 | 内容 |
| --- | --- |
| `web/src/App.tsx` | 工作流切换、画布选择、快捷键、运行状态和事件订阅 |
| `web/src/workbench/` | 节点库、搜索、项目列表、控制台和连线逻辑 |
| `web/src/components/` | 节点卡片、属性面板、模板编辑器、阅读器和业务弹窗 |
| `web/src/utils/` | 撤销与重做、自动布局 |
| `crates/baton-schema`、`crates/baton-prompt` | 数据结构、模板变量与渲染 |
| `crates/baton-engine`、`crates/baton-providers` | 工作流调度、路由、模型接入与事件 |
| `crates/baton-sandbox`、`crates/baton-server` | 本地工具、语法检查、API、SQLite 和静态页面 |

## 验证改动

```sh
(cd web && npm test && npm run build && node scripts/notices.cjs --check)
cargo test --workspace --locked
```

替换依赖时同步更新对应锁文件。在 `web` 目录执行 `node scripts/notices.cjs` 可根据安装的生产依赖更新第三方声明。Rust 依赖变化后，可在根目录运行 `cargo fetch --locked`，再使用 Python 3.11 或更新版本执行 `python3 qa/rust_notices.py`，并检查文件开头列出的人工复核项。

改动画布交互后，建议使用新建的模拟工作流检查以下场景。

- 在桌面和窄窗口上打开节点、调整面板宽度、切换弹窗和键盘焦点。
- 多选、复制、删除、撤销、插入节点，再切换工作流，确认草稿与连线仍然正确。
- 跑一次 Mock，检查控制台、审批状态与历史产物。涉及接入源的测试应使用模拟数据。

## 描述问题与变更

报告问题时注明系统、浏览器、版本、复现步骤、实际结果和预期结果。提交界面改动时附同一工作流的对照截图和测试结果。请使用最小化的合成样例，去掉密钥、客户数据、用户名、本地路径和真实附件。不要上传数据库或整个工作目录。

## 制作可分发的构建

在类 Unix 系统中，Rust 编译产物可能包含构建机的绝对路径。以下命令适用于默认 Cargo 目录且路径中没有空格的构建环境。请先完成前端构建。

```sh
RUSTFLAGS="--remap-path-prefix=$HOME=/build --remap-path-prefix=$HOME/.cargo=/cargo --remap-path-prefix=$PWD=/baton" \
  cargo build --release --locked --bin baton
```

发布前检查最终文件和压缩包，不要只检查 Git 工作区。请在空目录解压发布包，运行 `python3 qa/smoke.py`，再启动服务确认页面版本。使用 macOS 预编译包时，脚本会优先验证 `bin/baton`。自行构建的版本位于 `target/release/baton`。

Baton 采用 [MIT 许可证](LICENSE)。打包时保留 `LICENSE` 和 `NOTICE.txt`，并附上相关第三方声明。

制作源码包时排除 `bin/`、`data/`、`target/`、`web/node_modules/`、`web/dist/`、`qa/logs/` 与本地环境配置，保留两份锁文件和测试。分发编译产物时另行核对实际包含的依赖、版权与许可文本。
