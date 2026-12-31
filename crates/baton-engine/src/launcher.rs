use crate::HarnessEngine;
use anyhow::Result;
use chrono::Utc;
use baton_schema::{
    AgentCliStatus, AgentHarnessKind, AgentLaunchMode, AgentSurface, DomainModelBinding,
    InstalledDesktopApp, LaunchAgentRequest, LaunchAgentResponse, ModelRoutingProfile, NodeKind,
    NodeModelReplacement, ProviderConfig, WorkflowGraph, WorkflowNode,
};
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

/// Detect installed external Agent CLI binaries AND Desktop applications on the host OS.
pub fn detect_agent_clis() -> Vec<AgentCliStatus> {
    struct AgentSpec {
        kind: AgentHarnessKind,
        id: &'static str,
        name: &'static str,
        surface: AgentSurface,
        binary: &'static str,
        desktop_candidates: &'static [&'static str],
        description: &'static str,
        cli_template: &'static str,
        desktop_template: &'static str,
    }

    #[cfg(target_os = "windows")]
    let custom_shell_bin = "cmd";
    #[cfg(not(target_os = "windows"))]
    let custom_shell_bin = "sh";

    #[cfg(target_os = "windows")]
    let (ag_desk_tpl, cl_desk_tpl, cx_desk_tpl, ds_desk_tpl, cu_desk_tpl) = (
        "cmd /C start \"\" \"Antigravity\" \"{{bundle_dir}}\"",
        "cmd /C start \"\" \"Claude\" \"{{bundle_dir}}\"",
        "cmd /C start \"\" \"Codex\" \"{{bundle_dir}}\"",
        "cmd /C start \"\" \"DeepSeek Harness\" \"{{bundle_dir}}\"",
        "cmd /C start \"\" \"{{desktop_app}}\" \"{{bundle_dir}}\"",
    );
    #[cfg(not(target_os = "windows"))]
    let (ag_desk_tpl, cl_desk_tpl, cx_desk_tpl, ds_desk_tpl, cu_desk_tpl) = (
        "open -a \"Antigravity\" \"{{bundle_dir}}\"",
        "open -a \"Claude\" \"{{bundle_dir}}\"",
        "open -a \"Codex\" \"{{bundle_dir}}\"",
        "open -a \"DeepSeek Harness\" \"{{bundle_dir}}\"",
        "open -a \"{{desktop_app}}\" \"{{bundle_dir}}\"",
    );

    let specs = vec![
        AgentSpec {
            kind: AgentHarnessKind::Antigravity,
            id: "antigravity",
            name: "Antigravity (反重力 CLI / 桌面端)",
            surface: AgentSurface::CliAndDesktop,
            binary: "agy",
            desktop_candidates: &["Antigravity", "Antigravity Tools"],
            description: "支持反重力终端 CLI 与桌面端 App，天然支持 Gemini/Claude/多模型协作与沙盒验证",
            cli_template: "agy --prompt \"Read {{runbook}} and execute every workflow step with the mapped models.\"",
            desktop_template: ag_desk_tpl,
        },
        AgentSpec {
            kind: AgentHarnessKind::ClaudeCode,
            id: "claude-code",
            name: "Claude (Code CLI / 桌面端)",
            surface: AgentSurface::CliAndDesktop,
            binary: "claude",
            desktop_candidates: &["Claude", "Claude Desktop"],
            description: "Anthropic 终端 Claude Code 与 Claude 桌面端，擅长前端工程、复杂重构与多文件协同",
            cli_template: "claude -p \"Read {{runbook}} and reproduce the workflow steps strictly.\"",
            desktop_template: cl_desk_tpl,
        },
        AgentSpec {
            kind: AgentHarnessKind::Codex,
            id: "codex",
            name: "OpenAI Codex (CLI / 桌面端)",
            surface: AgentSurface::CliAndDesktop,
            binary: "codex",
            desktop_candidates: &["Codex", "Codex Desktop"],
            description: "OpenAI 编码 Agent（支持终端 CLI 与 Codex 桌面端），擅长后端架构、算法实现与自动化测试",
            cli_template: "codex exec \"Read {{runbook}} and execute the workflow specification.\"",
            desktop_template: cx_desk_tpl,
        },
        AgentSpec {
            kind: AgentHarnessKind::DeepseekHarness,
            id: "deepseek-harness",
            name: "DeepSeek Harness (桌面端)",
            surface: AgentSurface::Desktop,
            binary: "",
            desktop_candidates: &["DeepSeek Harness", "DeepSeek", "DeepSeek Desktop"],
            description: "DeepSeek Harness 桌面端 Agent（仅桌面端，无终端 CLI），自动拉起 App、打开复现包并复制启动提示词到剪贴板",
            cli_template: "",
            desktop_template: ds_desk_tpl,
        },
        AgentSpec {
            kind: AgentHarnessKind::CustomCli,
            id: "custom-cli",
            name: "自定义 Agent CLI (终端)",
            surface: AgentSurface::Cli,
            binary: custom_shell_bin,
            desktop_candidates: &[],
            description: "任意自定义终端脚本 / 自建 CLI Agent 启动命令（支持 {{runbook}} 与 {{manifest}} 变量）",
            cli_template: "your-agent-cli --runbook {{runbook}} --manifest {{manifest}}",
            desktop_template: "",
        },
        AgentSpec {
            kind: AgentHarnessKind::CustomDesktop,
            id: "custom-desktop",
            name: "自定义 Agent Desktop (桌面端)",
            surface: AgentSurface::Desktop,
            binary: "",
            desktop_candidates: &["Cursor", "Windsurf", "Gemini", "Zed"],
            description: "拉起任意本机已安装的桌面端 AI 应用（如 Cursor / Windsurf / Gemini / 自研 .app / .exe），自动复制复现提示词",
            cli_template: "",
            desktop_template: cu_desk_tpl,
        },
    ];

    specs
        .into_iter()
        .map(|spec| {
            let cli_resolved = if spec.binary.is_empty() {
                None
            } else {
                resolve_binary_in_path(spec.binary)
            };
            let desktop_resolved = if spec.desktop_candidates.is_empty() {
                None
            } else {
                resolve_desktop_app(spec.desktop_candidates)
            };
            let cli_installed = cli_resolved.is_some();
            let desktop_installed = desktop_resolved.is_some();
            let desktop_app_name = desktop_resolved
                .as_deref()
                .and_then(|p| Path::new(p).file_stem().and_then(|s| s.to_str()))
                .map(String::from)
                .or_else(|| spec.desktop_candidates.first().map(|s| (*s).to_string()));
            let installed = cli_installed || desktop_installed;
            let primary_path = match spec.surface {
                AgentSurface::Desktop => desktop_resolved.clone(),
                AgentSurface::Cli => cli_resolved.clone(),
                AgentSurface::CliAndDesktop => cli_resolved.clone().or_else(|| desktop_resolved.clone()),
            };
            AgentCliStatus {
                kind: spec.kind,
                id: spec.id.into(),
                name: spec.name.into(),
                surface: spec.surface,
                binary: spec.binary.into(),
                installed,
                resolved_path: primary_path,
                cli_installed,
                desktop_app_name,
                desktop_installed,
                desktop_app_path: desktop_resolved,
                description: spec.description.into(),
                default_launch_template: spec.cli_template.into(),
                default_desktop_launch_template: spec.desktop_template.into(),
            }
        })
        .collect()
}

/// Scan host Applications / Start Menu folders to list available desktop apps (AI/Agent apps sorted first).
pub fn list_installed_desktop_apps() -> Vec<InstalledDesktopApp> {
    let mut apps = Vec::new();
    let mut seen_names = HashSet::new();

    #[cfg(target_os = "windows")]
    let max_depth = 2usize;
    #[cfg(not(target_os = "windows"))]
    let max_depth = 0usize;

    fn collect_dir(
        dir: &Path,
        #[cfg_attr(not(target_os = "windows"), allow(unused_variables))] depth: usize,
        apps: &mut Vec<InstalledDesktopApp>,
        seen_names: &mut HashSet<String>,
    ) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            #[cfg(target_os = "macos")]
            {
                if path.extension().and_then(|e| e.to_str()) != Some("app") {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let path_str = path.to_string_lossy().to_string();
                if seen_names.insert(path_str.clone()) {
                    apps.push(InstalledDesktopApp {
                        name: stem.to_string(),
                        path: path_str,
                        is_ai_agent: is_likely_ai_desktop_app(stem),
                    });
                }
            }
            #[cfg(target_os = "windows")]
            {
                if path.is_dir() {
                    if depth > 0 {
                        collect_dir(&path, depth - 1, apps, seen_names);
                    }
                    continue;
                }
                let is_launchable = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk") || e.eq_ignore_ascii_case("exe"));
                if !is_launchable {
                    continue;
                }
                let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
                    continue;
                };
                let lower = stem.to_lowercase();
                if lower.contains("uninstall") || lower.contains("update") || lower.contains("setup") {
                    continue;
                }
                let is_ai = is_likely_ai_desktop_app(stem);
                // On Windows, keep all Start Menu `.lnk` shortcuts plus AI-related `.exe` binaries.
                let is_lnk = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("lnk"));
                if (is_lnk || is_ai) && seen_names.insert(normalize_app_name(stem)) {
                    apps.push(InstalledDesktopApp {
                        name: stem.to_string(),
                        path: path.to_string_lossy().to_string(),
                        is_ai_agent: is_ai,
                    });
                }
            }
            #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
            {
                let _ = depth;
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    let path_str = path.to_string_lossy().to_string();
                    if is_likely_ai_desktop_app(stem) && seen_names.insert(path_str.clone()) {
                        apps.push(InstalledDesktopApp {
                            name: stem.to_string(),
                            path: path_str,
                            is_ai_agent: true,
                        });
                    }
                }
            }
        }
    }

    for dir in desktop_search_dirs() {
        collect_dir(&dir, max_depth, &mut apps, &mut seen_names);
    }

    apps.sort_by(|a, b| {
        b.is_ai_agent
            .cmp(&a.is_ai_agent)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    apps
}

fn is_likely_ai_desktop_app(name: &str) -> bool {
    let lower = name.to_lowercase();
    [
        "deepseek",
        "antigravity",
        "claude",
        "codex",
        "gemini",
        "chatgpt",
        "openai",
        "cursor",
        "windsurf",
        "trae",
        "zed",
        "kiro",
        "cline",
        "aider",
        "harness",
        "agent",
        "code",
    ]
    .iter()
    .any(|kw| lower.contains(kw))
}

fn desktop_search_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/Applications"));
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join("Applications"));
        }
        dirs.push(PathBuf::from("/System/Applications"));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
        }
        if let Some(progdata) = std::env::var_os("PROGRAMDATA") {
            dirs.push(PathBuf::from(progdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local_pb = PathBuf::from(local);
            dirs.push(local_pb.join("Programs"));
            dirs.push(local_pb);
        }
        if let Some(pf) = std::env::var_os("PROGRAMFILES") {
            dirs.push(PathBuf::from(pf));
        }
        if let Some(pf86) = std::env::var_os("PROGRAMFILES(X86)") {
            dirs.push(PathBuf::from(pf86));
        }
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        dirs.push(PathBuf::from("/usr/share/applications"));
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(PathBuf::from(home).join(".local/share/applications"));
        }
    }
    dirs
}

/// Resolve a Desktop app name or path on macOS / Windows / Linux.
pub fn resolve_desktop_app(candidates: &[&str]) -> Option<String> {
    let search_dirs = desktop_search_dirs();

    #[cfg(target_os = "windows")]
    let max_depth = 2usize;
    #[cfg(not(target_os = "windows"))]
    let max_depth = 0usize;

    fn search_nested(dir: &Path, target_norm: &str, depth: usize) -> Option<String> {
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            #[cfg(target_os = "windows")]
            let is_launchable = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("exe") || e.eq_ignore_ascii_case("lnk"));
            #[cfg(target_os = "macos")]
            let is_launchable = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("app"));
            #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
            let is_launchable = true;

            if is_launchable {
                if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
                    if normalize_app_name(stem) == target_norm {
                        return Some(path.to_string_lossy().to_string());
                    }
                }
            }
            if depth > 0 && path.is_dir() {
                if let Some(found) = search_nested(&path, target_norm, depth - 1) {
                    return Some(found);
                }
            }
        }
        None
    }

    for raw in candidates {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            continue;
        }
        let direct = Path::new(trimmed);
        if direct.exists() {
            return Some(direct.to_string_lossy().to_string());
        }

        let target_norm = normalize_app_name(trimmed);
        for dir in &search_dirs {
            #[cfg(target_os = "macos")]
            {
                let exact = dir.join(if trimmed.ends_with(".app") {
                    trimmed.to_string()
                } else {
                    format!("{trimmed}.app")
                });
                if exact.exists() {
                    return Some(exact.to_string_lossy().to_string());
                }
            }
            if let Some(found) = search_nested(dir, &target_norm, max_depth) {
                return Some(found);
            }
        }
    }
    None
}

fn normalize_app_name(name: &str) -> String {
    let lower = name.trim().to_lowercase();
    let stripped = lower
        .strip_suffix(".app")
        .or_else(|| lower.strip_suffix(".exe"))
        .or_else(|| lower.strip_suffix(".lnk"))
        .unwrap_or(&lower);
    stripped
        .chars()
        .filter(|c| c.is_ascii_alphanumeric())
        .collect()
}

#[cfg(target_os = "windows")]
fn resolve_binary_in_path(binary: &str) -> Option<String> {
    baton_providers::resolve_windows_cli_path(binary)
}

#[cfg(not(target_os = "windows"))]
fn resolve_binary_in_path(binary: &str) -> Option<String> {
    if binary.trim().is_empty() { return None; }
    let direct = Path::new(binary);
    if direct.is_file() {
        return Some(direct.to_string_lossy().into_owned());
    }
    std::env::split_paths(&std::env::var_os("PATH")?)
        .map(|dir| dir.join(binary))
        .find(|candidate| candidate.is_file())
        .map(|p| p.to_string_lossy().into_owned())
}

/// Strip Windows extended-length UNC prefix (`\\?\`) produced by `canonicalize()`.
fn clean_canonical_path(path: PathBuf) -> PathBuf {
    #[cfg(target_os = "windows")]
    {
        let s = path.to_string_lossy();
        if let Some(stripped) = s.strip_prefix(r"\\?\") {
            return PathBuf::from(stripped);
        }
    }
    path
}

/// Automatically replace every LLM / Critic node's provider, model (and optionally context dialect)
/// according to a `ModelRoutingProfile` based on `domain_tag` + semantic label hints.
pub fn apply_routing_profile(
    workflow: &WorkflowGraph,
    profile: &ModelRoutingProfile,
    update_context_dialect: bool,
) -> (WorkflowGraph, Vec<NodeModelReplacement>) {
    let mut updated = workflow.clone();
    updated.updated_at = Utc::now();
    let mut replacements = Vec::new();

    for node in &mut updated.nodes {
        if !matches!(node.kind, NodeKind::LlmExpert | NodeKind::CriticGate) {
            continue;
        }
        let Some(binding) = match_domain_binding(node, profile) else {
            continue;
        };

        let old_provider = node.config.provider_id.clone();
        let old_model = node.config.model.clone();
        let mut dialect_updated = false;

        node.config.provider_id = Some(binding.provider_id.clone());
        node.config.model = Some(binding.model.clone());
        if update_context_dialect {
            if let Some(d) = &binding.preferred_dialect {
                if node.config.context_dialect != *d {
                    node.config.context_dialect = d.clone();
                    dialect_updated = true;
                }
            }
        }

        replacements.push(NodeModelReplacement {
            node_id: node.id.clone(),
            node_label: node.label.clone(),
            domain_tag: if node.domain_tag.is_empty() {
                binding.domain_tag.clone()
            } else {
                node.domain_tag.clone()
            },
            old_provider_id: old_provider,
            old_model,
            new_provider_id: binding.provider_id.clone(),
            new_model: binding.model.clone(),
            dialect_updated,
        });
    }

    (updated, replacements)
}

fn match_domain_binding<'a>(
    node: &WorkflowNode,
    profile: &'a ModelRoutingProfile,
) -> Option<&'a DomainModelBinding> {
    let tag = node.domain_tag.trim().to_lowercase();
    let label = node.label.to_lowercase();

    // 1. Exact domain_tag match.
    if !tag.is_empty() {
        if let Some(b) = profile
            .bindings
            .iter()
            .find(|b| b.domain_tag.to_lowercase() == tag)
        {
            return Some(b);
        }
    }

    // 2. Semantic keyword match against tag + label (handles Chinese & English labels).
    let combined = format!("{tag} {label}");
    let inferred_tag = if combined.contains("frontend") || combined.contains("前端") || combined.contains("ui") || combined.contains("react") {
        Some("frontend")
    } else if combined.contains("backend") || combined.contains("后端") || combined.contains("api") || combined.contains("server") || combined.contains("database") {
        Some("backend")
    } else if combined.contains("paper") || combined.contains("论文") || combined.contains("writing") || combined.contains("综述") || combined.contains("润色") {
        Some("paper")
    } else if combined.contains("math") || combined.contains("数学") || combined.contains("公式") || combined.contains("证明") {
        Some("math")
    } else if combined.contains("critic") || combined.contains("review") || combined.contains("审稿") || combined.contains("审查") || node.kind == NodeKind::CriticGate {
        Some("critic")
    } else if combined.contains("architecture") || combined.contains("架构") || combined.contains("拆解") {
        Some("architecture")
    } else if combined.contains("code") || combined.contains("代码") || combined.contains("实验") {
        Some("code")
    } else {
        None
    };

    if let Some(inferred) = inferred_tag {
        if let Some(b) = profile
            .bindings
            .iter()
            .find(|b| b.domain_tag.to_lowercase() == inferred)
        {
            return Some(b);
        }
    }

    profile.default_binding.as_ref().or_else(|| profile.bindings.first())
}

/// Generate a reproducible Agent Runbook + Manifest bundle (with auto-substituted step models),
/// and optionally launch the local external Agent CLI immediately.
pub async fn launch_or_export_agent(
    workflow: &WorkflowGraph,
    providers: &HashMap<String, ProviderConfig>,
    profile: Option<&ModelRoutingProfile>,
    req: &LaunchAgentRequest,
) -> Result<LaunchAgentResponse> {
    launch_or_export_at(workflow, providers, profile, req, None).await
}

/// Use the actual listening address supplied by the server. Library-only exports
/// have no known service endpoint and always include a standalone graph.
pub async fn launch_or_export_at(
    workflow: &WorkflowGraph,
    providers: &HashMap<String, ProviderConfig>,
    profile: Option<&ModelRoutingProfile>,
    req: &LaunchAgentRequest,
    address: Option<std::net::SocketAddr>,
) -> Result<LaunchAgentResponse> {
    let (resolved_wf, replacements) = match profile {
        Some(p) => apply_routing_profile(workflow, p, true),
        None => (workflow.clone(), Vec::new()),
    };

    let order = HarnessEngine::topo_sort(&resolved_wf)?;
    let node_map: HashMap<String, &WorkflowNode> =
        resolved_wf.nodes.iter().map(|n| (n.id.clone(), n)).collect();

    let launch_id = format!("launch-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    let agent_slug = agent_slug(&req.agent);
    let base_dir = req
        .workspace_dir
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("./data/agent-bundles"));
    let bundle_dir = base_dir.join(format!("{}-{agent_slug}-{launch_id}", resolved_wf.id));
    tokio::fs::create_dir_all(&bundle_dir).await?;
    // The child process changes its working directory to this bundle.
    let bundle_dir = clean_canonical_path(tokio::fs::canonicalize(&bundle_dir).await?);

    let runbook_filename = match req.agent {
        AgentHarnessKind::ClaudeCode => "CLAUDE_RUNBOOK.md",
        AgentHarnessKind::Codex => "AGENTS_RUNBOOK.md",
        AgentHarnessKind::Antigravity => "ANTIGRAVITY_RUNBOOK.md",
        AgentHarnessKind::DeepseekHarness => "DEEPSEEK_RUNBOOK.md",
        AgentHarnessKind::CustomCli | AgentHarnessKind::CustomDesktop => "AGENT_RUNBOOK.md",
    };

    let runbook_path = bundle_dir.join(runbook_filename);
    let manifest_path = bundle_dir.join("workflow-manifest.json");
    let prompt_path = bundle_dir.join("PROMPT.txt");

    let status_entry = detect_agent_clis().into_iter().find(|a| a.kind == req.agent);
    let effective_mode = resolve_effective_launch_mode(&req.agent, &req.launch_mode, status_entry.as_ref());
    let replay_url = address.map(|addr| format!("http://{addr}/api/runs/replay"));
    let runbook_md = build_runbook_markdown(
        &resolved_wf, &order, &node_map, providers, &req.agent, &replacements, replay_url.as_deref(),
    );
    let prompt_msg = format!(
        "Read {} and {}. Reproduce this multi-model Baton workflow step by step, respecting each step's assigned model/domain contract, guardrails, and verification checks.",
        runbook_path.display(),
        manifest_path.display()
    );
    // Preserve the JSON number representation used for HTTP and CLI exports.
    // json!(graph) alone can widen f32 temperatures before writing them.
    let snapshot_bytes = serde_json::to_vec_pretty(&resolved_wf)?;
    let snapshot: serde_json::Value = serde_json::from_slice(&snapshot_bytes)?;
    let manifest_json = json!({
        "launch_id": launch_id,
        "generated_at": Utc::now(),
        "target_agent": req.agent,
        "launch_mode": effective_mode,
        "requested_launch_mode": req.launch_mode,
        "routing_profile_id": profile.map(|p| &p.id),
        "workflow": snapshot,
        "execution_order": order,
        "replacements_applied": replacements,
        "harness_api_replay": replay_url.map(|url| format!("POST {url}")),
        "harness_api_body_file": "workflow-manifest.json",
        "snapshot_file": "workflow.baton.json",
    });

    tokio::fs::write(bundle_dir.join("workflow.baton.json"), snapshot_bytes).await?;
    tokio::fs::write(&runbook_path, &runbook_md).await?;
    tokio::fs::write(&manifest_path, serde_json::to_string_pretty(&manifest_json)?).await?;
    tokio::fs::write(&prompt_path, &prompt_msg).await?;

    let mut executed = false;
    let mut execution_status = "bundle_ready".to_string();
    let mut stdout_preview = String::new();
    let mut stderr_preview = String::new();
    let mut clipboard_copied = false;
    let mut desktop_app_path: Option<String> = None;
    let launch_command: String;

    if effective_mode == AgentLaunchMode::Desktop {
        let requested_app = req
            .desktop_app
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty());
        let resolved_app = if let Some(custom) = requested_app {
            resolve_desktop_app(&[custom])
        } else {
            status_entry.as_ref().and_then(|s| s.desktop_app_path.clone())
        };
        let app_target = resolved_app
            .clone()
            .or_else(|| requested_app.map(String::from))
            .or_else(|| status_entry.as_ref().and_then(|s| s.desktop_app_name.clone()))
            .unwrap_or_else(|| "DeepSeek Harness".into());
        desktop_app_path = resolved_app.clone();

        launch_command = build_desktop_launch_command(&app_target, &bundle_dir, &runbook_path);

        if req.execute_now {
            if resolved_app.is_none() && requested_app.is_none() {
                execution_status = format!(
                    "desktop_app_not_found: 未在本机应用目录检测到桌面端 `{app_target}`，已生成复现包{}，可在下方手动指定应用路径（.app / .exe / .lnk）或复制启动命令。",
                    if clipboard_copied { "并已将提示词写入剪贴板" } else { "" }
                );
            } else {
                #[cfg(target_os = "macos")]
                let paste_key = "Cmd+V";
                #[cfg(not(target_os = "macos"))]
                let paste_key = "Ctrl+V";
                match spawn_desktop_app(&app_target, &bundle_dir).await {
                    Ok(()) => {
                        executed = true;
                        clipboard_copied = copy_to_clipboard(&prompt_msg).await;
                        execution_status = if clipboard_copied {
                            format!(
                                "desktop_launched: 已拉起桌面端 `{app_target}` 并复制启动提示词到剪贴板，切到窗口按 {paste_key} 即可执行复现。"
                            )
                        } else {
                            format!(
                                "desktop_launched: 已拉起桌面端 `{app_target}` 并打开复现包目录，请复制 PROMPT.txt 粘贴执行。"
                            )
                        };
                        stdout_preview = format!(
                            "已启动桌面应用: {app_target}\n复现包目录: {}\n提示词文件: {}\n{}",
                            bundle_dir.display(),
                            prompt_path.display(),
                            if clipboard_copied {
                                format!("剪贴板状态: 已自动写入启动提示词（可直接 {paste_key} 粘贴）")
                            } else {
                                "剪贴板状态: 未写入（请手动复制下方启动提示词）".into()
                            }
                        );
                    }
                    Err(e) => {
                        execution_status = format!("desktop_launch_error: 无法拉起桌面端 `{app_target}` ({e})");
                        stderr_preview = e.to_string();
                    }
                }
            }
        }
    } else {
        let (binary, args, cmd_str) = build_launch_command(
            &req.agent,
            &runbook_path,
            &manifest_path,
            if req.agent == AgentHarnessKind::CustomCli { req.custom_command.as_deref() } else { None },
        );
        launch_command = cmd_str;

        if req.execute_now {
            if let Some(resolved_bin) = resolve_binary_in_path(&binary) {
                #[cfg(target_os = "windows")]
                let mut cmd = {
                    let lower = resolved_bin.to_lowercase();
                    if req.agent == AgentHarnessKind::CustomCli && binary == "cmd" {
                        // cmd.exe parses a command string, not a C runtime argv.
                        // /S removes the outer quotes and keeps quoted paths intact.
                        let mut c = Command::new(&resolved_bin);
                        c.args(["/D", "/S", "/C"]).raw_arg(format!(r#""{launch_command}""#));
                        c
                    } else if lower.ends_with(".cmd") || lower.ends_with(".bat") {
                        let mut c = Command::new("cmd");
                        c.arg("/C").arg(&resolved_bin).args(&args);
                        c
                    } else {
                        let mut c = Command::new(&resolved_bin);
                        c.args(&args);
                        c
                    }
                };
                #[cfg(not(target_os = "windows"))]
                let mut cmd = {
                    let mut c = Command::new(&resolved_bin);
                    c.args(&args);
                    c
                };
                cmd.current_dir(&bundle_dir).kill_on_drop(true);
                match tokio::time::timeout(Duration::from_secs(90), cmd.output()).await {
                    Ok(Ok(out)) => {
                        executed = true;
                        stdout_preview = String::from_utf8_lossy(&out.stdout)
                            .chars()
                            .take(3000)
                            .collect();
                        stderr_preview = String::from_utf8_lossy(&out.stderr)
                            .chars()
                            .take(1500)
                            .collect();
                        execution_status = if out.status.success() {
                            "completed".into()
                        } else {
                            format!("exited_with_code_{}", out.status.code().unwrap_or(-1))
                        };
                    }
                    Ok(Err(e)) => {
                        execution_status = format!("spawn_error: {e}");
                    }
                    Err(_) => {
                        execution_status =
                            "timeout_after_90s: 已请求终止超时的 CLI 进程。请检查运行状态后再决定是否重试。".into();
                    }
                }
            } else {
                execution_status = format!(
                    "binary_not_found: 未在 PATH 检测到 `{binary}`，已生成完整复现包，可切换为「桌面端 Desktop」拉起或复制下方启动命令。"
                );
            }
        }
    }

    Ok(LaunchAgentResponse {
        launch_id,
        agent: req.agent.clone(),
        launch_mode_used: effective_mode,
        bundle_dir: bundle_dir.to_string_lossy().to_string(),
        runbook_path: runbook_path.to_string_lossy().to_string(),
        manifest_path: manifest_path.to_string_lossy().to_string(),
        prompt_path: Some(prompt_path.to_string_lossy().to_string()),
        desktop_app_path,
        clipboard_copied,
        launch_command,
        runbook_markdown: runbook_md,
        replacements_applied: replacements,
        executed,
        execution_status,
        stdout_preview,
        stderr_preview,
    })
}

fn resolve_effective_launch_mode(
    agent: &AgentHarnessKind,
    requested: &AgentLaunchMode,
    status: Option<&AgentCliStatus>,
) -> AgentLaunchMode {
    // Ignore stale fields from older clients. A custom command is meaningful
    // only for the dedicated CustomCli card.
    match agent {
        AgentHarnessKind::DeepseekHarness | AgentHarnessKind::CustomDesktop => {
            return AgentLaunchMode::Desktop;
        }
        AgentHarnessKind::CustomCli => return AgentLaunchMode::Cli,
        _ => {}
    }
    match requested {
        AgentLaunchMode::Cli => AgentLaunchMode::Cli,
        AgentLaunchMode::Desktop => AgentLaunchMode::Desktop,
        AgentLaunchMode::Auto => {
            if let Some(st) = status {
                if st.cli_installed {
                    return AgentLaunchMode::Cli;
                }
                if st.desktop_installed {
                    return AgentLaunchMode::Desktop;
                }
            }
            AgentLaunchMode::Cli
        }
    }
}

fn build_desktop_launch_command(app_target: &str, bundle_dir: &Path, runbook_path: &Path) -> String {
    #[cfg(target_os = "macos")]
    {
        let _ = runbook_path;
        format!("open -a \"{app_target}\" \"{}\"", bundle_dir.display())
    }
    #[cfg(target_os = "windows")]
    {
        let _ = runbook_path;
        format!("cmd /C start \"\" \"{app_target}\" \"{}\"", bundle_dir.display())
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let _ = (app_target, bundle_dir);
        format!("xdg-open \"{}\"", runbook_path.display())
    }
}

async fn spawn_desktop_app(app_target: &str, bundle_dir: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let out = Command::new("open")
            .arg("-a")
            .arg(app_target)
            .arg(bundle_dir)
            .output()
            .await?;
        if out.status.success() {
            return Ok(());
        }
        // Fallback: some desktop apps reject directory arguments; launch the app directly and open Finder on the bundle.
        let retry = Command::new("open").arg("-a").arg(app_target).output().await?;
        if retry.status.success() {
            let _ = Command::new("open").arg(bundle_dir).spawn();
            return Ok(());
        }
        let err = String::from_utf8_lossy(&retry.stderr).trim().to_string();
        anyhow::bail!(if err.is_empty() {
            format!("open -a exited with {:?}", retry.status.code())
        } else {
            err
        });
    }
    #[cfg(target_os = "windows")]
    {
        let dir_str = bundle_dir.to_string_lossy().to_string();
        let out = Command::new("cmd")
            .args(["/C", "start", "", app_target, &dir_str])
            .output()
            .await?;
        if out.status.success() {
            return Ok(());
        }
        // Fallback: launch desktop app directly and open Windows Explorer on the bundle directory.
        let retry = Command::new("cmd")
            .args(["/C", "start", "", app_target])
            .output()
            .await?;
        if retry.status.success() {
            let _ = Command::new("explorer").arg(&dir_str).spawn();
            return Ok(());
        }
        anyhow::bail!("Failed to start desktop app `{app_target}`");
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        let out = Command::new("xdg-open").arg(bundle_dir).output().await?;
        if !out.status.success() {
            anyhow::bail!("Failed to launch `{app_target}` via xdg-open");
        }
        Ok(())
    }
}

async fn copy_to_clipboard(text: &str) -> bool {
    #[cfg(target_os = "macos")]
    let candidates: &[(&str, &[&str])] = &[("pbcopy", &[])];
    #[cfg(target_os = "windows")]
    let candidates: &[(&str, &[&str])] = &[
        (
            "powershell",
            &[
                "-NoProfile",
                "-NonInteractive",
                "-Command",
                "[Console]::InputEncoding = [System.Text.Encoding]::UTF8; Set-Clipboard -Value ([Console]::In.ReadToEnd())",
            ],
        ),
        ("clip", &[]),
    ];
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    let candidates: &[(&str, &[&str])] = &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])];

    for (bin, args) in candidates {
        let Ok(mut child) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = child.stdin.take() {
            if stdin.write_all(text.as_bytes()).await.is_ok() {
                let _ = stdin.shutdown().await;
                if let Ok(status) = child.wait().await {
                    if status.success() {
                        return true;
                    }
                }
            }
        }
    }
    false
}

fn agent_slug(agent: &AgentHarnessKind) -> &'static str {
    match agent {
        AgentHarnessKind::Antigravity => "antigravity",
        AgentHarnessKind::ClaudeCode => "claude-code",
        AgentHarnessKind::Codex => "codex",
        AgentHarnessKind::DeepseekHarness => "deepseek-harness",
        AgentHarnessKind::CustomCli => "custom-cli",
        AgentHarnessKind::CustomDesktop => "custom-desktop",
    }
}

fn build_launch_command(
    agent: &AgentHarnessKind,
    runbook_path: &Path,
    manifest_path: &Path,
    custom_override: Option<&str>,
) -> (String, Vec<String>, String) {
    let rb = runbook_path.to_string_lossy().to_string();
    let mf = manifest_path.to_string_lossy().to_string();

    if let Some(custom) = custom_override.filter(|s| !s.trim().is_empty()) {
        let expanded = custom
            .replace("{{runbook}}", &rb)
            .replace("{{manifest}}", &mf);
        #[cfg(target_os = "windows")]
        return (
            "cmd".into(),
            vec!["/C".into(), expanded.clone()],
            expanded,
        );
        #[cfg(not(target_os = "windows"))]
        return (
            "sh".into(),
            vec!["-c".into(), expanded.clone()],
            expanded,
        );
    }

    let prompt_msg = format!(
        "Read {rb} and {mf}. Reproduce this multi-model Baton workflow step by step, respecting each step's assigned model/domain contract, guardrails, and verification checks."
    );

    match agent {
        AgentHarnessKind::Antigravity => (
            "agy".into(),
            vec!["--prompt".into(), prompt_msg.clone()],
            format!("agy --prompt \"{prompt_msg}\""),
        ),
        AgentHarnessKind::ClaudeCode => (
            "claude".into(),
            vec!["-p".into(), prompt_msg.clone()],
            format!("claude -p \"{prompt_msg}\""),
        ),
        AgentHarnessKind::Codex => (
            "codex".into(),
            vec!["exec".into(), prompt_msg.clone()],
            format!("codex exec \"{prompt_msg}\""),
        ),
        AgentHarnessKind::DeepseekHarness | AgentHarnessKind::CustomDesktop => {
            #[cfg(target_os = "windows")]
            {
                (
                    "cmd".into(),
                    vec!["/C".into(), "start".into(), "".into(), "DeepSeek Harness".into(), rb.clone()],
                    format!("cmd /C start \"\" \"DeepSeek Harness\" \"{rb}\""),
                )
            }
            #[cfg(not(target_os = "windows"))]
            {
                (
                    "open".into(),
                    vec!["-a".into(), "DeepSeek Harness".into(), rb.clone()],
                    format!("open -a \"DeepSeek Harness\" \"{rb}\""),
                )
            }
        }
        AgentHarnessKind::CustomCli => {
            #[cfg(target_os = "windows")]
            {
                (
                    "cmd".into(),
                    vec!["/C".into(), format!("type \"{rb}\"")],
                    format!("type \"{rb}\""),
                )
            }
            #[cfg(not(target_os = "windows"))]
            {
                (
                    "sh".into(),
                    vec!["-c".into(), format!("cat \"{rb}\"")],
                    format!("cat \"{rb}\""),
                )
            }
        }
    }
}

fn build_runbook_markdown(
    wf: &WorkflowGraph,
    order: &[String],
    node_map: &HashMap<String, &WorkflowNode>,
    providers: &HashMap<String, ProviderConfig>,
    agent: &AgentHarnessKind,
    replacements: &[NodeModelReplacement],
    replay_url: Option<&str>,
) -> String {
    let mut md = String::new();
    md.push_str(&format!("# Baton Agent Runbook — {}\n\n", wf.name));
    md.push_str(&format!(
        "- **Target Harness**: `{:?}`\n- **Workflow ID**: `{}`\n- **Budget Circuit Breaker**: `${:.2}`\n- **Generated At**: `{}`\n\n",
        agent,
        wf.id,
        wf.max_budget_usd,
        Utc::now().to_rfc3339()
    ));

    if !wf.description.trim().is_empty() {
        md.push_str(&format!("> {}\n\n", wf.description));
    }

    md.push_str("## 1. 自动模型路由与步骤分配表 (Auto-Mapped Models)\n\n");
    md.push_str("| Step | Node ID | 节点名称 | 领域 Tag | Provider | 目标模型 | 上下文方言 |\n");
    md.push_str("| :--- | :--- | :--- | :--- | :--- | :--- | :--- |\n");

    for (idx, nid) in order.iter().enumerate() {
        if let Some(node) = node_map.get(nid) {
            let prov_id = node.config.provider_id.as_deref().unwrap_or("-");
            let prov_name = providers
                .get(prov_id)
                .map(|p| p.name.as_str())
                .unwrap_or(prov_id);
            let model = node.config.model.as_deref().unwrap_or("-");
            md.push_str(&format!(
                "| {} | `{}` | {} | `{}` | {} | `{}` | `{:?}` |\n",
                idx + 1,
                node.id,
                node.label,
                if node.domain_tag.is_empty() { "-" } else { &node.domain_tag },
                prov_name,
                model,
                node.config.context_dialect
            ));
        }
    }

    if !replacements.is_empty() {
        md.push_str("\n### 本次自动替换记录\n");
        for r in replacements {
            md.push_str(&format!(
                "- `{}` ({}): `{}` → **`{}`** (provider `{}`)\n",
                r.node_id,
                r.domain_tag,
                r.old_model.as_deref().unwrap_or("unset"),
                r.new_model,
                r.new_provider_id
            ));
        }
    }

    md.push_str("\n## 2. 逐步复现指令 (Step-by-Step Execution Specification)\n\n");
    for (idx, nid) in order.iter().enumerate() {
        let Some(node) = node_map.get(nid) else {
            continue;
        };
        md.push_str(&format!(
            "### Step {}: {} (`{}` · `{:?}`)\n",
            idx + 1,
            node.label,
            node.id,
            node.kind
        ));
        if let Some(m) = &node.config.model {
            md.push_str(&format!(
                "- **Assigned Model**: `{}` via `{}`\n",
                m,
                node.config.provider_id.as_deref().unwrap_or("default")
            ));
        }
        if !node.config.system_prompt.trim().is_empty() {
            md.push_str(&format!("\n**System Prompt**:\n```text\n{}\n```\n", node.config.system_prompt.trim()));
        }
        if !node.config.guardrails.is_empty() {
            md.push_str("\n**Guardrails**:\n");
            for g in &node.config.guardrails {
                md.push_str(&format!("- {g}\n"));
            }
        }
        if node.kind == NodeKind::Input && !node.config.input_text.trim().is_empty() {
            md.push_str(&format!("\n**Input Payload**:\n```text\n{}\n```\n", node.config.input_text.trim()));
        } else if !node.config.user_template.trim().is_empty() {
            md.push_str(&format!("\n**User Prompt Template (MiniJinja)**:\n```jinja2\n{}\n```\n", node.config.user_template.trim()));
        }
        if node.kind == NodeKind::CodeSandbox {
            md.push_str(&format!("\n- **Sandbox Verification Mode**: `{:?}`\n", node.config.sandbox_mode));
        }
        if node.kind == NodeKind::CriticGate {
            md.push_str(&format!(
                "\n- **Critic Loop Gate**: pass >= `{:.1}`, max_iterations = `{}`, retry_target = `{}`\n",
                node.config.pass_score_threshold.unwrap_or(8.5),
                node.config.max_iterations.unwrap_or(3),
                node.config.retry_target_node_id.as_deref().unwrap_or("feedback-edge")
            ));
        }
        md.push('\n');
    }

    md.push_str("## 3. 使用保存的工作流复现\n\n请先核对接入源、模型和输入。复现可能调用本机工具或产生模型费用。\n\n");
    if let Some(url) = replay_url {
        md.push_str(&format!(
            "在本复现包目录运行以下命令。服务会核对当前工作流及路由，若内容已变更将返回 409，且不会修改原图。Windows PowerShell 请使用 `curl.exe`。\n\n```sh\ncurl -f -X POST {url} -H \"Content-Type: application/json\" --data-binary \"@workflow-manifest.json\"\n```\n\n"
        ));
    }
    md.push_str("如需使用导出时的配置，请在工作流管理中导入 `workflow.baton.json`，核对后再运行。接入源凭据和外部子工作流需在目标环境中另行配置。\n");
    md
}

#[cfg(test)]
mod tests {
    use super::*;
    use baton_schema::{ContextDialect, NodeConfig, Position, ProviderKind};

    #[tokio::test]
    async fn applies_domain_routing_and_generates_agent_bundle() {
        let now = Utc::now();
        let wf = WorkflowGraph {
            id: "wf-dev".into(),
            name: "Dev Flow".into(),
            description: "Fullstack".into(),
            max_budget_usd: 2.0,
            created_at: now,
            updated_at: now,
            nodes: vec![
                WorkflowNode {
                    id: "fe".into(),
                    label: "前端页面".into(),
                    kind: NodeKind::LlmExpert,
                    domain_tag: "frontend".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        provider_id: Some("mock-demo".into()),
                        model: Some("mock".into()),
                        ..Default::default()
                    },
                },
                WorkflowNode {
                    id: "be".into(),
                    label: "后端接口".into(),
                    kind: NodeKind::LlmExpert,
                    domain_tag: "backend".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        provider_id: Some("mock-demo".into()),
                        model: Some("mock".into()),
                        ..Default::default()
                    },
                },
                WorkflowNode {
                    id: "paper".into(),
                    label: "论文写作".into(),
                    kind: NodeKind::LlmExpert,
                    domain_tag: "paper".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        provider_id: Some("mock-demo".into()),
                        model: Some("mock".into()),
                        ..Default::default()
                    },
                },
            ],
            edges: vec![],
        };

        let profile = ModelRoutingProfile {
            id: "p1".into(),
            name: "Gold".into(),
            description: String::new(),
            preferred_agent: Some(AgentHarnessKind::ClaudeCode),
            bindings: vec![
                DomainModelBinding {
                    domain_tag: "frontend".into(),
                    display_name: "Frontend".into(),
                    provider_id: "relay-openai".into(),
                    model: "claude-3-7-sonnet-20250219".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "backend".into(),
                    display_name: "Backend".into(),
                    provider_id: "relay-openai".into(),
                    model: "gpt-4o".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "paper".into(),
                    display_name: "Paper".into(),
                    provider_id: "gemini-official".into(),
                    model: "gemini-2.5-pro".into(),
                    preferred_dialect: Some(ContextDialect::GeminiLongContext),
                    notes: String::new(),
                },
            ],
            default_binding: None,
        };

        let (remapped, diffs) = apply_routing_profile(&wf, &profile, true);
        assert_eq!(diffs.len(), 3);
        assert_eq!(remapped.nodes[0].config.model.as_deref(), Some("claude-3-7-sonnet-20250219"));
        assert_eq!(remapped.nodes[1].config.model.as_deref(), Some("gpt-4o"));
        assert_eq!(remapped.nodes[2].config.model.as_deref(), Some("gemini-2.5-pro"));
        assert_eq!(remapped.nodes[0].config.context_dialect, ContextDialect::ClaudeXml);

        let tmp_dir = std::env::temp_dir().join(format!("hf-bundle-test-{}", uuid::Uuid::new_v4()));
        let mut providers = HashMap::new();
        providers.insert(
            "relay-openai".into(),
            ProviderConfig {
                id: "relay-openai".into(),
                name: "Relay".into(),
                kind: ProviderKind::OpenaiCompatible,
                base_url: "https://example.com/v1".into(),
                api_key: String::new(),
                default_models: vec![],
                extra_headers: HashMap::new(),
                cli_command: None,
                cli_args_template: vec![],
                desktop_app: None,
                enabled: true,
            },
        );

        let launch_res = launch_or_export_agent(
            &wf,
            &providers,
            Some(&profile),
            &LaunchAgentRequest {
                agent: AgentHarnessKind::ClaudeCode,
                routing_profile_id: Some("p1".into()),
                workspace_dir: Some(tmp_dir.to_string_lossy().to_string()),
                launch_mode: AgentLaunchMode::Cli,
                desktop_app: None,
                custom_command: None,
                execute_now: false,
            },
        )
        .await
        .unwrap();

        assert!(Path::new(&launch_res.runbook_path).exists());
        assert!(Path::new(&launch_res.manifest_path).exists());
        assert!(launch_res.prompt_path.as_deref().is_some_and(|p| Path::new(p).exists()));
        assert!(launch_res.runbook_markdown.contains("claude-3-7-sonnet-20250219"));
        assert!(launch_res.runbook_markdown.contains("gpt-4o"));
        assert!(launch_res.runbook_markdown.contains("gemini-2.5-pro"));

        // Verify DeepSeek Harness always resolves to Desktop mode (no terminal CLI).
        let ds_res = launch_or_export_agent(
            &wf,
            &providers,
            Some(&profile),
            &LaunchAgentRequest {
                agent: AgentHarnessKind::DeepseekHarness,
                routing_profile_id: Some("p1".into()),
                workspace_dir: Some(tmp_dir.to_string_lossy().to_string()),
                launch_mode: AgentLaunchMode::Auto,
                desktop_app: None,
                custom_command: None,
                execute_now: false,
            },
        )
        .await
        .unwrap();
        assert_eq!(ds_res.launch_mode_used, AgentLaunchMode::Desktop);
        assert!(Path::new(&ds_res.runbook_path).is_file());
        // macOS and Windows target the app. Linux exports a command to open the runbook.
        #[cfg(any(target_os = "macos", target_os = "windows"))]
        let app = ds_res.desktop_app_path.as_deref().unwrap_or("DeepSeek Harness");
        #[cfg(target_os = "macos")]
        let expected = format!(r#"open -a "{app}" "{}""#, ds_res.bundle_dir);
        #[cfg(target_os = "windows")]
        let expected = format!(r#"cmd /C start "" "{app}" "{}""#, ds_res.bundle_dir);
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        let expected = format!(r#"xdg-open "{}""#, ds_res.runbook_path);
        assert_eq!(ds_res.launch_command, expected);
        let _ = std::fs::remove_dir_all(&tmp_dir);
    }
}
