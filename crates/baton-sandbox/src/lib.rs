pub mod git_worktree;

use anyhow::{anyhow, Context, Result};
use baton_schema::{SandboxMode, ToolCallMode};
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SandboxResult {
    pub passed: bool,
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
    pub duration_ms: u64,
    pub summary: String,
}

/// Extract the first fenced ```python ... ``` code block from markdown text.
pub fn extract_python_code(text: &str) -> Option<String> {
    let re = Regex::new(r"(?s)```(?:python|py)\s*\n(.*?)```").ok()?;
    re.captures(text)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().trim().to_string())
}

/// Extract the first fenced code block matching any of the given language tags.
pub fn extract_fenced_code(text: &str, langs: &[&str]) -> Option<String> {
    let pattern = format!(r"(?s)```(?:{})\s*\n(.*?)```", langs.join("|"));
    let re = Regex::new(&pattern).ok()?;
    re.captures(text)
        .and_then(|caps| caps.get(1))
        .map(|m| m.as_str().trim().to_string())
}

/// Run a verification check in the local Harness sandbox (Python, LaTeX, Node/TS, Rust, or Shell Command).
pub async fn run_sandbox_extended(
    mode: &SandboxMode,
    input_content: &str,
    explicit_code: &str,
    custom_command: Option<&str>,
    workdir: Option<&str>,
    timeout_secs: u64,
) -> Result<SandboxResult> {
    match mode {
        SandboxMode::LatexSyntaxCheck => Ok(verify_latex_syntax(input_content)),
        SandboxMode::PythonExec => {
            let script = if !explicit_code.trim().is_empty() {
                explicit_code.to_string()
            } else {
                extract_python_code(input_content).ok_or_else(|| {
                    anyhow!("No ```python code block found in upstream output to execute")
                })?
            };
            run_python_script(&script, timeout_secs).await
        }
        SandboxMode::SympyMathVerify => {
            let latex_check = verify_latex_syntax(input_content);
            if let Some(script) = extract_python_code(input_content) {
                let mut py_res = run_python_script(&script, timeout_secs).await?;
                py_res.passed = py_res.passed && latex_check.passed;
                py_res.summary = format!("{}\n{}", latex_check.summary, py_res.summary);
                Ok(py_res)
            } else {
                Ok(latex_check)
            }
        }
        SandboxMode::NodeTsCheck => {
            let (code, lang) = if !explicit_code.trim().is_empty() {
                (explicit_code.to_string(), "auto")
            } else {
                let re = Regex::new(r"(?is)```(tsx|typescript|ts|javascript|jsx|mjs|js)[ \t]*\r?\n(.*?)```")?;
                let m = re.captures(input_content)
                    .ok_or_else(|| anyhow!("No TypeScript or JavaScript code block found"))?;
                let tag = match m[1].to_ascii_lowercase().as_str() {
                    "tsx" | "jsx" => "tsx",
                    "typescript" | "ts" => "ts",
                    _ => "js",
                };
                (m[2].trim().to_string(), tag)
            };
            run_node_ts_check(&code, lang, timeout_secs).await
        }
        SandboxMode::RustCargoCheck => {
            if let Some(dir) = workdir.filter(|s| !s.trim().is_empty()) {
                let cmd_str = custom_command
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or("cargo check");
                run_shell_validation(cmd_str, Some(dir), timeout_secs).await
            } else {
                let code = if !explicit_code.trim().is_empty() {
                    explicit_code.to_string()
                } else {
                    extract_fenced_code(input_content, &["rust", "rs"]).ok_or_else(|| {
                        anyhow!("No ```rust code block found and no workspace directory specified")
                    })?
                };
                run_rustc_snippet_check(&code, timeout_secs).await
            }
        }
        SandboxMode::ShellCommand => {
            let cmd_str = custom_command
                .filter(|s| !s.trim().is_empty())
                .or_else(|| (!explicit_code.trim().is_empty()).then_some(explicit_code.trim()))
                .ok_or_else(|| {
                    anyhow!("ShellCommand sandbox requires `sandbox_command` (e.g. `pytest`, `npm test`, `cargo test`)")
                })?;
            run_shell_validation(cmd_str, workdir, timeout_secs).await
        }
    }
}

/// Backward-compatible wrapper for basic sandbox calls.
pub async fn run_sandbox(
    mode: &SandboxMode,
    input_content: &str,
    explicit_code: &str,
    timeout_secs: u64,
) -> Result<SandboxResult> {
    run_sandbox_extended(mode, input_content, explicit_code, None, None, timeout_secs).await
}

/// Locate the matching compiler shipped with the macOS package, the Docker
/// image, or the source tree. No network lookup is performed.
fn typescript_path() -> Option<std::path::PathBuf> {
    let mut paths = Vec::new();
    if let Ok(exe) = std::env::current_exe() {
        if let Some(bin) = exe.parent() {
            paths.push(bin.join("typescript.cjs"));
            if let Some(root) = bin.parent() {
                paths.push(root.join("web/node_modules/typescript/lib/typescript.js"));
                if root.ends_with("target") {
                    if let Some(project) = root.parent() {
                        paths.push(project.join("bin/typescript.cjs"));
                        paths.push(project.join("web/node_modules/typescript/lib/typescript.js"));
                    }
                }
            }
        }
    }
    #[cfg(debug_assertions)]
    if let Some(root) = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2) {
        paths.push(root.join("bin/typescript.cjs"));
        paths.push(root.join("web/node_modules/typescript/lib/typescript.js"));
    }
    paths.into_iter().find(|p| p.is_file())
}

async fn run_node_ts_check(code: &str, lang: &str, timeout_secs: u64) -> Result<SandboxResult> {
    let start = Instant::now();
    let dir = std::env::temp_dir().join(format!("baton-node-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&dir).await?;
    let file = dir.join("snippet.mjs");
    let compiler = typescript_path();
    let task = async {
        tokio::fs::write(&file, code).await?;
        let mut cmd = Command::new("node");
        cmd.current_dir(&dir).kill_on_drop(true);
        // Preserve execution for JavaScript. For unlabelled snippets use
        // Node's syntax check first, then a real TS/TSX parser if needed.
        let js = match lang {
            "js" => true,
            "auto" => Command::new("node").arg("--check").arg(&file)
                .kill_on_drop(true).output().await?.status.success(),
            _ => false,
        };
        if js {
            cmd.arg(&file);
        } else {
            let ts = compiler.ok_or_else(|| anyhow!(
                "未找到 TypeScript 编译器，未完成语法校验。请保留 bin/typescript.cjs 或安装前端依赖。"
            ))?;
            cmd.arg("-e").arg(include_str!("check_syntax.cjs")).arg(ts).arg(&file).arg(lang);
        }
        let output = cmd.output().await?;
        Ok::<_, anyhow::Error>((output, js))
    };
    let result = tokio::time::timeout(Duration::from_secs(timeout_secs.clamp(2, 60)), task).await;
    let _ = tokio::fs::remove_dir_all(&dir).await;
    let (output, js) = result
        .map_err(|_| anyhow!("Node/TS sandbox timed out after {timeout_secs}s"))?
        .context("Node/TypeScript 校验未能完成")?;
    let exit_code = output.status.code().unwrap_or(-1);
    let passed = output.status.success();
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let duration_ms = start.elapsed().as_millis() as u64;
    let mode = if js { "JavaScript execution" } else { "TypeScript/TSX syntax" };
    let summary = if passed {
        format!("{mode} PASSED ({duration_ms}ms)\n{stdout}")
    } else {
        format!("{mode} FAILED (exit {exit_code}, {duration_ms}ms)\n{stderr}\n{stdout}")
    };
    Ok(SandboxResult { passed, exit_code, stdout, stderr, duration_ms, summary })
}

async fn run_rustc_snippet_check(code: &str, timeout_secs: u64) -> Result<SandboxResult> {
    let start = Instant::now();
    let run_dir = std::env::temp_dir().join(format!("baton-rust-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&run_dir).await?;
    let file_path = run_dir.join("check.rs");
    let wrapped = if code.contains("fn main") {
        code.to_string()
    } else {
        format!("{code}\nfn main() {{}}\n")
    };
    tokio::fs::write(&file_path, wrapped).await?;

    let mut cmd = Command::new("rustc");
    cmd.arg("--crate-type")
        .arg("bin")
        .arg("--emit=metadata")
        .arg("-o")
        .arg(run_dir.join("out.rmeta"))
        .arg(&file_path)
        .current_dir(&run_dir)
        .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(timeout_secs.clamp(5, 60)), cmd.output())
        .await
        .map_err(|_| anyhow!("Rust check timed out after {timeout_secs}s"))??;
    let _ = tokio::fs::remove_dir_all(&run_dir).await;

    let exit_code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let passed = exit_code == 0;
    let duration_ms = start.elapsed().as_millis() as u64;
    let summary = if passed {
        format!("Rust Check PASSED (rustc --emit=metadata exit 0, {duration_ms}ms)")
    } else {
        format!("Rust Check FAILED (exit {exit_code}, {duration_ms}ms)\n{stderr}")
    };
    Ok(SandboxResult { passed, exit_code, stdout, stderr, duration_ms, summary })
}

async fn run_shell_validation(
    command_str: &str,
    workdir: Option<&str>,
    timeout_secs: u64,
) -> Result<SandboxResult> {
    let start = Instant::now();
    #[cfg(target_os = "windows")]
    let mut cmd = {
        let mut c = Command::new("cmd");
        c.args(["/C", command_str]);
        c
    };
    #[cfg(not(target_os = "windows"))]
    let mut cmd = {
        let mut c = Command::new("sh");
        c.args(["-c", command_str]);
        c
    };
    cmd.env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .kill_on_drop(true);
    if let Some(dir) = workdir.filter(|s| !s.trim().is_empty()) {
        cmd.current_dir(dir);
    }
    let output = tokio::time::timeout(Duration::from_secs(timeout_secs.clamp(2, 180)), cmd.output())
        .await
        .map_err(|_| anyhow!("Shell validation timed out after {timeout_secs}s"))??;
    let exit_code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let passed = exit_code == 0;
    let duration_ms = start.elapsed().as_millis() as u64;
    let summary = if passed {
        format!(
            "Shell Validation PASSED (`{command_str}`, exit 0, {duration_ms}ms)\n{}",
            truncate_output(&stdout, 3000)
        )
    } else {
        format!(
            "Shell Validation FAILED (`{command_str}`, exit {exit_code}, {duration_ms}ms)\nSTDERR:\n{}\nSTDOUT:\n{}",
            truncate_output(&stderr, 2000),
            truncate_output(&stdout, 1500)
        )
    };
    Ok(SandboxResult { passed, exit_code, stdout, stderr, duration_ms, summary })
}

fn truncate_output(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_string()
    } else {
        let head: String = s.chars().take(max_chars).collect();
        format!("{head}\n... (truncated)")
    }
}

/// Execute an External Tool / DOI Verifier / Local MCP (stdio JSON-RPC 2.0) node.
pub async fn run_tool_call(
    mode: &ToolCallMode,
    input_content: &str,
    endpoint: Option<&str>,
    method: Option<&str>,
    args_json: Option<&str>,
    mcp_command: Option<&str>,
    mcp_args: &[String],
    mcp_tool_name: Option<&str>,
    timeout_secs: u64,
) -> Result<SandboxResult> {
    let start = Instant::now();
    match mode {
        ToolCallMode::HttpFetch => {
            let url = endpoint
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow!("HttpFetch tool node requires `tool_endpoint` URL"))?;
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(timeout_secs.clamp(3, 60)))
                .build()?;
            let meth = method.unwrap_or("GET").to_uppercase();
            let req = if meth == "POST" {
                let body = args_json.unwrap_or(input_content);
                client.post(url).header("content-type", "application/json").body(body.to_string())
            } else {
                client.get(url)
            };
            let resp = req.send().await.with_context(|| format!("HTTP request failed: {url}"))?;
            let status = resp.status();
            let body = resp.text().await.unwrap_or_default();
            let duration_ms = start.elapsed().as_millis() as u64;
            let passed = status.is_success();
            let summary = format!(
                "HTTP {meth} {url} -> {} ({duration_ms}ms)\n{}",
                status.as_u16(),
                truncate_output(&body, 6000)
            );
            Ok(SandboxResult {
                passed,
                exit_code: if passed { 0 } else { status.as_u16() as i32 },
                stdout: body,
                stderr: if passed { String::new() } else { format!("HTTP {status}") },
                duration_ms,
                summary,
            })
        }
        ToolCallMode::AcademicDoiVerify => {
            let doi_re = Regex::new(r"10\.\d{4,9}/[-._;()/:A-Za-z0-9]+").unwrap();
            let mut dois: Vec<String> = doi_re
                .find_iter(input_content)
                .map(|m| m.as_str().trim_end_matches(&['.', ',', ')', ']'][..]).to_string())
                .collect();
            if let Some(ep) = endpoint.filter(|s| !s.trim().is_empty()) {
                for m in doi_re.find_iter(ep) {
                    dois.push(m.as_str().to_string());
                }
            }
            dois.sort();
            dois.dedup();
            let duration_ms = start.elapsed().as_millis() as u64;
            if dois.is_empty() {
                let summary = "Academic DOI Verifier: 未在输入文本中检测到标准 DOI (10.xxxx/...)，请补充 DOI 或接入 Crossref 查询。".to_string();
                return Ok(SandboxResult {
                    passed: true,
                    exit_code: 0,
                    stdout: json!({"dois_found": 0, "verified": []}).to_string(),
                    stderr: String::new(),
                    duration_ms,
                    summary,
                });
            }
            let client = reqwest::Client::builder()
                .timeout(Duration::from_secs(timeout_secs.clamp(5, 30)))
                .user_agent("Baton-Academic-Verifier/0.1")
                .build()?;
            let mut report = Vec::new();
            for doi in dois.iter().take(10) {
                let url = format!("https://api.crossref.org/works/{doi}");
                match client.get(&url).send().await {
                    Ok(resp) if resp.status().is_success() => {
                        let v: Value = resp.json().await.unwrap_or_default();
                        let title = v["message"]["title"][0].as_str().unwrap_or("(untitled)");
                        let year = v["message"]["issued"]["date-parts"][0][0].as_i64().unwrap_or(0);
                        report.push(json!({"doi": doi, "status": "verified", "title": title, "year": year}));
                    }
                    Ok(resp) => {
                        report.push(json!({"doi": doi, "status": "not_found", "http": resp.status().as_u16()}));
                    }
                    Err(e) => {
                        report.push(json!({"doi": doi, "status": "offline_or_unreachable", "detail": e.to_string()}));
                    }
                }
            }
            let out_json = serde_json::to_string_pretty(&json!({"dois_checked": report.len(), "results": report}))?;
            let duration_ms = start.elapsed().as_millis() as u64;
            Ok(SandboxResult {
                passed: true,
                exit_code: 0,
                stdout: out_json.clone(),
                stderr: String::new(),
                duration_ms,
                summary: format!("Academic DOI Verifier ({} DOIs checked, {duration_ms}ms)\n```json\n{out_json}\n```", report.len()),
            })
        }
        ToolCallMode::McpStdioTool => {
            let bin = mcp_command
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow!("McpStdioTool requires `mcp_command` (e.g. `npx`, `uvx`, or path to local MCP server)"))?;
            let tool_name = mcp_tool_name
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow!("McpStdioTool requires `mcp_tool_name`"))?;
            let tool_args: Value = args_json
                .filter(|s| !s.trim().is_empty())
                .map(|s| serde_json::from_str(s).unwrap_or_else(|_| json!({ "input": s })))
                .unwrap_or_else(|| json!({ "input": input_content }));

            let mut child = build_cross_platform_command(bin, mcp_args)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .with_context(|| format!("Failed to spawn MCP stdio server `{bin}`"))?;

            let mut stdin = child.stdin.take().ok_or_else(|| anyhow!("No MCP stdin"))?;
            let stdout = child.stdout.take().ok_or_else(|| anyhow!("No MCP stdout"))?;
            let mut reader = BufReader::new(stdout);

            let init_msg = json!({
                "jsonrpc": "2.0",
                "id": 1,
                "method": "initialize",
                "params": {
                    "protocolVersion": "2024-11-05",
                    "capabilities": {},
                    "clientInfo": { "name": "baton", "version": env!("CARGO_PKG_VERSION") }
                }
            });
            stdin.write_all(format!("{init_msg}\n").as_bytes()).await?;
            stdin.flush().await?;

            let mut line = String::new();
            let _ = tokio::time::timeout(Duration::from_secs(10), reader.read_line(&mut line)).await;

            let initialized_notif = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
            stdin.write_all(format!("{initialized_notif}\n").as_bytes()).await?;

            let call_msg = json!({
                "jsonrpc": "2.0",
                "id": 2,
                "method": "tools/call",
                "params": {
                    "name": tool_name,
                    "arguments": tool_args
                }
            });
            stdin.write_all(format!("{call_msg}\n").as_bytes()).await?;
            stdin.flush().await?;

            let mut response_json = String::new();
            let deadline = Duration::from_secs(timeout_secs.clamp(5, 60));
            let _ = tokio::time::timeout(deadline, async {
                let mut buf = String::new();
                while reader.read_line(&mut buf).await.unwrap_or(0) > 0 {
                    if let Ok(v) = serde_json::from_str::<Value>(buf.trim()) {
                        if v.get("id").and_then(|x| x.as_i64()) == Some(2) {
                            response_json = serde_json::to_string_pretty(&v).unwrap_or(buf);
                            break;
                        }
                    }
                    buf.clear();
                }
            })
            .await;

            let _ = child.kill().await;
            let duration_ms = start.elapsed().as_millis() as u64;
            let passed = !response_json.is_empty() && !response_json.contains("\"error\"");
            Ok(SandboxResult {
                passed,
                exit_code: if passed { 0 } else { 1 },
                stdout: response_json.clone(),
                stderr: if passed { String::new() } else { "MCP tool call returned error or empty response".into() },
                duration_ms,
                summary: format!("MCP Tool `{tool_name}` via `{bin}` ({duration_ms}ms)\n```json\n{}\n```", if response_json.is_empty() { "{}" } else { &response_json }),
            })
        }
        ToolCallMode::LocalCommand => {
            let cmd_str = endpoint
                .or(mcp_command)
                .filter(|s| !s.trim().is_empty())
                .ok_or_else(|| anyhow!("LocalCommand tool node requires a shell command"))?;
            run_shell_validation(cmd_str, None, timeout_secs).await
        }
    }
}

/// Build a cross-platform `Command`, handling `.cmd`/`.bat` shims (e.g. `npx`, `claude`, `codex`) on Windows.
fn build_cross_platform_command(bin: &str, args: &[String]) -> Command {
    #[cfg(target_os = "windows")]
    {
        if let Some(resolved) = resolve_windows_command_path(bin) {
            let lower = resolved.to_lowercase();
            if lower.ends_with(".cmd") || lower.ends_with(".bat") {
                let mut cmd = Command::new("cmd");
                cmd.arg("/C").arg(&resolved).args(args);
                return cmd;
            }
            let mut cmd = Command::new(&resolved);
            cmd.args(args);
            return cmd;
        }
        let mut cmd = Command::new("cmd");
        cmd.arg("/C").arg(bin).args(args);
        cmd
    }
    #[cfg(not(target_os = "windows"))]
    {
        let mut cmd = Command::new(bin);
        cmd.args(args);
        cmd
    }
}

#[cfg(target_os = "windows")]
fn resolve_windows_command_path(binary: &str) -> Option<String> {
    let direct = std::path::Path::new(binary);
    if direct.is_file() {
        return Some(binary.to_string());
    }
    let path_var = std::env::var_os("PATH")?;
    let exts: Vec<String> = std::env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
        .split(';')
        .map(|s| s.trim().to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    for dir in std::env::split_paths(&path_var) {
        let exact = dir.join(binary);
        if exact.extension().is_some() && exact.is_file() {
            return Some(exact.to_string_lossy().to_string());
        }
        for ext in &exts {
            let cand = dir.join(format!("{binary}{ext}"));
            if cand.is_file() {
                return Some(cand.to_string_lossy().to_string());
            }
        }
    }
    None
}

async fn resolve_python_command() -> (&'static str, Vec<&'static str>) {
    #[cfg(target_os = "windows")]
    let candidates: &[(&str, &[&str])] = &[("python", &[]), ("py", &["-3"]), ("python3", &[])];
    #[cfg(not(target_os = "windows"))]
    let candidates: &[(&str, &[&str])] = &[("python3", &[]), ("python", &[])];

    for (bin, prefix) in candidates {
        let mut probe = Command::new(bin);
        probe.args(*prefix).arg("--version");
        if let Ok(out) = probe.output().await {
            if out.status.success() {
                return (bin, prefix.to_vec());
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        ("python", vec![])
    }
    #[cfg(not(target_os = "windows"))]
    {
        ("python3", vec![])
    }
}

async fn run_python_script(script: &str, timeout_secs: u64) -> Result<SandboxResult> {
    let start = Instant::now();
    let run_dir = std::env::temp_dir().join(format!("baton-sandbox-{}", Uuid::new_v4()));
    tokio::fs::create_dir_all(&run_dir).await?;
    let script_path = run_dir.join("verify.py");
    tokio::fs::write(&script_path, script).await?;

    let (py_bin, py_prefix) = resolve_python_command().await;
    let mut cmd = Command::new(py_bin);
    cmd.args(&py_prefix)
        .arg("-I") // Isolated mode: ignores user site-packages / PYTHONPATH injection
        .arg(&script_path)
        .env("PYTHONUTF8", "1")
        .env("PYTHONIOENCODING", "utf-8")
        .current_dir(&run_dir)
        .kill_on_drop(true);

    let output = tokio::time::timeout(Duration::from_secs(timeout_secs.clamp(2, 60)), cmd.output())
        .await
        .map_err(|_| anyhow!("Sandbox execution timed out after {timeout_secs}s"))??;

    let _ = tokio::fs::remove_dir_all(&run_dir).await;

    let exit_code = output.status.code().unwrap_or(-1);
    let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    let passed = exit_code == 0;
    let duration_ms = start.elapsed().as_millis() as u64;

    let summary = if passed {
        format!(
            "Python Sandbox PASSED (exit 0, {duration_ms}ms)\n```json\n{}\n```",
            if stdout.is_empty() { "(no stdout)" } else { &stdout }
        )
    } else {
        format!(
            "Python Sandbox FAILED (exit {exit_code}, {duration_ms}ms)\nSTDERR:\n{}\nSTDOUT:\n{}",
            stderr, stdout
        )
    };

    Ok(SandboxResult {
        passed,
        exit_code,
        stdout,
        stderr,
        duration_ms,
        summary,
    })
}

/// Pure-Rust LaTeX structural verifier (checks balanced delimiters, braces, and environments).
pub fn verify_latex_syntax(text: &str) -> SandboxResult {
    let start = Instant::now();
    let mut issues = Vec::new();

    // 1. Check display math $$ count is even.
    let dd_count = text.matches("$$").count();
    if dd_count % 2 != 0 {
        issues.push(format!("Unmatched display math delimiter `$$` (count={dd_count})"));
    }

    // 2. Inspect each $$...$$ block for balanced braces and \left / \right pairs.
    let block_re = Regex::new(r"(?s)\$\$(.*?)\$\$").unwrap();
    let mut equation_count = 0usize;
    for (idx, cap) in block_re.captures_iter(text).enumerate() {
        equation_count += 1;
        let expr = &cap[1];
        let mut brace_depth: i32 = 0;
        let mut prev_backslash = false;
        for ch in expr.chars() {
            if !prev_backslash {
                if ch == '{' {
                    brace_depth += 1;
                } else if ch == '}' {
                    brace_depth -= 1;
                    if brace_depth < 0 {
                        issues.push(format!("Equation #{}: unexpected closing `}}`", idx + 1));
                        break;
                    }
                }
            }
            prev_backslash = ch == '\\' && !prev_backslash;
        }
        if brace_depth != 0 {
            issues.push(format!(
                "Equation #{}: unbalanced curly braces (net depth={brace_depth})",
                idx + 1
            ));
        }

        let left_cnt = expr.matches("\\left").count();
        let right_cnt = expr.matches("\\right").count();
        if left_cnt != right_cnt {
            issues.push(format!(
                "Equation #{}: mismatched \\left ({left_cnt}) vs \\right ({right_cnt})",
                idx + 1
            ));
        }
    }

    // Match names in nesting order. Skip escaped commands and comments.
    let env_re = Regex::new(r"\\\\|\\%|%[^\n]*|\\(begin|end)\s*\{([^{}]+)\}").unwrap();
    let mut envs = Vec::new();
    for cap in env_re.captures_iter(text) {
        let (Some(cmd), Some(name)) = (cap.get(1), cap.get(2)) else { continue };
        let name = name.as_str();
        if cmd.as_str() == "begin" {
            envs.push(name);
        } else {
            match envs.pop() {
                Some(open) if open == name => {}
                Some(open) => issues.push(format!("Expected \\end{{{open}}}, found \\end{{{name}}}")),
                None => issues.push(format!("Unexpected \\end{{{name}}}")),
            }
        }
    }
    for name in envs.into_iter().rev() {
        issues.push(format!("Missing \\end{{{name}}}"));
    }

    let passed = issues.is_empty();
    let duration_ms = start.elapsed().as_millis() as u64;
    let summary = if passed {
        format!(
            "LaTeX Verifier PASSED ({equation_count} display equations checked, 0 syntax errors, {duration_ms}ms)"
        )
    } else {
        format!(
            "LaTeX Verifier FAILED ({} issues):\n- {}",
            issues.len(),
            issues.join("\n- ")
        )
    };

    SandboxResult {
        passed,
        exit_code: if passed { 0 } else { 1 },
        stdout: summary.clone(),
        stderr: if passed {
            String::new()
        } else {
            issues.join("; ")
        },
        duration_ms,
        summary,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn parses_typescript_and_tsx_and_executes_javascript() {
        let check = |code, lang| run_node_ts_check(code, lang, 10);
        let ts = check("const title: string = 'ok'", "auto").await.unwrap();
        assert!(ts.passed && ts.stdout.contains("TS syntax checked"), "{ts:?}");
        let bad = check("const title: string = ;", "auto").await.unwrap();
        assert!(!bad.passed && bad.stderr.contains("TS1109"), "{bad:?}");
        let tsx = check("const Title = () => <span>OK</span>", "tsx").await.unwrap();
        assert!(tsx.passed && tsx.stdout.contains("TSX syntax checked"), "{tsx:?}");
        let broken = check("const Title = () => <span>OK</div>", "auto").await.unwrap();
        assert!(!broken.passed && broken.stderr.contains("TS17002"), "{broken:?}");
        let js = check("console.log(21 * 2)", "auto").await.unwrap();
        assert!(js.passed && js.stdout == "42", "{js:?}");
    }

    #[test]
    fn checks_latex_environment_names_and_order() {
        assert!(verify_latex_syntax(r"\begin{align}\begin{split}x\end{split}\end{align}").passed);
        assert!(!verify_latex_syntax(r"\begin{a}\begin{b}\end{a}\end{b}").passed);
        assert!(!verify_latex_syntax(r"\end{a}\begin{a}").passed);
        assert!(verify_latex_syntax("% \\begin{a}\n\\begin{b}x\\end{b}").passed);
    }

    #[test]
    fn verifies_valid_and_broken_latex() {
        let ok = verify_latex_syntax("Equation: $$\\frac{1}{2} \\left(x + 1\\right)$$");
        assert!(ok.passed);

        let bad = verify_latex_syntax("Broken: $$\\frac{1{2} \\left(x$$");
        assert!(!bad.passed);
    }

    #[tokio::test]
    async fn runs_python_sandbox_extract() {
        let md = "Here is code:\n```python\nprint(21 * 2)\n```";
        let res = run_sandbox(&SandboxMode::PythonExec, md, "", 5)
            .await
            .unwrap();
        assert!(res.passed);
        assert_eq!(res.stdout, "42");
    }
}
