mod extras;
mod storage;

use axum::{
    extract::{Path, Query, State},
    http::{header, HeaderValue, StatusCode, Uri},
    middleware::{self, Next},
    response::{
        sse::{Event, KeepAlive, Sse},
        IntoResponse, Response,
    },
    routing::{delete, get, post},
    Json, Router,
};
use baton_engine::{
    launcher::{
        apply_routing_profile, detect_agent_clis, launch_or_export_at,
        list_installed_desktop_apps,
    },
    EngineStore, HarnessEngine,
};
#[cfg(test)]
#[allow(unused_imports)]
use baton_engine::launcher::launch_or_export_agent;
use baton_prompt::render_node_prompt;
use baton_schema::{
    ApplyProfileRequest, ApplyProfileResponse, Artifact, HitlResumeRequest, LaunchAgentRequest,
    ModelRoutingProfile, NodeRunStatus, PromptPreset, PromptPreviewRequest, PromptPreviewResponse,
    ProviderConfig, RunEvent, RunStatus, SafeExportWorkflowResponse, StartRunRequest, UsageStats,
    WorkflowGraph, WorkflowRun,
};
use chrono::Utc;
use clap::{Parser, Subcommand};
use futures::FutureExt;
use rust_embed::RustEmbed;
use serde_json::json;
use std::collections::HashMap;
use std::convert::Infallible;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use storage::SqliteStore;
use tokio::sync::{broadcast, watch};
use tokio_stream::wrappers::BroadcastStream;
use tokio_stream::StreamExt;
use tower_http::cors::{Any, CorsLayer};
use tower_http::services::{ServeDir, ServeFile};

/// Built React Flow Canvas Studio embedded directly inside the `baton` single binary.
#[derive(RustEmbed)]
#[folder = "../../web/dist"]
struct EmbeddedWeb;

#[derive(Parser, Debug)]
#[command(
    name = "baton",
    version,
    about = "Baton — Multi-Model Canvas Workflow & Agent Harness"
)]
struct Cli {
    /// SQLite database path (env: BATON_DB_PATH)
    #[arg(long, global = true, env = "BATON_DB_PATH", default_value = "./data/baton.db")]
    db: PathBuf,

    #[command(subcommand)]
    command: Option<Commands>,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start the Baton HTTP + SSE server and embedded Canvas Studio UI (default)
    Serve {
        /// Port to bind
        #[arg(short, long, env = "PORT", default_value_t = 3840)]
        port: u16,
        /// Bind host IP (env: BATON_HOST)
        #[arg(long, env = "BATON_HOST", default_value = "127.0.0.1")]
        host: String,
        /// Optional external web dist directory (overrides embedded UI for live frontend dev)
        #[arg(long, env = "BATON_WEB_DIST")]
        web_dist: Option<PathBuf>,
        /// Open the local UI after the requested port is bound.
        #[arg(long)]
        open_browser: bool,
    },
    /// Execute a workflow headlessly from SQLite ID or a .baton.json file
    Run {
        /// Workflow ID (e.g. wf-fullstack-dev) or path to a .baton.json file
        target: String,
        /// Optional routing profile ID to auto-remap node models before execution
        #[arg(short, long)]
        profile: Option<String>,
        /// Force bypass node cache
        #[arg(long)]
        force: bool,
    },
    /// List stored workflows and routing profiles
    List,
    /// Export a stored workflow as portable JSON (sanitizes secrets & local paths by default)
    Export {
        /// Workflow ID
        workflow_id: String,
        /// Output file path (prints to stdout if omitted)
        #[arg(short, long)]
        output: Option<PathBuf>,
        /// Workspace root to normalize into ${WORKSPACE}
        #[arg(long)]
        workspace: Option<PathBuf>,
        /// Skip secret redaction and path normalization
        #[arg(long)]
        raw: bool,
    },
}

pub(crate) struct AppState {
    pub(crate) store: Arc<SqliteStore>,
    pub(crate) engine: HarnessEngine,
    run_channels: Mutex<HashMap<String, broadcast::Sender<RunEvent>>>,
    run_cancels: Mutex<HashMap<String, watch::Sender<bool>>>,
}

impl AppState {
    fn channel_for_run(&self, run_id: &str) -> broadcast::Sender<RunEvent> {
        let mut map = self.run_channels.lock().unwrap();
        map.entry(run_id.to_string())
            .or_insert_with(|| broadcast::channel(512).0)
            .clone()
    }

    fn register_cancel(&self, run_id: &str) -> (watch::Sender<bool>, watch::Receiver<bool>) {
        let (tx, rx) = watch::channel(false);
        self.run_cancels
            .lock()
            .unwrap()
            .insert(run_id.to_string(), tx.clone());
        (tx, rx)
    }

    // A new resume may already have installed a fresh cancellation handle.
    fn cleanup_worker(&self, id: &str, owner: &watch::Sender<bool>) {
        let mut workers = self.run_cancels.lock().unwrap();
        if workers.get(id).is_some_and(|current| current.same_channel(owner)) {
            workers.remove(id);
            self.run_channels.lock().unwrap().remove(id);
        }
    }

    fn fail_worker(&self, id: &str, error: &str, tx: &broadcast::Sender<RunEvent>) {
        tracing::error!(run_id = id, error, "Workflow execution failed");
        if let Ok(Some(mut r)) = self.store.load_run(id) {
            if r.status != RunStatus::Running { return; }
            for node in r.node_states.values_mut() {
                if matches!(node.status, NodeRunStatus::Running | NodeRunStatus::WaitingHuman) {
                    node.status = NodeRunStatus::Failed;
                    node.error = Some(error.to_string());
                }
            }
            r.status = RunStatus::Failed;
            r.updated_at = Utc::now();
            if let Err(e) = self.store.save_run(&r) {
                tracing::error!(error = %e, "Failed to persist failure status");
            }
            if let Some(event) = snapshot_event(&r) { let _ = tx.send(event); }
        }
    }

    fn trigger_cancel(&self, run_id: &str) -> bool {
        if let Some(tx) = self.run_cancels.lock().unwrap().get(run_id) {
            tx.send(true).is_ok()
        } else {
            false
        }
    }
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                "baton=info,baton_server=info,baton_engine=info,baton_providers=info".into()
            }),
        )
        .init();

    let cli = Cli::parse();
    let command = cli.command.unwrap_or(Commands::Serve {
        port: std::env::var("PORT")
            .ok()
            .and_then(|s| s.parse().ok())
            .unwrap_or(3840),
        host: std::env::var("BATON_HOST")
            .or_else(|_| std::env::var("HOST"))
            .unwrap_or_else(|_| "127.0.0.1".into()),
        web_dist: std::env::var("BATON_WEB_DIST").ok().map(PathBuf::from),
        open_browser: false,
    });
    // An OS-held sidecar lock is released even on abrupt process exit. Never
    // reconcile an active writer's runs just because another process started.
    let _owner = if matches!(command, Commands::Serve { .. } | Commands::Run { .. })
        && cli.db != std::path::Path::new(":memory:")
    {
        Some(lock_execution_db(&cli.db)?)
    } else { None };
    let store = Arc::new(SqliteStore::open(&cli.db)?);
    match command {
        Commands::Serve {
            port,
            host,
            web_dist,
            open_browser,
        } => {
            #[cfg(unix)]
            eprintln!("[Baton] 数据文件: {}", cli.db.display());
            run_server(store, host, port, web_dist, open_browser).await
        }
        Commands::List => cmd_list(&store),
        Commands::Export {
            workflow_id,
            output,
            workspace,
            raw,
        } => cmd_export(&store, &workflow_id, output, workspace.as_deref(), raw),
        Commands::Run {
            target,
            profile,
            force,
        } => cmd_run(store, &target, profile.as_deref(), force).await,
    }
}

fn cmd_list(store: &SqliteStore) -> anyhow::Result<()> {
    println!("=== Workflows ===");
    for wf in store.list_workflows()? {
        println!("  {:<24} | {} ({} nodes)", wf.id, wf.name, wf.nodes.len());
    }
    println!("\n=== Routing Profiles ===");
    for p in store.list_routing_profiles()? {
        println!("  {:<32} | {}", p.id, p.name);
    }
    Ok(())
}

fn cmd_export(
    store: &SqliteStore,
    workflow_id: &str,
    output: Option<PathBuf>,
    workspace: Option<&std::path::Path>,
    raw: bool,
) -> anyhow::Result<()> {
    let wf = store
        .get_workflow(workflow_id)?
        .ok_or_else(|| anyhow::anyhow!("Workflow '{workflow_id}' not found"))?;
    let (exported, report) = if raw {
        (wf, Default::default())
    } else {
        let hint = workspace.map(|p| p.to_string_lossy().to_string());
        baton_providers::secrets::sanitize_workflow_for_export(&wf, hint.as_deref())
    };
    let json_text = serde_json::to_string_pretty(&exported)?;
    if let Some(path) = output {
        std::fs::write(&path, json_text)?;
        println!("Exported '{workflow_id}' to {}", path.display());
        if !raw && (report.redacted_secrets > 0 || report.normalized_paths > 0) {
            eprintln!(
                "[Baton Safe Export] 已脱敏 {} 处敏感凭证，已规范化 {} 处本机路径为 ${{WORKSPACE}}",
                report.redacted_secrets, report.normalized_paths
            );
        }
    } else {
        println!("{json_text}");
    }
    Ok(())
}

async fn cmd_run(
    store: Arc<SqliteStore>,
    target: &str,
    profile_id: Option<&str>,
    force: bool,
) -> anyhow::Result<()> {
    let mut wf = if std::path::Path::new(target).is_file() {
        let raw = std::fs::read_to_string(target)?;
        serde_json::from_str::<WorkflowGraph>(&raw)?
    } else {
        store
            .get_workflow(target)?
            .ok_or_else(|| anyhow::anyhow!("Workflow '{target}' not found in DB or filesystem"))?
    };

    if let Some(pid) = profile_id {
        let profile = store
            .get_routing_profile(pid)?
            .ok_or_else(|| anyhow::anyhow!("Routing profile '{pid}' not found"))?;
        let (remapped, diffs) = apply_routing_profile(&wf, &profile, true);
        wf = remapped;
        println!(
            "[routing] Applied profile '{}' ({} nodes remapped)",
            profile.name,
            diffs.len()
        );
        for d in diffs {
            println!("  {} [{}] -> {} ({})", d.node_id, d.domain_tag, d.new_model, d.new_provider_id);
        }
    }

    let providers = store.provider_map()?;
    let engine = HarnessEngine::new(store.clone());
    let req = StartRunRequest {
        force_rerun: force,
        ..Default::default()
    };
    let (run, target_set) = engine.prepare_run(&wf, &req)?;
    let (tx, mut rx) = broadcast::channel(512);

    let printer = tokio::spawn(async move {
        while let Ok(ev) = rx.recv().await {
            match ev {
                RunEvent::RunStarted { run_id, .. } => {
                    println!("[baton] Run started: {run_id}");
                }
                RunEvent::NodeCompleted {
                    node_id,
                    status,
                    artifact,
                    ..
                } => {
                    println!(
                        "  [{:?}] {} ({}, {}ms, {} tok)",
                        status,
                        node_id,
                        artifact.model_used.as_deref().unwrap_or("node"),
                        artifact.usage.latency_ms,
                        artifact.usage.total_tokens
                    );
                }
                RunEvent::CriticRevisionTriggered {
                    critic_node_id,
                    target_node_id,
                    iteration,
                    ..
                } => {
                    println!("  [CRITIC LOOP] {critic_node_id} -> revise {target_node_id} (round #{iteration})");
                }
                RunEvent::HumanInputRequired { node_id, .. } => {
                    println!("  [HITL PAUSED] Node '{node_id}' requires human review (resume via web UI or API).");
                }
                RunEvent::NodeFailed { node_id, error, .. } => {
                    eprintln!("  [FAILED] {node_id}: {error}");
                }
                RunEvent::RunCompleted {
                    status,
                    total_cost_usd,
                    total_tokens,
                    ..
                } => {
                    println!(
                        "[baton] Finished ({:?}) | {} tokens | ${:.4}",
                        status, total_tokens, total_cost_usd
                    );
                    break;
                }
                _ => {}
            }
        }
    });

    let finished = engine
        .execute_run(wf, providers, run, target_set, req, tx)
        .await?;
    let _ = tokio::time::timeout(std::time::Duration::from_secs(2), printer).await;

    if finished.status == RunStatus::Failed {
        anyhow::bail!("Workflow run failed");
    }
    Ok(())
}

fn lock_execution_db(path: &std::path::Path) -> anyhow::Result<std::fs::File> {
    let mut lock_path = path.canonicalize().unwrap_or_else(|_| path.to_path_buf()).into_os_string();
    lock_path.push(".baton-lock");
    if let Some(dir) = std::path::Path::new(&lock_path).parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir)?;
    }
    let owner = std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(lock_path)?;
    owner.try_lock().map_err(|e| anyhow::anyhow!(
        "无法独占数据库。请停止使用同一数据库的其他 Baton 实例，或通过 --db 选择独立文件。({e})"
    ))?;
    Ok(owner)
}

fn open_workbench(addr: SocketAddr) {
    let url = format!("http://{addr}");
    #[cfg(target_os = "windows")]
    let mut opener = {
        let mut cmd = tokio::process::Command::new("cmd.exe");
        cmd.args(["/D", "/C", "start", "", &url]);
        cmd
    };
    #[cfg(not(target_os = "windows"))]
    let mut opener = {
        let mut cmd = tokio::process::Command::new(if cfg!(target_os = "macos") { "open" } else { "xdg-open" });
        cmd.arg(&url);
        cmd
    };
    opener
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    tokio::spawn(async move {
        if !opener.status().await.is_ok_and(|s| s.success()) {
            eprintln!("[Baton] 浏览器未能自动打开，请手动访问: {url}");
        }
    });
}

async fn run_server(
    store: Arc<SqliteStore>,
    host: String,
    port: u16,
    web_dist: Option<PathBuf>,
    open_browser: bool,
) -> anyhow::Result<()> {
    let ip: IpAddr = host.parse()?;
    let listener = tokio::net::TcpListener::bind(SocketAddr::new(ip, port)).await?;
    let bound_addr = listener.local_addr()?;
    let mut addr = bound_addr;
    if addr.ip().is_unspecified() {
        addr.set_ip(if addr.is_ipv4() { IpAddr::from([127, 0, 0, 1]) } else { IpAddr::from(std::net::Ipv6Addr::LOCALHOST) });
    }
    let interrupted = store.recover_interrupted_runs()?;
    if interrupted > 0 { tracing::warn!("已将 {interrupted} 条未完成的运行标为中断，未自动重跑"); }
    let engine = HarnessEngine::new(store.clone());

    let state = Arc::new(AppState {
        store,
        engine,
        run_channels: Mutex::new(HashMap::new()),
        run_cancels: Mutex::new(HashMap::new()),
    });

    let api = Router::new()
        .route("/health", get(health))
        .route("/agents", get(list_agents))
        .route("/agents/desktop-apps", get(list_desktop_apps))
        .route("/providers", get(list_providers).post(upsert_provider))
        .route("/providers/test", post(extras::test_provider_handler))
        .route("/providers/{id}", delete(delete_provider))
        .route("/workspace/import-file", post(extras::import_file_handler))
        .route("/workspace/scan-dir", post(extras::scan_workspace_dir_handler))
        .route("/workspace/bundle-files", post(extras::bundle_workspace_files_handler))
        .route(
            "/routing-profiles",
            get(list_routing_profiles).post(upsert_routing_profile),
        )
        .route("/routing-profiles/{id}", delete(delete_routing_profile))
        .route(
            "/prompt-presets",
            get(list_prompt_presets).post(upsert_prompt_preset),
        )
        .route("/prompt-presets/{id}", delete(delete_prompt_preset))
        .route("/prompt/preview", post(preview_prompt))
        .route("/workflows", get(list_workflows).post(save_workflow))
        .route("/workflows/generate", post(extras::generate_workflow_handler))
        .route(
            "/workflows/{id}",
            get(get_workflow).put(update_workflow).delete(delete_workflow),
        )
        .route(
            "/workflows/{id}/export",
            get(export_workflow_safe).post(export_workflow_draft),
        )
        .route("/workflows/{id}/apply-profile", post(apply_profile_to_workflow))
        .route("/workflows/{id}/launch-agent", post(launch_agent_for_workflow))
        .route("/workflows/{id}/runs", get(list_workflow_runs).post(start_run))
        .route("/runs/replay", post(replay_manifest))
        .route("/runs/{run_id}", get(get_run))
        .route("/runs/{run_id}/export", get(extras::export_run_bundle_handler))
        .route("/runs/{run_id}/export.zip", get(extras::export_run_zip_handler))
        .route("/runs/{run_id}/events", get(stream_run_events))
        .route("/runs/{run_id}/resume", post(resume_run_hitl))
        .route("/runs/{run_id}/cancel", post(cancel_run))
        .route("/cache", delete(clear_cache))
        .layer(axum::Extension(addr))
        .fallback(api_not_found);

    let mut app = Router::new()
        .nest("/api", api)
        .layer(middleware::from_fn(no_cache_html_and_api))
        .layer(
            CorsLayer::new()
                .allow_origin(Any)
                .allow_methods(Any)
                .allow_headers(Any),
        )
        .with_state(state);

    if let Some(dir) = web_dist.filter(|d| d.exists()) {
        let index_file = dir.join("index.html");
        app = app.fallback_service(ServeDir::new(&dir).fallback(ServeFile::new(index_file)));
        tracing::info!(dir = %dir.display(), "Serving Canvas Studio from disk override");
    } else {
        app = app.fallback(serve_embedded_web);
        tracing::info!("Serving Canvas Studio from single-binary embedded assets");
    }

    // Report the actual socket, even for port 0, wildcard binds, or disabled logging.
    eprintln!("Baton server listening on http://{addr} (监听 {bound_addr})");
    let has_env = |key: &str| std::env::var_os(key).is_some_and(|value| !value.is_empty());
    let headless = cfg!(target_os = "linux") && !has_env("DISPLAY") && !has_env("WAYLAND_DISPLAY");
    if headless || has_env("SSH_CONNECTION") || has_env("SSH_TTY") {
        eprintln!("[Baton] 远程访问可使用 SSH 端口转发 ssh -L {}:{addr} <host>", addr.port());
    }
    #[cfg(unix)]
    eprintln!("[Baton] 按 Ctrl+C 停止服务");
    if open_browser && !headless && std::env::var("BATON_NO_BROWSER").as_deref() != Ok("1") {
        open_workbench(addr);
    }
    axum::serve(listener, app).await?;
    Ok(())
}

async fn serve_embedded_web(uri: Uri) -> Response {
    let raw_path = uri.path().trim_start_matches('/');
    let path = if raw_path.is_empty() {
        "index.html"
    } else {
        raw_path
    };

    if let Some(file) = EmbeddedWeb::get(path) {
        let mime = mime_guess::from_path(path).first_or_octet_stream();
        let mut resp = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, mime.as_ref())],
            file.data.into_owned(),
        )
            .into_response();
        if path == "index.html" {
            resp.headers_mut().insert(
                header::CACHE_CONTROL,
                HeaderValue::from_static("no-store, no-cache, must-revalidate"),
            );
        }
        return resp;
    }

    // SPA fallback to index.html for client routes
    if let Some(index) = EmbeddedWeb::get("index.html") {
        let mut resp = (
            StatusCode::OK,
            [(header::CONTENT_TYPE, "text/html; charset=utf-8")],
            index.data.into_owned(),
        )
            .into_response();
        resp.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, no-cache, must-revalidate"),
        );
        return resp;
    }

    (StatusCode::NOT_FOUND, "Embedded frontend assets not found").into_response()
}

fn mask_api_key(key: &str) -> String {
    let trimmed = key.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if baton_providers::secrets::is_pure_env_placeholder(trimmed) {
        return trimmed.to_string();
    }
    if baton_providers::secrets::is_keychain_ref(trimmed) {
        return "•••• (系统钥匙串)".into();
    }
    let chars: Vec<char> = trimmed.chars().collect();
    if chars.len() <= 8 {
        return "••••••".into();
    }
    let prefix: String = chars.iter().take(4).collect();
    let suffix: String = chars[chars.len() - 4..].iter().collect();
    format!("{prefix}••••{suffix}")
}

fn mask_provider(mut p: ProviderConfig) -> ProviderConfig {
    p.api_key = mask_api_key(&p.api_key);
    p
}

async fn health() -> impl IntoResponse {
    Json(json!({ "status": "ok", "service": "baton" }))
}

async fn list_agents() -> impl IntoResponse {
    Json(detect_agent_clis())
}

async fn list_desktop_apps() -> impl IntoResponse {
    Json(list_installed_desktop_apps())
}

async fn list_providers(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    match state.store.list_providers() {
        Ok(items) => {
            let masked: Vec<ProviderConfig> = items.into_iter().map(mask_provider).collect();
            (StatusCode::OK, Json(json!(masked))).into_response()
        }
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn upsert_provider(
    State(state): State<Arc<AppState>>,
    Json(mut provider): Json<ProviderConfig>,
) -> impl IntoResponse {
    // Preserve stored secret if the client submits the masked placeholder unchanged.
    if provider.api_key.contains("••••") {
        if let Ok(existing_map) = state.store.provider_map() {
            if let Some(existing) = existing_map.get(&provider.id) {
                provider.api_key = existing.api_key.clone();
            }
        }
    } else if provider.api_key.trim().is_empty() {
        baton_providers::secrets::delete_provider_secret(&provider.id);
    } else {
        let (stored_value, _in_keychain) =
            baton_providers::secrets::store_provider_secret(&provider.id, &provider.api_key);
        provider.api_key = stored_value;
    }
    match state.store.upsert_provider(&provider) {
        Ok(()) => (StatusCode::OK, Json(mask_provider(provider))).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn delete_provider(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    baton_providers::secrets::delete_provider_secret(&id);
    match state.store.delete_provider(&id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn list_routing_profiles(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    match state.store.list_routing_profiles() {
        Ok(items) => (StatusCode::OK, Json(items)).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn upsert_routing_profile(
    State(state): State<Arc<AppState>>,
    Json(mut profile): Json<ModelRoutingProfile>,
) -> impl IntoResponse {
    if profile.id.trim().is_empty() {
        profile.id = format!("profile-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    }
    match state.store.upsert_routing_profile(&profile) {
        Ok(()) => (StatusCode::OK, Json(profile)).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn delete_routing_profile(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.store.delete_routing_profile(&id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn list_prompt_presets(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    match state.store.list_prompt_presets() {
        Ok(items) => (StatusCode::OK, Json(items)).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn upsert_prompt_preset(
    State(state): State<Arc<AppState>>,
    Json(mut preset): Json<PromptPreset>,
) -> impl IntoResponse {
    if preset.id.trim().is_empty() {
        preset.id = format!("preset-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    }
    match state.store.upsert_prompt_preset(&preset) {
        Ok(()) => (StatusCode::OK, Json(preset)).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn delete_prompt_preset(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.store.delete_prompt_preset(&id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn preview_prompt(Json(req): Json<PromptPreviewRequest>) -> impl IntoResponse {
    let mut upstream = HashMap::new();
    let mut parent_ids = Vec::new();
    for (k, v) in req.sample_inputs {
        parent_ids.push(k.clone());
        upstream.insert(
            k.clone(),
            Artifact {
                node_id: k,
                content: v,
                structured_data: None,
                cache_key: String::new(),
                provider_used: None,
                model_used: None,
                usage: UsageStats::default(),
                iteration: 1,
                created_at: Utc::now(),
            },
        );
    }
    parent_ids.sort();
    match render_node_prompt(
        &req.config,
        &upstream,
        &parent_ids,
        req.revision_feedback.as_deref(),
    ) {
        Ok(rendered) => {
            let total_chars =
                rendered.system_prompt.chars().count() + rendered.user_prompt.chars().count();
            let estimated_tokens = ((total_chars as f64) / 3.2).ceil() as u32;
            (
                StatusCode::OK,
                Json(PromptPreviewResponse {
                    system_prompt: rendered.system_prompt,
                    user_prompt: rendered.user_prompt,
                    estimated_tokens,
                }),
            )
                .into_response()
        }
        Err(e) => error_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn list_workflows(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    match state.store.list_workflows() {
        Ok(items) => (StatusCode::OK, Json(items)).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn get_workflow(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.store.get_workflow(&id) {
        Ok(Some(wf)) => (StatusCode::OK, Json(wf)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Workflow not found" })),
        )
            .into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn save_workflow(
    State(state): State<Arc<AppState>>,
    Json(mut wf): Json<WorkflowGraph>,
) -> impl IntoResponse {
    if wf.id.trim().is_empty() {
        wf.id = format!("wf-{}", &uuid::Uuid::new_v4().to_string()[..8]);
    }
    wf.updated_at = Utc::now();
    match state.store.upsert_workflow(&wf) {
        Ok(()) => (StatusCode::OK, Json(wf)).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn update_workflow(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Json(mut wf): Json<WorkflowGraph>,
) -> impl IntoResponse {
    wf.id = id;
    wf.updated_at = Utc::now();
    match state.store.upsert_workflow(&wf) {
        Ok(()) => (StatusCode::OK, Json(wf)).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn delete_workflow(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.store.delete_workflow(&id) {
        Ok(()) => StatusCode::NO_CONTENT.into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

#[derive(serde::Deserialize, Default)]
struct ExportWorkflowQuery {
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    raw: Option<bool>,
}

async fn export_workflow_safe(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
    Query(query): Query<ExportWorkflowQuery>,
) -> impl IntoResponse {
    let wf = match state.store.get_workflow(&id) {
        Ok(Some(w)) => w,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Workflow not found" })),
            )
                .into_response()
        }
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    let (workflow, report) = if query.raw.unwrap_or(false) {
        (wf, Default::default())
    } else {
        baton_providers::secrets::sanitize_workflow_for_export(&wf, query.workspace.as_deref())
    };
    (
        StatusCode::OK,
        Json(SafeExportWorkflowResponse { workflow, report }),
    )
        .into_response()
}

// Export the current canvas, including unsaved edits, without changing the stored workflow.
async fn export_workflow_draft(
    Path(id): Path<String>,
    Query(query): Query<ExportWorkflowQuery>,
    Json(wf): Json<WorkflowGraph>,
) -> Response {
    if id != wf.id {
        return (
            StatusCode::BAD_REQUEST,
            Json(json!({ "error": "Workflow ID does not match the draft" })),
        )
            .into_response();
    }
    let (workflow, report) =
        baton_providers::secrets::sanitize_workflow_for_export(&wf, query.workspace.as_deref());
    Json(SafeExportWorkflowResponse { workflow, report }).into_response()
}

async fn apply_profile_to_workflow(
    State(state): State<Arc<AppState>>,
    Path(workflow_id): Path<String>,
    Json(req): Json<ApplyProfileRequest>,
) -> impl IntoResponse {
    let wf = match state.store.get_workflow(&workflow_id) {
        Ok(Some(wf)) => wf,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Workflow not found" })),
            )
                .into_response()
        }
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    let profile = match state.store.get_routing_profile(&req.profile_id) {
        Ok(Some(p)) => p,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Routing profile not found" })),
            )
                .into_response()
        }
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    let (updated_wf, replacements) =
        apply_routing_profile(&wf, &profile, req.update_context_dialect);
    if let Err(e) = state.store.upsert_workflow(&updated_wf) {
        return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e);
    }

    (
        StatusCode::OK,
        Json(ApplyProfileResponse {
            workflow: updated_wf,
            replacements,
        }),
    )
        .into_response()
}

async fn launch_agent_for_workflow(
    State(state): State<Arc<AppState>>,
    Path(workflow_id): Path<String>,
    axum::Extension(addr): axum::Extension<SocketAddr>,
    Json(req): Json<LaunchAgentRequest>,
) -> impl IntoResponse {
    let wf = match state.store.get_workflow(&workflow_id) {
        Ok(Some(wf)) => wf,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Workflow not found" })),
            )
                .into_response()
        }
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    let providers = match state.store.provider_map() {
        Ok(p) => p,
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    let profile = match &req.routing_profile_id {
        Some(pid) if !pid.trim().is_empty() => match state.store.get_routing_profile(pid) {
            Ok(Some(p)) => Some(p),
            Ok(None) => return error_resp(StatusCode::NOT_FOUND, anyhow::anyhow!("路由策略不存在，请重新选择")) ,
            Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
        },
        _ => None,
    };

    match launch_or_export_at(&wf, &providers, profile.as_ref(), &req, Some(addr)).await {
        Ok(resp) => (StatusCode::OK, Json(resp)).into_response(),
        Err(e) => error_resp(StatusCode::BAD_REQUEST, e),
    }
}

async fn list_workflow_runs(
    State(state): State<Arc<AppState>>,
    Path(id): Path<String>,
) -> impl IntoResponse {
    match state.store.list_runs_for_workflow(&id) {
        Ok(runs) => (StatusCode::OK, Json(runs)).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

async fn start_run(
    State(state): State<Arc<AppState>>,
    Path(workflow_id): Path<String>,
    Json(req): Json<StartRunRequest>,
) -> impl IntoResponse {
    let wf = match state.store.get_workflow(&workflow_id) {
        Ok(Some(wf)) => wf,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Workflow not found" })),
            )
                .into_response()
        }
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    submit_run(state, wf, req)
}

#[derive(serde::Deserialize)]
struct ReplayManifest {
    workflow: WorkflowGraph,
    routing_profile_id: Option<String>,
}

// Only dispatch the graph read from this instance's database. The manifest
// verifies its expected contents and model mapping, without overwriting it.
async fn replay_manifest(
    State(state): State<Arc<AppState>>,
    Json(manifest): Json<ReplayManifest>,
) -> Response {
    let mut graph = match state.store.get_workflow(&manifest.workflow.id) {
        Ok(Some(g)) => g,
        Ok(None) => return error_resp(StatusCode::NOT_FOUND, anyhow::anyhow!("本实例中没有该工作流")),
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if let Some(id) = manifest.routing_profile_id {
        let profile = match state.store.get_routing_profile(&id) {
            Ok(Some(p)) => p,
            Ok(None) => return error_resp(StatusCode::CONFLICT, anyhow::anyhow!("导出的路由策略已不存在")),
            Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
        };
        graph = apply_routing_profile(&graph, &profile, true).0;
    }
    // A subsequent save can change only the timestamp, which does not alter execution.
    let mut expected = manifest.workflow;
    expected.updated_at = graph.updated_at;
    let same_graph = matches!((serde_json::to_value(&expected), serde_json::to_value(&graph)),
        (Ok(a), Ok(b)) if a == b);
    if !same_graph {
        return error_resp(StatusCode::CONFLICT, anyhow::anyhow!("工作流或模型路由已变更。请核对导出快照后重新生成复现包。"));
    }
    submit_run(state, graph, StartRunRequest::default())
}

fn submit_run(state: Arc<AppState>, wf: WorkflowGraph, req: StartRunRequest) -> Response {
    let providers = match state.store.provider_map() {
        Ok(p) => p,
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    let (run, target_set) = match state.engine.prepare_run(&wf, &req) {
        Ok(pair) => pair,
        Err(e) => return error_resp(StatusCode::BAD_REQUEST, e),
    };

    let run_snapshot = run.clone();
    let tx = state.channel_for_run(&run.id);
    let (owner, cancel_rx) = state.register_cancel(&run.id);
    let engine = state.engine.clone();
    let state_cleanup = state.clone();
    let rid = run.id.clone();

    tokio::spawn(async move {
        let task = engine.execute_run_cancellable(
            wf, providers, run, target_set, req, tx.clone(), cancel_rx,
        );
        match std::panic::AssertUnwindSafe(task).catch_unwind().await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => state_cleanup.fail_worker(&rid, &err.to_string(), &tx),
            Err(_) => state_cleanup.fail_worker(&rid, "Workflow task panicked", &tx),
        }
        state_cleanup.cleanup_worker(&rid, &owner);
    });

    (StatusCode::ACCEPTED, Json(run_snapshot)).into_response()
}

async fn cancel_run(
    State(state): State<Arc<AppState>>,
    Path(run_id): Path<String>,
) -> impl IntoResponse {
    let signalled = state.trigger_cancel(&run_id);
    (
        StatusCode::OK,
        Json(json!({ "run_id": run_id, "cancelled": signalled })),
    )
        .into_response()
}

async fn get_run(
    State(state): State<Arc<AppState>>,
    Path(run_id): Path<String>,
) -> impl IntoResponse {
    match state.store.load_run(&run_id) {
        Ok(Some(run)) => (StatusCode::OK, Json(run)).into_response(),
        Ok(None) => (
            StatusCode::NOT_FOUND,
            Json(json!({ "error": "Run not found" })),
        )
            .into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

/// Synthesise the event a late subscriber missed from the persisted run.
fn snapshot_event(run: &WorkflowRun) -> Option<RunEvent> {
    match run.status {
        RunStatus::Running => None,
        RunStatus::WaitingHuman => {
            let st = run.node_states.values()
                .filter(|s| s.status == NodeRunStatus::WaitingHuman)
                .min_by_key(|s| &s.node_id)?;
            let draft = st.output.as_ref();
            Some(RunEvent::HumanInputRequired {
                run_id: run.id.clone(), node_id: st.node_id.clone(),
                instructions: baton_engine::review_instructions(run, &st.node_id),
                draft_content: draft.map(|a| a.content.clone()).unwrap_or_default(),
            })
        }
        _ => Some(RunEvent::RunCompleted {
            run_id: run.id.clone(), status: run.status.clone(),
            total_cost_usd: run.total_cost_usd, total_tokens: run.total_tokens,
        }),
    }
}

fn sse_event(ev: RunEvent) -> Option<Result<Event, Infallible>> {
    serde_json::to_string(&ev).ok().map(|s| Ok(Event::default().data(s)))
}

async fn stream_run_events(
    State(state): State<Arc<AppState>>,
    Path(run_id): Path<String>,
) -> Response {
    // Subscribe first, then read. If completion races the snapshot, it is
    // either in the snapshot or already in the broadcast queue.
    // If no worker is registered yet, also prevent registration in the gap
    // between reading a Running record and installing the first subscriber.
    let mut channels = state.run_channels.lock().unwrap();
    let rx = channels.get(&run_id).map(|tx| tx.subscribe());
    let run = match state.store.load_run(&run_id) {
        Ok(Some(r)) => r,
        Ok(None) => return error_resp(StatusCode::NOT_FOUND, anyhow::anyhow!("Run not found")),
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };
    if let Some(ev) = snapshot_event(&run) {
        return Sse::new(tokio_stream::iter(sse_event(ev))).into_response();
    }
    let rx = rx.unwrap_or_else(|| channels.entry(run_id.clone())
        .or_insert_with(|| broadcast::channel(512).0).subscribe());
    drop(channels);
    let stream = BroadcastStream::new(rx).filter_map(move |msg| {
        let ev = match msg {
            Ok(ev) => ev,
            Err(_) => snapshot_event(&state.store.load_run(&run_id).ok()??)?,
        };
        sse_event(ev)
    });
    Sse::new(stream).keep_alive(KeepAlive::default()).into_response()
}

// Nested checkpoints can share a visible parent node ID. Bind an approval
// to the exact snapshot the editor displayed. Older API clients can omit it.
#[derive(serde::Deserialize)]
struct CheckpointDecision {
    #[serde(default)]
    expected_updated_at: Option<chrono::DateTime<Utc>>,
    #[serde(flatten)]
    resume: HitlResumeRequest,
}

async fn resume_run_hitl(
    State(state): State<Arc<AppState>>,
    Path(run_id): Path<String>,
    Json(decision): Json<CheckpointDecision>,
) -> impl IntoResponse {
    let resume = decision.resume;
    let run = match state.store.load_run(&run_id) {
        Ok(Some(r)) => r,
        Ok(None) => {
            return (
                StatusCode::NOT_FOUND,
                Json(json!({ "error": "Run not found" })),
            )
                .into_response()
        }
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    if run.parent_run_id.is_some() {
        return error_resp(StatusCode::CONFLICT, anyhow::anyhow!("请在父工作流中处理子流程审批"));
    }
    if decision.expected_updated_at.is_some_and(|version| version != run.updated_at) {
        return error_resp(StatusCode::CONFLICT, anyhow::anyhow!("审批内容已更新，请重新打开本次运行后审阅"));
    }
    if run.status != RunStatus::WaitingHuman || !run.node_states.get(&resume.node_id)
        .is_some_and(|st| st.status == NodeRunStatus::WaitingHuman)
    {
        return error_resp(StatusCode::CONFLICT, anyhow::anyhow!("当前节点不在等待审批，请刷新运行状态"));
    }
    let wf = match run.workflow_snapshot.as_ref() {
        Some(snapshot) => snapshot.clone(),
        None => match state.store.get_workflow(&run.workflow_id) {
            Ok(Some(w)) => w,
            Ok(None) => return error_resp(StatusCode::NOT_FOUND, anyhow::anyhow!("Workflow not found")),
            Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
        },
    };

    let providers = match state.store.provider_map() {
        Ok(p) => p,
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    };

    if let Err(err) = baton_engine::validate_handoff(&run, &resume) {
        return error_resp(StatusCode::BAD_REQUEST, err);
    }
    match state.store.claim_checkpoint(&run, &resume.node_id) {
        Ok(true) => {}
        Ok(false) => return error_resp(StatusCode::CONFLICT, anyhow::anyhow!("此审批已经处理")),
        Err(e) => return error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
    let (owner, cancel_rx) = state.register_cancel(&run_id);
    let tx = state.channel_for_run(&run_id);
    let engine = state.engine.clone();
    let state_cleanup = state.clone();
    let rid = run_id.clone();

    tokio::spawn(async move {
        let task = engine.resume_hitl_preclaimed(
            wf, providers, &rid, resume, tx.clone(), cancel_rx,
        );
        match std::panic::AssertUnwindSafe(task).catch_unwind().await {
            Ok(Ok(_)) => {}
            Ok(Err(err)) => state_cleanup.fail_worker(&rid, &err.to_string(), &tx),
            Err(_) => state_cleanup.fail_worker(&rid, "Resume task panicked", &tx),
        }
        state_cleanup.cleanup_worker(&rid, &owner);
    });

    (
        StatusCode::ACCEPTED,
        Json(json!({ "status": "resuming", "run_id": run_id })),
    )
        .into_response()
}

async fn clear_cache(State(state): State<Arc<AppState>>) -> impl IntoResponse {
    match state.store.clear_cache() {
        Ok(deleted) => (StatusCode::OK, Json(json!({ "cleared": deleted }))).into_response(),
        Err(e) => error_resp(StatusCode::INTERNAL_SERVER_ERROR, e),
    }
}

pub(crate) fn error_resp(status: StatusCode, err: anyhow::Error) -> axum::response::Response {
    (status, Json(json!({ "error": err.to_string() }))).into_response()
}

async fn api_not_found() -> impl IntoResponse {
    (
        StatusCode::NOT_FOUND,
        Json(json!({ "error": "API endpoint not found — ensure baton server is restarted with the latest build" })),
    )
}

async fn no_cache_html_and_api(req: axum::extract::Request, next: Next) -> Response {
    let path = req.uri().path().to_string();
    let mut resp = next.run(req).await;
    if path == "/" || path.ends_with(".html") || path.starts_with("/api/") {
        resp.headers_mut().insert(
            header::CACHE_CONTROL,
            HeaderValue::from_static("no-store, no-cache, must-revalidate"),
        );
    }
    resp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn masks_api_keys_safely() {
        assert_eq!(mask_api_key(""), "");
        assert_eq!(mask_api_key("short"), "••••••");
        assert_eq!(mask_api_key("sk-ant-1234567890abcd"), "sk-a••••abcd");
        assert_eq!(mask_api_key("${OPENAI_API_KEY}"), "${OPENAI_API_KEY}");
        assert_eq!(mask_api_key("keychain://baton/relay-openai"), "•••• (系统钥匙串)");
    }

    #[test]
    fn builds_valid_store_zip_archive() {
        let zip = extras::build_store_zip(&[
            ("REPORT.md".into(), b"# Baton Report\n".to_vec()),
            ("files/demo.py".into(), b"print(42)\n".to_vec()),
        ]);
        assert!(zip.starts_with(b"PK\x03\x04"));
        assert!(zip.windows(4).any(|w| w == b"PK\x05\x06"));
    }
}
