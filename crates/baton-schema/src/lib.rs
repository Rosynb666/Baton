use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;

/// Supported model provider protocol types.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProviderKind {
    /// Built-in deterministic mock provider for zero-key testing and demos.
    Mock,
    /// OpenAI official API or any OpenAI-compatible relay (One-API, New-API, OpenRouter, DeepSeek).
    OpenaiCompatible,
    /// Official Anthropic Messages API or native Anthropic relay.
    Anthropic,
    /// Google Gemini native generateContent / streamGenerateContent API.
    Gemini,
    /// Local external Agent CLI harness (Antigravity, Claude Code, Codex, etc.).
    AgentCli,
    /// Local external Agent Desktop application (DeepSeek Harness, Antigravity.app, Claude.app, Codex.app, etc.).
    AgentDesktop,
}

/// Supported external Agent harnesses for one-click workflow launch & reproduction.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentHarnessKind {
    Antigravity,
    ClaudeCode,
    Codex,
    DeepseekHarness,
    CustomCli,
    CustomDesktop,
}

/// Supported runtime surface(s) for an external Agent harness.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentSurface {
    #[default]
    Cli,
    Desktop,
    CliAndDesktop,
}

/// Launch mode selected when reproducing a workflow in an external Agent.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AgentLaunchMode {
    #[default]
    Auto,
    Cli,
    Desktop,
}

/// Installed local desktop application discovered on the host OS.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstalledDesktopApp {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub is_ai_agent: bool,
}

/// Persisted provider connection profile (supports official APIs, relays, and local Agent CLIs).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderConfig {
    pub id: String,
    pub name: String,
    pub kind: ProviderKind,
    pub base_url: String,
    #[serde(default)]
    pub api_key: String,
    #[serde(default)]
    pub default_models: Vec<String>,
    #[serde(default)]
    pub extra_headers: HashMap<String, String>,
    /// For `ProviderKind::AgentCli`: binary name (e.g. `claude`, `codex`, `agy`).
    #[serde(default)]
    pub cli_command: Option<String>,
    /// For `ProviderKind::AgentCli`: args template supporting `{{prompt}}` and `{{model}}`.
    #[serde(default)]
    pub cli_args_template: Vec<String>,
    /// For `ProviderKind::AgentDesktop`: desktop app name or `.app` / executable path (e.g. `DeepSeek Harness`).
    #[serde(default)]
    pub desktop_app: Option<String>,
    #[serde(default)]
    pub enabled: bool,
}

/// Single domain -> (provider, model, optional prompt dialect) assignment rule.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DomainModelBinding {
    pub domain_tag: String,
    pub display_name: String,
    pub provider_id: String,
    pub model: String,
    #[serde(default)]
    pub preferred_dialect: Option<ContextDialect>,
    #[serde(default)]
    pub notes: String,
}

/// Reusable multi-model routing profile (e.g. Frontend->Claude, Backend->GPT, Paper->Gemini).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ModelRoutingProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub preferred_agent: Option<AgentHarnessKind>,
    pub bindings: Vec<DomainModelBinding>,
    /// Fallback binding used when a node's domain_tag doesn't match an explicit rule.
    #[serde(default)]
    pub default_binding: Option<DomainModelBinding>,
}

/// Detailed diff entry returned when applying a routing profile to a workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeModelReplacement {
    pub node_id: String,
    pub node_label: String,
    pub domain_tag: String,
    pub old_provider_id: Option<String>,
    pub old_model: Option<String>,
    pub new_provider_id: String,
    pub new_model: String,
    pub dialect_updated: bool,
}

/// Request to apply a routing profile to a workflow and auto-replace node models.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyProfileRequest {
    pub profile_id: String,
    #[serde(default)]
    pub update_context_dialect: bool,
}

/// Response after auto-replacing models across a workflow.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApplyProfileResponse {
    pub workflow: WorkflowGraph,
    pub replacements: Vec<NodeModelReplacement>,
}

/// Status of an external Agent CLI and/or Desktop harness detected on the host machine.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AgentCliStatus {
    pub kind: AgentHarnessKind,
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub surface: AgentSurface,
    pub binary: String,
    pub installed: bool,
    pub resolved_path: Option<String>,
    #[serde(default)]
    pub cli_installed: bool,
    #[serde(default)]
    pub desktop_app_name: Option<String>,
    #[serde(default)]
    pub desktop_installed: bool,
    #[serde(default)]
    pub desktop_app_path: Option<String>,
    pub description: String,
    pub default_launch_template: String,
    #[serde(default)]
    pub default_desktop_launch_template: String,
}

/// Request to launch or generate a reproducible bundle for an external Agent harness (CLI or Desktop).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchAgentRequest {
    pub agent: AgentHarnessKind,
    /// Optional routing profile to apply BEFORE launching/exporting so every step gets the right model.
    #[serde(default)]
    pub routing_profile_id: Option<String>,
    /// Target workspace directory where runbook/manifest will be written and agent launched.
    #[serde(default)]
    pub workspace_dir: Option<String>,
    /// Preferred launch surface: `auto`, `cli`, or `desktop`.
    #[serde(default)]
    pub launch_mode: AgentLaunchMode,
    /// Optional Desktop app name or `.app` / executable path override (e.g. `/Applications/DeepSeek Harness.app`).
    #[serde(default)]
    pub desktop_app: Option<String>,
    /// Optional custom CLI command override for `CustomCli` or custom flags.
    #[serde(default)]
    pub custom_command: Option<String>,
    /// If true, spawns the local Agent CLI or launches the Desktop app immediately.
    #[serde(default)]
    pub execute_now: bool,
}

/// Result of launching or exporting a workflow for an external Agent harness.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LaunchAgentResponse {
    pub launch_id: String,
    pub agent: AgentHarnessKind,
    #[serde(default)]
    pub launch_mode_used: AgentLaunchMode,
    pub bundle_dir: String,
    pub runbook_path: String,
    pub manifest_path: String,
    #[serde(default)]
    pub prompt_path: Option<String>,
    #[serde(default)]
    pub desktop_app_path: Option<String>,
    #[serde(default)]
    pub clipboard_copied: bool,
    pub launch_command: String,
    pub runbook_markdown: String,
    pub replacements_applied: Vec<NodeModelReplacement>,
    pub executed: bool,
    pub execution_status: String,
    pub stdout_preview: String,
    pub stderr_preview: String,
}

/// Category of workflow node.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeKind {
    Input,
    Router,
    PromptTemplate,
    LlmExpert,
    ModelArena,
    CodeSandbox,
    ToolCall,
    CriticGate,
    HumanCheckpoint,
    Merge,
    Subflow,
}

/// Target model formatting dialect for cross-model context translation.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ContextDialect {
    #[default]
    Markdown,
    ClaudeXml,
    GptJson,
    GeminiLongContext,
}

/// Snapshot of a prompt version for prompt engineering history.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptVersion {
    pub version: u32,
    pub label: String,
    pub system_prompt: String,
    pub user_template: String,
    #[serde(default)]
    pub guardrails: Vec<String>,
    pub created_at: DateTime<Utc>,
}

/// Attachment type for multimodal / local file & codebase grounding on Input nodes.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum AttachmentKind {
    #[default]
    TextFile,
    Pdf,
    CsvTable,
    Image,
    CodeDirectory,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InputAttachment {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub kind: AttachmentKind,
    #[serde(default)]
    pub mime_type: String,
    /// Extracted or raw text content injected into the prompt context.
    #[serde(default)]
    pub content_text: String,
    /// Base64 payload for images passed natively to multimodal vision models.
    #[serde(default)]
    pub base64_data: Option<String>,
    #[serde(default)]
    pub token_estimate: u32,
    #[serde(default)]
    pub source_path: Option<String>,
}

/// Multi-model A/B Arena decision strategy.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ArenaMode {
    #[default]
    ManualSelect,
    AutoJudge,
    SynthesizeBest,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArenaCandidate {
    pub label: String,
    pub provider_id: String,
    pub model: String,
    #[serde(default)]
    pub temperature: Option<f32>,
}

/// External Tool / MCP execution mode for `NodeKind::ToolCall`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ToolCallMode {
    #[default]
    HttpFetch,
    AcademicDoiVerify,
    McpStdioTool,
    LocalCommand,
}

/// Node-specific configuration payload.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct NodeConfig {
    // --- Input node ---
    #[serde(default)]
    pub input_text: String,
    #[serde(default)]
    pub attachments: Vec<InputAttachment>,

    // --- LLM / Router / Critic model binding ---
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub fallback_provider_id: Option<String>,
    #[serde(default)]
    pub fallback_model: Option<String>,
    #[serde(default)]
    pub temperature: Option<f32>,
    #[serde(default)]
    pub max_tokens: Option<u32>,

    // --- Prompt engineering ---
    #[serde(default)]
    pub system_prompt: String,
    #[serde(default)]
    pub user_template: String,
    /// Explicit negative constraints / quality guardrails injected into the compiled prompt.
    #[serde(default)]
    pub guardrails: Vec<String>,
    #[serde(default)]
    pub output_schema: Option<String>,
    #[serde(default)]
    pub context_dialect: ContextDialect,
    #[serde(default)]
    pub few_shot_examples: Vec<FewShotExample>,
    #[serde(default)]
    pub prompt_versions: Vec<PromptVersion>,

    // --- Router rules ---
    #[serde(default)]
    pub routes: Vec<RouteRule>,

    // --- Model Arena (A/B parallel comparison) ---
    #[serde(default)]
    pub arena_candidates: Vec<ArenaCandidate>,
    #[serde(default)]
    pub arena_mode: ArenaMode,
    #[serde(default)]
    pub arena_judge_provider_id: Option<String>,
    #[serde(default)]
    pub arena_judge_model: Option<String>,

    // --- Code / Math / LaTeX / Multi-language Sandbox ---
    #[serde(default)]
    pub sandbox_mode: SandboxMode,
    #[serde(default)]
    pub code_template: String,
    #[serde(default)]
    pub sandbox_command: Option<String>,
    #[serde(default)]
    pub sandbox_workdir: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,

    // --- Git Worktree Sandbox (Phase 2) ---
    /// Run file-modifying local Agent CLI / Sandbox nodes inside an isolated `git worktree`.
    #[serde(default)]
    pub git_sandbox_enabled: bool,
    /// Local Git repository path (supports `${WORKSPACE}` / `${ENV_VAR}`).
    #[serde(default)]
    pub git_repo_path: Option<String>,
    /// Optional base branch or commit ref for creating the sandbox worktree (defaults to HEAD).
    #[serde(default)]
    pub git_base_branch: Option<String>,

    // --- External Tool / MCP ---
    #[serde(default)]
    pub tool_mode: ToolCallMode,
    #[serde(default)]
    pub tool_endpoint: Option<String>,
    #[serde(default)]
    pub tool_method: Option<String>,
    #[serde(default)]
    pub tool_args_json: Option<String>,
    #[serde(default)]
    pub mcp_command: Option<String>,
    #[serde(default)]
    pub mcp_args: Vec<String>,
    #[serde(default)]
    pub mcp_tool_name: Option<String>,

    // --- Subflow encapsulation ---
    #[serde(default)]
    pub subflow_workflow_id: Option<String>,
    #[serde(default)]
    pub subflow_inline_graph: Option<Box<WorkflowGraph>>,
    /// Original crossing edges of an inline subflow, indexed by their stable outer edge IDs.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub subflow_boundary_edges: Vec<WorkflowEdge>,

    // --- Critic Loop ---
    #[serde(default)]
    pub max_iterations: Option<u32>,
    #[serde(default)]
    pub pass_score_threshold: Option<f32>,
    #[serde(default)]
    pub retry_target_node_id: Option<String>,
    #[serde(default)]
    pub review_criteria: String,

    // --- Human-in-the-Loop ---
    #[serde(default)]
    pub hitl_instructions: String,

    // --- Caching control ---
    #[serde(default = "default_true")]
    pub enable_cache: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FewShotExample {
    pub input: String,
    pub output: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum RouteConditionKind {
    #[default]
    Keyword,
    ExitCode,
    Regex,
    JsonField,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RouteRule {
    pub label: String,
    pub keyword_pattern: String,
    pub target_handle: String,
    #[serde(default)]
    pub condition_kind: RouteConditionKind,
}

/// Snapshot of file changes captured inside an isolated Git worktree sandbox for visual Diff review.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GitSandboxDiff {
    pub repo_path: String,
    pub worktree_path: String,
    pub branch_name: String,
    pub base_commit: String,
    #[serde(default)]
    pub changed_files: Vec<String>,
    #[serde(default)]
    pub diff_stat: String,
    #[serde(default)]
    pub unified_diff: String,
    /// Hash of the complete patch, including binary data and truncated text.
    #[serde(default)]
    pub patch_hash: String,
    /// `"pending"` | `"applied"` | `"discarded"`
    pub status: String,
    #[serde(default)]
    pub workspace_was_dirty: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum SandboxMode {
    #[default]
    PythonExec,
    SympyMathVerify,
    LatexSyntaxCheck,
    NodeTsCheck,
    RustCargoCheck,
    ShellCommand,
}

/// Visual 2D position on the React Flow canvas.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct Position {
    pub x: f64,
    pub y: f64,
}

/// Single node inside a workflow graph.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowNode {
    pub id: String,
    pub label: String,
    pub kind: NodeKind,
    #[serde(default)]
    pub domain_tag: String,
    pub position: Position,
    #[serde(default)]
    pub config: NodeConfig,
}

/// Directed edge connecting two workflow nodes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowEdge {
    pub id: String,
    pub source: String,
    pub target: String,
    #[serde(default)]
    pub source_handle: Option<String>,
    #[serde(default)]
    pub target_handle: Option<String>,
    #[serde(default)]
    pub label: Option<String>,
    /// Marks feedback edges (Critic Loop / Auto-Repair back-edges) so topological sort ignores cycles.
    #[serde(default)]
    pub is_feedback: bool,
    /// Optional conditional edge predicate (e.g. `exit_code==0`, `exit_code!=0`, `regex:PASS`, `json:verdict==pass`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub condition: Option<String>,
}

/// Complete serializable workflow definition.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowGraph {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub nodes: Vec<WorkflowNode>,
    pub edges: Vec<WorkflowEdge>,
    #[serde(default = "default_budget")]
    pub max_budget_usd: f64,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn default_budget() -> f64 {
    2.0
}

/// Execution status of a single node within a run.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum NodeRunStatus {
    Idle,
    Pending,
    Running,
    Cached,
    Stale,
    WaitingHuman,
    Passed,
    RevisionRequested,
    Skipped,
    Failed,
}

/// Overall workflow run status.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum RunStatus {
    Running,
    WaitingHuman,
    Completed,
    Failed,
    Cancelled,
}

/// Token & cost telemetry captured per node execution.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct UsageStats {
    pub prompt_tokens: u32,
    pub completion_tokens: u32,
    pub total_tokens: u32,
    pub estimated_cost_usd: f64,
    pub latency_ms: u64,
}

/// Structured artifact emitted by any node.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Artifact {
    pub node_id: String,
    pub content: String,
    #[serde(default)]
    pub structured_data: Option<Value>,
    #[serde(default)]
    pub cache_key: String,
    #[serde(default)]
    pub provider_used: Option<String>,
    #[serde(default)]
    pub model_used: Option<String>,
    #[serde(default)]
    pub usage: UsageStats,
    #[serde(default)]
    pub iteration: u32,
    pub created_at: DateTime<Utc>,
}

/// Per-model aggregated telemetry for cost & latency analytics.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ModelUsageSummary {
    pub model: String,
    pub calls: u32,
    pub prompt_tokens: u64,
    pub completion_tokens: u64,
    pub total_tokens: u64,
    pub estimated_cost_usd: f64,
    pub total_latency_ms: u64,
}

/// Runtime state of a node inside a workflow run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeRunState {
    pub node_id: String,
    pub status: NodeRunStatus,
    #[serde(default)]
    pub output: Option<Artifact>,
    /// Historical outputs across Critic revisions or reruns (enables round-by-round Diff view).
    #[serde(default)]
    pub history: Vec<Artifact>,
    #[serde(default)]
    pub error: Option<String>,
    #[serde(default)]
    pub rendered_prompt: Option<String>,
    #[serde(default)]
    pub iteration: u32,
    #[serde(default)]
    pub review_feedback: Option<String>,
}

/// Full snapshot of a workflow run (persisted for checkpoint & resume).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkflowRun {
    pub id: String,
    pub workflow_id: String,
    /// Freeze graph edits and input overrides for resume and historical exports.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workflow_snapshot: Option<WorkflowGraph>,
    /// Nested runs are resumed exclusively through the enclosing run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent_run_id: Option<String>,
    /// Nodes still due at suspension, including other branches and active revision paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending_node_ids: Option<Vec<String>>,
    pub status: RunStatus,
    pub node_states: HashMap<String, NodeRunState>,
    /// Number of participating nodes before cancellation resets unfinished nodes to idle.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub progress_total: Option<usize>,
    pub total_cost_usd: f64,
    pub total_tokens: u32,
    #[serde(default)]
    pub cached_tokens_saved: u64,
    #[serde(default)]
    pub cached_cost_saved_usd: f64,
    #[serde(default)]
    pub cache_hits: u32,
    #[serde(default)]
    pub total_nodes_executed: u32,
    #[serde(default)]
    pub per_model_usage: HashMap<String, ModelUsageSummary>,
    pub started_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// Streaming Server-Sent Event pushed from Harness engine to Canvas UI.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RunEvent {
    RunStarted {
        run_id: String,
        workflow_id: String,
    },
    NodeStatusChanged {
        run_id: String,
        node_id: String,
        status: NodeRunStatus,
        iteration: u32,
        #[serde(default)]
        message: Option<String>,
    },
    NodeTokenDelta {
        run_id: String,
        node_id: String,
        delta: String,
    },
    NodeCompleted {
        run_id: String,
        node_id: String,
        status: NodeRunStatus,
        artifact: Artifact,
        rendered_prompt: Option<String>,
    },
    NodeFailed {
        run_id: String,
        node_id: String,
        error: String,
    },
    HumanInputRequired {
        run_id: String,
        node_id: String,
        instructions: String,
        draft_content: String,
    },
    CriticRevisionTriggered {
        run_id: String,
        critic_node_id: String,
        target_node_id: String,
        iteration: u32,
        feedback: String,
    },
    RunCompleted {
        run_id: String,
        status: RunStatus,
        total_cost_usd: f64,
        total_tokens: u32,
    },
}

/// Request payload to execute a workflow (all nodes, from a specific node, or single node).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct StartRunRequest {
    #[serde(default)]
    pub base_run_id: Option<String>,
    #[serde(default)]
    pub start_node_id: Option<String>,
    #[serde(default)]
    pub only_node_id: Option<String>,
    #[serde(default)]
    pub force_rerun: bool,
    #[serde(default)]
    pub input_overrides: HashMap<String, String>,
}

/// Request payload for Human-in-the-Loop checkpoint decision.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HitlResumeRequest {
    pub node_id: String,
    pub action: HitlAction,
    #[serde(default)]
    pub edited_content: Option<String>,
    #[serde(default)]
    pub feedback: Option<String>,
    #[serde(default)]
    pub reject_to_node_id: Option<String>,
    /// Optional additional budget (USD) when approving a Budget Cap circuit breaker checkpoint.
    #[serde(default)]
    pub budget_increase_usd: Option<f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum HitlAction {
    Approve,
    RejectAndRevise,
    RejectAndDiscard,
}

/// Reusable prompt engineering preset stored in the library (persisted in SQLite).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptPreset {
    pub id: String,
    pub name: String,
    pub category: String,
    #[serde(default)]
    pub domain_tag: String,
    pub recommended_models: Vec<String>,
    pub system_prompt: String,
    pub user_template: String,
    #[serde(default)]
    pub guardrails: Vec<String>,
    #[serde(default)]
    pub output_schema: Option<String>,
    pub context_dialect: ContextDialect,
}

/// Payload for live prompt compilation preview in Prompt Studio.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptPreviewRequest {
    pub config: NodeConfig,
    #[serde(default)]
    pub sample_inputs: HashMap<String, String>,
    #[serde(default)]
    pub revision_feedback: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PromptPreviewResponse {
    pub system_prompt: String,
    pub user_prompt: String,
    pub estimated_tokens: u32,
}

/// Provider health check & live `/models` discovery response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProviderTestResponse {
    pub ok: bool,
    pub latency_ms: u64,
    #[serde(default)]
    pub discovered_models: Vec<String>,
    pub message: String,
}

/// Request to parse an uploaded local file (PDF / CSV / Image / Code / Markdown) into an InputAttachment.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ImportFileRequest {
    pub name: String,
    #[serde(default)]
    pub mime_type: String,
    #[serde(default)]
    pub content_text: Option<String>,
    #[serde(default)]
    pub base64_data: Option<String>,
}

/// Local workspace codebase directory scan request/response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceScanRequest {
    pub dir_path: String,
    #[serde(default)]
    pub extensions: Vec<String>,
    #[serde(default)]
    pub max_files: Option<usize>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceFileEntry {
    pub rel_path: String,
    pub abs_path: String,
    pub size_bytes: u64,
    pub token_estimate: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceScanResponse {
    pub dir_path: String,
    pub files: Vec<WorkspaceFileEntry>,
    pub total_tokens: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WorkspaceBundleRequest {
    pub dir_path: String,
    pub rel_paths: Vec<String>,
}

/// Natural Language -> DAG workflow generation request/response.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateWorkflowRequest {
    pub goal: String,
    #[serde(default)]
    pub provider_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub routing_profile_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GenerateWorkflowResponse {
    pub workflow: WorkflowGraph,
    pub rationale: String,
    pub used_model: String,
}

/// Structured deliverable bundle extracted from a completed run.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExtractedCodeFile {
    pub path: String,
    pub language: String,
    pub source_node_id: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ExportRunBundleResponse {
    pub filename: String,
    pub markdown_report: String,
    pub extracted_files: Vec<ExtractedCodeFile>,
}

/// Audit summary emitted when exporting a workflow template with secret redaction and path normalization.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ExportSanitizationReport {
    pub redacted_secrets: usize,
    pub normalized_paths: usize,
    #[serde(default)]
    pub findings: Vec<String>,
}

/// Response from safe workflow template export (`GET /api/workflows/{id}/export`).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SafeExportWorkflowResponse {
    pub workflow: WorkflowGraph,
    pub report: ExportSanitizationReport,
}
