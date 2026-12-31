use crate::{error_resp, AppState};
use axum::{
    extract::{Path as AxumPath, State},
    http::{header, HeaderValue, StatusCode},
    response::IntoResponse,
    Json,
};
use baton_engine::{launcher::apply_routing_profile, EngineStore};
use baton_providers::CompletionRequest;
use baton_schema::{
    ArenaCandidate, ArenaMode, AttachmentKind, ContextDialect, ExportRunBundleResponse,
    ExtractedCodeFile, GenerateWorkflowRequest, GenerateWorkflowResponse, ImportFileRequest,
    InputAttachment, NodeConfig, NodeKind, Position, PromptPreset, ProviderConfig, ProviderKind,
    SandboxMode, WorkflowEdge, WorkflowGraph, WorkflowNode, WorkspaceBundleRequest,
    WorkspaceFileEntry, WorkspaceScanRequest, WorkspaceScanResponse,
};
use chrono::Utc;
use regex::Regex;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::process::Command;
use uuid::Uuid;

fn approx_tokens(text: &str) -> u32 {
    ((text.chars().count() as f64) / 3.2).ceil() as u32
}

/// POST /api/providers/test — Live connectivity check, latency measurement, and `/models` discovery.
pub(crate) async fn test_provider_handler(
    State(state): State<Arc<AppState>>,
    Json(mut provider): Json<ProviderConfig>,
) -> impl IntoResponse {
    if provider.api_key.contains("••••") {
        if let Ok(existing_map) = state.store.provider_map() {
            if let Some(existing) = existing_map.get(&provider.id) {
                provider.api_key = existing.api_key.clone();
            }
        }
    }
    let res = state.engine.gateway().test_provider(&provider).await;
    (StatusCode::OK, Json(res)).into_response()
}

/// POST /api/workspace/import-file — Parse PDF / CSV / Image / Text / Code file into an `InputAttachment`.
pub(crate) async fn import_file_handler(Json(req): Json<ImportFileRequest>) -> impl IntoResponse {
    let lower_name = req.name.to_lowercase();
    let mime = if !req.mime_type.trim().is_empty() {
        req.mime_type.clone()
    } else {
        mime_guess::from_path(&req.name)
            .first_or_octet_stream()
            .to_string()
    };

    if mime.starts_with("image/")
        || lower_name.ends_with(".png")
        || lower_name.ends_with(".jpg")
        || lower_name.ends_with(".jpeg")
        || lower_name.ends_with(".webp")
    {
        let b64 = req.base64_data.unwrap_or_default();
        let est = ((b64.len() / 1024).max(1) as u32) * 8;
        let att = InputAttachment {
            id: format!("att-{}", &Uuid::new_v4().to_string()[..8]),
            name: req.name,
            kind: AttachmentKind::Image,
            mime_type: mime,
            content_text: String::new(),
            base64_data: Some(b64),
            token_estimate: est.clamp(256, 2048),
            source_path: None,
        };
        return (StatusCode::OK, Json(att)).into_response();
    }

    if lower_name.ends_with(".pdf") || mime == "application/pdf" {
        let extracted = if let Some(b64) = req.base64_data.as_deref().filter(|s| !s.is_empty()) {
            extract_pdf_text_from_base64(b64)
                .await
                .unwrap_or_else(|e| format!("[PDF 文本提取降级提示: {e}]"))
        } else {
            req.content_text.unwrap_or_default()
        };
        let clipped: String = extracted.chars().take(48_000).collect();
        let att = InputAttachment {
            id: format!("att-{}", &Uuid::new_v4().to_string()[..8]),
            name: req.name,
            kind: AttachmentKind::Pdf,
            mime_type: mime,
            token_estimate: approx_tokens(&clipped),
            content_text: clipped,
            base64_data: None,
            source_path: None,
        };
        return (StatusCode::OK, Json(att)).into_response();
    }

    let raw_text = if let Some(t) = req.content_text.filter(|s| !s.is_empty()) {
        t
    } else if let Some(b64) = req.base64_data.as_deref().filter(|s| !s.is_empty()) {
        decode_base64_utf8(b64).unwrap_or_default()
    } else {
        String::new()
    };

    if lower_name.ends_with(".csv") || lower_name.ends_with(".tsv") || mime.contains("csv") {
        let summary = summarize_csv_text(&req.name, &raw_text);
        let att = InputAttachment {
            id: format!("att-{}", &Uuid::new_v4().to_string()[..8]),
            name: req.name,
            kind: AttachmentKind::CsvTable,
            mime_type: mime,
            token_estimate: approx_tokens(&summary),
            content_text: summary,
            base64_data: None,
            source_path: None,
        };
        return (StatusCode::OK, Json(att)).into_response();
    }

    let clipped: String = raw_text.chars().take(48_000).collect();
    let att = InputAttachment {
        id: format!("att-{}", &Uuid::new_v4().to_string()[..8]),
        name: req.name,
        kind: AttachmentKind::TextFile,
        mime_type: mime,
        token_estimate: approx_tokens(&clipped),
        content_text: clipped,
        base64_data: None,
        source_path: None,
    };
    (StatusCode::OK, Json(att)).into_response()
}

/// POST /api/workspace/scan-dir — Scan a local directory for source/docs/data files with token estimates.
pub(crate) async fn scan_workspace_dir_handler(
    Json(req): Json<WorkspaceScanRequest>,
) -> impl IntoResponse {
    let root = PathBuf::from(req.dir_path.trim());
    if !root.is_dir() {
        return error_resp(
            StatusCode::BAD_REQUEST,
            anyhow::anyhow!("目录不存在或不可访问: {}", root.display()),
        );
    }

    let max_files = req.max_files.unwrap_or(150).clamp(10, 500);
    let exts: Vec<String> = if req.extensions.is_empty() {
        vec![
            "rs", "ts", "tsx", "js", "jsx", "py", "go", "java", "cpp", "c", "h", "sql", "md",
            "toml", "json", "yaml", "yml", "css", "html", "csv", "tex",
        ]
        .into_iter()
        .map(String::from)
        .collect()
    } else {
        req.extensions
            .iter()
            .map(|e| e.trim_start_matches('.').to_lowercase())
            .collect()
    };

    let mut files = Vec::new();
    collect_workspace_files(&root, &root, &exts, max_files, &mut files);
    files.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
    let total_tokens: u32 = files.iter().map(|f| f.token_estimate).sum();

    (
        StatusCode::OK,
        Json(WorkspaceScanResponse {
            dir_path: root.to_string_lossy().to_string(),
            files,
            total_tokens,
        }),
    )
        .into_response()
}

/// POST /api/workspace/bundle-files — Bundle selected local files into a single `InputAttachment`.
pub(crate) async fn bundle_workspace_files_handler(
    Json(req): Json<WorkspaceBundleRequest>,
) -> impl IntoResponse {
    let root = PathBuf::from(req.dir_path.trim());
    if !root.is_dir() {
        return error_resp(
            StatusCode::BAD_REQUEST,
            anyhow::anyhow!("目录不存在: {}", root.display()),
        );
    }
    let canonical_root = match std::fs::canonicalize(&root) {
        Ok(p) => p,
        Err(e) => return error_resp(StatusCode::BAD_REQUEST, e.into()),
    };

    let mut bundled = String::new();
    let mut included = 0usize;
    for rel in &req.rel_paths {
        let candidate = canonical_root.join(rel);
        let Ok(canon) = std::fs::canonicalize(&candidate) else {
            continue;
        };
        if !canon.starts_with(&canonical_root) || !canon.is_file() {
            continue;
        }
        if let Ok(text) = std::fs::read_to_string(&canon) {
            let trimmed: String = text.chars().take(16_000).collect();
            bundled.push_str(&format!("<file path=\"{rel}\">\n{trimmed}\n</file>\n\n"));
            included += 1;
        }
    }

    let dir_name = root
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("workspace");
    let att = InputAttachment {
        id: format!("dir-{}", &Uuid::new_v4().to_string()[..8]),
        name: format!("{dir_name}/ ({included} 个文件)"),
        kind: AttachmentKind::CodeDirectory,
        mime_type: "text/plain".into(),
        token_estimate: approx_tokens(&bundled),
        content_text: bundled,
        base64_data: None,
        source_path: Some(root.to_string_lossy().to_string()),
    };
    (StatusCode::OK, Json(att)).into_response()
}

/// POST /api/workflows/generate — Natural Language -> DAG generator (LLM or deterministic multi-domain synthesizer).
pub(crate) async fn generate_workflow_handler(
    State(state): State<Arc<AppState>>,
    Json(req): Json<GenerateWorkflowRequest>,
) -> impl IntoResponse {
    let goal = req.goal.trim();
    if goal.is_empty() {
        return error_resp(
            StatusCode::BAD_REQUEST,
            anyhow::anyhow!("请输入一句话工作流目标描述"),
        );
    }

    let presets = state.store.list_prompt_presets().unwrap_or_default();
    let providers = state.store.provider_map().unwrap_or_default();

    let selected = req.provider_id.as_deref().and_then(|id| providers.get(id));
    if selected.is_some_and(|p| matches!(p.kind, ProviderKind::AgentCli | ProviderKind::AgentDesktop)) {
        return error_resp(StatusCode::BAD_REQUEST, anyhow::anyhow!(
            "自动编排支持 API 和本地模拟。请在专家节点使用本机 Agent。"
        ));
    }
    let requested_provider = selected
        .filter(|p| p.kind != ProviderKind::Mock && !p.api_key.trim().is_empty());

    let (mut workflow, rationale, used_model) = if let Some(prov) = requested_provider {
        let model = req
            .model
            .clone()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| prov.default_models.first().cloned())
            .unwrap_or_else(|| "gpt-6.3-astra".into());
        match generate_dag_via_llm(&state, prov, &model, goal, &presets).await {
            Ok(wf) => (
                wf,
                format!("已调用 {model} 根据你的目标自动编排节点拓扑、领域分工与校验门禁。"),
                model,
            ),
            Err(err) => {
                let (wf, why) = synthesize_smart_dag(goal, &presets);
                (
                    wf,
                    format!("LLM 自动生成降级为本地智能编排（原因: {err}）。{why}"),
                    "local-smart-synthesizer".into(),
                )
            }
        }
    } else {
        let (wf, why) = synthesize_smart_dag(goal, &presets);
        (wf, why, "local-smart-synthesizer".into())
    };

    if let Some(pid) = req.routing_profile_id.as_deref().filter(|s| !s.is_empty()) {
        if let Ok(Some(profile)) = state.store.get_routing_profile(pid) {
            let (remapped, _) = apply_routing_profile(&workflow, &profile, true);
            workflow = remapped;
        }
    }

    if let Err(e) = state.store.upsert_workflow(&workflow) {
        return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e);
    }

    (
        StatusCode::OK,
        Json(GenerateWorkflowResponse {
            workflow,
            rationale,
            used_model,
        }),
    )
        .into_response()
}

/// GET /api/runs/{run_id}/export — Export structured Markdown report + extracted fenced code files.
pub(crate) async fn export_run_bundle_handler(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
) -> impl IntoResponse {
    match build_run_export_bundle(&state, &run_id) {
        Ok(bundle) => (StatusCode::OK, Json(bundle)).into_response(),
        Err(e) => error_resp(StatusCode::NOT_FOUND, e),
    }
}

/// GET /api/runs/{run_id}/export.zip — Downloadable pure-Rust ZIP archive containing REPORT.md + extracted code files.
pub(crate) async fn export_run_zip_handler(
    State(state): State<Arc<AppState>>,
    AxumPath(run_id): AxumPath<String>,
) -> impl IntoResponse {
    let bundle = match build_run_export_bundle(&state, &run_id) {
        Ok(b) => b,
        Err(e) => return error_resp(StatusCode::NOT_FOUND, e),
    };

    let mut entries: Vec<(String, Vec<u8>)> = vec![(
        "REPORT.md".into(),
        bundle.markdown_report.into_bytes(),
    )];
    for f in bundle.extracted_files {
        entries.push((format!("files/{}", f.path), f.content.into_bytes()));
    }
    let zip_bytes = build_store_zip(&entries);
    let disposition = format!("attachment; filename=\"{}.zip\"", bundle.filename);

    (
        StatusCode::OK,
        [
            (header::CONTENT_TYPE, HeaderValue::from_static("application/zip")),
            (
                header::CONTENT_DISPOSITION,
                HeaderValue::from_str(&disposition)
                    .unwrap_or_else(|_| HeaderValue::from_static("attachment; filename=\"baton-bundle.zip\"")),
            ),
        ],
        zip_bytes,
    )
        .into_response()
}

fn build_run_export_bundle(
    state: &Arc<AppState>,
    run_id: &str,
) -> anyhow::Result<ExportRunBundleResponse> {
    let run = state
        .store
        .load_run(run_id)?
        .ok_or_else(|| anyhow::anyhow!("Run '{run_id}' not found"))?;
    let wf = match run.workflow_snapshot.as_ref() {
        Some(snapshot) => Some(snapshot.clone()),
        None => state.store.get_workflow(&run.workflow_id)?,
    };

    let wf_name = wf
        .as_ref()
        .map(|w| w.name.clone())
        .unwrap_or_else(|| run.workflow_id.clone());

    let mut md = format!(
        "# Baton 交付报告 · {wf_name}\n\n- **Run ID**: `{}`\n- **状态**: `{:?}`\n- **总 Token**: `{}`（缓存节省 `{}` tokens）\n- **预估费用**: `${:.4}`（缓存节省 `${:.4}`）\n- **导出时间**: {}\n\n---\n\n",
        run.id,
        run.status,
        run.total_tokens,
        run.cached_tokens_saved,
        run.total_cost_usd,
        run.cached_cost_saved_usd,
        Utc::now().to_rfc3339()
    );

    // Older runs have no graph snapshot. Retain deleted nodes and files
    // from the saved run even when only a newer graph is available.
    let mut ordered_ids: Vec<(String, String)> = wf.iter()
        .flat_map(|w| &w.nodes)
        .map(|n| (n.id.clone(), n.label.clone()))
        .collect();
    let mut missing: Vec<_> = run.node_states.keys()
        .filter(|id| !ordered_ids.iter().any(|(nid, _)| nid == *id))
        .cloned().collect();
    missing.sort();
    ordered_ids.extend(missing.into_iter().map(|id| (id.clone(), id)));

    let code_re = Regex::new(r"(?s)```([a-zA-Z0-9_+-]*)\s*\n(.*?)```").unwrap();
    let mut extracted_files = Vec::new();

    for (nid, label) in ordered_ids {
        let Some(st) = run.node_states.get(&nid) else {
            continue;
        };
        let Some(art) = &st.output else {
            continue;
        };
        md.push_str(&format!(
            "## {label} (`{nid}`)\n\n> 模型: `{}` · 状态: `{:?}` · 轮次: `#{} ` · Tokens: `{}` · 耗时: `{}ms`\n\n{}\n\n---\n\n",
            art.model_used.as_deref().unwrap_or("node"),
            st.status,
            st.iteration,
            art.usage.total_tokens,
            art.usage.latency_ms,
            art.content
        ));

        for (idx, cap) in code_re.captures_iter(&art.content).enumerate() {
            let lang = cap[1].trim().to_lowercase();
            let code = cap[2].trim();
            if code.is_empty() {
                continue;
            }
            let ext = match lang.as_str() {
                "python" | "py" => "py",
                "typescript" | "ts" => "ts",
                "tsx" => "tsx",
                "javascript" | "js" => "js",
                "rust" | "rs" => "rs",
                "sql" => "sql",
                "json" => "json",
                "yaml" | "yml" => "yaml",
                "bash" | "sh" => "sh",
                "html" => "html",
                "css" => "css",
                _ => "txt",
            };
            extracted_files.push(ExtractedCodeFile {
                path: format!("{nid}_{}.{ext}", idx + 1),
                language: if lang.is_empty() { "text".into() } else { lang },
                source_node_id: nid.clone(),
                content: code.to_string(),
            });
        }
    }

    let safe_name = format!(
        "baton-{}-{}",
        run.workflow_id.replace(' ', "-"),
        &run.id[..run.id.len().min(8)]
    );

    Ok(ExportRunBundleResponse {
        filename: safe_name,
        markdown_report: md,
        extracted_files,
    })
}

async fn generate_dag_via_llm(
    state: &Arc<AppState>,
    provider: &ProviderConfig,
    model: &str,
    goal: &str,
    presets: &[PromptPreset],
) -> anyhow::Result<WorkflowGraph> {
    let preset_list: String = presets
        .iter()
        .take(38)
        .map(|p| format!("- {} ({} / domain={})", p.id, p.name, p.domain_tag))
        .collect::<Vec<_>>()
        .join("\n");

    let system = "You are Baton Workflow Architect. Convert a natural-language goal into a valid JSON workflow specification with keys: name, description, nodes (array of {id, label, kind, domain_tag, system_prompt, user_template, preset_id}), edges (array of {source, target, label, is_feedback}). Valid kinds: input, llm_expert, model_arena, code_sandbox, tool_call, merge, critic_gate, human_checkpoint. Return ONLY raw JSON.";
    let user = format!("User Goal:\n{goal}\n\nAvailable Prompt Presets:\n{preset_list}");
    let req = CompletionRequest {
        model: model.to_string(),
        system_prompt: system.into(),
        user_prompt: user,
        temperature: Some(0.2),
        max_tokens: Some(3000),
        domain_hint: "architecture".into(),
        iteration: 1,
        images: vec![],
        workdir: None,
    };
    let resp = state
        .engine
        .gateway()
        .complete_with_fallback(provider, &req, None, None)
        .await?;

    let start = resp
        .content
        .find('{')
        .ok_or_else(|| anyhow::anyhow!("Model response did not contain JSON object"))?;
    let end = resp
        .content
        .rfind('}')
        .ok_or_else(|| anyhow::anyhow!("Model response did not close JSON object"))?;
    let v: serde_json::Value = serde_json::from_str(&resp.content[start..=end])?;

    let preset_map: HashMap<&str, &PromptPreset> =
        presets.iter().map(|p| (p.id.as_str(), p)).collect();
    let now = Utc::now();
    let mut nodes = Vec::new();

    if let Some(arr) = v["nodes"].as_array() {
        for (idx, item) in arr.iter().enumerate() {
            let id = item["id"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| format!("node_{}", idx + 1));
            let label = item["label"]
                .as_str()
                .map(String::from)
                .unwrap_or_else(|| id.clone());
            let kind_str = item["kind"].as_str().unwrap_or("llm_expert");
            let kind: NodeKind =
                serde_json::from_value(serde_json::json!(kind_str)).unwrap_or(NodeKind::LlmExpert);
            let domain_tag = item["domain_tag"]
                .as_str()
                .unwrap_or("general")
                .to_string();
            let preset = item["preset_id"]
                .as_str()
                .and_then(|pid| preset_map.get(pid).copied());

            let mut cfg = NodeConfig {
                enable_cache: kind != NodeKind::CriticGate,
                ..Default::default()
            };
            if kind == NodeKind::Input {
                cfg.input_text = goal.to_string();
            } else if matches!(kind, NodeKind::LlmExpert | NodeKind::CriticGate) {
                cfg.provider_id = Some(provider.id.clone());
                cfg.model = Some(model.to_string());
                cfg.system_prompt = item["system_prompt"]
                    .as_str()
                    .map(String::from)
                    .or_else(|| preset.map(|p| p.system_prompt.clone()))
                    .unwrap_or_default();
                cfg.user_template = item["user_template"]
                    .as_str()
                    .map(String::from)
                    .or_else(|| preset.map(|p| p.user_template.clone()))
                    .unwrap_or_else(|| "{{ input }}".into());
                if let Some(p) = preset {
                    cfg.guardrails = p.guardrails.clone();
                    cfg.context_dialect = p.context_dialect.clone();
                }
                if kind == NodeKind::CriticGate {
                    cfg.max_iterations = Some(3);
                    cfg.pass_score_threshold = Some(8.5);
                }
            }
            nodes.push(WorkflowNode {
                id,
                label,
                kind,
                domain_tag,
                position: Position {
                    x: 40.0 + (idx as f64) * 300.0,
                    y: 180.0,
                },
                config: cfg,
            });
        }
    }

    if nodes.len() < 2 {
        anyhow::bail!("Generated graph had fewer than 2 nodes");
    }

    let mut edges = Vec::new();
    if let Some(arr) = v["edges"].as_array() {
        for (idx, item) in arr.iter().enumerate() {
            if let (Some(src), Some(tgt)) = (item["source"].as_str(), item["target"].as_str()) {
                edges.push(WorkflowEdge {
                    id: format!("gen-e-{}", idx + 1),
                    source: src.into(),
                    target: tgt.into(),
                    source_handle: None,
                    target_handle: None,
                    label: item["label"].as_str().map(String::from),
                    is_feedback: item["is_feedback"].as_bool().unwrap_or(false),
                    condition: item["condition"].as_str().map(String::from),
                });
            }
        }
    }

    Ok(WorkflowGraph {
        id: format!("wf-gen-{}", &Uuid::new_v4().to_string()[..8]),
        name: v["name"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| format!("AI 生成流 · {}", goal.chars().take(24).collect::<String>())),
        description: v["description"]
            .as_str()
            .map(String::from)
            .unwrap_or_else(|| goal.to_string()),
        nodes,
        edges,
        max_budget_usd: 3.0,
        created_at: now,
        updated_at: now,
    })
}

/// Deterministic zero-key multi-domain DAG synthesizer that composes real presets from the 38-template library.
fn synthesize_smart_dag(goal: &str, presets: &[PromptPreset]) -> (WorkflowGraph, String) {
    let lower = goal.to_lowercase();
    let now = Utc::now();
    let preset_by_id = |id: &str| presets.iter().find(|p| p.id == id);

    let wants_arena = lower.contains("对比") || lower.contains("盲测") || lower.contains("a/b") || lower.contains("arena") || lower.contains("竞技");
    let wants_ppt = lower.contains("ppt") || lower.contains("汇报") || lower.contains("答辩") || lower.contains("路演");
    let wants_quant = lower.contains("金融") || lower.contains("量化") || lower.contains("回测") || lower.contains("研报") || lower.contains("股票");
    let wants_paper = lower.contains("论文") || lower.contains("科研") || lower.contains("pinn") || lower.contains("实验") || lower.contains("综述");
    let wants_fullstack = lower.contains("全栈") || lower.contains("网站") || lower.contains("前端") || lower.contains("后端") || lower.contains("数据库") || lower.contains("app");
    let wants_ai = lower.contains("agent") || lower.contains("rag") || lower.contains("微调") || lower.contains("大模型") || lower.contains("mcp");
    let wants_viz = lower.contains("图") || lower.contains("可视化") || lower.contains("看板") || lower.contains("plot") || wants_quant || wants_paper;

    let mut nodes: Vec<WorkflowNode> = vec![WorkflowNode {
        id: "gen_input".into(),
        label: "任务目标与文件输入".into(),
        kind: NodeKind::Input,
        domain_tag: "input".into(),
        position: Position { x: 40.0, y: 220.0 },
        config: NodeConfig {
            input_text: goal.to_string(),
            ..Default::default()
        },
    }];
    let mut edges: Vec<WorkflowEdge> = Vec::new();
    let mut track_ends: Vec<String> = Vec::new();

    let make_expert = |id: &str, label: &str, domain: &str, demo_model: &str, preset_id: &str, x: f64, y: f64, user_tpl: &str| -> WorkflowNode {
        let p = preset_by_id(preset_id);
        WorkflowNode {
            id: id.into(),
            label: label.into(),
            kind: NodeKind::LlmExpert,
            domain_tag: domain.into(),
            position: Position { x, y },
            config: NodeConfig {
                provider_id: Some("mock-demo".into()),
                model: Some(demo_model.into()),
                temperature: Some(0.25),
                system_prompt: p
                    .map(|x| x.system_prompt.clone())
                    .unwrap_or_else(|| "You are a senior domain specialist.".into()),
                user_template: user_tpl.into(),
                guardrails: p.map(|x| x.guardrails.clone()).unwrap_or_default(),
                context_dialect: p
                    .map(|x| x.context_dialect.clone())
                    .unwrap_or(ContextDialect::Markdown),
                enable_cache: true,
                ..Default::default()
            },
        }
    };

    let mut rationale_parts = Vec::new();

    if wants_quant {
        rationale_parts.push("识别到量化/金融研报场景：并行编排数据清洗 EDA、防泄露因子回测（+ Python 沙盒）、以及数据可视化".to_string());
        nodes.push(make_expert("quant_eda", "研报数据提取与清洗 (GPT-6.3 Astra)", "data_science", "gpt-6.3-astra-demo", "data-eda-cleaning", 360.0, 40.0, "请针对以下金融/数据研究目标梳理字段、清洗与防泄露规则：\n\n{{ gen_input.output }}"));
        nodes.push(make_expert("quant_model", "量化因子建模与回测脚本 (GPT-6.2 Sol)", "quant", "gpt-6.2-sol-math-demo", "xdisc-quant-econometrics", 360.0, 220.0, "请构建防前视偏差的量化/计量模型与可运行 Python 回测校验脚本：\n\n{{ gen_input.output }}"));
        nodes.push(WorkflowNode {
            id: "quant_sandbox".into(),
            label: "Python 回测沙盒校验".into(),
            kind: NodeKind::CodeSandbox,
            domain_tag: "sandbox".into(),
            position: Position { x: 680.0, y: 220.0 },
            config: NodeConfig { sandbox_mode: SandboxMode::PythonExec, timeout_secs: Some(20), enable_cache: true, ..Default::default() },
        });
        edges.push(WorkflowEdge { id: "ge-1".into(), source: "gen_input".into(), target: "quant_eda".into(), source_handle: None, target_handle: None, label: Some("数据清洗".into()), is_feedback: false, condition: None });
        edges.push(WorkflowEdge { id: "ge-2".into(), source: "gen_input".into(), target: "quant_model".into(), source_handle: None, target_handle: None, label: Some("回测建模".into()), is_feedback: false, condition: None });
        edges.push(WorkflowEdge { id: "ge-3".into(), source: "quant_model".into(), target: "quant_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None });
        track_ends.push("quant_eda".into());
        track_ends.push("quant_sandbox".into());
    } else if wants_fullstack || wants_ai {
        rationale_parts.push("识别到计算机/全栈/AI 工程场景：架构拆解后并行推进后端/AI 引擎（+ 沙盒）与前端实现".to_string());
        nodes.push(make_expert("arch_spec", "系统架构与契约拆解 (GPT-6.3 Astra)", "architecture", "gpt-6.3-astra-demo", "system-architect", 340.0, 220.0, "请拆解需求并输出明确接口契约：\n\n{{ gen_input.output }}"));
        edges.push(WorkflowEdge { id: "ge-arch".into(), source: "gen_input".into(), target: "arch_spec".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None });

        let be_preset = if wants_ai { "cs-ai-agent-rag" } else { "backend-gpt" };
        let be_domain = if wants_ai { "ai_eng" } else { "backend" };
        nodes.push(make_expert("core_backend", "后端 / AI 核心引擎 (GPT-6.3 Astra)", be_domain, "gpt-6.3-astra-demo", be_preset, 660.0, 60.0, "基于架构契约实现后端/AI 核心逻辑与可运行 Python 验证脚本：\n\n{{ arch_spec.output }}"));
        nodes.push(WorkflowNode {
            id: "core_sandbox".into(),
            label: "工程沙盒自测".into(),
            kind: NodeKind::CodeSandbox,
            domain_tag: "sandbox".into(),
            position: Position { x: 980.0, y: 60.0 },
            config: NodeConfig { sandbox_mode: SandboxMode::PythonExec, timeout_secs: Some(20), enable_cache: true, ..Default::default() },
        });
        nodes.push(make_expert("core_frontend", "前端交互界面 (Claude Opus 5.6)", "frontend", "claude-opus-5.6-demo", "frontend-claude", 660.0, 340.0, "基于架构契约实现高完成度前端界面：\n\n{{ arch_spec.output }}"));
        edges.push(WorkflowEdge { id: "ge-be".into(), source: "arch_spec".into(), target: "core_backend".into(), source_handle: None, target_handle: None, label: Some("后端/AI".into()), is_feedback: false, condition: None });
        edges.push(WorkflowEdge { id: "ge-sb".into(), source: "core_backend".into(), target: "core_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None });
        edges.push(WorkflowEdge { id: "ge-fe".into(), source: "arch_spec".into(), target: "core_frontend".into(), source_handle: None, target_handle: None, label: Some("前端".into()), is_feedback: false, condition: None });
        track_ends.push("core_sandbox".into());
        track_ends.push("core_frontend".into());
    } else {
        rationale_parts.push("识别到科研/综合多方法场景：并行编排理论建模（+ LaTeX 校验）与实验验证（+ Python 沙盒）".to_string());
        nodes.push(make_expert("gen_theory", "理论建模与公式推导 (GPT-6.2 Sol)", "math", "gpt-6.2-sol-math-demo", "sci-research-methodology", 360.0, 40.0, "请构建严谨理论框架与公式推导：\n\n{{ gen_input.output }}"));
        nodes.push(WorkflowNode {
            id: "gen_latex".into(),
            label: "LaTeX 公式校验".into(),
            kind: NodeKind::CodeSandbox,
            domain_tag: "latex".into(),
            position: Position { x: 680.0, y: 40.0 },
            config: NodeConfig { sandbox_mode: SandboxMode::LatexSyntaxCheck, enable_cache: true, ..Default::default() },
        });
        nodes.push(make_expert("gen_exp", "实验脚本与消融对照 (Claude Opus 5.6)", "code", "claude-opus-5.6-demo", "sci-deep-learning-pinn", 360.0, 220.0, "请编写可运行实验验证与灵敏度分析代码：\n\n{{ gen_input.output }}"));
        nodes.push(WorkflowNode {
            id: "gen_py".into(),
            label: "Python 沙盒验证".into(),
            kind: NodeKind::CodeSandbox,
            domain_tag: "sandbox".into(),
            position: Position { x: 680.0, y: 220.0 },
            config: NodeConfig { sandbox_mode: SandboxMode::PythonExec, timeout_secs: Some(20), enable_cache: true, ..Default::default() },
        });
        edges.push(WorkflowEdge { id: "ge-t".into(), source: "gen_input".into(), target: "gen_theory".into(), source_handle: None, target_handle: None, label: Some("理论".into()), is_feedback: false, condition: None });
        edges.push(WorkflowEdge { id: "ge-tl".into(), source: "gen_theory".into(), target: "gen_latex".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None });
        edges.push(WorkflowEdge { id: "ge-e".into(), source: "gen_input".into(), target: "gen_exp".into(), source_handle: None, target_handle: None, label: Some("实验".into()), is_feedback: false, condition: None });
        edges.push(WorkflowEdge { id: "ge-ep".into(), source: "gen_exp".into(), target: "gen_py".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None });
        track_ends.push("gen_latex".into());
        track_ends.push("gen_py".into());
    }

    if wants_viz && !wants_fullstack {
        nodes.push(make_expert("gen_viz", "数据图可视化脚本 (Claude Opus 5.6)", "viz", "claude-opus-5.6-demo", "sci-figure-visualization", 360.0, 400.0, "规划高质量多面板数据可视化规范并输出校验脚本：\n\n{{ gen_input.output }}"));
        edges.push(WorkflowEdge { id: "ge-viz".into(), source: "gen_input".into(), target: "gen_viz".into(), source_handle: None, target_handle: None, label: Some("可视化".into()), is_feedback: false, condition: None });
        track_ends.push("gen_viz".into());
    }

    let merge_x = 1020.0;
    nodes.push(WorkflowNode {
        id: "gen_merge".into(),
        label: "多源产物结构化汇聚".into(),
        kind: NodeKind::Merge,
        domain_tag: "merge".into(),
        position: Position { x: merge_x, y: 220.0 },
        config: NodeConfig {
            context_dialect: ContextDialect::GeminiLongContext,
            enable_cache: true,
            ..Default::default()
        },
    });
    for (i, src) in track_ends.iter().enumerate() {
        edges.push(WorkflowEdge {
            id: format!("ge-m-{i}"),
            source: src.clone(),
            target: "gen_merge".into(),
            source_handle: None,
            target_handle: None,
            label: None,
            is_feedback: false,
            condition: None,
        });
    }

    let synth_node_id = if wants_arena {
        rationale_parts.push("已加入「多模型 A/B 竞技场」节点用于并行盲测择优".to_string());
        nodes.push(WorkflowNode {
            id: "gen_arena".into(),
            label: "多模型 A/B 竞技场 (Opus 5.6 vs Astra vs Neon)".into(),
            kind: NodeKind::ModelArena,
            domain_tag: if wants_paper { "paper" } else { "general" }.into(),
            position: Position { x: merge_x + 310.0, y: 220.0 },
            config: NodeConfig {
                arena_mode: ArenaMode::SynthesizeBest,
                arena_candidates: vec![
                    ArenaCandidate { label: "A · Claude Opus 5.6".into(), provider_id: "mock-demo".into(), model: "claude-opus-5.6-demo".into(), temperature: Some(0.3) },
                    ArenaCandidate { label: "B · GPT-6.3 Astra".into(), provider_id: "mock-demo".into(), model: "gpt-6.3-astra-demo".into(), temperature: Some(0.3) },
                    ArenaCandidate { label: "C · Gemini Neon".into(), provider_id: "mock-demo".into(), model: "gemini-neon-demo".into(), temperature: Some(0.35) },
                ],
                user_template: "基于以下汇聚产物输出最终高质量交付方案：\n\n{{ gen_merge.output }}".into(),
                enable_cache: true,
                ..Default::default()
            },
        });
        "gen_arena".to_string()
    } else {
        let (final_label, final_preset) = if wants_ppt {
            ("汇报 PPT 逐页脚本与配图指令 (Gemini Neon)", "content-ppt-deck")
        } else if wants_paper {
            ("学术论文全章整合撰写 (Gemini Neon)", "academic-paper-gemini")
        } else {
            ("最终技术方案与文档整合 (Gemini Neon)", "tech-docs-api-guide")
        };
        nodes.push(make_expert(
            "gen_final",
            final_label,
            "paper",
            "gemini-neon-demo",
            final_preset,
            merge_x + 310.0,
            220.0,
            "严格基于以下已校验的上游汇聚产物产出最终交付文档：\n\n{{ gen_merge.output }}",
        ));
        "gen_final".to_string()
    };

    edges.push(WorkflowEdge {
        id: "ge-synth".into(),
        source: "gen_merge".into(),
        target: synth_node_id.clone(),
        source_handle: None,
        target_handle: None,
        label: Some("整合输出".into()),
        is_feedback: false, condition: None,
    });

    nodes.push(WorkflowNode {
        id: "gen_critic".into(),
        label: "交叉审查门控 (Claude Opus 5.5 Critic)".into(),
        kind: NodeKind::CriticGate,
        domain_tag: "critic".into(),
        position: Position { x: merge_x + 620.0, y: 220.0 },
        config: NodeConfig {
            provider_id: Some("mock-demo".into()),
            model: Some("claude-opus-5.5-critic-demo".into()),
            temperature: Some(0.1),
            max_iterations: Some(3),
            pass_score_threshold: Some(8.5),
            retry_target_node_id: Some(synth_node_id.clone()),
            system_prompt: "You are a strict cross-domain Reviewer. Return JSON {\"score\": 0-10, \"verdict\": \"pass\"|\"revise\", \"issues\": [...], \"summary\": \"...\"}.".into(),
            user_template: format!("审查以下最终交付产物是否存在数据口径不一致或逻辑缺陷：\n\n{{{{ {synth_node_id}.output }}}}"),
            context_dialect: ContextDialect::GptJson,
            enable_cache: false,
            ..Default::default()
        },
    });
    edges.push(WorkflowEdge {
        id: "ge-critic".into(),
        source: synth_node_id.clone(),
        target: "gen_critic".into(),
        source_handle: None,
        target_handle: None,
        label: Some("质量审查".into()),
        is_feedback: false, condition: None,
    });
    edges.push(WorkflowEdge {
        id: "ge-loop".into(),
        source: "gen_critic".into(),
        target: synth_node_id,
        source_handle: None,
        target_handle: None,
        label: Some("不通过打回".into()),
        is_feedback: true, condition: None,
    });

    let title_snippet: String = goal.chars().take(22).collect();
    let wf = WorkflowGraph {
        id: format!("wf-gen-{}", &Uuid::new_v4().to_string()[..8]),
        name: format!("AI 生成流 · {title_snippet}"),
        description: goal.to_string(),
        nodes,
        edges,
        max_budget_usd: 3.5,
        created_at: now,
        updated_at: now,
    };
    (wf, rationale_parts.join("；"))
}

fn collect_workspace_files(
    root: &Path,
    dir: &Path,
    exts: &[String],
    max_files: usize,
    out: &mut Vec<WorkspaceFileEntry>,
) {
    if out.len() >= max_files {
        return;
    }
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read_dir.flatten() {
        if out.len() >= max_files {
            break;
        }
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.')
            || matches!(
                name.as_str(),
                "node_modules" | "target" | "dist" | "build" | "__pycache__" | ".venv" | "venv" | ".git"
            )
        {
            continue;
        }
        if path.is_dir() {
            collect_workspace_files(root, &path, exts, max_files, out);
        } else if path.is_file() {
            let ext = path
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if !exts.is_empty() && !exts.contains(&ext) {
                continue;
            }
            if let Ok(meta) = entry.metadata() {
                if meta.len() > 2 * 1024 * 1024 {
                    continue;
                }
                let rel = path
                    .strip_prefix(root)
                    .unwrap_or(&path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let est = ((meta.len() as f64) / 3.5).ceil() as u32;
                out.push(WorkspaceFileEntry {
                    rel_path: rel,
                    abs_path: path.to_string_lossy().to_string(),
                    size_bytes: meta.len(),
                    token_estimate: est,
                });
            }
        }
    }
}

async fn extract_pdf_text_from_base64(b64: &str) -> anyhow::Result<String> {
    let bytes = decode_base64_bytes(b64)?;
    let tmp = std::env::temp_dir().join(format!("baton-pdf-{}.pdf", Uuid::new_v4()));
    tokio::fs::write(&tmp, &bytes).await?;

    let py_script = r#"
import sys, re
path = sys.argv[1]
text = ""
for mod in ("pypdf", "PyPDF2"):
    try:
        m = __import__(mod)
        reader = m.PdfReader(path)
        text = "\n\n".join((p.extract_text() or "") for p in reader.pages[:60])
        if text.strip():
            print(text)
            sys.exit(0)
    except Exception:
        pass
try:
    import fitz
    doc = fitz.open(path)
    text = "\n\n".join(page.get_text("text") for page in doc[:60])
    if text.strip():
        print(text)
        sys.exit(0)
except Exception:
    pass
raw = open(path, "rb").read().decode("latin-1", errors="ignore")
chunks = re.findall(r"\(([^()]{4,200})\)", raw)
print("\n".join(chunks[:400]) if chunks else "[PDF 已载入，但本机未安装 pypdf/PyMuPDF 且文件为压缩流；建议安装 pypdf 或转为 Markdown 上传]")
"#;

    #[cfg(target_os = "windows")]
    let py_candidates: &[(&str, &[&str])] = &[("python", &[]), ("py", &["-3"]), ("python3", &[])];
    #[cfg(not(target_os = "windows"))]
    let py_candidates: &[(&str, &[&str])] = &[("python3", &[]), ("python", &[])];

    let mut out = Err(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        "Python 3 interpreter not found on PATH",
    ));
    for (bin, prefix) in py_candidates {
        let attempt = Command::new(bin)
            .args(*prefix)
            .arg("-c")
            .arg(py_script)
            .arg(&tmp)
            .env("PYTHONUTF8", "1")
            .env("PYTHONIOENCODING", "utf-8")
            .output()
            .await;
        if let Ok(ref res) = attempt {
            if res.status.success() {
                out = attempt;
                break;
            }
        }
        out = attempt;
    }
    let _ = tokio::fs::remove_file(&tmp).await;
    match out {
        Ok(o) => Ok(String::from_utf8_lossy(&o.stdout).trim().to_string()),
        Err(e) => Err(anyhow::anyhow!(e)),
    }
}

fn summarize_csv_text(name: &str, raw: &str) -> String {
    let lines: Vec<&str> = raw.lines().filter(|l| !l.trim().is_empty()).collect();
    let total_rows = lines.len().saturating_sub(1);
    let header = lines.first().copied().unwrap_or("(empty)");
    let preview: String = lines.iter().take(31).copied().collect::<Vec<_>>().join("\n");
    format!(
        "### CSV Dataset: {name}\n- Rows: {total_rows}\n- Columns: {header}\n\n```csv\n{preview}\n```"
    )
}

fn decode_base64_utf8(input: &str) -> anyhow::Result<String> {
    let bytes = decode_base64_bytes(input)?;
    Ok(String::from_utf8_lossy(&bytes).to_string())
}

fn decode_base64_bytes(input: &str) -> anyhow::Result<Vec<u8>> {
    let cleaned: Vec<u8> = input
        .bytes()
        .filter(|b| !b.is_ascii_whitespace())
        .collect();
    let mut out = Vec::with_capacity((cleaned.len() * 3) / 4);
    let val = |c: u8| -> Option<u8> {
        match c {
            b'A'..=b'Z' => Some(c - b'A'),
            b'a'..=b'z' => Some(c - b'a' + 26),
            b'0'..=b'9' => Some(c - b'0' + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut i = 0;
    while i + 3 < cleaned.len() {
        let a = val(cleaned[i]).unwrap_or(0);
        let b = val(cleaned[i + 1]).unwrap_or(0);
        let c_pad = cleaned[i + 2] == b'=';
        let d_pad = cleaned[i + 3] == b'=';
        let c = if c_pad { 0 } else { val(cleaned[i + 2]).unwrap_or(0) };
        let d = if d_pad { 0 } else { val(cleaned[i + 3]).unwrap_or(0) };
        out.push((a << 2) | (b >> 4));
        if !c_pad {
            out.push((b << 4) | (c >> 2));
        }
        if !d_pad {
            out.push((c << 6) | d);
        }
        i += 4;
    }
    Ok(out)
}

/// Pure-Rust minimal Store ZIP builder (zero external crates, IEEE CRC-32 compliant).
pub(crate) fn build_store_zip(files: &[(String, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    let mut central = Vec::new();

    for (name, data) in files {
        let name_bytes = name.as_bytes();
        let crc = crc32_ieee(data);
        let size = data.len() as u32;
        let local_offset = out.len() as u32;

        // Local file header
        out.extend_from_slice(&0x04034b50u32.to_le_bytes());
        out.extend_from_slice(&20u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        out.extend_from_slice(&0u16.to_le_bytes()); // store method
        out.extend_from_slice(&0u16.to_le_bytes()); // mod time
        out.extend_from_slice(&0u16.to_le_bytes()); // mod date
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&size.to_le_bytes());
        out.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes()); // extra len
        out.extend_from_slice(name_bytes);
        out.extend_from_slice(data);

        // Central directory header
        central.extend_from_slice(&0x02014b50u32.to_le_bytes());
        central.extend_from_slice(&20u16.to_le_bytes()); // version made by
        central.extend_from_slice(&20u16.to_le_bytes()); // version needed
        central.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 flag
        central.extend_from_slice(&0u16.to_le_bytes()); // store
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&size.to_le_bytes());
        central.extend_from_slice(&(name_bytes.len() as u16).to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u16.to_le_bytes());
        central.extend_from_slice(&0u32.to_le_bytes());
        central.extend_from_slice(&local_offset.to_le_bytes());
        central.extend_from_slice(name_bytes);
    }

    let central_offset = out.len() as u32;
    let central_size = central.len() as u32;
    let count = files.len() as u16;
    out.extend_from_slice(&central);

    // End of central directory record
    out.extend_from_slice(&0x06054b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&count.to_le_bytes());
    out.extend_from_slice(&central_size.to_le_bytes());
    out.extend_from_slice(&central_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

fn crc32_ieee(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        crc ^= byte as u32;
        for _ in 0..8 {
            if crc & 1 != 0 {
                crc = (crc >> 1) ^ 0xEDB8_8320;
            } else {
                crc >>= 1;
            }
        }
    }
    !crc
}
