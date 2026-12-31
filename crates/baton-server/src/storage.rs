use anyhow::Result;
use chrono::Utc;
use baton_engine::EngineStore;
use baton_prompt::builtin_prompt_presets;
use baton_schema::{
    AgentHarnessKind, Artifact, ContextDialect, DomainModelBinding, ModelRoutingProfile,
    NodeConfig, NodeKind, Position, PromptPreset, ProviderConfig, ProviderKind, RouteRule,
    SandboxMode, WorkflowEdge, WorkflowGraph, WorkflowNode, WorkflowRun,
};
use rusqlite::{params, Connection, OptionalExtension, TransactionBehavior};
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;

pub struct SqliteStore {
    conn: Mutex<Connection>,
}

impl SqliteStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let mut conn = Connection::open(path)?;
        conn.execute_batch("PRAGMA journal_mode = WAL;")?;
        // Schema creation and initial data are one operation. A pre-existing
        // table (including an empty table) already belongs to the user.
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let fresh = |table: &str| -> rusqlite::Result<bool> {
            tx.query_row(
                "SELECT NOT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table], |row| row.get(0),
            )
        };
        let seed_providers = fresh("providers")?;
        let seed_workflows = fresh("workflows")?;
        let seed_profiles = fresh("routing_profiles")?;
        let seed_presets = fresh("prompt_presets")?;
        tx.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS providers (
                id TEXT PRIMARY KEY,
                payload TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS workflows (
                id TEXT PRIMARY KEY,
                name TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                payload TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS runs (
                id TEXT PRIMARY KEY,
                workflow_id TEXT NOT NULL,
                updated_at TEXT NOT NULL,
                payload TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS artifact_cache (
                cache_key TEXT PRIMARY KEY,
                created_at TEXT NOT NULL,
                payload TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS routing_profiles (
                id TEXT PRIMARY KEY,
                payload TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS prompt_presets (
                id TEXT PRIMARY KEY,
                payload TEXT NOT NULL
            );
            "#,
        )?;

        if seed_providers {
            for p in default_providers() {
                tx.execute(
                    "INSERT INTO providers (id, payload) VALUES (?1, ?2)",
                    params![p.id, serde_json::to_string(&p)?],
                )?;
            }
        }
        migrate_agent_templates(&tx)?;
        if seed_workflows {
            for w in default_workflows() {
                tx.execute(
                    "INSERT INTO workflows (id, name, updated_at, payload) VALUES (?1, ?2, ?3, ?4)",
                    params![w.id, w.name, w.updated_at.to_rfc3339(), serde_json::to_string(&w)?],
                )?;
            }
        }
        if seed_profiles {
            for profile in default_routing_profiles() {
                tx.execute(
                    "INSERT INTO routing_profiles (id, payload) VALUES (?1, ?2)",
                    params![profile.id, serde_json::to_string(&profile)?],
                )?;
            }
        }
        if seed_presets {
            for preset in builtin_prompt_presets() {
                tx.execute(
                    "INSERT INTO prompt_presets (id, payload) VALUES (?1, ?2)",
                    params![preset.id, serde_json::to_string(&preset)?],
                )?;
            }
        }
        tx.commit()?;
        Ok(Self { conn: Mutex::new(conn) })
    }

    /// Atomically claim this exact waiting snapshot. A stale click must never
    /// approve a different checkpoint or schedule the same run twice.
    pub fn claim_checkpoint(&self, run: &WorkflowRun, node_id: &str) -> Result<bool> {
        use baton_schema::{NodeRunStatus, RunStatus};
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let payload: Option<String> = tx.query_row(
            "SELECT payload FROM runs WHERE id=?1", [&run.id], |row| row.get(0),
        ).optional()?;
        let Some(raw) = payload else { return Ok(false) };
        let mut current: WorkflowRun = serde_json::from_str(&raw)?;
        if current.status != RunStatus::WaitingHuman
            || current.updated_at != run.updated_at
            || current.parent_run_id.is_some()
            || !current.node_states.get(node_id)
                .is_some_and(|st| st.status == NodeRunStatus::WaitingHuman)
        {
            return Ok(false);
        }
        current.status = RunStatus::Running;
        current.updated_at = Utc::now();
        tx.execute(
            "UPDATE runs SET updated_at=?2, payload=?3 WHERE id=?1",
            params![run.id, current.updated_at.to_rfc3339(), serde_json::to_string(&current)?],
        )?;
        tx.commit()?;
        Ok(true)
    }

    pub fn list_providers(&self) -> Result<Vec<ProviderConfig>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT payload FROM providers ORDER BY id ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for r in rows {
            items.push(serde_json::from_str(&r?)?);
        }
        Ok(items)
    }

    pub fn provider_map(&self) -> Result<HashMap<String, ProviderConfig>> {
        Ok(self
            .list_providers()?
            .into_iter()
            .map(|p| (p.id.clone(), p))
            .collect())
    }

    pub fn upsert_provider(&self, provider: &ProviderConfig) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let payload = serde_json::to_string(provider)?;
        conn.execute(
            "INSERT INTO providers (id, payload) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET payload = excluded.payload",
            params![provider.id, payload],
        )?;
        Ok(())
    }

    pub fn delete_provider(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM providers WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_routing_profiles(&self) -> Result<Vec<ModelRoutingProfile>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT payload FROM routing_profiles ORDER BY id ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for r in rows {
            items.push(serde_json::from_str(&r?)?);
        }
        Ok(items)
    }

    pub fn get_routing_profile(&self, id: &str) -> Result<Option<ModelRoutingProfile>> {
        let conn = self.conn.lock().unwrap();
        let payload: Option<String> = conn
            .query_row(
                "SELECT payload FROM routing_profiles WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        match payload {
            Some(p) => Ok(Some(serde_json::from_str(&p)?)),
            None => Ok(None),
        }
    }

    pub fn upsert_routing_profile(&self, profile: &ModelRoutingProfile) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let payload = serde_json::to_string(profile)?;
        conn.execute(
            "INSERT INTO routing_profiles (id, payload) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET payload = excluded.payload",
            params![profile.id, payload],
        )?;
        Ok(())
    }

    pub fn delete_routing_profile(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM routing_profiles WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_prompt_presets(&self) -> Result<Vec<PromptPreset>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare("SELECT payload FROM prompt_presets ORDER BY id ASC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for r in rows {
            items.push(serde_json::from_str(&r?)?);
        }
        Ok(items)
    }

    pub fn upsert_prompt_preset(&self, preset: &PromptPreset) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let payload = serde_json::to_string(preset)?;
        conn.execute(
            "INSERT INTO prompt_presets (id, payload) VALUES (?1, ?2)
             ON CONFLICT(id) DO UPDATE SET payload = excluded.payload",
            params![preset.id, payload],
        )?;
        Ok(())
    }

    pub fn delete_prompt_preset(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM prompt_presets WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_workflows(&self) -> Result<Vec<WorkflowGraph>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt =
            conn.prepare("SELECT payload FROM workflows ORDER BY updated_at DESC")?;
        let rows = stmt.query_map([], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for r in rows {
            items.push(serde_json::from_str(&r?)?);
        }
        Ok(items)
    }

    pub fn get_workflow(&self, id: &str) -> Result<Option<WorkflowGraph>> {
        let conn = self.conn.lock().unwrap();
        let payload: Option<String> = conn
            .query_row(
                "SELECT payload FROM workflows WHERE id = ?1",
                params![id],
                |row| row.get(0),
            )
            .optional()?;
        match payload {
            Some(p) => Ok(Some(serde_json::from_str(&p)?)),
            None => Ok(None),
        }
    }

    pub fn upsert_workflow(&self, wf: &WorkflowGraph) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let payload = serde_json::to_string(wf)?;
        conn.execute(
            "INSERT INTO workflows (id, name, updated_at, payload) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET
               name = excluded.name,
               updated_at = excluded.updated_at,
               payload = excluded.payload",
            params![wf.id, wf.name, wf.updated_at.to_rfc3339(), payload],
        )?;
        Ok(())
    }

    pub fn delete_workflow(&self, id: &str) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        conn.execute("DELETE FROM workflows WHERE id = ?1", params![id])?;
        Ok(())
    }

    pub fn list_runs_for_workflow(&self, workflow_id: &str) -> Result<Vec<WorkflowRun>> {
        let conn = self.conn.lock().unwrap();
        let mut stmt = conn.prepare(
            "SELECT payload FROM runs WHERE workflow_id = ?1 ORDER BY updated_at DESC LIMIT 20",
        )?;
        let rows = stmt.query_map(params![workflow_id], |row| row.get::<_, String>(0))?;
        let mut items = Vec::new();
        for r in rows {
            items.push(serde_json::from_str(&r?)?);
        }
        Ok(items)
    }

    pub fn clear_cache(&self) -> Result<usize> {
        let conn = self.conn.lock().unwrap();
        Ok(conn.execute("DELETE FROM artifact_cache", [])?)
    }
}

impl EngineStore for SqliteStore {
    fn get_cached_artifact(&self, cache_key: &str) -> Result<Option<Artifact>> {
        let conn = self.conn.lock().unwrap();
        let payload: Option<String> = conn
            .query_row(
                "SELECT payload FROM artifact_cache WHERE cache_key = ?1",
                params![cache_key],
                |row| row.get(0),
            )
            .optional()?;
        match payload {
            Some(p) => Ok(Some(serde_json::from_str(&p)?)),
            None => Ok(None),
        }
    }

    fn put_cached_artifact(&self, cache_key: &str, artifact: &Artifact) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let payload = serde_json::to_string(artifact)?;
        conn.execute(
            "INSERT INTO artifact_cache (cache_key, created_at, payload) VALUES (?1, ?2, ?3)
             ON CONFLICT(cache_key) DO UPDATE SET payload = excluded.payload, created_at = excluded.created_at",
            params![cache_key, Utc::now().to_rfc3339(), payload],
        )?;
        Ok(())
    }

    fn save_run(&self, run: &WorkflowRun) -> Result<()> {
        let conn = self.conn.lock().unwrap();
        let payload = serde_json::to_string(run)?;
        conn.execute(
            "INSERT INTO runs (id, workflow_id, updated_at, payload) VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(id) DO UPDATE SET updated_at = excluded.updated_at, payload = excluded.payload",
            params![run.id, run.workflow_id, run.updated_at.to_rfc3339(), payload],
        )?;
        Ok(())
    }

    fn load_run(&self, run_id: &str) -> Result<Option<WorkflowRun>> {
        let conn = self.conn.lock().unwrap();
        let payload: Option<String> = conn
            .query_row(
                "SELECT payload FROM runs WHERE id = ?1",
                params![run_id],
                |row| row.get(0),
            )
            .optional()?;
        match payload {
            Some(p) => Ok(Some(serde_json::from_str(&p)?)),
            None => Ok(None),
        }
    }

    fn load_workflow(&self, workflow_id: &str) -> Result<Option<WorkflowGraph>> {
        self.get_workflow(workflow_id)
    }
}

// Upgrade only stock CLI commands, once. Re-entering a former default by
// hand after the update must not cause it to be silently rewritten on restart.
fn migrate_agent_templates(conn: &Connection) -> Result<()> {
    conn.execute_batch("CREATE TABLE IF NOT EXISTS provider_migrations (id TEXT PRIMARY KEY);")?;
    if conn.execute("INSERT OR IGNORE INTO provider_migrations VALUES ('agent-templates-v2')", [])? == 0 {
        return Ok(());
    }
    for (id, command, first_arg) in [
        ("cli-claude-code", "claude", "-p"),
        ("cli-codex", "codex", "exec"),
        ("cli-deepseek", "deepseek", "run"),
    ] {
        let raw: Option<String> = conn.query_row(
            "SELECT payload FROM providers WHERE id = ?1", [id], |row| row.get(0),
        ).optional()?;
        let Some(raw) = raw else { continue };
        let Ok(mut provider) = serde_json::from_str::<ProviderConfig>(&raw) else { continue };
        if provider.id != id
            || provider.kind != ProviderKind::AgentCli
            || provider.cli_command.as_deref() != Some(command)
            || provider.base_url != format!("cli://{command}")
            || provider.cli_args_template != [first_arg, "{{prompt}}"]
        {
            continue;
        }
        if id == "cli-deepseek" {
            if provider.name != "Agent CLI · DeepSeek Harness" || provider.desktop_app.is_some() {
                continue;
            }
            provider.name = "Agent Desktop · DeepSeek Harness (桌面端)".into();
            provider.kind = ProviderKind::AgentDesktop;
            provider.base_url = "desktop://DeepSeek Harness".into();
            provider.cli_command = None;
            provider.cli_args_template.clear();
            provider.desktop_app = Some("DeepSeek Harness".into());
        } else {
            provider.cli_args_template = model_cli_args(first_arg);
        }
        conn.execute(
            "UPDATE providers SET payload = ?2 WHERE id = ?1",
            params![id, serde_json::to_string(&provider)?],
        )?;
    }
    Ok(())
}

fn model_cli_args(mode: &str) -> Vec<String> {
    vec![mode.into(), "--model".into(), "{{model}}".into(), "{{prompt}}".into()]
}

fn default_providers() -> Vec<ProviderConfig> {
    vec![
        ProviderConfig {
            id: "mock-demo".into(),
            name: "Mock Demo (零 Key 体验多模型流转)".into(),
            kind: ProviderKind::Mock,
            base_url: "local://mock".into(),
            api_key: String::new(),
            default_models: vec![
                "gpt-6.3-astra-demo".into(),
                "claude-opus-5.6-demo".into(),
                "gemini-neon-demo".into(),
                "gpt-6.2-sol-math-demo".into(),
                "claude-opus-5.5-critic-demo".into(),
            ],
            extra_headers: HashMap::new(),
            cli_command: None,
            cli_args_template: vec![],
            desktop_app: None,
            enabled: true,
        },
        ProviderConfig {
            id: "relay-openai".into(),
            name: "中转站 (One-API / New-API / OpenRouter)".into(),
            kind: ProviderKind::OpenaiCompatible,
            base_url: "https://api.openai.com/v1".into(),
            api_key: if std::env::var("OPENAI_API_KEY").is_ok_and(|v| !v.trim().is_empty()) {
                "${OPENAI_API_KEY}".into()
            } else {
                String::new()
            },
            default_models: vec![
                "claude-opus-5.6".into(),
                "claude-opus-5.5".into(),
                "gpt-6.3-astra".into(),
                "gpt-6.2-sol".into(),
                "gemini-neon".into(),
                "gemini-carbon".into(),
                "deepseek-reasoner".into(),
            ],
            extra_headers: HashMap::new(),
            cli_command: None,
            cli_args_template: vec![],
            desktop_app: None,
            enabled: true,
        },
        ProviderConfig {
            id: "anthropic-official".into(),
            name: "Anthropic 官方原生 API (Claude)".into(),
            kind: ProviderKind::Anthropic,
            base_url: "https://api.anthropic.com/v1".into(),
            api_key: if std::env::var("ANTHROPIC_API_KEY").is_ok_and(|v| !v.trim().is_empty()) {
                "${ANTHROPIC_API_KEY}".into()
            } else {
                String::new()
            },
            default_models: vec![
                "claude-opus-5.6".into(),
                "claude-opus-5.5".into(),
            ],
            extra_headers: HashMap::new(),
            cli_command: None,
            cli_args_template: vec![],
            desktop_app: None,
            enabled: true,
        },
        ProviderConfig {
            id: "gemini-official".into(),
            name: "Google Gemini 官方原生 API".into(),
            kind: ProviderKind::Gemini,
            base_url: "https://generativelanguage.googleapis.com/v1beta".into(),
            api_key: if std::env::var("GEMINI_API_KEY").is_ok_and(|v| !v.trim().is_empty()) {
                "${GEMINI_API_KEY}".into()
            } else {
                String::new()
            },
            default_models: vec!["gemini-neon".into(), "gemini-carbon".into()],
            extra_headers: HashMap::new(),
            cli_command: None,
            cli_args_template: vec![],
            desktop_app: None,
            enabled: true,
        },
        ProviderConfig {
            id: "cli-claude-code".into(),
            name: "Agent CLI · Claude Code".into(),
            kind: ProviderKind::AgentCli,
            base_url: "cli://claude".into(),
            api_key: String::new(),
            default_models: vec!["claude-opus-5.6".into(), "claude-opus-5.5".into()],
            extra_headers: HashMap::new(),
            cli_command: Some("claude".into()),
            cli_args_template: model_cli_args("-p"),
            desktop_app: Some("Claude".into()),
            enabled: true,
        },
        ProviderConfig {
            id: "cli-codex".into(),
            name: "Agent CLI · OpenAI Codex".into(),
            kind: ProviderKind::AgentCli,
            base_url: "cli://codex".into(),
            api_key: String::new(),
            default_models: vec!["gpt-6.3-astra".into(), "gpt-6.2-sol".into()],
            extra_headers: HashMap::new(),
            cli_command: Some("codex".into()),
            cli_args_template: model_cli_args("exec"),
            desktop_app: Some("Codex".into()),
            enabled: true,
        },
        ProviderConfig {
            id: "cli-antigravity".into(),
            name: "Agent CLI · Antigravity（模型由 CLI 决定）".into(),
            kind: ProviderKind::AgentCli,
            base_url: "cli://agy".into(),
            api_key: String::new(),
            default_models: vec!["cli-default".into()],
            extra_headers: HashMap::new(),
            cli_command: Some("agy".into()),
            cli_args_template: vec!["--prompt".into(), "{{prompt}}".into()],
            desktop_app: Some("Antigravity".into()),
            enabled: true,
        },
        ProviderConfig {
            id: "cli-deepseek".into(),
            name: "Agent Desktop · DeepSeek Harness (桌面端)".into(),
            kind: ProviderKind::AgentDesktop,
            base_url: "desktop://DeepSeek Harness".into(),
            api_key: String::new(),
            default_models: vec!["deepseek-reasoner".into(), "deepseek-coder".into()],
            extra_headers: HashMap::new(),
            cli_command: None,
            cli_args_template: vec![],
            desktop_app: Some("DeepSeek Harness".into()),
            enabled: true,
        },
    ]
}

#[cfg(test)]
mod agent_template_tests {
    use super::*;

    #[test]
    fn migrate_only_stock_templates_and_respect_later_changes() -> Result<()> {
        let conn = Connection::open_in_memory()?;
        conn.execute_batch("CREATE TABLE providers (id TEXT PRIMARY KEY, payload TEXT NOT NULL);")?;
        let save = |p: &ProviderConfig| -> Result<()> {
            conn.execute("INSERT OR REPLACE INTO providers VALUES (?1, ?2)",
                params![p.id, serde_json::to_string(p)?])?;
            Ok(())
        };
        let load = |id: &str| -> Result<ProviderConfig> {
            let raw: String = conn.query_row("SELECT payload FROM providers WHERE id = ?1",
                [id], |row| row.get(0))?;
            Ok(serde_json::from_str(&raw)?)
        };
        let builtin = |id: &str| default_providers().into_iter().find(|p| p.id == id).unwrap();
        let mut stock = builtin("cli-codex");
        assert_eq!(stock.cli_args_template, model_cli_args("exec"));
        stock.cli_args_template = vec!["exec".into(), "{{prompt}}".into()];
        stock.enabled = false;
        stock.default_models = vec!["my-model".into()];
        save(&stock)?;
        let mut custom = builtin("cli-claude-code");
        assert_eq!(custom.cli_args_template, model_cli_args("-p"));
        custom.cli_args_template = vec!["-p".into(), "my flag".into(), "{{prompt}}".into()];
        save(&custom)?;
        migrate_agent_templates(&conn)?;
        let updated = load(&stock.id)?;
        assert_eq!(updated.cli_args_template, model_cli_args("exec"));
        assert_eq!(updated.default_models, stock.default_models);
        assert!(!updated.enabled);
        assert_eq!(load(&custom.id)?.cli_args_template, custom.cli_args_template);
        save(&stock)?;
        migrate_agent_templates(&conn)?;
        assert_eq!(load(&stock.id)?.cli_args_template, stock.cli_args_template);
        Ok(())
    }
}

fn default_routing_profiles() -> Vec<ModelRoutingProfile> {
    vec![
        ModelRoutingProfile {
            id: "profile-gold-relay".into(),
            name: "黄金分工 · 前端Claude / 后端GPT / 论文Gemini (中转站)".into(),
            description: "通过统一中转站自动将前端给 Claude Opus 5.6、后端与架构给 GPT-6.3 Astra、论文给 Gemini Neon、数学推理给 GPT-6.2 Sol，一键完成全工作流模型替换。".into(),
            preferred_agent: Some(AgentHarnessKind::Antigravity),
            bindings: vec![
                DomainModelBinding {
                    domain_tag: "frontend".into(),
                    display_name: "前端开发 / 组件交互".into(),
                    provider_id: "relay-openai".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: "Claude 擅长高完成度 React/TS 组件与交互细节".into(),
                },
                DomainModelBinding {
                    domain_tag: "backend".into(),
                    display_name: "后端架构 / API / 数据库".into(),
                    provider_id: "relay-openai".into(),
                    model: "gpt-6.3-astra".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: "GPT 擅长接口契约、并发安全与系统设计".into(),
                },
                DomainModelBinding {
                    domain_tag: "paper".into(),
                    display_name: "论文撰写 / 学术整合".into(),
                    provider_id: "relay-openai".into(),
                    model: "gemini-neon".into(),
                    preferred_dialect: Some(ContextDialect::GeminiLongContext),
                    notes: "Gemini 超长上下文与长文连贯叙事极强".into(),
                },
                DomainModelBinding {
                    domain_tag: "math".into(),
                    display_name: "数学推导 / 公式证明".into(),
                    provider_id: "relay-openai".into(),
                    model: "gpt-6.2-sol".into(),
                    preferred_dialect: Some(ContextDialect::Markdown),
                    notes: "强推理模型适合严格推导与边界检查".into(),
                },
                DomainModelBinding {
                    domain_tag: "code".into(),
                    display_name: "实验脚本 / 工程实现".into(),
                    provider_id: "relay-openai".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "pinn".into(),
                    display_name: "PINN / 科学计算神经网络".into(),
                    provider_id: "relay-openai".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: "PyTorch 物理约束网络与对照实验脚本".into(),
                },
                DomainModelBinding {
                    domain_tag: "viz".into(),
                    display_name: "科研数据图可视化".into(),
                    provider_id: "relay-openai".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: "Matplotlib 多面板科研图件脚本".into(),
                },
                DomainModelBinding {
                    domain_tag: "product".into(),
                    display_name: "PRD / 产品与商业策略".into(),
                    provider_id: "relay-openai".into(),
                    model: "gemini-neon".into(),
                    preferred_dialect: Some(ContextDialect::GeminiLongContext),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "architecture".into(),
                    display_name: "系统架构 / 需求拆解".into(),
                    provider_id: "relay-openai".into(),
                    model: "gpt-6.3-astra".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "critic".into(),
                    display_name: "交叉审稿 / 代码审查".into(),
                    provider_id: "relay-openai".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
            ],
            default_binding: Some(DomainModelBinding {
                domain_tag: "general".into(),
                display_name: "默认兜底模型".into(),
                provider_id: "relay-openai".into(),
                model: "gpt-6.3-astra".into(),
                preferred_dialect: Some(ContextDialect::Markdown),
                notes: String::new(),
            }),
        },
        ModelRoutingProfile {
            id: "profile-gemini-fe-deepseek-math".into(),
            name: "Gemini 前端+论文 / GPT 后端 / DeepSeek 数学推理".into(),
            description: "前端视觉与论文统一由 Gemini Neon 负责，后端由 GPT-6.3 Astra 负责，数学与深推交给 DeepSeek-R1 / GPT-6.2 Sol。".into(),
            preferred_agent: Some(AgentHarnessKind::Antigravity),
            bindings: vec![
                DomainModelBinding {
                    domain_tag: "frontend".into(),
                    display_name: "前端视觉与页面".into(),
                    provider_id: "relay-openai".into(),
                    model: "gemini-neon".into(),
                    preferred_dialect: Some(ContextDialect::GeminiLongContext),
                    notes: "Gemini 擅长前端布局美学与大上下文组件生成".into(),
                },
                DomainModelBinding {
                    domain_tag: "backend".into(),
                    display_name: "后端服务".into(),
                    provider_id: "relay-openai".into(),
                    model: "gpt-6.3-astra".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "paper".into(),
                    display_name: "论文写作".into(),
                    provider_id: "relay-openai".into(),
                    model: "gemini-neon".into(),
                    preferred_dialect: Some(ContextDialect::GeminiLongContext),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "math".into(),
                    display_name: "数学推导".into(),
                    provider_id: "relay-openai".into(),
                    model: "deepseek-reasoner".into(),
                    preferred_dialect: Some(ContextDialect::Markdown),
                    notes: "DeepSeek-R1 性价比极高的长链条数学推理".into(),
                },
                DomainModelBinding {
                    domain_tag: "code".into(),
                    display_name: "代码实现".into(),
                    provider_id: "relay-openai".into(),
                    model: "gpt-6.3-astra".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "critic".into(),
                    display_name: "审稿与QA".into(),
                    provider_id: "relay-openai".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
            ],
            default_binding: Some(DomainModelBinding {
                domain_tag: "general".into(),
                display_name: "默认模型".into(),
                provider_id: "relay-openai".into(),
                model: "gemini-neon".into(),
                preferred_dialect: Some(ContextDialect::Markdown),
                notes: String::new(),
            }),
        },
        ModelRoutingProfile {
            id: "profile-official-native".into(),
            name: "官方原生直连 · Anthropic前端 + OpenAI后端 + Gemini论文".into(),
            description: "各家官方原生协议直连，充分利用 Anthropic/Gemini 原生特性。".into(),
            preferred_agent: Some(AgentHarnessKind::ClaudeCode),
            bindings: vec![
                DomainModelBinding {
                    domain_tag: "frontend".into(),
                    display_name: "前端开发".into(),
                    provider_id: "anthropic-official".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "backend".into(),
                    display_name: "后端开发".into(),
                    provider_id: "relay-openai".into(),
                    model: "gpt-6.3-astra".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "paper".into(),
                    display_name: "论文写作".into(),
                    provider_id: "gemini-official".into(),
                    model: "gemini-neon".into(),
                    preferred_dialect: Some(ContextDialect::GeminiLongContext),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "math".into(),
                    display_name: "数学推导".into(),
                    provider_id: "relay-openai".into(),
                    model: "gpt-6.2-sol".into(),
                    preferred_dialect: Some(ContextDialect::Markdown),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "code".into(),
                    display_name: "代码实验".into(),
                    provider_id: "anthropic-official".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "critic".into(),
                    display_name: "审稿检查".into(),
                    provider_id: "anthropic-official".into(),
                    model: "claude-opus-5.6".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
            ],
            default_binding: Some(DomainModelBinding {
                domain_tag: "general".into(),
                display_name: "默认".into(),
                provider_id: "gemini-official".into(),
                model: "gemini-neon".into(),
                preferred_dialect: Some(ContextDialect::Markdown),
                notes: String::new(),
            }),
        },
        ModelRoutingProfile {
            id: "profile-agent-cli-swarm".into(),
            name: "多 Agent CLI 协同 · Claude Code前端 + Codex后端 + 反重力论文".into(),
            description: "节点级直接调度本机已安装的外部 Agent CLI（Claude Code / Codex / Antigravity / DeepSeek Harness）。".into(),
            preferred_agent: Some(AgentHarnessKind::Antigravity),
            bindings: vec![
                DomainModelBinding {
                    domain_tag: "frontend".into(),
                    display_name: "前端 -> Claude Code".into(),
                    provider_id: "cli-claude-code".into(),
                    model: "claude-code".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "backend".into(),
                    display_name: "后端 -> Codex CLI".into(),
                    provider_id: "cli-codex".into(),
                    model: "codex".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "paper".into(),
                    display_name: "论文/前端 -> Antigravity".into(),
                    provider_id: "cli-antigravity".into(),
                    model: "antigravity-gemini".into(),
                    preferred_dialect: Some(ContextDialect::GeminiLongContext),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "math".into(),
                    display_name: "数学 -> DeepSeek Harness".into(),
                    provider_id: "cli-deepseek".into(),
                    model: "deepseek-reasoner".into(),
                    preferred_dialect: Some(ContextDialect::Markdown),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "code".into(),
                    display_name: "代码 -> Codex CLI".into(),
                    provider_id: "cli-codex".into(),
                    model: "codex".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "critic".into(),
                    display_name: "审查 -> Claude Code".into(),
                    provider_id: "cli-claude-code".into(),
                    model: "claude-code".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
            ],
            default_binding: Some(DomainModelBinding {
                domain_tag: "general".into(),
                display_name: "默认 -> Antigravity".into(),
                provider_id: "cli-antigravity".into(),
                model: "antigravity-auto".into(),
                preferred_dialect: Some(ContextDialect::Markdown),
                notes: String::new(),
            }),
        },
        ModelRoutingProfile {
            id: "profile-mock-demo".into(),
            name: "零 Key 本地演示方案 (Mock Demo)".into(),
            description: "一键将所有节点切回本地内置 Mock 模型，零费用测试画布流转、沙盒与审稿闭环。".into(),
            preferred_agent: None,
            bindings: vec![
                DomainModelBinding {
                    domain_tag: "frontend".into(),
                    display_name: "前端 Demo".into(),
                    provider_id: "mock-demo".into(),
                    model: "claude-opus-5.6-demo".into(),
                    preferred_dialect: Some(ContextDialect::ClaudeXml),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "backend".into(),
                    display_name: "后端 Demo".into(),
                    provider_id: "mock-demo".into(),
                    model: "gpt-6.3-astra-demo".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "paper".into(),
                    display_name: "论文 Demo".into(),
                    provider_id: "mock-demo".into(),
                    model: "gemini-neon-demo".into(),
                    preferred_dialect: Some(ContextDialect::GeminiLongContext),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "math".into(),
                    display_name: "数学 Demo".into(),
                    provider_id: "mock-demo".into(),
                    model: "gpt-6.2-sol-math-demo".into(),
                    preferred_dialect: Some(ContextDialect::Markdown),
                    notes: String::new(),
                },
                DomainModelBinding {
                    domain_tag: "critic".into(),
                    display_name: "审稿 Demo".into(),
                    provider_id: "mock-demo".into(),
                    model: "claude-opus-5.5-critic-demo".into(),
                    preferred_dialect: Some(ContextDialect::GptJson),
                    notes: String::new(),
                },
            ],
            default_binding: Some(DomainModelBinding {
                domain_tag: "general".into(),
                display_name: "默认 Demo".into(),
                provider_id: "mock-demo".into(),
                model: "gpt-6.3-astra-demo".into(),
                preferred_dialect: Some(ContextDialect::Markdown),
                notes: String::new(),
            }),
        },
        ModelRoutingProfile {
            id: "profile-cs-xdisc-pro".into(),
            name: "计算机与跨学科全能方案 · 前端/重构Opus 5.6 + 后端/DB/AI用GPT-6.3 Astra + 算法GPT-6.2 Sol + 论文Gemini Neon".into(),
            description: "面向全栈开发、计算机系统/AI工程与跨学科科研的精细分工：前端与代码重构交 Claude，后端/数据库/AI系统交 GPT，算法与数学交 o3/DeepSeek，文档/论文/社科交 Gemini。".into(),
            preferred_agent: Some(AgentHarnessKind::Antigravity),
            bindings: vec![
                DomainModelBinding { domain_tag: "frontend".into(), display_name: "前端 / UI 交互".into(), provider_id: "relay-openai".into(), model: "claude-opus-5.6".into(), preferred_dialect: Some(ContextDialect::ClaudeXml), notes: String::new() },
                DomainModelBinding { domain_tag: "refactoring".into(), display_name: "代码重构 / 技术债".into(), provider_id: "relay-openai".into(), model: "claude-opus-5.6".into(), preferred_dialect: Some(ContextDialect::ClaudeXml), notes: String::new() },
                DomainModelBinding { domain_tag: "debugging".into(), display_name: "Bug RCA 根因排查".into(), provider_id: "relay-openai".into(), model: "claude-opus-5.6".into(), preferred_dialect: Some(ContextDialect::ClaudeXml), notes: String::new() },
                DomainModelBinding { domain_tag: "mobile".into(), display_name: "移动端 / 跨端应用".into(), provider_id: "relay-openai".into(), model: "claude-opus-5.6".into(), preferred_dialect: Some(ContextDialect::ClaudeXml), notes: String::new() },
                DomainModelBinding { domain_tag: "backend".into(), display_name: "后端服务 / API".into(), provider_id: "relay-openai".into(), model: "gpt-6.3-astra".into(), preferred_dialect: Some(ContextDialect::GptJson), notes: String::new() },
                DomainModelBinding { domain_tag: "database".into(), display_name: "数据库建模 / SQL调优".into(), provider_id: "relay-openai".into(), model: "gpt-6.3-astra".into(), preferred_dialect: Some(ContextDialect::GptJson), notes: String::new() },
                DomainModelBinding { domain_tag: "systems".into(), display_name: "分布式系统 / 容错架构".into(), provider_id: "relay-openai".into(), model: "gpt-6.3-astra".into(), preferred_dialect: Some(ContextDialect::GptJson), notes: String::new() },
                DomainModelBinding { domain_tag: "ai_eng".into(), display_name: "AI Agent / RAG / 评测".into(), provider_id: "relay-openai".into(), model: "gpt-6.3-astra".into(), preferred_dialect: Some(ContextDialect::GptJson), notes: String::new() },
                DomainModelBinding { domain_tag: "architecture".into(), display_name: "全栈架构 / 契约拆解".into(), provider_id: "relay-openai".into(), model: "gpt-6.3-astra".into(), preferred_dialect: Some(ContextDialect::GptJson), notes: String::new() },
                DomainModelBinding { domain_tag: "devops".into(), display_name: "DevOps / CI/CD / SRE".into(), provider_id: "relay-openai".into(), model: "gpt-6.3-astra".into(), preferred_dialect: Some(ContextDialect::Markdown), notes: String::new() },
                DomainModelBinding { domain_tag: "algorithm".into(), display_name: "算法与性能证明".into(), provider_id: "relay-openai".into(), model: "gpt-6.2-sol".into(), preferred_dialect: Some(ContextDialect::Markdown), notes: String::new() },
                DomainModelBinding { domain_tag: "math".into(), display_name: "数学推导 / 理论建模".into(), provider_id: "relay-openai".into(), model: "gpt-6.2-sol".into(), preferred_dialect: Some(ContextDialect::Markdown), notes: String::new() },
                DomainModelBinding { domain_tag: "quant".into(), display_name: "量化金融 / 计量模型".into(), provider_id: "relay-openai".into(), model: "gpt-6.2-sol".into(), preferred_dialect: Some(ContextDialect::GptJson), notes: String::new() },
                DomainModelBinding { domain_tag: "pinn".into(), display_name: "深度学习 / PINN".into(), provider_id: "relay-openai".into(), model: "claude-opus-5.6".into(), preferred_dialect: Some(ContextDialect::ClaudeXml), notes: String::new() },
                DomainModelBinding { domain_tag: "viz".into(), display_name: "科研与商业数据可视化".into(), provider_id: "relay-openai".into(), model: "claude-opus-5.6".into(), preferred_dialect: Some(ContextDialect::ClaudeXml), notes: String::new() },
                DomainModelBinding { domain_tag: "interdisciplinary".into(), display_name: "AI4Science 跨学科建模".into(), provider_id: "relay-openai".into(), model: "gpt-6.3-astra".into(), preferred_dialect: Some(ContextDialect::Markdown), notes: String::new() },
                DomainModelBinding { domain_tag: "bioinfo".into(), display_name: "生物信息 / 医学统计".into(), provider_id: "relay-openai".into(), model: "claude-opus-5.6".into(), preferred_dialect: Some(ContextDialect::GeminiLongContext), notes: String::new() },
                DomainModelBinding { domain_tag: "social_science".into(), display_name: "计算社科 / 因果推断".into(), provider_id: "relay-openai".into(), model: "gemini-neon".into(), preferred_dialect: Some(ContextDialect::GeminiLongContext), notes: String::new() },
                DomainModelBinding { domain_tag: "paper".into(), display_name: "论文撰写 / 专利 / 汇报".into(), provider_id: "relay-openai".into(), model: "gemini-neon".into(), preferred_dialect: Some(ContextDialect::GeminiLongContext), notes: String::new() },
                DomainModelBinding { domain_tag: "docs".into(), display_name: "技术文档 / ADR / 博客".into(), provider_id: "relay-openai".into(), model: "gemini-neon".into(), preferred_dialect: Some(ContextDialect::Markdown), notes: String::new() },
                DomainModelBinding { domain_tag: "product".into(), display_name: "PRD / 商业分析".into(), provider_id: "relay-openai".into(), model: "gemini-neon".into(), preferred_dialect: Some(ContextDialect::GeminiLongContext), notes: String::new() },
                DomainModelBinding { domain_tag: "critic".into(), display_name: "安全审计 / 交叉审稿".into(), provider_id: "relay-openai".into(), model: "claude-opus-5.6".into(), preferred_dialect: Some(ContextDialect::GptJson), notes: String::new() },
            ],
            default_binding: Some(DomainModelBinding {
                domain_tag: "general".into(),
                display_name: "默认兜底模型".into(),
                provider_id: "relay-openai".into(),
                model: "gpt-6.3-astra".into(),
                preferred_dialect: Some(ContextDialect::Markdown),
                notes: String::new(),
            }),
        },
    ]
}

fn default_workflows() -> Vec<WorkflowGraph> {
    let now = Utc::now();

    // 1. Flagship Full-Stack Dev Multi-Model Workflow (Claude Frontend + GPT Backend + Sandbox + Critic)
    let fullstack_wf = WorkflowGraph {
        id: "wf-fullstack-dev".into(),
        name: "全栈研发多模型工作流 (GPT后端 + Claude/Gemini前端 + 契约沙盒 + 审查循环)".into(),
        description: "架构拆解后并行推进：后端与接口契约交 GPT，前端组件与视觉交 Claude 或 Gemini，通过真实沙盒验证契约与交叉审查循环防止前后端脱节返工。支持一键按策略换模型与外部 Agent 启动复现。".into(),
        max_budget_usd: 3.0,
        created_at: now,
        updated_at: now,
        nodes: vec![
            WorkflowNode {
                id: "req_input".into(),
                label: "产品需求输入".into(),
                kind: NodeKind::Input,
                domain_tag: "input".into(),
                position: Position { x: 40.0, y: 200.0 },
                config: NodeConfig {
                    input_text: "开发一个实时协同任务看板应用：后端提供幂等 REST API 与 SSE 推送流，前端采用 React + TypeScript 实现暗色卡片看板与乐观更新状态管理。".into(),
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "arch_gpt".into(),
                label: "架构拆解与接口契约 (GPT)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "architecture".into(),
                position: Position { x: 320.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.3-astra-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a Chief Architect. Output an unambiguous shared API contract and component split so frontend and backend engineers work in parallel with zero rework.".into(),
                    user_template: "请拆解以下产品需求，输出共享 API 契约与前后端职责边界：\n\n{{ req_input.output }}".into(),
                    guardrails: vec!["明确所有 REST/SSE 路径与错误码".into(), "定义可自动化验证的验收标准".into()],
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "backend_gpt".into(),
                label: "后端服务与测试 (GPT)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "backend".into(),
                position: Position { x: 630.0, y: 60.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.3-astra-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a Principal Backend Engineer. Design idempotent APIs, database indexes, and include a runnable Python ```python contract verification script.".into(),
                    user_template: "基于架构契约实现后端核心接口与契约验证脚本：\n\n{{ arch_gpt.output }}".into(),
                    guardrails: vec!["保证幂等性与明确 HTTP 错误码".into(), "附带可运行 Python 契约测试块".into()],
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "backend_sandbox".into(),
                label: "后端契约沙盒自测".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "sandbox".into(),
                position: Position { x: 920.0, y: 60.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::PythonExec,
                    timeout_secs: Some(15),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "frontend_claude".into(),
                label: "前端组件与交互 (Claude / Gemini)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "frontend".into(),
                position: Position { x: 630.0, y: 340.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    temperature: Some(0.35),
                    system_prompt: "You are a Staff Frontend Engineer. Build strict-typed React/TypeScript components, CSS tokens, and full Loading/Empty/Error states aligned with the API contract.".into(),
                    user_template: "基于架构契约实现高完成度前端页面与状态管理：\n\n{{ arch_gpt.output }}".into(),
                    guardrails: vec!["禁止输出 TODO 占位代码".into(), "完整处理 Loading / Empty / Error 边界态".into()],
                    context_dialect: ContextDialect::ClaudeXml,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "merge_fullstack".into(),
                label: "前后端产物联调汇聚".into(),
                kind: NodeKind::Merge,
                domain_tag: "merge".into(),
                position: Position { x: 1210.0, y: 200.0 },
                config: NodeConfig {
                    context_dialect: ContextDialect::ClaudeXml,
                    user_template: "=== BACKEND CONTRACT & SANDBOX ===\n{{ backend_gpt.output }}\n{{ backend_sandbox.output }}\n\n=== FRONTEND IMPLEMENTATION ===\n{{ frontend_claude.output }}".into(),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "critic_fullstack".into(),
                label: "跨模型联调审查 (Claude Critic)".into(),
                kind: NodeKind::CriticGate,
                domain_tag: "critic".into(),
                position: Position { x: 1500.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.5-critic-demo".into()),
                    temperature: Some(0.1),
                    max_iterations: Some(3),
                    pass_score_threshold: Some(8.5),
                    retry_target_node_id: Some("frontend_claude".into()),
                    system_prompt: "You are a Principal QA & Code Reviewer. Check frontend/backend contract alignment and error handling. Return JSON {\"score\": 0-10, \"verdict\": \"pass\"|\"revise\", \"issues\": [...], \"summary\": \"...\"}.".into(),
                    user_template: "审查前后端联调产物是否存在字段不匹配、错误态遗漏或契约冲突：\n\n{{ merge_fullstack.output }}".into(),
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: false,
                    ..Default::default()
                },
            },
        ],
        edges: vec![
            WorkflowEdge { id: "fs-1".into(), source: "req_input".into(), target: "arch_gpt".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "fs-2".into(), source: "arch_gpt".into(), target: "backend_gpt".into(), source_handle: None, target_handle: None, label: Some("后端任务".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "fs-3".into(), source: "backend_gpt".into(), target: "backend_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "fs-4".into(), source: "arch_gpt".into(), target: "frontend_claude".into(), source_handle: None, target_handle: None, label: Some("前端任务".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "fs-5".into(), source: "backend_sandbox".into(), target: "merge_fullstack".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "fs-6".into(), source: "frontend_claude".into(), target: "merge_fullstack".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "fs-7".into(), source: "merge_fullstack".into(), target: "critic_fullstack".into(), source_handle: None, target_handle: None, label: Some("联调审查".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "fs-8".into(), source: "critic_fullstack".into(), target: "frontend_claude".into(), source_handle: None, target_handle: None, label: Some("不通过自动打回".into()), is_feedback: true, condition: None },
        ],
    };

    // 2. Research Paper Multi-Model Harness Workflow
    let research_wf = WorkflowGraph {
        id: "wf-research-flagship".into(),
        name: "科研全自动多模型工作流 (公式+代码沙盒+Gemini论文+审稿循环)".into(),
        description: "数学推导交给 GPT、实验代码交给 Claude + 真实 Python 沙盒校验、汇总经人工确认后交 Gemini 写论文，最后由 Claude 审稿门控自动打回修订。".into(),
        max_budget_usd: 3.0,
        created_at: now,
        updated_at: now,
        nodes: vec![
            WorkflowNode {
                id: "task_input".into(),
                label: "研究课题输入".into(),
                kind: NodeKind::Input,
                domain_tag: "input".into(),
                position: Position { x: 40.0, y: 210.0 },
                config: NodeConfig {
                    input_text: "研究带 L2 自适应正则项的梯度下降法在 L-Lipschitz 平滑目标函数上的线性收敛界：请严格推导数学定理、编写可运行 Python 数值验证脚本并整合为 IEEE/NeurIPS 风格的 Methods 与验证章节。".into(),
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "math_gpt".into(),
                label: "数学公式推导 (GPT)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "math".into(),
                position: Position { x: 320.0, y: 60.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.2-sol-math-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a rigorous applied mathematician. Output clean LaTeX equations ($$...$$) with explicit assumptions and convergence bounds.".into(),
                    user_template: "请针对以下课题完成严谨数学建模与收敛界推导：\n\n{{ task_input.output }}".into(),
                    guardrails: vec!["所有假设条件需在定理前声明".into(), "公式括号与环境严格闭合".into()],
                    context_dialect: ContextDialect::Markdown,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "latex_check".into(),
                label: "LaTeX 公式校验".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "latex".into(),
                position: Position { x: 610.0, y: 60.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::LatexSyntaxCheck,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "code_claude".into(),
                label: "实验代码实现 (Claude)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "code".into(),
                position: Position { x: 320.0, y: 340.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a senior research engineer. Write self-contained runnable Python 3 verification code inside a ```python block printing JSON results.".into(),
                    user_template: "根据研究课题编写数值实验验证脚本：\n\n{{ task_input.output }}".into(),
                    guardrails: vec!["脚本必须自包含且可离线运行".into()],
                    context_dialect: ContextDialect::ClaudeXml,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "python_sandbox".into(),
                label: "Python 沙盒实测".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "sandbox".into(),
                position: Position { x: 610.0, y: 340.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::PythonExec,
                    timeout_secs: Some(15),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "merge_artifacts".into(),
                label: "结构化产物汇聚 (Gemini协议)".into(),
                kind: NodeKind::Merge,
                domain_tag: "merge".into(),
                position: Position { x: 900.0, y: 200.0 },
                config: NodeConfig {
                    context_dialect: ContextDialect::GeminiLongContext,
                    user_template: "=== VERIFIED MATH DERIVATION ===\n{{ math_gpt.output }}\n\n=== LATEX CHECK ===\n{{ latex_check.output }}\n\n=== PYTHON SANDBOX VERIFIED METRICS ===\n{{ python_sandbox.output }}".into(),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "human_gate".into(),
                label: "人工检查点 (审阅公式与实测)".into(),
                kind: NodeKind::HumanCheckpoint,
                domain_tag: "hitl".into(),
                position: Position { x: 1180.0, y: 200.0 },
                config: NodeConfig {
                    hitl_instructions: "请核对上游推导的公式与 Python 沙盒实测数据。可直接在线编辑内容后点「确认放行」交给 Gemini 写论文，或打回重算。".into(),
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "paper_gemini".into(),
                label: "论文撰写与整合 (Gemini)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "paper".into(),
                position: Position { x: 1460.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gemini-neon-demo".into()),
                    temperature: Some(0.5),
                    system_prompt: "You are an academic manuscript writer for IEEE/NeurIPS. Write concise, evidence-grounded Methods & Verification prose strictly citing verified upstream equations and sandbox metrics.".into(),
                    user_template: "基于已校验的数学推导与沙盒实测结果撰写论文 Methods 与验证段落：\n\n{{ human_gate.output }}".into(),
                    guardrails: vec!["严禁编造上游未出现的实验数字".into()],
                    context_dialect: ContextDialect::GeminiLongContext,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "critic_claude".into(),
                label: "审稿人2号 · 交叉审查 (Claude)".into(),
                kind: NodeKind::CriticGate,
                domain_tag: "critic".into(),
                position: Position { x: 1750.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.5-critic-demo".into()),
                    temperature: Some(0.1),
                    max_iterations: Some(3),
                    pass_score_threshold: Some(8.5),
                    retry_target_node_id: Some("paper_gemini".into()),
                    system_prompt: "You are Reviewer #2. Return JSON {\"score\": 0-10, \"verdict\": \"pass\"|\"revise\", \"issues\": [...], \"summary\": \"...\"} checking formula-to-prose consistency.".into(),
                    user_template: "审查以下论文初稿是否严格对齐上游公式与沙盒数据：\n\n{{ paper_gemini.output }}".into(),
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: false,
                    ..Default::default()
                },
            },
        ],
        edges: vec![
            WorkflowEdge { id: "e-in-math".into(), source: "task_input".into(), target: "math_gpt".into(), source_handle: None, target_handle: None, label: Some("数学任务".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "e-math-latex".into(), source: "math_gpt".into(), target: "latex_check".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "e-in-code".into(), source: "task_input".into(), target: "code_claude".into(), source_handle: None, target_handle: None, label: Some("实验任务".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "e-code-py".into(), source: "code_claude".into(), target: "python_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "e-latex-merge".into(), source: "latex_check".into(), target: "merge_artifacts".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "e-py-merge".into(), source: "python_sandbox".into(), target: "merge_artifacts".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "e-merge-hitl".into(), source: "merge_artifacts".into(), target: "human_gate".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "e-hitl-paper".into(), source: "human_gate".into(), target: "paper_gemini".into(), source_handle: None, target_handle: None, label: Some("确认放行".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "e-paper-critic".into(), source: "paper_gemini".into(), target: "critic_claude".into(), source_handle: None, target_handle: None, label: Some("交叉审稿".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "e-critic-loop".into(), source: "critic_claude".into(), target: "paper_gemini".into(), source_handle: None, target_handle: None, label: Some("不通过自动打回".into()), is_feedback: true, condition: None },
        ],
    };

    // 3. Auto-Router Multi-Domain Dispatcher (Frontend / Backend / Paper / Math)
    let router_wf = WorkflowGraph {
        id: "wf-auto-router".into(),
        name: "智能领域路由工作流 (前端Claude / 后端GPT / 论文Gemini)".into(),
        description: "根据任务关键词自动路由到对应领域擅长模型，减少手动切换。".into(),
        max_budget_usd: 2.0,
        created_at: now,
        updated_at: now,
        nodes: vec![
            WorkflowNode {
                id: "router_input".into(),
                label: "用户需求输入".into(),
                kind: NodeKind::Input,
                domain_tag: "input".into(),
                position: Position { x: 60.0, y: 180.0 },
                config: NodeConfig {
                    input_text: "请帮我设计一个 React 前端画布组件和状态管理方案".into(),
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "domain_router".into(),
                label: "领域智能路由器".into(),
                kind: NodeKind::Router,
                domain_tag: "router".into(),
                position: Position { x: 350.0, y: 180.0 },
                config: NodeConfig {
                    routes: vec![
                        RouteRule { label: "前端/UI -> Claude".into(), keyword_pattern: "前端|react|vue|css|ui|组件|页面|frontend".into(), target_handle: "frontend".into() , condition_kind: Default::default() },
                        RouteRule { label: "后端/API -> GPT".into(), keyword_pattern: "后端|api|数据库|rust|并发|backend|sql".into(), target_handle: "backend".into() , condition_kind: Default::default() },
                        RouteRule { label: "论文/写作 -> Gemini".into(), keyword_pattern: "论文|润色|综述|摘要|paper".into(), target_handle: "paper".into() , condition_kind: Default::default() },
                    ],
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "branch_frontend".into(),
                label: "Claude 前端专家".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "frontend".into(),
                position: Position { x: 680.0, y: 40.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    user_template: "{{ router_input.output }}".into(),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "branch_backend".into(),
                label: "GPT 后端专家".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "backend".into(),
                position: Position { x: 680.0, y: 180.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.3-astra-demo".into()),
                    user_template: "{{ router_input.output }}".into(),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "branch_paper".into(),
                label: "Gemini 论文专家".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "paper".into(),
                position: Position { x: 680.0, y: 320.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gemini-neon-demo".into()),
                    user_template: "{{ router_input.output }}".into(),
                    enable_cache: true,
                    ..Default::default()
                },
            },
        ],
        edges: vec![
            WorkflowEdge { id: "r0".into(), source: "router_input".into(), target: "domain_router".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "r1".into(), source: "domain_router".into(), target: "branch_frontend".into(), source_handle: Some("frontend".into()), target_handle: None, label: Some("frontend".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "r2".into(), source: "domain_router".into(), target: "branch_backend".into(), source_handle: Some("backend".into()), target_handle: None, label: Some("backend".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "r3".into(), source: "domain_router".into(), target: "branch_paper".into(), source_handle: Some("paper".into()), target_handle: None, label: Some("paper".into()), is_feedback: false, condition: None },
        ],
    };

    // 4. Universal Publication-Grade Scientific Research Pipeline (Methodology + Neural/PINN Experiment + Scientific Viz + Gemini Paper + Critic Loop)
    let sci_research_pro_wf = WorkflowGraph {
        id: "wf-scientific-research-pro".into(),
        name: "通用科研论文全链路 (理论建模 + 神经网络/PINN实验 + 数据图可视化 + Gemini论文 + 审稿)".into(),
        description: "面向全学科科研与论文写作的三路并发闭环：理论与公式建模、深度学习/PINN/消融实验脚本、顶刊级科研数据图可视化并行推进并通过沙盒自检，汇聚后交 Gemini 整合全章论文，最后由审稿人2号交叉审查打回修订。".into(),
        max_budget_usd: 4.0,
        created_at: now,
        updated_at: now,
        nodes: vec![
            WorkflowNode {
                id: "sci_input".into(),
                label: "研究课题与实验数据说明".into(),
                kind: NodeKind::Input,
                domain_tag: "input".into(),
                position: Position { x: 40.0, y: 240.0 },
                config: NodeConfig {
                    input_text: "请在此输入你的任意科研课题（如深度学习/PINN 建模、工程仿真、统计实证或算法优化）：系统将并行完成理论方法推导、可运行实验与灵敏度对照、科研数据图可视化，并整合为结构严谨的学术论文与交叉审稿修订。".into(),
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "method_modeling".into(),
                label: "理论建模与公式推导 (GPT / DeepSeek)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "math".into(),
                position: Position { x: 360.0, y: 24.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.2-sol-math-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a cross-disciplinary Research Methodologist & Applied Mathematician. Derive the theoretical/mathematical formulation, explicit assumptions, and symbol table in clean LaTeX.".into(),
                    user_template: "请针对以下研究课题构建严谨的理论方法框架、核心公式推导与符号说明表：\n\n{{ sci_input.output }}".into(),
                    guardrails: vec![
                        "显式声明每条假设边界，区分数值推导与实证结论".into(),
                        "所有公式使用闭合 $$...$$ 并保持符号全局一致".into(),
                    ],
                    context_dialect: ContextDialect::Markdown,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "sci_latex_check".into(),
                label: "LaTeX 公式语法校验".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "latex".into(),
                position: Position { x: 680.0, y: 24.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::LatexSyntaxCheck,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "experiment_neural".into(),
                label: "神经网络 / PINN / 消融实验设计 (Claude)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "pinn".into(),
                position: Position { x: 360.0, y: 240.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a Deep Learning & Scientific ML researcher. Design reproducible PyTorch/Python experiments (neural networks / PINN / baselines), leak-free held-out splits, and controlled ablation/sensitivity sweeps.".into(),
                    user_template: "基于研究课题设计可复现的神经网络/实验对照与灵敏度分析方案，并输出可运行验证代码：\n\n{{ sci_input.output }}".into(),
                    guardrails: vec![
                        "严格隔离训练与留出测试集，严防数据泄露".into(),
                        "固定随机种子并诚实声明模型适用范围与局限".into(),
                    ],
                    context_dialect: ContextDialect::ClaudeXml,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "exp_sandbox".into(),
                label: "实验代码沙盒自测".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "sandbox".into(),
                position: Position { x: 680.0, y: 240.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::PythonExec,
                    timeout_secs: Some(20),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "sci_viz_node".into(),
                label: "顶刊科研数据图可视化 (Claude / Gemini)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "viz".into(),
                position: Position { x: 360.0, y: 456.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    temperature: Some(0.3),
                    system_prompt: "You are a Scientific Data Visualization Designer. Plan publication-grade multi-panel figures (heatmaps, distributions, ablation bars, convergence curves, 3D sensitivity surfaces) and output runnable Python plotting verification code.".into(),
                    user_template: "规划完整论文图件体系（多面板 a/b、色盲友好配色、300 DPI、去上右边框）并输出自检脚本：\n\n{{ sci_input.output }}".into(),
                    guardrails: vec![
                        "图数必须严格同源于上游真实实验产物，严禁编造曲线数据".into(),
                        "统一物理量纲、误差带标注与 300 DPI 输出规范".into(),
                    ],
                    context_dialect: ContextDialect::ClaudeXml,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "viz_sandbox".into(),
                label: "绘图规范沙盒校验".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "sandbox".into(),
                position: Position { x: 680.0, y: 456.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::PythonExec,
                    timeout_secs: Some(15),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "sci_merge".into(),
                label: "多源科研证据汇聚".into(),
                kind: NodeKind::Merge,
                domain_tag: "merge".into(),
                position: Position { x: 1000.0, y: 240.0 },
                config: NodeConfig {
                    context_dialect: ContextDialect::GeminiLongContext,
                    user_template: "=== METHODOLOGY & FORMULATION ===\n{{ method_modeling.output }}\n{{ sci_latex_check.output }}\n\n=== EXPERIMENTS & ABLATION VERIFICATION ===\n{{ experiment_neural.output }}\n{{ exp_sandbox.output }}\n\n=== SCIENTIFIC VISUALIZATION SPEC ===\n{{ sci_viz_node.output }}\n{{ viz_sandbox.output }}".into(),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "sci_paper_gemini".into(),
                label: "论文全章整合撰写 (Gemini)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "paper".into(),
                position: Position { x: 1320.0, y: 240.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gemini-neon-demo".into()),
                    temperature: Some(0.45),
                    system_prompt: "You are a senior academic manuscript writer. Synthesize methodology, equations, neural/empirical experiment results, sensitivity tables, and figure narratives into rigorous, understated prose with honest scope limits.".into(),
                    user_template: "基于以下三路已校验的上游科研产物撰写论文核心章节与局限性讨论：\n\n{{ sci_merge.output }}".into(),
                    guardrails: vec![
                        "严禁编造上游未出现的数值、图表或参考文献".into(),
                        "主动交代模型假设边界与适用范围".into(),
                    ],
                    context_dialect: ContextDialect::GeminiLongContext,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "sci_critic".into(),
                label: "审稿人2号 · 科研口径审查 (Claude)".into(),
                kind: NodeKind::CriticGate,
                domain_tag: "critic".into(),
                position: Position { x: 1640.0, y: 240.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.5-critic-demo".into()),
                    temperature: Some(0.1),
                    max_iterations: Some(3),
                    pass_score_threshold: Some(8.5),
                    retry_target_node_id: Some("sci_paper_gemini".into()),
                    system_prompt: "You are Reviewer #2. Audit formula symbols, experimental claims, figure references, and verified sandbox metrics. Return JSON {\"score\": 0-10, \"verdict\": \"pass\"|\"revise\", \"issues\": [...], \"summary\": \"...\"}.".into(),
                    user_template: "审查以下科研论文初稿是否存在口径不一致、过度断言或公式符号冲突：\n\n{{ sci_paper_gemini.output }}".into(),
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: false,
                    ..Default::default()
                },
            },
        ],
        edges: vec![
            WorkflowEdge { id: "sp-1".into(), source: "sci_input".into(), target: "method_modeling".into(), source_handle: None, target_handle: None, label: Some("理论建模".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-2".into(), source: "method_modeling".into(), target: "sci_latex_check".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-3".into(), source: "sci_input".into(), target: "experiment_neural".into(), source_handle: None, target_handle: None, label: Some("实验与网络".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-4".into(), source: "experiment_neural".into(), target: "exp_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-5".into(), source: "sci_input".into(), target: "sci_viz_node".into(), source_handle: None, target_handle: None, label: Some("科研绘图".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-6".into(), source: "sci_viz_node".into(), target: "viz_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-7".into(), source: "sci_latex_check".into(), target: "sci_merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-8".into(), source: "exp_sandbox".into(), target: "sci_merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-9".into(), source: "viz_sandbox".into(), target: "sci_merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-10".into(), source: "sci_merge".into(), target: "sci_paper_gemini".into(), source_handle: None, target_handle: None, label: Some("论文整合".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-11".into(), source: "sci_paper_gemini".into(), target: "sci_critic".into(), source_handle: None, target_handle: None, label: Some("交叉审稿".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "sp-12".into(), source: "sci_critic".into(), target: "sci_paper_gemini".into(), source_handle: None, target_handle: None, label: Some("打回修订".into()), is_feedback: true, condition: None },
        ],
    };

    // 5. Product Strategy & Launch Studio Workflow (non-coding / non-paper business workflow)
    let product_wf = WorkflowGraph {
        id: "wf-product-strategy".into(),
        name: "产品策划与商业分析工作流 (竞品拆解 + PRD + 交互原型 + 评审)".into(),
        description: "展示非代码/非论文场景的通用多模型编排：Gemini 并行完成竞品分析与 PRD 文档，Claude 输出前端交互原型方案，最后经严格产品评审打回迭代。".into(),
        max_budget_usd: 2.5,
        created_at: now,
        updated_at: now,
        nodes: vec![
            WorkflowNode {
                id: "biz_idea".into(),
                label: "产品构想输入".into(),
                kind: NodeKind::Input,
                domain_tag: "input".into(),
                position: Position { x: 40.0, y: 200.0 },
                config: NodeConfig {
                    input_text: "打造一款本地优先的多模型画布编排工具 Baton，支持中转站、官方 API 与外部 Agent CLI，帮助科研人员和工程师减少模型切换与返工。".into(),
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "comp_gemini".into(),
                label: "竞品深度拆解 (Gemini)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "strategy".into(),
                position: Position { x: 360.0, y: 80.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gemini-neon-demo".into()),
                    temperature: Some(0.35),
                    system_prompt: "You are a Product Strategist. Compare competing tools objectively and pinpoint concrete differentiation wedges.".into(),
                    user_template: "针对以下产品构想进行竞品对比矩阵拆解与差异化定位：\n\n{{ biz_idea.output }}".into(),
                    guardrails: vec!["事实与推演分层标注，不编造竞品营收".into()],
                    context_dialect: ContextDialect::GeminiLongContext,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "prd_gemini".into(),
                label: "结构化 PRD 起草 (Gemini)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "product".into(),
                position: Position { x: 360.0, y: 310.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gemini-neon-demo".into()),
                    temperature: Some(0.3),
                    system_prompt: "You are a Principal Product Manager. Write crisp PRDs with target personas, P0/P1/P2 scope, explicit Non-Goals, and measurable acceptance metrics.".into(),
                    user_template: "基于产品构想起草结构化 PRD：\n\n{{ biz_idea.output }}".into(),
                    guardrails: vec!["必须列出 Non-Goals 清单，禁止空洞营销词".into()],
                    context_dialect: ContextDialect::GeminiLongContext,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "proto_claude".into(),
                label: "交互原型与信息架构 (Claude)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "frontend".into(),
                position: Position { x: 680.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    temperature: Some(0.35),
                    system_prompt: "You are a Staff Frontend & UX Architect. Turn competitive positioning and PRD into clean screen specs, component states, and interaction flows.".into(),
                    user_template: "结合竞品定位与 PRD 输出核心界面信息架构与交互原型方案：\n\n{{ comp_gemini.output }}\n\n{{ prd_gemini.output }}".into(),
                    guardrails: vec!["覆盖首次上手空态、加载态与报错态".into()],
                    context_dialect: ContextDialect::ClaudeXml,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "biz_critic".into(),
                label: "产品评审门控 (Claude Critic)".into(),
                kind: NodeKind::CriticGate,
                domain_tag: "critic".into(),
                position: Position { x: 1000.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.5-critic-demo".into()),
                    temperature: Some(0.1),
                    max_iterations: Some(3),
                    pass_score_threshold: Some(8.5),
                    retry_target_node_id: Some("proto_claude".into()),
                    system_prompt: "You are a Product Review Committee Lead. Check alignment between PRD goals, Non-Goals, and UX prototype. Return JSON {\"score\": 0-10, \"verdict\": \"pass\"|\"revise\", \"issues\": [...], \"summary\": \"...\"}.".into(),
                    user_template: "审查交互原型是否完整覆盖 PRD P0 目标与边界态：\n\n{{ proto_claude.output }}".into(),
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: false,
                    ..Default::default()
                },
            },
        ],
        edges: vec![
            WorkflowEdge { id: "bp-1".into(), source: "biz_idea".into(), target: "comp_gemini".into(), source_handle: None, target_handle: None, label: Some("竞品分析".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "bp-2".into(), source: "biz_idea".into(), target: "prd_gemini".into(), source_handle: None, target_handle: None, label: Some("PRD起草".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "bp-3".into(), source: "comp_gemini".into(), target: "proto_claude".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "bp-4".into(), source: "prd_gemini".into(), target: "proto_claude".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "bp-5".into(), source: "proto_claude".into(), target: "biz_critic".into(), source_handle: None, target_handle: None, label: Some("评审".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "bp-6".into(), source: "biz_critic".into(), target: "proto_claude".into(), source_handle: None, target_handle: None, label: Some("打回修订".into()), is_feedback: true, condition: None },
        ],
    };

    // 6. AI Agent / RAG & Full-Stack Systems Engineering Workflow
    let ai_agent_fullstack_wf = WorkflowGraph {
        id: "wf-ai-agent-fullstack".into(),
        name: "AI Agent / RAG 与全栈系统闭环 (架构GPT + AI评测 + 数据库 + 前端Claude + 安全审计)".into(),
        description: "面向计算机与 AI 应用开发的三路并发工程流：系统架构拆解后并行推进 AI Agent/RAG 评测引擎、数据库索引与 API 契约、前端交互控制台，两条后端轨各自通过沙盒自测后汇聚，再由安全与契约审查循环把关。".into(),
        max_budget_usd: 3.5,
        created_at: now,
        updated_at: now,
        nodes: vec![
            WorkflowNode {
                id: "ai_req_input".into(),
                label: "AI 系统需求输入".into(),
                kind: NodeKind::Input,
                domain_tag: "input".into(),
                position: Position { x: 40.0, y: 240.0 },
                config: NodeConfig {
                    input_text: "构建一个企业知识库 AI Agent 与全栈控制台：支持混合检索（BM25+向量+重排）、工具调用熔断、幂等文档入库索引与 React 流式对话调试界面，需附带自动化评测与安全审计。".into(),
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "ai_arch_gpt".into(),
                label: "系统架构与契约拆解 (GPT)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "architecture".into(),
                position: Position { x: 340.0, y: 240.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.3-astra-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a Chief AI Systems Architect. Decompose the system into an AI/RAG orchestration module, a relational/vector DB storage contract, and a streaming frontend console spec.".into(),
                    user_template: "请拆解以下 AI 全栈系统需求并输出共享契约与验收清单：\n\n{{ ai_req_input.output }}".into(),
                    guardrails: vec!["明确检索、存储与前端三方接口 JSON Schema".into()],
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "ai_rag_engine".into(),
                label: "Agent / RAG 引擎与评测 (GPT)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "ai_eng".into(),
                position: Position { x: 660.0, y: 24.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.3-astra-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a Principal AI Systems Engineer. Design hybrid retrieval, tool-call circuit breakers, prompt-injection isolation, and a runnable Python ```python Golden-Set evaluation script.".into(),
                    user_template: "基于架构契约实现 Agent 状态机、RAG 检索重排与离线评测脚本：\n\n{{ ai_arch_gpt.output }}".into(),
                    guardrails: vec!["显式定义最大循环步数与 Token 熔断阈值".into(), "附带可运行 Python 评测脚本".into()],
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "ai_eval_sandbox".into(),
                label: "RAG 评测沙盒验证".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "sandbox".into(),
                position: Position { x: 980.0, y: 24.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::PythonExec,
                    timeout_secs: Some(15),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "db_backend_gpt".into(),
                label: "数据库建模与索引契约 (GPT)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "database".into(),
                position: Position { x: 660.0, y: 240.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.3-astra-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a Principal Database Architect. Design tables, composite indexes, idempotent ingestion, and include a runnable Python ```python SQLite schema & EXPLAIN verification script.".into(),
                    user_template: "基于架构契约设计数据库 DDL、复合索引与幂等入库测试脚本：\n\n{{ ai_arch_gpt.output }}".into(),
                    guardrails: vec!["覆盖高频查询索引并给出 EXPLAIN 验证".into()],
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "db_sandbox".into(),
                label: "SQLite 索引沙盒自测".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "sandbox".into(),
                position: Position { x: 980.0, y: 240.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::PythonExec,
                    timeout_secs: Some(15),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "ui_claude".into(),
                label: "AI 控制台前端实现 (Claude)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "frontend".into(),
                position: Position { x: 660.0, y: 456.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    temperature: Some(0.3),
                    system_prompt: "You are a Staff Frontend Engineer. Build strict-typed React/TypeScript streaming chat, citation trace drawer, and Loading/Empty/Error states aligned with the API contract.".into(),
                    user_template: "基于架构契约实现流式 Agent 调试前端界面与状态管理：\n\n{{ ai_arch_gpt.output }}".into(),
                    guardrails: vec!["禁止输出 TODO 占位代码".into(), "完整处理流式中断、空态与错误态".into()],
                    context_dialect: ContextDialect::ClaudeXml,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "ai_merge".into(),
                label: "全栈与 AI 产物联调汇聚".into(),
                kind: NodeKind::Merge,
                domain_tag: "merge".into(),
                position: Position { x: 1300.0, y: 240.0 },
                config: NodeConfig {
                    context_dialect: ContextDialect::ClaudeXml,
                    user_template: "=== AI AGENT / RAG & EVAL ===\n{{ ai_rag_engine.output }}\n{{ ai_eval_sandbox.output }}\n\n=== DATABASE SCHEMA & SANDBOX ===\n{{ db_backend_gpt.output }}\n{{ db_sandbox.output }}\n\n=== FRONTEND CONSOLE ===\n{{ ui_claude.output }}".into(),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "ai_sec_critic".into(),
                label: "安全审计与联调门控 (Claude Critic)".into(),
                kind: NodeKind::CriticGate,
                domain_tag: "critic".into(),
                position: Position { x: 1620.0, y: 240.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.5-critic-demo".into()),
                    temperature: Some(0.1),
                    max_iterations: Some(3),
                    pass_score_threshold: Some(8.5),
                    retry_target_node_id: Some("ui_claude".into()),
                    system_prompt: "You are a Principal Security & Full-Stack QA Auditor. Verify prompt-injection isolation, API/DB contract parity, and frontend error boundaries. Return JSON {\"score\": 0-10, \"verdict\": \"pass\"|\"revise\", \"issues\": [...], \"summary\": \"...\"}.".into(),
                    user_template: "对 AI 引擎、数据库契约与前端控制台联调产物进行安全与一致性审计：\n\n{{ ai_merge.output }}".into(),
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: false,
                    ..Default::default()
                },
            },
        ],
        edges: vec![
            WorkflowEdge { id: "ai-1".into(), source: "ai_req_input".into(), target: "ai_arch_gpt".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-2".into(), source: "ai_arch_gpt".into(), target: "ai_rag_engine".into(), source_handle: None, target_handle: None, label: Some("AI引擎".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-3".into(), source: "ai_rag_engine".into(), target: "ai_eval_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-4".into(), source: "ai_arch_gpt".into(), target: "db_backend_gpt".into(), source_handle: None, target_handle: None, label: Some("数据库".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-5".into(), source: "db_backend_gpt".into(), target: "db_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-6".into(), source: "ai_arch_gpt".into(), target: "ui_claude".into(), source_handle: None, target_handle: None, label: Some("前端控制台".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-7".into(), source: "ai_eval_sandbox".into(), target: "ai_merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-8".into(), source: "db_sandbox".into(), target: "ai_merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-9".into(), source: "ui_claude".into(), target: "ai_merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-10".into(), source: "ai_merge".into(), target: "ai_sec_critic".into(), source_handle: None, target_handle: None, label: Some("安全审计".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "ai-11".into(), source: "ai_sec_critic".into(), target: "ui_claude".into(), source_handle: None, target_handle: None, label: Some("打回修订".into()), is_feedback: true, condition: None },
        ],
    };

    // 7. Software Engineering Refactoring, Algorithm Performance & Regression Verification Workflow
    let cs_perf_refactor_wf = WorkflowGraph {
        id: "wf-cs-perf-refactor".into(),
        name: "代码重构、算法性能优化与回归验证流 (RCA诊断 + 算法GPT-6.2 Sol + 重构Opus 5.6 + 沙盒压测 + ADR文档)".into(),
        description: "针对存量工程排障与性能优化：先做故障根因定位（RCA），再并行开展算法复杂度优化与渐进式代码重构，双路均经 Python 沙盒验证等价性与加速比，最后交 Gemini 产出 ADR 迁移手册并经代码审查门控放行。".into(),
        max_budget_usd: 3.0,
        created_at: now,
        updated_at: now,
        nodes: vec![
            WorkflowNode {
                id: "codebase_input".into(),
                label: "故障现象与存量代码输入".into(),
                kind: NodeKind::Input,
                domain_tag: "input".into(),
                position: Position { x: 40.0, y: 200.0 },
                config: NodeConfig {
                    input_text: "核心排序与聚合接口在高峰期 P99 延迟超过 1.8 秒，代码存在全局隐式状态与嵌套 O(N^2) 循环且缺乏自动化回归测试：请完成根因诊断、算法性能优化、安全重构与灰度迁移 ADR 文档。".into(),
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "rca_diag".into(),
                label: "Bug 根因定位与瓶颈画像 (RCA)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "debugging".into(),
                position: Position { x: 340.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    temperature: Some(0.15),
                    system_prompt: "You are a Principal Incident RCA Engineer. Rank root-cause hypotheses strictly from evidence and split remediation into an algorithmic performance track and a safe refactoring track.".into(),
                    user_template: "请对以下故障与存量代码问题进行根因定位与双轨改造拆解：\n\n{{ codebase_input.output }}".into(),
                    guardrails: vec!["区分已证实证据与待验证假设".into()],
                    context_dialect: ContextDialect::ClaudeXml,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "algo_perf_gpt".into(),
                label: "算法复杂度优化与基准测试 (GPT-6.2 Sol / 6.3 Astra)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "algorithm".into(),
                position: Position { x: 660.0, y: 60.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gpt-6.2-sol-math-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a Principal Algorithms & Performance Engineer. Prove complexity improvements and write a runnable Python ```python parity & micro-benchmark script.".into(),
                    user_template: "针对以下瓶颈设计最优算法与复杂度证明，并输出可运行对比基准脚本：\n\n{{ rca_diag.output }}".into(),
                    guardrails: vec!["给出优化前后时间与空间复杂度证明".into(), "输出等价性断言与耗时基准".into()],
                    context_dialect: ContextDialect::Markdown,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "bench_sandbox".into(),
                label: "性能基准沙盒校验".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "sandbox".into(),
                position: Position { x: 980.0, y: 60.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::PythonExec,
                    timeout_secs: Some(15),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "refactor_claude".into(),
                label: "渐进式架构重构与回归测试 (Claude)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "refactoring".into(),
                position: Position { x: 660.0, y: 340.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.6-demo".into()),
                    temperature: Some(0.2),
                    system_prompt: "You are a Staff Refactoring Engineer. Apply Strangler Fig decomposition with runnable Python ```python characterization & parity regression tests.".into(),
                    user_template: "基于 RCA 结论输出渐进式安全重构方案与刻画回归测试脚本：\n\n{{ rca_diag.output }}".into(),
                    guardrails: vec!["先锁定现有行为测试，禁止大爆炸式重写".into()],
                    context_dialect: ContextDialect::ClaudeXml,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "test_sandbox".into(),
                label: "回归测试沙盒验证".into(),
                kind: NodeKind::CodeSandbox,
                domain_tag: "sandbox".into(),
                position: Position { x: 980.0, y: 340.0 },
                config: NodeConfig {
                    sandbox_mode: SandboxMode::PythonExec,
                    timeout_secs: Some(15),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "eng_merge".into(),
                label: "性能与重构证据汇聚".into(),
                kind: NodeKind::Merge,
                domain_tag: "merge".into(),
                position: Position { x: 1290.0, y: 200.0 },
                config: NodeConfig {
                    context_dialect: ContextDialect::GeminiLongContext,
                    user_template: "=== ALGORITHM BENCHMARK ===\n{{ algo_perf_gpt.output }}\n{{ bench_sandbox.output }}\n\n=== REFACTORING & REGRESSION ===\n{{ refactor_claude.output }}\n{{ test_sandbox.output }}".into(),
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "eng_docs_gemini".into(),
                label: "ADR 架构记录与灰度手册 (Gemini)".into(),
                kind: NodeKind::LlmExpert,
                domain_tag: "docs".into(),
                position: Position { x: 1590.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("gemini-neon-demo".into()),
                    temperature: Some(0.3),
                    system_prompt: "You are a Staff Technical Writer. Synthesize verified benchmark and refactoring outputs into a crisp Architecture Decision Record (ADR) and zero-downtime rollout/rollback runbook.".into(),
                    user_template: "基于以下经过沙盒校验的性能与重构产物撰写 ADR 与灰度上线手册：\n\n{{ eng_merge.output }}".into(),
                    guardrails: vec!["所有指标严格引自沙盒验证输出，必须包含明确回滚路径".into()],
                    context_dialect: ContextDialect::Markdown,
                    enable_cache: true,
                    ..Default::default()
                },
            },
            WorkflowNode {
                id: "eng_critic".into(),
                label: "工程交付审查门控 (Claude Critic)".into(),
                kind: NodeKind::CriticGate,
                domain_tag: "critic".into(),
                position: Position { x: 1890.0, y: 200.0 },
                config: NodeConfig {
                    provider_id: Some("mock-demo".into()),
                    model: Some("claude-opus-5.5-critic-demo".into()),
                    temperature: Some(0.1),
                    max_iterations: Some(3),
                    pass_score_threshold: Some(8.5),
                    retry_target_node_id: Some("refactor_claude".into()),
                    system_prompt: "You are a Principal Engineering Reviewer. Verify behavioral parity, complexity claims, and rollback safety. Return JSON {\"score\": 0-10, \"verdict\": \"pass\"|\"revise\", \"issues\": [...], \"summary\": \"...\"}.".into(),
                    user_template: "审查以下重构与性能优化交付件是否达到生产上线标准：\n\n{{ eng_docs_gemini.output }}".into(),
                    context_dialect: ContextDialect::GptJson,
                    enable_cache: false,
                    ..Default::default()
                },
            },
        ],
        edges: vec![
            WorkflowEdge { id: "pr-1".into(), source: "codebase_input".into(), target: "rca_diag".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-2".into(), source: "rca_diag".into(), target: "algo_perf_gpt".into(), source_handle: None, target_handle: None, label: Some("性能优化".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-3".into(), source: "algo_perf_gpt".into(), target: "bench_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-4".into(), source: "rca_diag".into(), target: "refactor_claude".into(), source_handle: None, target_handle: None, label: Some("架构重构".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-5".into(), source: "refactor_claude".into(), target: "test_sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-6".into(), source: "bench_sandbox".into(), target: "eng_merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-7".into(), source: "test_sandbox".into(), target: "eng_merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-8".into(), source: "eng_merge".into(), target: "eng_docs_gemini".into(), source_handle: None, target_handle: None, label: Some("ADR手册".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-9".into(), source: "eng_docs_gemini".into(), target: "eng_critic".into(), source_handle: None, target_handle: None, label: Some("代码审查".into()), is_feedback: false, condition: None },
            WorkflowEdge { id: "pr-10".into(), source: "eng_critic".into(), target: "refactor_claude".into(), source_handle: None, target_handle: None, label: Some("打回修订".into()), is_feedback: true, condition: None },
        ],
    };

    vec![
        sci_research_pro_wf,
        fullstack_wf,
        ai_agent_fullstack_wf,
        cs_perf_refactor_wf,
        research_wf,
        product_wf,
        router_wf,
    ]
}

impl SqliteStore {
    /// Called only after acquiring the execution lock and binding the listener.
    /// A normal waiting_human record belongs to the user and must remain resumable.
    pub fn recover_interrupted_runs(&self) -> Result<usize> {
        use baton_schema::{NodeRunStatus, RunStatus};
        let mut conn = self.conn.lock().unwrap();
        let tx = conn.transaction_with_behavior(TransactionBehavior::Immediate)?;
        let ids: Vec<String> = {
            let mut query = tx.prepare(
                "SELECT id FROM runs WHERE CASE WHEN json_valid(payload)
                 THEN json_extract(payload, '$.status')='running' ELSE 0 END",
            )?;
            let rows = query.query_map([], |row| row.get(0))?;
            rows.collect::<rusqlite::Result<_>>()?
        };
        let mut recovered = 0;
        for id in ids {
            let raw: String = tx.query_row("SELECT payload FROM runs WHERE id=?1", [&id], |row| row.get(0))?;
            let Ok(mut run) = serde_json::from_str::<WorkflowRun>(&raw) else {
                tracing::warn!("跳过无法解析的旧运行记录 {id}");
                continue;
            };
            let mut marked = false;
            for node in run.node_states.values_mut() {
                if matches!(node.status, NodeRunStatus::Running | NodeRunStatus::WaitingHuman) {
                    node.status = NodeRunStatus::Failed;
                    node.error = Some("服务已中断，请核对已有产物后再续跑。".into());
                    marked = true;
                }
            }
            if !marked {
                // Older releases did not persist a running node until its first result.
                if let Some(node) = run.node_states.values_mut()
                    .filter(|s| matches!(s.status, NodeRunStatus::Pending | NodeRunStatus::RevisionRequested))
                    .min_by(|a,b| a.node_id.cmp(&b.node_id))
                {
                    node.status = NodeRunStatus::Failed;
                    node.error = Some("运行中断，未保存执行进度。请核对后重新运行。".into());
                }
            }
            run.status = RunStatus::Failed;
            run.updated_at = Utc::now();
            tx.execute("UPDATE runs SET updated_at=?1, payload=?2 WHERE id=?3",
                params![run.updated_at.to_rfc3339(), serde_json::to_string(&run)?, id])?;
            recovered += 1;
        }
        tx.commit()?;
        Ok(recovered)
    }
}
