pub mod secrets;

use anyhow::{anyhow, Context, Result};
use eventsource_stream::Eventsource;
use futures::StreamExt;
use baton_schema::{ProviderConfig, ProviderKind, ProviderTestResponse, UsageStats};
use reqwest::Client;
use serde_json::{json, Value};
use std::process::Stdio;
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::sync::mpsc;

#[derive(Debug, Clone)]
pub struct ImageInput {
    pub mime_type: String,
    pub base64_data: String,
}

#[derive(Debug, Clone)]
pub struct CompletionRequest {
    pub model: String,
    pub system_prompt: String,
    pub user_prompt: String,
    pub temperature: Option<f32>,
    pub max_tokens: Option<u32>,
    /// Used by the Mock provider to synthesize realistic domain-specific demo output.
    pub domain_hint: String,
    pub iteration: u32,
    /// Optional multimodal images propagated from Input node attachments.
    pub images: Vec<ImageInput>,
    /// Optional working directory for local Agent CLI execution (e.g. isolated Git worktree).
    pub workdir: Option<std::path::PathBuf>,
}

#[derive(Debug, Clone)]
pub struct CompletionResponse {
    pub content: String,
    pub provider_id: String,
    pub model: String,
    pub usage: UsageStats,
}

/// Unified Model Gateway supporting Official APIs, OpenAI-compatible Relays, Local Agent CLIs, and Mock demos.
#[derive(Clone)]
pub struct ModelGateway {
    client: Client,
}

impl Default for ModelGateway {
    fn default() -> Self {
        Self::new()
    }
}

impl ModelGateway {
    pub fn new() -> Self {
        let client = Client::builder()
            .timeout(Duration::from_secs(180))
            .build()
            .expect("failed to build reqwest client");
        Self { client }
    }

    /// Test provider connectivity, measure latency, and auto-discover live `/models`.
    pub async fn test_provider(&self, provider: &ProviderConfig) -> ProviderTestResponse {
        let start = Instant::now();
        let resolved_provider = match secrets::resolve_provider_runtime(provider) {
            Ok(p) => p,
            Err(e) => {
                return ProviderTestResponse {
                    ok: false,
                    latency_ms: start.elapsed().as_millis() as u64,
                    discovered_models: vec![],
                    message: e.to_string(),
                };
            }
        };
        let provider = &resolved_provider;
        match provider.kind {
            ProviderKind::Mock => ProviderTestResponse {
                ok: true,
                latency_ms: start.elapsed().as_millis().max(1) as u64,
                discovered_models: provider.default_models.clone(),
                message: "本地 Mock Demo 运行正常，无需 API Key 即可验证全部画布与沙盒功能。".into(),
            },
            ProviderKind::AgentCli => {
                let bin = provider.cli_command.as_deref().unwrap_or("").trim();
                if bin.is_empty() {
                    return ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: "未配置 CLI 命令名（如 claude / codex / agy）。".into(),
                    };
                }
                let check = async {
                    let mut cmd = build_cli_command(bin, &["--version".into()])?;
                    checked_command_output(&mut cmd).await
                }.await;
                ProviderTestResponse {
                    ok: check.is_ok(),
                    latency_ms: start.elapsed().as_millis() as u64,
                    // --version verifies that the program runs. It does not list models.
                    discovered_models: vec![],
                    message: match check {
                        Ok(version) => {
                            let note = if provider.cli_args_template.iter().any(|s| s.contains("{{model}}")) {
                                "实际可用模型以 CLI 为准"
                            } else {
                                "参数模板未指定模型，模型由 CLI 决定"
                            };
                            format!("`{bin}` 版本检查成功。{version}。{note}。")
                        }
                        Err(e) => format!("`{bin} --version` 检查失败。{e}"),
                    },
                }
            }
            ProviderKind::AgentDesktop => {
                let app_name = provider
                    .desktop_app
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .or_else(|| provider.base_url.strip_prefix("desktop://").filter(|s| !s.is_empty()))
                    .unwrap_or("")
                    .trim();
                if app_name.is_empty() {
                    return ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: "未配置桌面端应用名称或可执行路径 (.app / .exe / .lnk，如 DeepSeek Harness / Antigravity / Claude)。".into(),
                    };
                }
                match find_desktop_app_on_host(app_name) {
                    Some(resolved) => ProviderTestResponse {
                        ok: true,
                        latency_ms: start.elapsed().as_millis().max(1) as u64,
                        discovered_models: vec![],
                        message: format!("找到桌面端应用 `{app_name}` ({resolved})。模型由桌面端决定，运行时需要人工回填结果。"),
                    },
                    None => ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: format!("未在本机应用目录或开始菜单中找到桌面端应用 `{app_name}`，请检查名称或填写完整可执行路径 (.app / .exe / .lnk)。"),
                    },
                }
            }
            ProviderKind::OpenaiCompatible => {
                if provider.api_key.trim().is_empty() {
                    return ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: "请先填入 API Key 再测试中转站连通性。".into(),
                    };
                }
                let base = provider.base_url.trim_end_matches('/');
                let base_root = base.strip_suffix("/chat/completions").unwrap_or(base);
                let url = format!("{base_root}/models");
                let mut req = self.client.get(&url).bearer_auth(&provider.api_key);
                for (k, v) in &provider.extra_headers {
                    req = req.header(k, v);
                }
                match req.send().await {
                    Ok(resp) => {
                        let status = resp.status();
                        let latency_ms = start.elapsed().as_millis() as u64;
                        if !status.is_success() {
                            let body = resp.text().await.unwrap_or_default();
                            return ProviderTestResponse {
                                ok: false,
                                latency_ms,
                                discovered_models: vec![],
                                message: format!("HTTP {status}: {}", body.chars().take(240).collect::<String>()),
                            };
                        }
                        let v: Value = resp.json().await.unwrap_or_default();
                        let mut models: Vec<String> = v["data"]
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|m| m["id"].as_str().map(String::from))
                                    .collect()
                            })
                            .unwrap_or_default();
                        models.sort();
                        models.dedup();
                        ProviderTestResponse {
                            ok: true,
                            latency_ms,
                            message: format!("连通成功 ({latency_ms}ms)，拉取到 {} 个可用模型。", models.len()),
                            discovered_models: models,
                        }
                    }
                    Err(e) => ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: format!("连接失败 ({url}): {e}"),
                    },
                }
            }
            ProviderKind::Anthropic => {
                if provider.api_key.trim().is_empty() {
                    return ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: "请先填入 Anthropic API Key。".into(),
                    };
                }
                let base = provider.base_url.trim_end_matches('/');
                let base_root = base.strip_suffix("/messages").unwrap_or(base);
                let url = format!("{base_root}/models");
                let resp = self
                    .client
                    .get(&url)
                    .header("x-api-key", &provider.api_key)
                    .header("anthropic-version", "2023-06-01")
                    .send()
                    .await;
                match resp {
                    Ok(r) if r.status().is_success() => {
                        let latency_ms = start.elapsed().as_millis() as u64;
                        let v: Value = r.json().await.unwrap_or_default();
                        let models: Vec<String> = v["data"]
                            .as_array()
                            .map(|arr| arr.iter().filter_map(|m| m["id"].as_str().map(String::from)).collect())
                            .unwrap_or_default();
                        ProviderTestResponse {
                            ok: true,
                            latency_ms,
                            message: format!("Anthropic 原生接口连通 ({latency_ms}ms)，拉取 {} 个模型。", models.len()),
                            discovered_models: models,
                        }
                    }
                    Ok(r) => ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: format!("HTTP {} from Anthropic", r.status()),
                    },
                    Err(e) => ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: format!("连接 Anthropic 失败: {e}"),
                    },
                }
            }
            ProviderKind::Gemini => {
                if provider.api_key.trim().is_empty() {
                    return ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: "请先填入 Gemini API Key。".into(),
                    };
                }
                let base = provider.base_url.trim_end_matches('/');
                let url = format!("{base}/models?key={}", provider.api_key);
                match self.client.get(&url).send().await {
                    Ok(r) if r.status().is_success() => {
                        let latency_ms = start.elapsed().as_millis() as u64;
                        let v: Value = r.json().await.unwrap_or_default();
                        let models: Vec<String> = v["models"]
                            .as_array()
                            .map(|arr| {
                                arr.iter()
                                    .filter_map(|m| m["name"].as_str().map(|s| s.trim_start_matches("models/").to_string()))
                                    .collect()
                            })
                            .unwrap_or_default();
                        ProviderTestResponse {
                            ok: true,
                            latency_ms,
                            message: format!("Gemini 原生接口连通 ({latency_ms}ms)，拉取 {} 个模型。", models.len()),
                            discovered_models: models,
                        }
                    }
                    Ok(r) => ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: format!("HTTP {} from Gemini", r.status()),
                    },
                    Err(e) => ProviderTestResponse {
                        ok: false,
                        latency_ms: start.elapsed().as_millis() as u64,
                        discovered_models: vec![],
                        message: format!("连接 Gemini 失败: {e}"),
                    },
                }
            }
        }
    }

    /// Execute a completion with automatic retry and optional fallback provider failover.
    pub async fn complete_with_fallback(
        &self,
        primary: &ProviderConfig,
        req: &CompletionRequest,
        fallback: Option<(&ProviderConfig, &str)>,
        delta_tx: Option<mpsc::UnboundedSender<String>>,
    ) -> Result<CompletionResponse> {
        let mut deltas = OutputDeltas::new(delta_tx);
        let mut last_err = None;
        for attempt in 0..2 {
            match self.complete_once(primary, req, &mut deltas).await {
                Ok(resp) => return Ok(resp),
                Err(err) => {
                    tracing::warn!(
                        provider = %primary.id,
                        model = %req.model,
                        attempt,
                        error = %err,
                        "Primary model call failed"
                    );
                    deltas.before_retry();
                    last_err = Some(err);
                    if attempt == 0 && !matches!(primary.kind, ProviderKind::Mock | ProviderKind::AgentCli | ProviderKind::AgentDesktop) {
                        tokio::time::sleep(Duration::from_millis(500)).await;
                    } else {
                        break;
                    }
                }
            }
        }

        if let Some((fb_provider, fb_model)) = fallback {
            tracing::info!(
                fallback_provider = %fb_provider.id,
                fallback_model = %fb_model,
                "Failing over to fallback provider"
            );
            let mut fb_req = req.clone();
            fb_req.model = fb_model.to_string();
            return self.complete_once(fb_provider, &fb_req, &mut deltas).await;
        }

        Err(last_err.unwrap_or_else(|| anyhow!("Model invocation failed")))
    }

    async fn complete_once(
        &self,
        provider: &ProviderConfig,
        req: &CompletionRequest,
        deltas: &mut OutputDeltas,
    ) -> Result<CompletionResponse> {
        let start = Instant::now();
        let resolved_provider = secrets::resolve_provider_runtime(provider)?;
        let provider = &resolved_provider;
        let (content, prompt_tokens, completion_tokens) = match provider.kind {
            ProviderKind::Mock => self.call_mock(req, deltas).await?,
            ProviderKind::OpenaiCompatible => {
                self.call_openai_compatible(provider, req, deltas).await?
            }
            ProviderKind::Anthropic => self.call_anthropic(provider, req, deltas).await?,
            ProviderKind::Gemini => self.call_gemini(provider, req, deltas).await?,
            ProviderKind::AgentCli => self.call_agent_cli(provider, req, deltas).await?,
            ProviderKind::AgentDesktop => self.call_agent_desktop(provider, req).await?,
        };

        let latency_ms = start.elapsed().as_millis() as u64;
        let total_tokens = prompt_tokens + completion_tokens;
        let estimated_cost_usd =
            estimate_cost_usd(&req.model, prompt_tokens, completion_tokens, &provider.kind);

        Ok(CompletionResponse {
            content,
            provider_id: provider.id.clone(),
            // A CLI accepting a model flag is not confirmation of the model actually used.
            model: match provider.kind {
                ProviderKind::AgentCli if cli_passes_model(provider, &req.model) => {
                    format!("CLI 请求 · {}", req.model)
                }
                ProviderKind::AgentCli => "由 CLI 决定".into(),
                ProviderKind::AgentDesktop => "由桌面应用决定".into(),
                _ => req.model.clone(),
            },
            usage: UsageStats {
                prompt_tokens,
                completion_tokens,
                total_tokens,
                estimated_cost_usd,
                latency_ms,
            },
        })
    }

    /// Launch a local Agent Desktop application (e.g. DeepSeek Harness.app) with a prepared prompt handoff.
    async fn call_agent_desktop(
        &self,
        provider: &ProviderConfig,
        req: &CompletionRequest,
    ) -> Result<(String, u32, u32)> {
        let app_name = provider
            .desktop_app
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .or_else(|| provider.base_url.strip_prefix("desktop://").filter(|s| !s.is_empty()))
            .ok_or_else(|| {
                anyhow!(
                    "Agent Desktop provider '{}' has no desktop_app configured (e.g. DeepSeek Harness).",
                    provider.name
                )
            })?;

        let resolved = find_desktop_app_on_host(app_name).ok_or_else(|| {
            anyhow!(
                "Desktop Agent `{app_name}` not found on this machine. Install it or update desktop_app path (.app / .exe / .lnk)."
            )
        })?;

        let combined_prompt = if req.system_prompt.trim().is_empty() {
            req.user_prompt.clone()
        } else {
            format!(
                "[SYSTEM INSTRUCTIONS]\n{}\n\n[TASK]\n{}",
                req.system_prompt.trim(),
                req.user_prompt.trim()
            )
        };

        static NEXT_HANDOFF: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let handoff_dir = std::env::temp_dir().join(format!(
            "baton-desktop-handoff-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)?.as_nanos(),
            NEXT_HANDOFF.fetch_add(1, std::sync::atomic::Ordering::Relaxed),
        ));
        tokio::fs::create_dir(&handoff_dir).await?;
        let prompt_file = handoff_dir.join("PROMPT.md");
        let launch = async {
            tokio::fs::write(&prompt_file, &combined_prompt).await?;
            launch_desktop_app_for_handoff(&resolved, &handoff_dir).await
        }.await;
        if let Err(err) = launch {
            let _ = tokio::fs::remove_file(&prompt_file).await;
            let _ = tokio::fs::remove_dir(&handoff_dir).await;
            return Err(anyhow!("无法启动桌面应用 `{app_name}`。{err}"));
        }
        let clipboard_copied = tokio::time::timeout(
            Duration::from_secs(5), copy_text_to_clipboard(&combined_prompt)
        ).await.unwrap_or(false);

        #[cfg(target_os = "macos")]
        let paste_shortcut = "Cmd+V";
        #[cfg(not(target_os = "macos"))]
        let paste_shortcut = "Ctrl+V";

        let summary = format!(
            "## 等待回填 {app_name} 的运行结果\n\n已发送启动请求。{}，请在 `{app_name}` 窗口中按 `{paste_shortcut}` 粘贴并执行。\n\n提示词文件为 `{}`。\n\n请将桌面应用返回的实际结果粘贴到 Baton，确认后继续工作流。",
            if clipboard_copied { "已复制提示词" } else { "请先从提示词文件复制内容" },
            prompt_file.display(),
        );
        // The engine presents this as review instructions. No model tokens were received.
        Ok((summary, 0, 0))
    }

    /// Invoke a local Agent CLI harness (Claude Code / Codex / Antigravity / Custom).
    async fn call_agent_cli(
        &self,
        provider: &ProviderConfig,
        req: &CompletionRequest,
        deltas: &mut OutputDeltas,
    ) -> Result<(String, u32, u32)> {
        let bin = provider
            .cli_command
            .as_deref()
            .filter(|s| !s.trim().is_empty())
            .ok_or_else(|| {
                anyhow!(
                    "Agent CLI provider '{}' has no cli_command configured (e.g. claude, codex, agy).",
                    provider.name
                )
            })?;

        let combined_prompt = if req.system_prompt.trim().is_empty() {
            req.user_prompt.clone()
        } else {
            format!(
                "[SYSTEM INSTRUCTIONS]\n{}\n\n[TASK]\n{}",
                req.system_prompt.trim(),
                req.user_prompt.trim()
            )
        };

        let bin = bin.trim();
        let (args, stdin) = cli_invocation(provider, &req.model, &combined_prompt);
        #[cfg(target_os = "windows")]
        let (args, stdin) = windows_cli_input(provider, args, stdin, &combined_prompt);
        let mut cmd = build_cli_command(bin, &args)?;
        if let Some(dir) = &req.workdir {
            cmd.current_dir(dir);
        }
        let full_out = run_cli(cmd, stdin, deltas, Duration::from_secs(300)).await
            .map_err(|err| anyhow!("Agent CLI `{bin}` ({}) failed: {err}", provider.name))?;

        let pt = approx_tokens(&combined_prompt);
        let ct = approx_tokens(&full_out);
        Ok((full_out, pt, ct))
    }

    /// OpenAI Official + Any Relay (One-API / New-API / DeepSeek / OpenRouter).
    async fn call_openai_compatible(
        &self,
        provider: &ProviderConfig,
        req: &CompletionRequest,
        deltas: &mut OutputDeltas,
    ) -> Result<(String, u32, u32)> {
        if provider.api_key.trim().is_empty() {
            return Err(anyhow!(
                "Provider '{}' has no API key configured. Set an API key in Provider Settings or switch node to Mock Demo.",
                provider.name
            ));
        }

        let base = provider.base_url.trim_end_matches('/');
        let url = if base.ends_with("/chat/completions") {
            base.to_string()
        } else {
            format!("{base}/chat/completions")
        };

        let mut messages = Vec::new();
        if !req.system_prompt.trim().is_empty() {
            messages.push(json!({ "role": "system", "content": req.system_prompt }));
        }
        if req.images.is_empty() {
            messages.push(json!({ "role": "user", "content": req.user_prompt }));
        } else {
            let mut parts = vec![json!({ "type": "text", "text": req.user_prompt })];
            for img in &req.images {
                parts.push(json!({
                    "type": "image_url",
                    "image_url": { "url": format!("data:{};base64,{}", img.mime_type, img.base64_data) }
                }));
            }
            messages.push(json!({ "role": "user", "content": parts }));
        }

        let mut body = json!({
            "model": req.model,
            "messages": messages,
            "stream": true
        });
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        }
        if let Some(max) = req.max_tokens {
            body["max_tokens"] = json!(max);
        }

        let mut builder = self
            .client
            .post(&url)
            .bearer_auth(&provider.api_key)
            .json(&body);

        for (k, v) in &provider.extra_headers {
            builder = builder.header(k, v);
        }

        let resp = builder
            .send()
            .await
            .with_context(|| format!("Failed connecting to OpenAI-compatible endpoint {url}"))?;

        let status = resp.status();
        if !status.is_success() {
            let err_text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("HTTP {status} from {}: {err_text}", provider.name));
        }

        let content_type = resp
            .headers()
            .get(reqwest::header::CONTENT_TYPE)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
            .to_string();

        if content_type.to_ascii_lowercase().contains("application/json") {
            let payload: Value = resp.json().await?;
            let decoded = decode_openai_json(&payload, req)?;
            deltas.emit(&decoded.0);
            return Ok(decoded);
        }

        decode_sse(Api::OpenAi, resp.bytes_stream().eventsource(), req, deltas).await
    }

    /// Anthropic Native Messages API (/v1/messages) with SSE streaming.
    async fn call_anthropic(
        &self,
        provider: &ProviderConfig,
        req: &CompletionRequest,
        deltas: &mut OutputDeltas,
    ) -> Result<(String, u32, u32)> {
        if provider.api_key.trim().is_empty() {
            return Err(anyhow!(
                "Anthropic provider '{}' requires an API key.",
                provider.name
            ));
        }

        let base = provider.base_url.trim_end_matches('/');
        let url = if base.ends_with("/messages") {
            base.to_string()
        } else {
            format!("{base}/messages")
        };

        let user_content: Value = if req.images.is_empty() {
            json!(req.user_prompt)
        } else {
            let mut blocks = Vec::new();
            for img in &req.images {
                blocks.push(json!({
                    "type": "image",
                    "source": {
                        "type": "base64",
                        "media_type": img.mime_type,
                        "data": img.base64_data
                    }
                }));
            }
            blocks.push(json!({ "type": "text", "text": req.user_prompt }));
            Value::Array(blocks)
        };

        let mut body = json!({
            "model": req.model,
            "max_tokens": req.max_tokens.unwrap_or(4096),
            "stream": true,
            "messages": [
                { "role": "user", "content": user_content }
            ]
        });
        if !req.system_prompt.trim().is_empty() {
            body["system"] = json!(req.system_prompt);
        }
        if let Some(t) = req.temperature {
            body["temperature"] = json!(t);
        }

        let mut builder = self
            .client
            .post(&url)
            .header("x-api-key", &provider.api_key)
            .header("anthropic-version", "2023-06-01")
            .json(&body);

        for (k, v) in &provider.extra_headers {
            builder = builder.header(k, v);
        }

        let resp = builder
            .send()
            .await
            .with_context(|| format!("Failed connecting to Anthropic endpoint {url}"))?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("HTTP {status} from Anthropic: {err_text}"));
        }

        decode_sse(Api::Anthropic, resp.bytes_stream().eventsource(), req, deltas).await
    }

    /// Google Gemini Native API (streamGenerateContent?alt=sse).
    async fn call_gemini(
        &self,
        provider: &ProviderConfig,
        req: &CompletionRequest,
        deltas: &mut OutputDeltas,
    ) -> Result<(String, u32, u32)> {
        if provider.api_key.trim().is_empty() {
            return Err(anyhow!(
                "Gemini provider '{}' requires an API key.",
                provider.name
            ));
        }

        let base = provider.base_url.trim_end_matches('/');
        let url = format!(
            "{base}/models/{}:streamGenerateContent?alt=sse&key={}",
            req.model, provider.api_key
        );

        let mut parts = Vec::new();
        for img in &req.images {
            parts.push(json!({
                "inlineData": {
                    "mimeType": img.mime_type,
                    "data": img.base64_data
                }
            }));
        }
        parts.push(json!({ "text": req.user_prompt }));

        let mut body = json!({
            "contents": [
                {
                    "role": "user",
                    "parts": parts
                }
            ],
            "generationConfig": {
                "temperature": req.temperature.unwrap_or(0.4),
                "maxOutputTokens": req.max_tokens.unwrap_or(4096)
            }
        });
        if !req.system_prompt.trim().is_empty() {
            body["systemInstruction"] = json!({
                "parts": [{ "text": req.system_prompt }]
            });
        }

        let mut builder = self.client.post(&url).json(&body);
        for (k, v) in &provider.extra_headers {
            builder = builder.header(k, v);
        }

        let resp = builder
            .send()
            .await
            .with_context(|| "Failed connecting to Gemini endpoint")?;

        if !resp.status().is_success() {
            let status = resp.status();
            let err_text = resp.text().await.unwrap_or_default();
            return Err(anyhow!("HTTP {status} from Gemini: {err_text}"));
        }

        decode_sse(Api::Gemini, resp.bytes_stream().eventsource(), req, deltas).await
    }

    /// Zero-key deterministic demo provider covering Math, Code, Frontend, Backend, Architecture, Paper, and Critic.
    async fn call_mock(
        &self,
        req: &CompletionRequest,
        deltas: &mut OutputDeltas,
    ) -> Result<(String, u32, u32)> {
        let hint = req.domain_hint.to_lowercase();
        let response = if hint.contains("critic") || hint.contains("review") || hint.contains("审稿")
        {
            mock_review(req, &hint)
        } else if hint.contains("ai_eng") || hint.contains("agent") || hint.contains("rag") {
            r#"## AI Agent / RAG 检索与评测引擎设计 (Model: GPT / Claude AI Systems Expert)

### 1. 架构与护栏策略
- **混合检索**：BM25 + Dense Embedding + Cross-Encoder Rerank（Top-K=20 → Rerank Top-5）
- **状态机与熔断**：单次运行最大工具循环 6 步，Token 预算上限 `$1.50`，工具失败 2 次自动降级返回部分证据
- **安全边界**：外部文档全部包裹 `<untrusted_context>` 隔离标签，严格校验 Tool JSON Schema

### 2. 离线 Golden-Set 评测校验脚本
```python
import json

eval_samples = [
    {"id": "q1", "recall_at_5": 1.0, "faithfulness": 0.96, "latency_ms": 420},
    {"id": "q2", "recall_at_5": 0.8, "faithfulness": 0.92, "latency_ms": 510},
    {"id": "q3", "recall_at_5": 1.0, "faithfulness": 0.95, "latency_ms": 390},
]
avg_recall = round(sum(s["recall_at_5"] for s in eval_samples) / len(eval_samples), 4)
avg_faith = round(sum(s["faithfulness"] for s in eval_samples) / len(eval_samples), 4)
assert avg_recall >= 0.9 and avg_faith >= 0.9
print(json.dumps({
    "rag_eval_verified": True,
    "avg_recall_at_5": avg_recall,
    "avg_faithfulness": avg_faith,
    "circuit_breaker_max_steps": 6
}, indent=2))
```"#
                .to_string()
        } else if hint.contains("database") || hint.contains("sql") || hint.contains("db") {
            r#"## 数据库表结构、复合索引与迁移契约 (Model: GPT Database Architect)

### 1. 核心表与索引设计
- `documents(id PRIMARY KEY, workspace_id, content_hash UNIQUE, updated_at)`
- `chunks(id PRIMARY KEY, doc_id REFERENCES documents(id), chunk_idx, embedding_ver)`
- 复合覆盖索引：`idx_chunks_doc_idx(doc_id, chunk_idx)`、`idx_runs_wf_status_time(workflow_id, status, updated_at DESC)`
- 幂等写入：`INSERT ... ON CONFLICT(content_hash) DO NOTHING` 避免重复向量化

### 2. SQLite 模式与索引自测脚本
```python
import json, sqlite3

conn = sqlite3.connect(":memory:")
conn.executescript("""
CREATE TABLE documents (id TEXT PRIMARY KEY, workspace_id TEXT NOT NULL, content_hash TEXT UNIQUE NOT NULL);
CREATE TABLE chunks (id TEXT PRIMARY KEY, doc_id TEXT NOT NULL, chunk_idx INTEGER NOT NULL);
CREATE INDEX idx_chunks_doc_idx ON chunks(doc_id, chunk_idx);
""")
conn.execute("INSERT INTO documents VALUES ('d1', 'ws1', 'h1')")
conn.execute("INSERT OR IGNORE INTO documents VALUES ('d2', 'ws1', 'h1')")
count = conn.execute("SELECT COUNT(*) FROM documents").fetchone()[0]
plan = conn.execute("EXPLAIN QUERY PLAN SELECT * FROM chunks WHERE doc_id = 'd1' ORDER BY chunk_idx").fetchall()
assert count == 1 and any("idx_chunks_doc_idx" in str(row) for row in plan)
print(json.dumps({"db_schema_verified": True, "idempotent_insert": True, "index_used": "idx_chunks_doc_idx"}, indent=2))
```"#
                .to_string()
        } else if hint.contains("algorithm") || hint.contains("perf") || hint.contains("算法") {
            r#"## 算法复杂度证明与高性能优化方案 (Model: o3 / DeepSeek Algorithm Expert)

### 1. 瓶颈分析与数据结构升级
- 原朴素实现存在 $\mathcal{O}(N^2)$ 嵌套扫描与重复哈希分配
- 升级为 **前缀索引 + 滑动窗口 / 最小堆 Top-K**，最坏时间复杂度降至 $\mathcal{O}(N \log K)$，额外空间 $\mathcal{O}(K)$

### 2. 正确性与加速比基准验证脚本
```python
import heapq, json, time

data = [(i * 37 % 10007, i) for i in range(4000)]
k = 10
t0 = time.perf_counter()
naive = sorted(data, reverse=True)[:k]
t_naive = (time.perf_counter() - t0) * 1000

t1 = time.perf_counter()
fast = heapq.nlargest(k, data)
t_fast = (time.perf_counter() - t1) * 1000

assert naive == fast
print(json.dumps({
    "algorithm_verified": True,
    "exact_parity": True,
    "naive_ms": round(t_naive, 4),
    "heap_ms": round(t_fast, 4),
    "complexity": "O(N log K)"
}, indent=2))
```"#
                .to_string()
        } else if hint.contains("refactoring") || hint.contains("重构") {
            let rev = if req.iteration > 1 || req.user_prompt.contains("REVISION") {
                "\n\n> **[已响应代码审查修订]** 补齐了边界空集测试、错误类型显式透传与向后兼容 Adapter 注释。"
            } else {
                ""
            };
            format!(
                r#"## 渐进式代码重构与回归保护测试 (Model: Claude Refactoring Specialist — v{})

### 1. Strangler Fig 拆解方案
- 剥离全局隐式状态为显式只读 `Config` + 纯函数 `PipelineStage`
- 保留旧入口薄适配层（Adapter），确保零破坏性变更与单 PR 可回滚

### 2. 刻画测试与等价性回归校验脚本
```python
import json

def legacy_score(items):
    out = []
    for x in items:
        if x.get("active") and x.get("val", 0) > 0:
            out.append(round(x["val"] * 1.15, 2))
    return out

def refactored_score(items, multiplier=1.15):
    return [round(x["val"] * multiplier, 2) for x in items if x.get("active") and x.get("val", 0) > 0]

cases = [
    [],
    [{{"active": True, "val": 10}}, {{"active": False, "val": 20}}, {{"active": True, "val": -5}}],
]
assert all(legacy_score(c) == refactored_score(c) for c in cases)
print(json.dumps({{"refactoring_parity_verified": True, "test_cases": len(cases)}}, indent=2))
```{}
"#,
                req.iteration.max(1),
                rev
            )
        } else if hint.contains("debugging") || hint.contains("rca") || hint.contains("排查") {
            r#"## 故障根因定位 (RCA) 与瓶颈画像 (Model: Claude / o3 RCA Engineer)

### 1. 已证实根因排序
1. **[P0 根因]** 热路径中每请求重复构建无索引全量扫描（$\mathcal{O}(N^2)$）导致 P99 延迟飙升至 1.8s；
2. **[P1 隐患]** 共享模块存在隐式全局可变缓存且缺少并发读写边界，高并发下偶发脏读；
3. **[P2 维护]** 业务逻辑与 I/O 强耦合，缺少刻画测试导致每次改逻辑频繁返工。

### 2. 建议拆解给下游的两条并行修复轨道
- **算法性能轨（GPT/o3）**：将热路径改为 $\mathcal{O}(N \log K)$ 并用基准脚本校验加速比；
- **架构重构轨（Claude）**：先建刻画测试，再做纯函数解耦与安全迁移。"#
                .to_string()
        } else if hint.contains("docs") || hint.contains("adr") || hint.contains("文档") {
            r#"## 架构决策记录 (ADR) 与灰度迁移手册 (Model: Gemini Technical Writer)

### 1. 决策背景与改造摘要
- 通过算法轨道将核心排序/检索热路径由 $\mathcal{O}(N^2)$ 降至 $\mathcal{O}(N \log K)$，并经沙盒校验与旧实现 100% 等价；
- 通过 Strangler Fig 重构剥离隐式全局状态，补齐刻画测试锁定历史行为，消除后续迭代返工风险。

### 2. 灰度发布与回滚清单
1. 开启影子对比模式校验新旧接口输出零差异；
2. 按 5% → 25% → 100% 流量切换，监控 P99 延迟与错误率；
3. 如触发告警，一键切回 Adapter 旧分支，零数据损毁回滚。"#
                .to_string()
        } else if hint.contains("quant") || hint.contains("量化") {
            r#"## 隔日动量回测示例

以下收盘价是演示数据。用前一交易日的涨跌决定下一段持仓，按时间顺序逐日计算，不计交易成本。

```python
import json
import math

prices = [100, 102, 101, 104, 103, 105, 108]
returns = [b / a - 1 for a, b in zip(prices, prices[1:])]
positions = [int(r > 0) for r in returns[:-1]]
pnl = [pos * r for pos, r in zip(positions, returns[1:])]
assert positions == [1, 0, 1, 0, 1]
assert len(pnl) == len(prices) - 2
wealth = math.prod(1 + r for r in pnl)
reference = (101 / 102) * (103 / 104) * (108 / 105)
assert math.isclose(wealth, reference)
print(json.dumps({
    "synthetic_data": True, "periods": len(pnl),
    "invested_periods": sum(positions), "return": round(wealth - 1, 6)
}))
```"#
                .to_string()
        } else if hint.contains("interdisciplinary") || hint.contains("bioinfo") || hint.contains("social_science") {
            r#"## 跨学科融合研究设计与防泄露验证方案 (Model: Cross-Disciplinary Specialist)

### 1. 研究设计与方法边界
- **领域先验与模型耦合**：将领域守恒/对称性或因果识别结构显式写入特征与约束层；
- **严防数据泄露**：按时间滚动 / 受试者独立 / 域外分布（OOD）严格切分训练与留出评估集；
- **稳健性与外推界**：输出置信区间、多重检验校正与模型失效边界声明。"#
                .to_string()
        } else if hint.contains("pinn") || hint.contains("神经网络") || hint.contains("代理") {
            r#"## PINN 物理信息神经网络与 3×3 权重灵敏度设计 (Model: Claude / GPT SciML Expert)

### 1. 硬约束网络结构
- 输入：归一化时间 $s = t / t_{\text{end}}$ 与材料坐标 $x = r / R(t)$
- 中心对称构造：输入层使用 $2x^2 - 1$，确保 $\left.\frac{\partial u}{\partial x}\right|_{x=0} = 0$
- 硬初值门函数：$g(s) = 1 - \exp(-s / 0.015)$，保证 $s=0$ 时精确满足初始温度与含水率
- 复合损失：$L = L_d + w(t)\left(\lambda_p L_p + \lambda_b L_b\right)$，前 500 轮线性 Warm-up

### 2. 可运行代理模型与 3×3 权重对照校验脚本
```python
import json

# Deterministic verification of 3x3 PINN loss-weight sensitivity & held-out comparison
fvm_ref = {"T_24h5m": 50.1650, "C_24h5m": 0.28296, "threshold_h": 50.8714}
grid_preds = [
    {"lp": 0.003, "lb": 0.03, "T": 50.1292, "C": 0.27531},
    {"lp": 0.010, "lb": 0.10, "T": 49.9933, "C": 0.28629},
    {"lp": 0.030, "lb": 0.30, "T": 49.9732, "C": 0.28955},
]
summary = {
    "pinn_design_verified": True,
    "heldout_disjoint_split": True,
    "baseline_pinn_T_err_C": round(abs(grid_preds[1]["T"] - fvm_ref["T_24h5m"]), 4),
    "baseline_pinn_C_err": round(abs(grid_preds[1]["C"] - fvm_ref["C_24h5m"]), 5),
    "physics_residual_drop": "7133 -> 0.1756",
    "endpoint_policy": "PINN is data-assisted surrogate only; drying endpoint remains FVM 50.8714 h",
}
print(json.dumps(summary, ensure_ascii=False, indent=2))
```"#
                .to_string()
        } else if hint.contains("viz") || hint.contains("可视化") || hint.contains("绘图") || hint.contains("图件") {
            r#"## 科研数据图可视化规范与脚本 (Model: Claude / Gemini Scientific Viz)

### 1. 多面板图件规划
- **图 A（时空场 + 径向剖面）**：左面板 `viridis` 热图 + 顶部色标，右面板指定时刻剖面曲线，隐藏上/右坐标轴边框
- **图 B（收敛性与灵敏度）**：左面板网格/步长收敛折线，右面板单因素扰动条形对比
- **图 C（PINN 留出误差与 3×3 权重曲面）**：对数损失曲线 + 9 个固定种子实测点 3D 曲面

### 2. 图件元信息与数据同源性自检脚本
```python
import json

figures = [
    {"id": "Fig_1", "panels": ["a: Spatiotemporal Heatmap", "b: Radial Profiles"], "dpi": 300, "spines_off": ["top", "right"], "cmap": "viridis"},
    {"id": "Fig_2", "panels": ["a: Grid Refinement", "b: Single-Factor Sensitivity"], "dpi": 300, "spines_off": ["top", "right"], "palette": "Okabe-Ito"},
    {"id": "Fig_3", "panels": ["a: PINN Loss Trace", "b: 3x3 Weight Surface"], "dpi": 300, "data_source": "q4.npz + weight_sensitivity/*.json"},
]
assert all(f["dpi"] >= 300 for f in figures)
print(json.dumps({"viz_spec_verified": True, "figure_count": len(figures), "source_grounded": True}, indent=2))
```"#
                .to_string()
        } else if hint.contains("strategy") || hint.contains("竞品") || hint.contains("商业") {
            r#"## 竞品拆解与差异化切入策略 (Model: Gemini Strategy Analyst)

### 1. 现有竞品对比矩阵
| 维度 | 通用低代码工作流 (n8n / Dify) | 单一 CLI Agent | Baton 多模型画布宿主 |
| :--- | :--- | :--- | :--- |
| 多模型分工 | 手动配置、无领域策略 | 绑定单一厂商模型 | 按领域标签一键替换 + 上下文方言翻译 |
| 防返工机制 | 缺少沙盒校验与审稿环 | 依赖人工盯盘 | 内置 Python/LaTeX 沙盒 + 受控 Critic Loop |
| 复现与交付 | 云端绑定重 | 难可视化复用 | 单二进制 + `.baton.json` + Agent Runbook 导出 |

### 2. 核心切入动作
1. 聚焦“科研多方法验证”与“全栈前后端协同”两个高返工痛点场景；
2. 坚持零外部数据库依赖的单二进制开源交付，降低开发者试用门槛。"#
                .to_string()
        } else if hint.contains("product") || hint.contains("prd") || hint.contains("产品") {
            let rev = if req.iteration > 1 || req.user_prompt.contains("REVISION") {
                "\n\n> **[已响应评审修订]** 补充了 Non-Goals 边界清单、P0 验收指标与失败降级交互规范。"
            } else {
                ""
            };
            format!(
                r#"## 产品需求文档 (PRD — Draft v{})

### 1. 目标用户与核心痛点
面向需要频繁在 GPT / Claude / Gemini / DeepSeek 间切换的科研人员与全栈工程师，解决上下文重复粘贴与返工耗时问题。

### 2. P0 核心闭环与 Non-Goals
- **P0**：画布编排、领域一键换模型、真实沙盒校验、审稿循环与 Agent CLI 复现包导出。
- **Non-Goals（本期不做）**：重型企业多租户权限计费系统、内嵌云端 GPU 训练集群。

### 3. 验收指标
- 首次打开到跑通完整工作流 <= 2 分钟；单节点修改后局部重跑缓存命中率 >= 70%。{}"#,
                req.iteration.max(1),
                rev
            )
        } else if hint.contains("frontend") || hint.contains("前端") || hint.contains("ui") {
            let rev = if req.iteration > 1 || req.user_prompt.contains("REVISION") {
                "\n\n> **[已响应审查修订]** 补全了 HTTP 400/409/500 错误态 Toast 反馈与无障碍 ARIA 标签。"
            } else {
                ""
            };
            format!(
                r#"## 前端组件与状态设计 (Model: {} — Claude/Gemini Frontend Expert)

### 1. 页面模块拆分
- `WorkspaceShell`: 响应式三栏布局 + CSS Design Tokens 暗色主题
- `TaskBoardCanvas`: 乐观更新 + Loading / Empty / Error 全状态兜底
- `ApiClient`: 严格对齐后端 OpenAPI 契约的类型安全请求封装

```tsx
export interface TaskItem {{ id: string; title: string; status: 'todo' | 'running' | 'done'; }}
export function StatusBadge({{ status }}: {{ status: TaskItem['status'] }}) {{
  return <span data-status={{status}} className="badge">{{status.toUpperCase()}}</span>;
}}
```{}
"#,
                req.model, rev
            )
        } else if hint.contains("backend") || hint.contains("后端") || hint.contains("api") {
            r#"## 后端服务架构与接口实现 (Model: GPT Backend Expert)

### 1. REST + SSE 接口契约
- `POST /api/tasks` — 幂等创建任务（校验 payload，返回 `201 Created`）
- `GET /api/tasks/{id}/stream` — 实时推送状态变更事件
- 错误边界：`400 Bad Request`、`404 Not Found`、`409 Conflict`

### 2. 自动化契约验证脚本
```python
import json
contract = {
    "endpoints": ["POST /api/tasks", "GET /api/tasks/{id}/stream"],
    "idempotent": True,
    "error_codes": [400, 404, 409],
    "db_indexes": ["idx_tasks_status_updated"]
}
assert contract["idempotent"] and 409 in contract["error_codes"]
print(json.dumps({"backend_contract_verified": True, "endpoints": len(contract["endpoints"])}))
```"#
                .to_string()
        } else if hint.contains("architecture") || hint.contains("架构") {
            r#"## 全栈架构拆解与接口契约 (Architecture Spec)
1. **后端域（交 GPT / Codex）**：负责 SQLite/Postgres 持久化、并发安全状态机、REST+SSE API 及单测。
2. **前端域（交 Claude / Gemini）**：负责画布/面板交互、状态流同步、Error/Empty 边界态与设计系统。
3. **联调验收标准**：API Schema 一致、沙盒契约测试退出码 0、审查评分 >= 8.5。"#
                .to_string()
        } else if hint.contains("math") || hint.contains("formula") || hint.contains("数学") {
            r#"## 数学建模与收敛性推导 (Model: GPT / DeepSeek Math Expert)

### 1. 目标函数定义
考虑带自适应正则项的平滑损失函数：

$$\mathcal{L}(\theta) = \frac{1}{N} \sum_{i=1}^{N} \ell(f_\theta(x_i), y_i) + \frac{\lambda}{2} \|\theta\|_2^2$$

### 2. 梯度更新与 Lipschitz 界
假设 $\nabla \mathcal{L}$ 满足 $L$-Lipschitz 连续，当步长 $\eta_t = \frac{1}{L + \lambda}$ 时，单步下降满足：

$$\mathcal{L}(\theta_{t+1}) - \mathcal{L}(\theta^*) \le \left(1 - \frac{\lambda}{L + \lambda}\right) \left(\mathcal{L}(\theta_t) - \mathcal{L}(\theta^*)\right)$$

### 3. 核心结论
当条件数 $\kappa = \frac{L + \lambda}{\lambda}$ 有界时，算法以几何速率 $\mathcal{O}\left((1 - \kappa^{-1})^T\right)$ 线性收敛至唯一全局最优点 $\theta^*$。"#
                .to_string()
        } else if hint.contains("code") || hint.contains("代码") || hint.contains("experiment") {
            r#"## 数值验证脚本 (Model: Claude / GPT Code Expert)

```python
import json

L = 4.0
lam = 1.0
eta = 1.0 / (L + lam)
kappa = (L + lam) / lam
theta = 10.0

history = []
for t in range(1, 16):
    grad = (L + lam) * theta
    theta = theta - eta * grad
    loss = 0.5 * (L + lam) * (theta ** 2)
    bound = 0.5 * (L + lam) * (10.0 ** 2) * ((1.0 - 1.0 / kappa) ** t)
    history.append({"step": t, "loss": round(loss, 8), "bound": round(bound, 8)})

result = {
    "status": "verified",
    "kappa": kappa,
    "final_step": history[-1]["step"],
    "final_loss": history[-1]["loss"],
    "theoretical_bound": history[-1]["bound"],
    "bound_satisfied": all(h["loss"] <= h["bound"] + 1e-12 for h in history),
}
print(json.dumps(result, indent=2))
```"#
                .to_string()
        } else if hint.contains("paper") || hint.contains("writing") || hint.contains("论文") {
            let revision_note = if req.iteration > 1 || req.user_prompt.contains("REVISION") {
                "\n\n> **[已响应审稿意见修订]** 明确补充了 $\\eta_t = 1/(L+\\lambda)$、$\\kappa = 5.0$ 及沙盒实测 `bound_satisfied = true`、`final_loss = 0.0` 的严格映射。"
            } else {
                ""
            };
            format!(
                r#"## 3. Method & Empirical Verification (Model: Gemini Paper Writer — Draft v{})

### 3.1 Theoretical Formulation
To ensure stable convergence under ill-conditioned regimes, we formulate a regularized objective $\mathcal{{L}}(\theta)$ with step size $\eta_t = (L + \lambda)^{{-1}}$. Under $L$-Lipschitz smoothness, the optimality gap contracts geometrically at rate $(1 - \kappa^{{-1}})^T$, where $\kappa = (L + \lambda)/\lambda$.

### 3.2 Sandbox Verification Summary
Executing our deterministic numerical verification script in the Harness Python Sandbox confirms that every iteration strictly respects the theoretical upper bound (`bound_satisfied = true`, $\kappa = 5.0$, rapid decay to machine precision within 15 iterations).{}
"#,
                req.iteration.max(1),
                revision_note
            )
        } else {
            format!(
                "[Mock Output | model={}] Processed prompt ({} chars).\n\nPreview:\n{}",
                req.model,
                req.user_prompt.len(),
                req.user_prompt.chars().take(240).collect::<String>()
            )
        };

        if deltas.tx.is_some() {
            let chars: Vec<char> = response.chars().collect();
            for chunk in chars.chunks(18) {
                let s: String = chunk.iter().collect();
                deltas.emit(&s);
                tokio::time::sleep(Duration::from_millis(12)).await;
            }
        }

        let pt = approx_tokens(&req.system_prompt) + approx_tokens(&req.user_prompt);
        let ct = approx_tokens(&response);
        Ok((response, pt, ct))
    }
}

fn mock_review(req: &CompletionRequest, hint: &str) -> String {
    // Built-in review nodes share the `critic` routing tag. Use their label and
    // review instructions to choose feedback that fits the deliverable.
    let focus = format!("{hint} {}", req.system_prompt.to_lowercase());
    let has_phrase = |phrases: &[&str]| phrases.iter().any(|phrase| focus.contains(*phrase));
    let has_word = |words: &[&str]| {
        focus
            .split(|ch: char| !ch.is_ascii_alphanumeric() && ch != '_')
            .any(|word| words.contains(&word))
    };
    let (issues, pass_summary) = if has_word(&["product", "prd"]) || has_phrase(&["产品评审"]) {
        (
            [
                "请逐项标注原型对应的 PRD P0 需求及验收条件。",
                "请补齐首次使用、加载失败和重试流程，并明确本期范围。",
            ],
            "修订后的原型覆盖 PRD P0 验收条件和异常状态，产品范围清楚，建议通过评审。",
        )
    } else if has_word(&["rag", "ai_eng"])
        || has_phrase(&["prompt-injection isolation", "安全审计与联调"])
    {
        (
            [
                "请补充对检索内容隔离和工具参数校验的验证用例。",
                "请说明检索为空或工具超时时，服务和控制台如何降级。",
            ],
            "修订版补齐检索隔离、工具校验和降级用例，服务与控制台的处理一致，建议通过审计。",
        )
    } else if has_word(&["refactor", "refactoring"])
        || has_phrase(&["behavioral parity", "工程交付审查", "重构"])
    {
        (
            [
                "请补充重构前后在空输入与兼容性边界上的行为等价用例。",
                "请列出性能基准的对照条件，并写明出现回归时的回滚步骤。",
            ],
            "修订版补齐行为等价测试和性能基准，回滚步骤明确，建议通过交付审查。",
        )
    } else if has_phrase(&["frontend/backend", "full-stack", "fullstack", "联调审查", "全栈"]) {
        (
            [
                "请逐项核对前后端接口字段、可空值和错误码。",
                "请补充加载、空结果、请求失败三种状态的联调用例。",
            ],
            "修订版对齐前后端接口字段和错误处理，联调用例覆盖主要边界状态，建议通过审查。",
        )
    } else if has_word(&["paper", "research", "manuscript"])
        || has_phrase(&["formula-to-prose", "formula symbols", "论文", "科研", "审稿"])
    {
        (
            [
                "请统一正文和公式的变量定义与适用假设。",
                "请将论文中的实验指标与沙盒验证结果逐项对应，并说明结论的适用范围。",
            ],
            "修订稿已统一公式与正文的变量定义，实验指标与沙盒验证结果能够对应，建议通过审稿。",
        )
    } else {
        (
            [
                "请逐项说明交付内容如何满足上游需求和验收条件。",
                "请补充边界情况与对应的验证结果。",
            ],
            "修订版已明确需求与交付内容的对应关系，并补齐边界情况的验证结果，建议通过评审。",
        )
    };

    if req.iteration <= 1 {
        json!({
            "score": 7.4,
            "verdict": "revise",
            "issues": issues,
            "summary": "交付内容主体完整，请补齐下列检查项后再次评审。"
        })
    } else {
        json!({
            "score": 9.4,
            "verdict": "pass",
            "issues": [],
            "summary": pass_summary
        })
    }
    .to_string()
}

/// The UI appends deltas. After a partial attempt, it must receive the next
/// attempt through NodeCompleted only, which replaces the entire preview.
struct OutputDeltas {
    tx: Option<mpsc::UnboundedSender<String>>,
    sent: bool,
}

impl OutputDeltas {
    fn new(tx: Option<mpsc::UnboundedSender<String>>) -> Self {
        Self { tx, sent: false }
    }

    fn emit(&mut self, text: &str) {
        if !text.is_empty() {
            if let Some(tx) = &self.tx {
                self.sent |= tx.send(text.to_owned()).is_ok();
            }
        }
    }

    fn before_retry(&mut self) {
        if self.sent {
            self.tx = None;
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
enum Api {
    OpenAi,
    Anthropic,
    Gemini,
}

#[derive(Default)]
struct Decoded {
    text: String,
    prompt_tokens: Option<u32>,
    completion_tokens: Option<u32>,
    finished: bool,
}

impl Decoded {
    fn append(&mut self, token: &Value, deltas: &mut OutputDeltas) {
        if let Some(text) = token.as_str() {
            self.text.push_str(text);
            deltas.emit(text);
        }
    }

    fn usage(&mut self, prompt: &Value, completion: &Value) {
        if let Some(n) = prompt.as_u64().and_then(|v| v.try_into().ok()) {
            self.prompt_tokens = Some(n);
        }
        if let Some(n) = completion.as_u64().and_then(|v| v.try_into().ok()) {
            self.completion_tokens = Some(n);
        }
    }

    fn finish(self, api: Api, req: &CompletionRequest) -> Result<(String, u32, u32)> {
        anyhow::ensure!(self.finished, "{api:?} stream ended before a completion marker");
        anyhow::ensure!(!self.text.trim().is_empty(), "{api:?} returned no usable text");
        let prompt = self.prompt_tokens.unwrap_or_else(|| {
            approx_tokens(&req.system_prompt) + approx_tokens(&req.user_prompt)
        });
        let completion = self.completion_tokens.unwrap_or_else(|| approx_tokens(&self.text));
        Ok((self.text, prompt, completion))
    }
}

fn check_api_error(api: Api, data: &Value) -> Result<()> {
    if !data["error"].is_null() || data["type"] == "error" {
        let message = data["error"]["message"].as_str()
            .or_else(|| data["error"].as_str())
            .or_else(|| data["message"].as_str())
            .unwrap_or("provider error");
        anyhow::bail!("{api:?} returned an error: {message}");
    }
    Ok(())
}

fn decode_openai_json(data: &Value, req: &CompletionRequest) -> Result<(String, u32, u32)> {
    check_api_error(Api::OpenAi, data)?;
    let choice = &data["choices"][0];
    if let Some(reason) = choice["finish_reason"].as_str() {
        anyhow::ensure!(reason == "stop", "OpenAI incomplete response: {reason}");
    }
    let mut out = Decoded {
        text: choice["message"]["content"].as_str().unwrap_or_default().to_owned(),
        finished: true,
        ..Decoded::default()
    };
    out.usage(&data["usage"]["prompt_tokens"], &data["usage"]["completion_tokens"]);
    out.finish(Api::OpenAi, req)
}

async fn decode_sse<E>(
    api: Api,
    mut events: impl futures::Stream<Item = Result<eventsource_stream::Event, E>> + Unpin,
    req: &CompletionRequest,
    deltas: &mut OutputDeltas,
) -> Result<(String, u32, u32)> {
    let mut out = Decoded::default();
    while let Some(event) = events.next().await {
        let event = event.map_err(|_| anyhow!("{api:?} stream read failed"))?;
        let raw = event.data.trim();
        if event.event == "error" {
            if let Ok(error) = serde_json::from_str::<Value>(raw) {
                check_api_error(api, &error)?;
            }
            anyhow::bail!("{api:?} stream returned an error event");
        }
        if raw.is_empty() || event.event == "ping" {
            continue;
        }
        if api == Api::OpenAi && raw == "[DONE]" {
            out.finished = true;
            break;
        }
        let data: Value = serde_json::from_str(raw)
            .with_context(|| format!("Invalid {api:?} stream event"))?;
        check_api_error(api, &data)?;
        match api {
            Api::OpenAi => {
                let choice = &data["choices"][0];
                out.append(&choice["delta"]["content"], deltas);
                if let Some(reason) = choice["finish_reason"].as_str() {
                    anyhow::ensure!(reason == "stop", "OpenAI incomplete response: {reason}");
                    // Some compatible servers send finish_reason without [DONE].
                    // Continue to collect trailing usage or an explicit error.
                    out.finished = true;
                }
                out.usage(&data["usage"]["prompt_tokens"], &data["usage"]["completion_tokens"]);
            }
            Api::Anthropic => match data["type"].as_str().unwrap_or(&event.event) {
                "message_start" => {
                    out.usage(&data["message"]["usage"]["input_tokens"], &Value::Null);
                }
                "content_block_start" => out.append(&data["content_block"]["text"], deltas),
                "content_block_delta" => out.append(&data["delta"]["text"], deltas),
                "message_delta" => {
                    if let Some(reason) = data["delta"]["stop_reason"].as_str() {
                        anyhow::ensure!(
                            matches!(reason, "end_turn" | "stop_sequence"),
                            "Anthropic incomplete response: {reason}"
                        );
                    }
                    out.usage(&Value::Null, &data["usage"]["output_tokens"]);
                }
                "message_stop" => {
                    out.finished = true;
                    break;
                }
                _ => {}
            },
            Api::Gemini => {
                if let Some(reason) = data["promptFeedback"]["blockReason"].as_str() {
                    anyhow::bail!("Gemini prompt blocked: {reason}");
                }
                let candidate = &data["candidates"][0];
                if let Some(parts) = candidate["content"]["parts"].as_array() {
                    for part in parts {
                        if part["thought"] != true {
                            out.append(&part["text"], deltas);
                        }
                    }
                }
                if let Some(reason) = candidate["finishReason"].as_str() {
                    anyhow::ensure!(reason == "STOP", "Gemini incomplete response: {reason}");
                    out.finished = true;
                }
                out.usage(
                    &data["usageMetadata"]["promptTokenCount"],
                    &data["usageMetadata"]["candidatesTokenCount"],
                );
            }
        }
    }
    out.finish(api, req)
}

#[cfg(test)]
mod response_tests {
    use super::*;

    fn request() -> CompletionRequest {
        CompletionRequest {
            model: "test".into(),
            system_prompt: String::new(),
            user_prompt: "hello".into(),
            temperature: None,
            max_tokens: None,
            domain_hint: "quant".into(),
            iteration: 1,
            images: vec![],
            workdir: None,
        }
    }

    async fn decode(api: Api, input: &str) -> Result<(String, u32, u32)> {
        // Split frames, including multibyte UTF-8 characters, at arbitrary boundaries.
        let chunks = input.as_bytes().chunks(7).map(Ok::<_, ()>);
        let events = futures::stream::iter(chunks).eventsource();
        decode_sse(api, events, &request(), &mut OutputDeltas::new(None)).await
    }

    #[tokio::test]
    async fn mock_reviews_match_the_deliverable_in_both_rounds() {
        let gateway = ModelGateway::new();
        let cases = [
            ("critic 产品评审门控", "", "PRD"),
            ("critic", "Check frontend/backend contract alignment.", "前后端"),
            ("critic", "Full-Stack QA Auditor. Verify prompt-injection isolation.", "检索"),
            ("critic", "Verify behavioral parity and rollback safety.", "等价"),
            ("critic 审稿人2号", "Audit formula symbols and experiments.", "公式"),
            ("critic", "Check production rollout coverage and logic.", "边界情况"),
        ];

        for (hint, system_prompt, expected) in cases {
            let mut req = request();
            req.domain_hint = hint.into();
            req.system_prompt = system_prompt.into();
            // A reviewer can receive upstream text on any topic. The configured
            // review still decides which demo feedback to generate.
            req.user_prompt = "Research experiments, PRD, and tool call data".into();
            let mut deltas = OutputDeltas::new(None);
            let (first, _, _) = gateway.call_mock(&req, &mut deltas).await.unwrap();
            let first_json: Value = serde_json::from_str(&first).unwrap();
            assert_eq!(first_json["score"], 7.4);
            assert_eq!(first_json["verdict"], "revise");
            assert_eq!(first_json["issues"].as_array().unwrap().len(), 2);
            assert!(first_json["issues"].to_string().contains(expected), "{first}");

            req.iteration = 2;
            let (second, _, _) = gateway.call_mock(&req, &mut deltas).await.unwrap();
            let second_json: Value = serde_json::from_str(&second).unwrap();
            assert_eq!(second_json["score"], 9.4);
            assert_eq!(second_json["verdict"], "pass");
            assert_eq!(second_json["issues"], json!([]));
            assert!(second_json["summary"].as_str().unwrap().contains(expected), "{second}");

            if expected != "公式" {
                for research_term in ["公式", "沙盒", "kappa"] {
                    assert!(!first.contains(research_term), "{first}");
                    assert!(!second.contains(research_term), "{second}");
                }
            }
        }
    }

    #[tokio::test]
    async fn accepts_complete_responses_and_trailing_usage() {
        let streams = [
            (Api::OpenAi, concat!(
                "data: {\"choices\":[{\"delta\":{\"content\":\"你好\"}}]}\n\n",
                "data: {\"choices\":[{\"finish_reason\":\"stop\"}]}\n\n",
                "data: {\"usage\":{\"prompt_tokens\":7,\"completion_tokens\":4}}\n\n",
                "data: [DONE]\n\n",
            )),
            (Api::Anthropic, concat!(
                "data: {\"type\":\"message_start\",\"message\":{\"usage\":{\"input_tokens\":7}}}\n\n",
                "data: {\"type\":\"content_block_delta\",\"delta\":{\"text\":\"你好\"}}\n\n",
                "data: {\"type\":\"message_delta\",\"delta\":{\"stop_reason\":\"end_turn\"},\"usage\":{\"output_tokens\":4}}\n\n",
                "data: {\"type\":\"message_stop\"}\n\n",
            )),
            (Api::Gemini, concat!(
                "data: {\"candidates\":[{\"content\":{\"parts\":[{\"text\":\"你好\"}]}}]}\n\n",
                "data: {\"candidates\":[{\"finishReason\":\"STOP\"}],\"usageMetadata\":{\"promptTokenCount\":7,\"candidatesTokenCount\":4}}\n\n",
            )),
        ];
        for (api, stream) in streams {
            assert_eq!(decode(api, stream).await.unwrap(), ("你好".into(), 7, 4));
        }
    }

    #[tokio::test]
    async fn rejects_partial_malformed_and_explicit_error_streams() {
        for (api, initial, finish, truncated) in [
            (
                Api::OpenAi,
                r#"{"choices":[{"delta":{"content":"first"}}]}"#,
                "[DONE]",
                r#"{"choices":[{"finish_reason":"length"}]}"#,
            ),
            (
                Api::Anthropic,
                r#"{"type":"content_block_delta","delta":{"text":"first"}}"#,
                r#"{"type":"message_stop"}"#,
                r#"{"type":"message_delta","delta":{"stop_reason":"max_tokens"}}"#,
            ),
            (
                Api::Gemini,
                r#"{"candidates":[{"content":{"parts":[{"text":"first"}]}}]}"#,
                r#"{"candidates":[{"finishReason":"STOP"}]}"#,
                r#"{"candidates":[{"finishReason":"MAX_TOKENS"}]}"#,
            ),
        ] {
            let first = format!("data: {initial}\n\n");
            let stop = format!("data: {finish}\n\n");
            assert!(decode(api, &first).await.is_err());
            assert!(decode(api, &stop).await.is_err());
            assert!(decode(api, &format!("{first}{stop}")).await.is_ok());
            for bad in [
                "event: error\ndata: interrupted".into(),
                "data: {\"error\":{\"message\":\"failed\"}}".into(),
                "data: {invalid".into(),
                format!("data: {truncated}"),
            ] {
                let stream = format!("{first}{bad}\n\n{stop}");
                assert!(decode(api, &stream).await.is_err(), "{api:?} accepted {bad}");
            }
        }
    }

    #[tokio::test]
    async fn retries_never_append_to_an_abandoned_preview() {
        let (tx, mut rx) = mpsc::unbounded_channel();
        let mut deltas = OutputDeltas::new(Some(tx));
        let first = "data: {\"choices\":[{\"delta\":{\"content\":\"first\"}}]}\n\n";
        let broken = futures::stream::iter([Ok(first), Err("lost"), Ok("data: [DONE]\n\n")]);
        assert!(decode_sse(Api::OpenAi, broken.eventsource(), &request(), &mut deltas).await.is_err());
        assert_eq!(rx.try_recv().unwrap(), "first");
        deltas.before_retry();
        let complete = futures::stream::iter([Ok::<_, ()>(first), Ok("data: [DONE]\n\n")]);
        let result = decode_sse(Api::OpenAi, complete.eventsource(), &request(), &mut deltas)
            .await.unwrap();
        assert_eq!(result.0, "first");
        assert!(rx.try_recv().is_err());
    }

    #[test]
    fn non_streaming_relays_cannot_report_partial_success() {
        let req = request();
        let mut message = json!({"choices":[{"message":{"content":"result"}}]});
        assert_eq!(decode_openai_json(&message, &req).unwrap().0, "result");
        message["choices"][0]["finish_reason"] = json!("length");
        assert!(decode_openai_json(&message, &req).is_err());
        assert!(decode_openai_json(&json!({"error":{"message":"failed"}}), &req).is_err());
        assert!(decode_openai_json(&json!({"choices":[]}), &req).is_err());
    }

    fn cli_provider(id: &str, bin: &str, args: &[&str]) -> ProviderConfig {
        serde_json::from_value(json!({
            "id": id, "name": "Stub", "kind": "agent_cli", "base_url": "cli://stub",
            "cli_command": bin, "cli_args_template": args, "default_models": ["model-a", "model-b"],
        })).unwrap()
    }

    #[test]
    fn cli_templates_pass_explicit_models_and_keep_prompt_literals() {
        for (id, mode, alias) in [
            ("cli-codex", "exec", "codex"),
            ("cli-claude-code", "-p", "claude-code"),
        ] {
            let p = cli_provider(id, "stub", &[mode, "--model", "{{model}}", "{{prompt}}"]);
            for model in ["model-a", "model-b"] {
                let (args, stdin) = cli_invocation(&p, model, "literal {{model}}");
                assert_eq!(args, [mode, "--model", model, "literal {{model}}"]);
                assert_eq!(stdin, None);
            }
            assert_eq!(cli_invocation(&p, alias, "text").0, [mode, "text"]);
        }
        let p = cli_provider("custom", "stub", &["--config", "folder with space"]);
        assert!(!cli_passes_model(&p, "model-a"));
        assert_eq!(cli_invocation(&p, "model-a", "text").1, Some("text"));
    }

    #[test]
    fn windows_cli_search_honors_extensions_and_skips_unix_shims() {
        let names = windows_cli_names("demo", ".EXE;.CMD;.BAT;.PS1");
        assert_eq!(names, ["demo.exe", "demo.cmd", "demo.bat", "demo.com"]);
        assert_eq!(windows_cli_names("custom.CMD", ""), ["custom.CMD"]);
    }

    #[test]
    fn windows_builtin_cli_uses_stdin_for_multiline_prompts() {
        let prompt = "first line\n第二行";
        let template = ["exec", "--model", "{{model}}", "{{prompt}}"];
        for id in ["cli-codex", "custom"] {
            let p = cli_provider(id, "codex", &template);
            let (args, input) = cli_invocation(&p, "model-a", prompt);
            let (args, input) = windows_cli_input(&p, args, input, prompt);
            if id == "cli-codex" {
                assert_eq!(args, ["exec", "--model", "model-a", "-"]);
                assert_eq!(input, Some(prompt));
            } else {
                assert_eq!(args, ["exec", "--model", "model-a", prompt]);
                assert_eq!(input, None);
            }
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn nonzero_launch_or_probe_is_an_error_and_version_is_not_a_model_list() {
        let err = checked_command_output(Command::new("/bin/sh")
            .args(["-c", "echo unavailable >&2; exit 17"])).await.unwrap_err();
        assert!(err.to_string().contains("17") && err.to_string().contains("unavailable"));
        let gateway = ModelGateway::new();
        let failed = gateway.test_provider(&cli_provider("stub", "/usr/bin/false", &[])).await;
        assert!(!failed.ok && failed.discovered_models.is_empty());
        let success = gateway.test_provider(&cli_provider("stub", "/bin/echo", &[])).await;
        assert!(success.ok && success.discovered_models.is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn cli_deadline_includes_stalled_io_and_streams_large_input() {
        let mut deltas = OutputDeltas::new(None);
        let input = "a".repeat(512 * 1024);
        let mut sleeper = Command::new("/bin/sleep");
        sleeper.arg("5");
        let err = run_cli(sleeper, Some(&input), &mut deltas, Duration::from_millis(100))
            .await.unwrap_err();
        assert!(err.to_string().contains("timed out"));
        let text = run_cli(Command::new("/bin/cat"), Some(&input), &mut deltas, Duration::from_secs(5))
            .await.unwrap();
        assert_eq!(text, input);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn only_report_cli_model_when_requested_in_arguments() {
        let gateway = ModelGateway::new();
        let mut p = cli_provider("stub", "/bin/echo", &["--model", "{{model}}", "{{prompt}}"]);
        let response = gateway.complete_with_fallback(&p, &request(), None, None).await.unwrap();
        assert_eq!(response.content.trim(), "--model test hello");
        assert_eq!(response.model, "CLI 请求 · test");
        p.cli_args_template = vec!["{{prompt}}".into()];
        let response = gateway.complete_with_fallback(&p, &request(), None, None).await.unwrap();
        assert_eq!(response.content.trim(), "hello");
        assert_eq!(response.model, "由 CLI 决定");
    }
}

fn builtin_cli_alias(provider: &ProviderConfig) -> Option<&'static str> {
    match provider.id.as_str() {
        "cli-codex" if provider.cli_args_template == ["exec", "--model", "{{model}}", "{{prompt}}"] => Some("codex"),
        "cli-claude-code" if provider.cli_args_template == ["-p", "--model", "{{model}}", "{{prompt}}"] => Some("claude-code"),
        _ => None,
    }
}

// Older routing profiles used the harness name as a model alias.
fn cli_passes_model(provider: &ProviderConfig, model: &str) -> bool {
    if let Some(alias) = builtin_cli_alias(provider) {
        return model != alias && model != "cli-default" && !model.is_empty();
    }
    provider.cli_args_template.iter().any(|arg| arg.contains("{{model}}"))
}

#[cfg(any(target_os = "windows", test))]
fn windows_cli_input<'a>(
    provider: &ProviderConfig,
    mut args: Vec<String>,
    stdin: Option<&'a str>,
    prompt: &'a str,
) -> (Vec<String>, Option<&'a str>) {
    // Windows batch shims cannot transport multiline arguments. The stock
    // Codex and Claude commands both support piped input. Leave custom
    // templates and command overrides untouched.
    if let Some(alias) = builtin_cli_alias(provider) {
        let bin = provider.cli_command.as_deref();
        if (alias == "codex" && bin == Some("codex")) || (alias == "claude-code" && bin == Some("claude")) {
            args.pop();
            if alias == "codex" {
                args.push("-".into());
            }
            return (args, Some(prompt));
        }
    }
    (args, stdin)
}

fn cli_invocation<'a>(
    provider: &ProviderConfig,
    model: &str,
    prompt: &'a str,
) -> (Vec<String>, Option<&'a str>) {
    let pass_model = cli_passes_model(provider, model);
    let mut stdin = Some(prompt);
    let mut args = Vec::new();
    let mut template = provider.cli_args_template.iter().peekable();
    while let Some(arg) = template.next() {
        if !pass_model && arg == "--model" && template.peek().is_some_and(|next| *next == "{{model}}") {
            template.next();
            continue;
        }
        if arg.contains("{{prompt}}") {
            stdin = None;
        }
        // Only expand placeholders in the template. A prompt may contain literal {{model}}.
        args.push(arg.split("{{prompt}}")
            .map(|part| part.replace("{{model}}", model))
            .collect::<Vec<_>>()
            .join(prompt));
    }
    (args, stdin)
}

async fn run_cli(
    mut cmd: Command,
    input: Option<&str>,
    deltas: &mut OutputDeltas,
    limit: Duration,
) -> Result<String> {
    // Feed stdin and drain both pipes concurrently. The deadline covers all
    // three pipes as well as the final wait, without detached reader tasks.
    let run = async {
        let mut child = cmd
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()?;
        let stdin = child.stdin.take();
        let mut stdout = BufReader::new(child.stdout.take().context("Missing CLI stdout")?);
        let mut stderr = child.stderr.take().context("Missing CLI stderr")?;
        let mut output = String::new();
        let mut errors = Vec::new();
        let send = async move {
            if let (Some(mut pipe), Some(text)) = (stdin, input) {
                pipe.write_all(text.as_bytes()).await?;
                pipe.shutdown().await?;
            }
            Ok::<_, std::io::Error>(())
        };
        let receive = async {
            loop {
                let start = output.len();
                if stdout.read_line(&mut output).await? == 0 {
                    break;
                }
                deltas.emit(&output[start..]);
            }
            Ok::<_, std::io::Error>(())
        };
        let (_, _, _, status) = tokio::try_join!(
            send, receive, stderr.read_to_end(&mut errors), child.wait()
        )?;
        if !status.success() {
            anyhow::bail!("{status}: {}", String::from_utf8_lossy(&errors).trim());
        }
        Ok(output)
    };
    tokio::time::timeout(limit, run).await
        .map_err(|_| anyhow!("timed out after {limit:?}"))?
}

fn build_cli_command(bin: &str, args: &[String]) -> Result<Command> {
    #[cfg(target_os = "windows")]
    let bin = resolve_windows_cli_path(bin)
        .ok_or_else(|| anyhow!("未找到可执行文件 `{bin}`"))?;
    // Rust's Windows process implementation dispatches .cmd and .bat shims.
    let mut cmd = Command::new(bin);
    cmd.args(args);
    Ok(cmd)
}

#[cfg(target_os = "windows")]
pub fn resolve_windows_cli_path(binary: &str) -> Option<String> {
    if binary.trim().is_empty() {
        return None;
    }
    let names = windows_cli_names(binary, &std::env::var("PATHEXT").unwrap_or_default());
    let paths = std::env::var_os("PATH").unwrap_or_default();
    let explicit = std::path::Path::new(binary).components().count() > 1;
    let dirs = std::iter::once(std::path::PathBuf::new())
        .chain(std::env::split_paths(&paths).take_while(|_| !explicit));
    for dir in dirs {
        for name in &names {
            let path = dir.join(name);
            if path.is_file() {
                return Some(std::path::absolute(path).ok()?.to_string_lossy().into_owned());
            }
        }
    }
    None
}

#[cfg(any(target_os = "windows", test))]
fn windows_cli_names(binary: &str, pathext: &str) -> Vec<String> {
    // npm puts a Unix shell script beside its .cmd shim. Never prefer the
    // extensionless script on Windows, even if it appears first in PATH.
    let supported = [".com", ".exe", ".bat", ".cmd"];
    let lower = binary.to_ascii_lowercase();
    if supported.iter().any(|ext| lower.ends_with(ext)) {
        return vec![binary.to_owned()];
    }
    let mut names = Vec::new();
    for ext in pathext.split(';').chain(supported) {
        let ext = ext.trim().to_ascii_lowercase();
        let name = format!("{binary}{ext}");
        if supported.contains(&ext.as_str()) && !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

async fn checked_command_output(cmd: &mut Command) -> Result<String> {
    let out = tokio::time::timeout(
        Duration::from_secs(10), cmd.stdin(Stdio::null()).kill_on_drop(true).output(),
    ).await.map_err(|_| anyhow!("启动检查超过 10 秒"))??;
    let bytes = if out.status.success() && !out.stdout.is_empty() || out.stderr.is_empty() {
        &out.stdout
    } else {
        &out.stderr
    };
    let detail: String = String::from_utf8_lossy(bytes).trim().chars().take(500).collect();
    if !out.status.success() {
        anyhow::bail!("{} {detail}", out.status);
    }
    Ok(detail)
}

async fn copy_text_to_clipboard(text: &str) -> bool {
    #[cfg(target_os = "macos")]
    let attempts: &[(&str, &[&str])] = &[("pbcopy", &[])];
    #[cfg(target_os = "windows")]
    let attempts: &[(&str, &[&str])] = &[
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
    let attempts: &[(&str, &[&str])] = &[("wl-copy", &[]), ("xclip", &["-selection", "clipboard"])];

    for (bin, args) in attempts {
        let Ok(mut clip) = Command::new(bin)
            .args(*args)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .kill_on_drop(true)
            .spawn()
        else {
            continue;
        };
        if let Some(mut stdin) = clip.stdin.take() {
            if stdin.write_all(text.as_bytes()).await.is_ok() {
                let _ = stdin.shutdown().await;
                if let Ok(st) = clip.wait().await {
                    if st.success() {
                        return true;
                    }
                }
            }
        }
    }
    false
}

async fn launch_desktop_app_for_handoff(
    resolved: &str,
    handoff_dir: &std::path::Path,
) -> Result<()> {
    #[cfg(any(target_os = "macos", target_os = "windows"))]
    {
        let launcher = || {
            #[cfg(target_os = "macos")]
            let mut cmd = Command::new("open");
            #[cfg(target_os = "macos")]
            cmd.args(["-a", resolved]);
            #[cfg(target_os = "windows")]
            let mut cmd = Command::new("cmd");
            #[cfg(target_os = "windows")]
            cmd.args(["/C", "start", "", resolved]);
            cmd
        };
        // Some applications reject an initial directory. Retry without it,
        // but require actual launcher success before returning a handoff.
        if checked_command_output(launcher().arg(handoff_dir)).await.is_err() {
            checked_command_output(&mut launcher()).await?;
        }
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        // xdg-open on a directory only opens the file manager.
        checked_command_output(Command::new("gio").args(["launch", resolved]).arg(handoff_dir)).await?;
    }
    Ok(())
}

fn find_desktop_app_on_host(name_or_path: &str) -> Option<String> {
    let trimmed = name_or_path.trim();
    if trimmed.is_empty() {
        return None;
    }
    let direct = std::path::Path::new(trimmed);
    if direct.exists() {
        return Some(direct.to_string_lossy().to_string());
    }
    let norm = |s: &str| -> String {
        let lower = s.trim().to_lowercase();
        let stripped = lower
            .strip_suffix(".app")
            .or_else(|| lower.strip_suffix(".exe"))
            .or_else(|| lower.strip_suffix(".lnk"))
            .unwrap_or(&lower);
        stripped
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect()
    };
    let target = norm(trimmed);
    let mut dirs = Vec::new();
    #[cfg(target_os = "macos")]
    {
        dirs.push(std::path::PathBuf::from("/Applications"));
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(std::path::PathBuf::from(home).join("Applications"));
        }
        dirs.push(std::path::PathBuf::from("/System/Applications"));
    }
    #[cfg(target_os = "windows")]
    {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            dirs.push(std::path::PathBuf::from(appdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
        }
        if let Some(progdata) = std::env::var_os("PROGRAMDATA") {
            dirs.push(std::path::PathBuf::from(progdata).join("Microsoft\\Windows\\Start Menu\\Programs"));
        }
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let local_pb = std::path::PathBuf::from(local);
            dirs.push(local_pb.join("Programs"));
            dirs.push(local_pb);
        }
        if let Some(pf) = std::env::var_os("PROGRAMFILES") {
            dirs.push(std::path::PathBuf::from(pf));
        }
        if let Some(pf86) = std::env::var_os("PROGRAMFILES(X86)") {
            dirs.push(std::path::PathBuf::from(pf86));
        }
    }
    #[cfg(all(not(target_os = "macos"), not(target_os = "windows")))]
    {
        dirs.push(std::path::PathBuf::from("/usr/share/applications"));
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(std::path::PathBuf::from(home).join(".local/share/applications"));
        }
    }

    fn search_dir(dir: &std::path::Path, target: &str, depth: usize, norm: &impl Fn(&str) -> String) -> Option<String> {
        let entries = std::fs::read_dir(dir).ok()?;
        for entry in entries.flatten() {
            let path = entry.path();
            if let Some(stem) = path.file_stem().and_then(|s| s.to_str()) {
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

                if is_launchable && norm(stem) == target {
                    return Some(path.to_string_lossy().to_string());
                }
            }
            if depth > 0 && path.is_dir() {
                if let Some(found) = search_dir(&path, target, depth - 1, norm) {
                    return Some(found);
                }
            }
        }
        None
    }

    #[cfg(target_os = "windows")]
    let max_depth = 2;
    #[cfg(not(target_os = "windows"))]
    let max_depth = 0;

    for dir in dirs {
        if let Some(found) = search_dir(&dir, &target, max_depth, &norm) {
            return Some(found);
        }
    }
    None
}

fn approx_tokens(text: &str) -> u32 {
    ((text.chars().count() as f64) / 3.2).ceil() as u32
}

fn estimate_cost_usd(
    model: &str,
    prompt_tokens: u32,
    completion_tokens: u32,
    kind: &ProviderKind,
) -> f64 {
    if matches!(kind, ProviderKind::Mock | ProviderKind::AgentCli | ProviderKind::AgentDesktop) {
        return 0.0;
    }
    let m = model.to_lowercase();
    let (in_per_m, out_per_m) = if m.contains("claude-opus-5.6") || m.contains("claude-opus-5.5") {
        (5.0, 25.0)
    } else if m.contains("claude") {
        (3.0, 15.0)
    } else if m.contains("gemini-neon") || m.contains("neon") {
        (2.0, 12.0)
    } else if m.contains("gemini-carbon") || m.contains("carbon") {
        (1.0, 6.0)
    } else if m.contains("gemini") {
        (0.5, 2.5)
    } else if m.contains("gpt-6.3-astra") || m.contains("astra") {
        (4.0, 16.0)
    } else if m.contains("gpt-6.2-sol") || m.contains("sol") {
        (2.0, 8.0)
    } else if m.contains("deepseek") {
        (0.55, 2.19)
    } else {
        (2.5, 10.0)
    };
    (prompt_tokens as f64 / 1_000_000.0) * in_per_m
        + (completion_tokens as f64 / 1_000_000.0) * out_per_m
}
