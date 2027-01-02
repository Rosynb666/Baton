<p align="center"><a href="README.md">简体中文</a> · <strong>English</strong></p>

# Baton

**Use Codex or Claude Code to edit code in a separate Git worktree, test the changes, and review the diff before applying it to your main checkout.**

Baton is a local workflow canvas that connects CLI agents, test commands, and human approval. Route by test results, or send edits back to a specific step with feedback.

[Download v0.4.3](#download--quick-start) · [Try without an API key](#try-the-git-worktree-demo) · [Build from source](#build-from-source)

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Rosynb666/Baton/main/docs/assets/worktree-review-dark.webp">
  <img src="https://raw.githubusercontent.com/Rosynb666/Baton/main/docs/assets/worktree-review-light.webp" alt="Baton v0.4.3 shows the four-step free-shipping fix after regression tests pass. The inspector displays the shipping.py diff for human review.">
</picture>

[Watch the 30-second v0.4.2 demo (MP4)](https://github.com/Rosynb666/Baton/blob/main/docs/assets/Baton-worktree-demo.mp4) · [View GIF](https://github.com/Rosynb666/Baton/blob/v0.4.2/docs/assets/worktree-demo.gif)

This 30-second recording follows a free-shipping threshold bug from a failing assertion to an approved diff. The workflow applies a fixed patch and runs the regression tests locally.

## Download & Quick Start

Choose the portable build for your operating system and CPU. Extract the archive to a writable folder and run the launcher for your platform.

| Platform | v0.4.3 portable build | Launch |
| :--- | :--- | :--- |
| Windows 10 / 11 · x64 | [ZIP](https://github.com/Rosynb666/Baton/releases/download/v0.4.3/baton-v0.4.3-windows-x86_64.zip) | Double-click `start.bat` or run `.\start.ps1` in PowerShell |
| macOS · Apple Silicon | [tar.gz](https://github.com/Rosynb666/Baton/releases/download/v0.4.3/baton-v0.4.3-macos-arm64.tar.gz) | Open the extracted directory in a terminal and run `./start.sh` |
| Linux · x64 | [tar.gz](https://github.com/Rosynb666/Baton/releases/download/v0.4.3/baton-v0.4.3-linux-x86_64.tar.gz) | Open the extracted directory in a terminal and run `./start.sh` |
| Linux · ARM64 | [tar.gz](https://github.com/Rosynb666/Baton/releases/download/v0.4.3/baton-v0.4.3-linux-arm64.tar.gz) | Open the extracted directory in a terminal and run `./start.sh` |

[GitHub Release](https://github.com/Rosynb666/Baton/releases/tag/v0.4.3) · [SHA-256 checksums](https://github.com/Rosynb666/Baton/releases/download/v0.4.3/SHA256SUMS.txt) · [Changelog](CHANGELOG.md)

The default address is [http://127.0.0.1:3840](http://127.0.0.1:3840/). In a headless or SSH session, the launcher prints the URL. Press <kbd>Ctrl</kbd> + <kbd>C</kbd> to stop the server.

<details>
<summary>Customize the listen address and port</summary>

```bash
# macOS / Linux
PORT=3841 ./start.sh
HOST=0.0.0.0 PORT=3840 BATON_NO_BROWSER=1 ./start.sh
```

```powershell
.\start.ps1 -Port 3841
```

</details>

> [!NOTE]
> Windows packages lack an Authenticode signature, and macOS packages use ad-hoc signing without Apple notarization. Your operating system may ask you to verify the publisher. To upgrade, stop the old instance and back up the full `data/` directory. Pending human approvals are preserved, and interrupted runs are marked as failed.

## Try the Git worktree demo

With Git and Python 3.9+ installed, follow the example to create a disposable Git repository and import the workflow. Baton reproduces the failing test, applies a fixed patch in a separate worktree, and reruns the tests. Open the review node to inspect the diff and either apply it to the example repository or discard it. The demo needs no model API key.

The [step-by-step guide](examples/worktree-review/README_EN.md) also shows how to replace the fixed patch with a local Codex or Claude Code CLI that you have installed and signed into.

## Highlights

- **Approve with feedback**. Inspect per-step outputs, timing, and costs. Add a note when approving, or send the work back to an upstream step and keep revision history.
- **Route on test results**. Choose the next step by exit code, regex, or a JSON field. Set retry limits and a budget for repair loops.
- **Resume from a node**. Rerun after a prompt or code change and reuse eligible cached results.
- **Run locally**. Portable builds include the browser UI, and Baton stores workflows and runs in local SQLite by default. Connect model APIs, local agents, and MCP tools as needed.

## Try the Product Strategy Demo

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Rosynb666/Baton/main/docs/assets/product-strategy-dark.webp">
  <img src="https://raw.githubusercontent.com/Rosynb666/Baton/main/docs/assets/product-strategy-light.webp" alt="Baton’s built-in Product Strategy demo completes with mock models. All five nodes have passed, and the canvas shows the reviewer’s feedback edge.">
</picture>

Experience multi-model orchestration and cache-aware resume in under a minute — **no API keys required**:

1. **Pick the demo flow**: Click the workflow title in the top-left corner and choose **"Product Strategy & Business Analysis"** from the 7 built-in workflows, keeping the default mock provider.
2. **Enter your idea**: Click the input node, swap in your own product pitch (or keep the default prompt), and click **Run Workflow** in the top-right.
3. **Inspect outputs**: Once the footer shows **Completed · `5 / 5`**, click **View Results** — or expand the **Console** to inspect per-node outputs, tokens, and latency.
4. **Test smart resume**: Edit the prototype node's prompt and click **Resume from Node** to see unchanged upstream steps skip via cache while only downstream nodes re-execute.

> [!NOTE]
> Mock models produce demo data for exploring the canvas. To run real models, configure an endpoint in **Providers**, click **Test & Fetch Models**, and assign live models to each node. External providers receive node inputs and may incur API charges.

---

## Nodes & Architecture

```mermaid
flowchart LR
  subgraph Studio["React Flow Local Canvas Studio"]
    A["Task Input / Prompt-to-DAG"] --> B["11 Visual Node Kinds"]
    B --> C["Console · Reader · Cost Analytics"]
  end

  subgraph Engine["Rust Parallel Engine (Axum + Tokio + SQLite)"]
    D["Parallel JoinSet DAG Scheduler"] --> E["BLAKE3 Content-Addressed Cache"]
    E --> F["MiniJinja Prompts & Dialect Translator"]
  end

  subgraph Targets["Models · Sandboxes · Tools · Local Agents"]
    G["Multi-Model APIs / Proxies / A·B Arena"]
    H["Code Sandbox (Python / Node·TS / Rust / LaTeX / Shell)"]
    I["Tools & MCP (HTTP / Crossref DOI / stdio MCP)"]
    J["Local Agent Runbooks (Antigravity / Claude / Codex / DSH)"]
  end

  B -->|REST + SSE| D
  F --> G & H & I & J
  G & H & I & J --> K{"Critic Loop / Human Checkpoint"}
  K -->|Revise & Resume| D
  K -->|Approve & Export| L["REPORT.md · Code ZIP · Agent Runbook"]
```

<details>
<summary><strong>Explore all 11 node kinds &amp; 7 built-in workflows</strong></summary>

### 11 Canvas Node Kinds

| Group | Node Kinds | Capabilities |
| :--- | :--- | :--- |
| **Input & Routing** | `Input` · `Router` · `PromptTemplate` | Multimodal files & local context; domain-based routing; 38 cross-discipline MiniJinja templates |
| **Models & Arena** | `LlmExpert` · `ModelArena` | Assign specialized models or local agents per step; run blind side-by-side A/B comparisons |
| **Execution & Tools** | `CodeSandbox` · `ToolCall` | Run local Python / Node·TS / Rust / LaTeX / Shell checks; invoke HTTP, Crossref DOI & stdio MCP servers |
| **Quality & Control** | `CriticGate` · `HumanCheckpoint` | Structured rubric scoring with automated revision loops; pause for manual approval or desktop handoff |
| **Composition** | `Merge` · `Subflow` | Aggregate parallel branches; box-select nodes and package them into reusable subflows |

### 7 Built-in Workflows

- **Product Strategy & Business Analysis**: Competitive breakdown + PRD + interactive prototype + critic gate
- **Full-Stack Multi-Model Engineering**: Backend architecture + frontend implementation + contract sandbox + review loop
- **AI Agent / RAG Full-Stack Loop**: System design + AI evals + database + frontend + security audit
- **Code Refactoring & Algorithm Optimization**: RCA diagnosis + algorithm tuning + refactoring + benchmark sandbox + ADR doc
- **Scientific Paper End-to-End Pipeline**: Theory modeling + neural/PINN experiments + plots + manuscript drafting + review
- **Automated Research Workflow**: Symbolic derivations + code verification sandbox + paper synthesis + critic loop
- **Smart Domain Router**: Automatic task dispatch across frontend, backend, and research specialist models

</details>

---

## Co-maintain Baton

We are looking for developers interested in long-term co-maintenance of Baton. Start with a feature you use, open an issue with repro steps or ideas in [Issues](https://github.com/Rosynb666/Baton/issues), or submit a PR with tests.

<table>
  <tr>
    <td width="64%" valign="top">
      <p><strong>Great places to start:</strong></p>
      <ul>
        <li><strong>Canvas &amp; UX · React / TypeScript</strong><br>Test wiring, undo/redo, and shortcuts in narrow viewports and add an interaction test for any rough edges.</li>
        <li><strong>Execution Engine · Rust / SQLite</strong><br>Add regression tests covering approval recovery, nested subflows, and BLAKE3 cache invalidation.</li>
        <li><strong>Models &amp; Local Agents</strong><br>Verify model parameter passing, timeout handling, and desktop handoff with mocked transports.</li>
        <li><strong>Cross-Platform QA &amp; Examples</strong><br>Validate startup scripts on fresh environments or share sanitized real-world workflow JSONs.</li>
      </ul>
      <p>
        📖 <a href="CONTRIBUTING.md"><strong>Contributing Guide</strong></a> &nbsp;·&nbsp;
        🛠️ <a href="MAINTENANCE.md"><strong>Maintenance &amp; Packaging</strong></a> &nbsp;·&nbsp;
        🧪 <a href="qa/README.md"><strong>QA &amp; Smoke Tests</strong></a>
      </p>
    </td>
    <td width="36%" align="center" valign="middle">
      <a href="https://raw.githubusercontent.com/Rosynb666/Baton/v0.4.2/docs/assets/qq-group.jpg">
        <img src="https://raw.githubusercontent.com/Rosynb666/Baton/v0.4.2/docs/assets/qq-group.jpg" width="188" alt="Baton Maintainer QQ Group QR Code, Group 375274432">
      </a>
      <br>
      <a href="https://qm.qq.com/q/GjtuJ21ZKK"><strong>Join QQ Group · 375274432</strong></a>
      <br>
      <sub>Click link, scan with QQ, or search ID</sub>
    </td>
  </tr>
</table>

---

## Build from Source

The frontend uses **React 19 + TypeScript + React Flow** and is embedded directly into the single Rust binary, with workflows and history persisted in a local **SQLite** database.

**Prerequisites**: Rust `1.89+`, Node.js `22` or `24`, npm, and native C/C++ build tools. Full test suites also require Python `3.9+` (initial build downloads crate and npm dependencies).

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

Install the Rust MSVC toolchain and the *"Desktop development with C++"* workload in Visual Studio Build Tools, then run:

```powershell
git clone https://github.com/Rosynb666/Baton.git
cd Baton
.\scripts\build-windows.ps1
.\start.ps1
```

</details>

---

## Advanced Usage

<details>
<summary><strong>Reproducing workflows with Local Agents (Antigravity / Claude / Codex / DeepSeek Harness)</strong></summary>

Open **Agent Repro** or **Providers** inside the studio. Choosing **"Generate Package Only"** writes out the Runbook, Manifest, prompts, and standalone workflow snapshot without launching external apps. Expert nodes backed by desktop providers pause for user reply paste-back; automated critic loops and arenas require providers that return outputs directly.

CLI model logs separate *requested* models from tool-selected models. Always configure model IDs supported by your target tool before running.

| Local Agent | Detection & Launch Behavior |
| :--- | :--- |
| **Antigravity / Claude / Codex** | Auto-detects both terminal CLIs (including Windows `.cmd`/`.bat`/`.exe` shims) and desktop apps (macOS `/Applications/*.app`, Windows Start Menu `.lnk` & standard `.exe` paths) |
| **DeepSeek Harness** | Desktop-only mode: detects the app, writes Runbook + Manifest + `PROMPT.txt`, copies the bootstrap prompt to your clipboard, and opens the app & folder — press <kbd>Cmd/Ctrl</kbd> + <kbd>V</kbd> to start |
| **Custom CLI / Desktop App** | Supports arbitrary third-party CLI command templates or local `.app` / `.exe` / `.lnk` targets |

</details>

<details>
<summary><strong>Canvas editing, prompt templates, run history &amp; keyboard shortcuts</strong></summary>

- **Graph Editing**: Drag or add any of the 11 node kinds; double-click empty space to place; click `+` on a standard edge to insert inline (critic feedback edges and subflow boundaries excluded).
- **Prompt Templates**: Type `{{` inside a user prompt for upstream variable autocomplete (`{{ input }}` merges direct upstream outputs; `{{ step_id.output }}` targets a specific step). Includes full-screen editor and 12-version snapshot diffing.
- **Execution**: Supports single-node runs, resume from any node, BLAKE3 caching, human checkpoints, and A/B arenas. Parallel approvals resolve sequentially; nested approvals are completed on the parent subflow node.
- **Local Coding Loop (Git Sandbox & Controlled Auto-Repair)**:
  - **Git worktree and diff review**. Enable Git worktree on a compatible local agent or command node to run it in a separate checkout on a temporary branch. At a human checkpoint, review the diff and choose to apply the patch to your main checkout or discard the temporary worktree.
  - **Resume with Feedback**: Edit upstream drafts directly at checkpoints, attach natural-language review annotations that auto-inject into downstream prompts on approval, or send back to any chosen upstream node with round-by-round history diffing.
  - **Conditional Routing & Dual Circuit Breakers**: Route branches by exit code, regex, or structured JSON fields. Sandbox nodes support bounded auto-repair loops with mandatory **Max Retries** and per-run **Budget Cap** — exceeding either suspends cleanly into human review for approval or cancellation.
- **History & Export**: Switching workflows does not cancel active background runs. Safe-export workflow JSONs (stripping leaked credentials and normalizing host paths to `${WORKSPACE}`), download `REPORT.md` + extracted code ZIP bundles from Run Analytics, or generate local Agent repro bundles.

| Action | macOS | Windows / Linux |
| :--- | :--- | :--- |
| Command palette (nodes, flows & commands) | <kbd>⌘</kbd> + <kbd>K</kbd> | <kbd>Ctrl</kbd> + <kbd>K</kbd> |
| Find node on canvas | <kbd>⌘</kbd> + <kbd>F</kbd> | <kbd>Ctrl</kbd> + <kbd>F</kbd> |
| Save / Run or jump to approval | <kbd>⌘</kbd> + <kbd>S</kbd> / <kbd>⌘</kbd> + <kbd>Enter</kbd> | <kbd>Ctrl</kbd> + <kbd>S</kbd> / <kbd>Ctrl</kbd> + <kbd>Enter</kbd> |
| Duplicate selected nodes | <kbd>⌘</kbd> + <kbd>D</kbd> | <kbd>Ctrl</kbd> + <kbd>D</kbd> |
| Undo / Redo | <kbd>⌘</kbd> + <kbd>Z</kbd> / <kbd>⇧</kbd> + <kbd>⌘</kbd> + <kbd>Z</kbd> | <kbd>Ctrl</kbd> + <kbd>Z</kbd> / <kbd>Ctrl</kbd> + <kbd>Shift</kbd> + <kbd>Z</kbd> |
| Box-select & pack into subflow | Hold <kbd>Shift</kbd> + Drag | Hold <kbd>Shift</kbd> + Drag |
| Shortcut help / Close active panel | <kbd>?</kbd> / <kbd>Esc</kbd> | <kbd>?</kbd> / <kbd>Esc</kbd> |

</details>

<details>
<summary><strong>Headless CLI Mode</strong></summary>

```bash
# List all built-in workflows
./bin/baton --db ./data/baton.db list

# Run a full workflow headlessly without API keys
./bin/baton --db ./data/baton.db run wf-product-strategy --force
```

</details>

---

## Data & Runtime Environment

- **Local Storage**: Data lives in `data/baton.db` by default (configurable via `BATON_DB_PATH` or `--db`). Never run two Baton processes against the same SQLite database simultaneously.
- **Credential Isolation & Safe Export**:
  - Provider API keys and node configurations support `${ENV_VAR}` placeholders (e.g. `${OPENAI_API_KEY}`, `${WORKSPACE}`), resolved only at runtime and never written in plaintext into workflow definitions or run snapshots.
  - Plaintext API keys saved in the UI are stored preferentially in the OS keychain (macOS Keychain / Windows Credential Manager / Linux Secret Service) and referenced in SQLite as `keychain://baton/<provider_id>`, with graceful fallback on headless hosts.
  - Exporting a workflow (via UI **Safe Export JSON** or `baton export`) automatically scans and redacts leaked credentials and normalizes host absolute paths into `${WORKSPACE}` relative variables for safe template sharing.
- **Host Toolchains**: Python, Node, Rust, and external agent nodes require the corresponding host tools. TS/TSX nodes perform syntax validation rather than full project type-checking; JS snippets execute locally. Keep `bin/typescript.cjs` and license files alongside portable binaries.

> [!CAUTION]
> **Security Boundary**: Run Baton only in trusted local environments and keep the default `127.0.0.1` bind address. Code sandboxes, tool nodes, and local agents can access local host resources. Always inspect imported workflow graphs before running them, and strip private inputs or host paths before sharing repro packages.

---

## Activity & Star History

<p align="center">
  <a href="https://github.com/Rosynb666/Baton/stargazers"><img src="https://img.shields.io/github/stars/Rosynb666/Baton?style=flat-square&color=0EA5E9&label=Stars" alt="GitHub Stars"></a>
  <a href="https://github.com/Rosynb666/Baton/network/members"><img src="https://img.shields.io/github/forks/Rosynb666/Baton?style=flat-square&color=3B82F6&label=Forks" alt="GitHub Forks"></a>
  <a href="https://github.com/Rosynb666/Baton/issues"><img src="https://img.shields.io/github/issues/Rosynb666/Baton?style=flat-square&color=7C3AED&label=Issues" alt="Open Issues"></a>
  <a href="https://github.com/Rosynb666/Baton/commits/main"><img src="https://img.shields.io/github/commit-activity/m/Rosynb666/Baton?style=flat-square&color=EC4899&label=Commits" alt="Commit Activity"></a>
</p>

<p align="center">
  <a href="https://star-history.com/#Rosynb666/Baton&Date">
    <picture>
      <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=Rosynb666/Baton&type=Date&theme=dark">
      <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=Rosynb666/Baton&type=Date">
      <img alt="Baton Star History Chart" src="https://api.star-history.com/svg?repos=Rosynb666/Baton&type=Date" width="100%">
    </picture>
  </a>
</p>

---

## License & Third-Party Notices

Baton is licensed under the **[MIT License](LICENSE)** — free to use, modify, distribute, and use commercially with attribution preserved.

Third-party components follow their respective licenses: [Frontend Notices](web/THIRD_PARTY_NOTICES.txt) · [Rust Notices](THIRD_PARTY_RUST.txt) · [Additional Attribution](NOTICE.txt).

<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/Rosynb666/Baton/v0.4.2/docs/assets/divider-dark.svg">
    <img src="https://raw.githubusercontent.com/Rosynb666/Baton/v0.4.2/docs/assets/divider-light.svg" width="100%" alt="">
  </picture>
</p>

<p align="center">
  <a href="https://github.com/Rosynb666/Baton/releases/latest">Latest Release</a> &nbsp;·&nbsp;
  <a href="https://github.com/Rosynb666/Baton/issues">Issues</a> &nbsp;·&nbsp;
  <a href="CONTRIBUTING.md">Contribute</a> &nbsp;·&nbsp;
  <a href="https://github.com/Rosynb666">Maintainer Rosy</a>
</p>
