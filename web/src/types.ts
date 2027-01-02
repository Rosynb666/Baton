export type ProviderKind =
  | 'mock'
  | 'openai_compatible'
  | 'anthropic'
  | 'gemini'
  | 'agent_cli'
  | 'agent_desktop';

export type AgentHarnessKind =
  | 'antigravity'
  | 'claude_code'
  | 'codex'
  | 'deepseek_harness'
  | 'custom_cli'
  | 'custom_desktop';

export type AgentSurface = 'cli' | 'desktop' | 'cli_and_desktop';
export type AgentLaunchMode = 'auto' | 'cli' | 'desktop';

export interface InstalledDesktopApp {
  name: string;
  path: string;
  is_ai_agent: boolean;
}

export interface ProviderConfig {
  id: string;
  name: string;
  kind: ProviderKind;
  base_url: string;
  api_key: string;
  default_models: string[];
  extra_headers: Record<string, string>;
  cli_command?: string | null;
  cli_args_template?: string[];
  desktop_app?: string | null;
  enabled: boolean;
}

export interface DomainModelBinding {
  domain_tag: string;
  display_name: string;
  provider_id: string;
  model: string;
  preferred_dialect?: ContextDialect | null;
  notes: string;
}

export interface ModelRoutingProfile {
  id: string;
  name: string;
  description: string;
  preferred_agent?: AgentHarnessKind | null;
  bindings: DomainModelBinding[];
  default_binding?: DomainModelBinding | null;
}

export interface NodeModelReplacement {
  node_id: string;
  node_label: string;
  domain_tag: string;
  old_provider_id?: string | null;
  old_model?: string | null;
  new_provider_id: string;
  new_model: string;
  dialect_updated: boolean;
}

export interface ApplyProfileResponse {
  workflow: WorkflowGraph;
  replacements: NodeModelReplacement[];
}

export interface AgentCliStatus {
  kind: AgentHarnessKind;
  id: string;
  name: string;
  surface?: AgentSurface;
  binary: string;
  installed: boolean;
  resolved_path?: string | null;
  cli_installed?: boolean;
  desktop_app_name?: string | null;
  desktop_installed?: boolean;
  desktop_app_path?: string | null;
  description: string;
  default_launch_template: string;
  default_desktop_launch_template?: string;
}

export interface LaunchAgentRequest {
  agent: AgentHarnessKind;
  routing_profile_id?: string | null;
  workspace_dir?: string | null;
  launch_mode?: AgentLaunchMode;
  desktop_app?: string | null;
  custom_command?: string | null;
  execute_now: boolean;
}

export interface LaunchAgentResponse {
  launch_id: string;
  agent: AgentHarnessKind;
  launch_mode_used?: AgentLaunchMode;
  bundle_dir: string;
  runbook_path: string;
  manifest_path: string;
  prompt_path?: string | null;
  desktop_app_path?: string | null;
  clipboard_copied?: boolean;
  launch_command: string;
  runbook_markdown: string;
  replacements_applied: NodeModelReplacement[];
  executed: boolean;
  execution_status: string;
  stdout_preview: string;
  stderr_preview: string;
}

export type NodeKind =
  | 'input'
  | 'router'
  | 'prompt_template'
  | 'llm_expert'
  | 'model_arena'
  | 'code_sandbox'
  | 'tool_call'
  | 'critic_gate'
  | 'human_checkpoint'
  | 'merge'
  | 'subflow';

export type ContextDialect =
  | 'markdown'
  | 'claude_xml'
  | 'gpt_json'
  | 'gemini_long_context';

export type SandboxMode =
  | 'python_exec'
  | 'sympy_math_verify'
  | 'latex_syntax_check'
  | 'node_ts_check'
  | 'rust_cargo_check'
  | 'shell_command';

export type AttachmentKind = 'text_file' | 'pdf' | 'csv_table' | 'image' | 'code_directory';

export interface InputAttachment {
  id: string;
  name: string;
  kind: AttachmentKind;
  mime_type: string;
  content_text: string;
  base64_data?: string | null;
  token_estimate: number;
  source_path?: string | null;
}

export type ArenaMode = 'manual_select' | 'auto_judge' | 'synthesize_best';

export interface ArenaCandidate {
  label: string;
  provider_id: string;
  model: string;
  temperature?: number | null;
}

export interface ArenaCandidateResult {
  label: string;
  provider_id: string;
  model: string;
  content: string;
  usage: UsageStats;
  error?: string | null;
}

export type ToolCallMode =
  | 'http_fetch'
  | 'academic_doi_verify'
  | 'mcp_stdio_tool'
  | 'local_command';

export interface PromptVersion {
  version: number;
  label: string;
  system_prompt: string;
  user_template: string;
  guardrails?: string[];
  created_at: string;
}

export interface FewShotExample {
  input: string;
  output: string;
}

export type RouteConditionKind = 'keyword' | 'exit_code' | 'regex' | 'json_field';

export interface RouteRule {
  label: string;
  keyword_pattern: string;
  target_handle: string;
  condition_kind?: RouteConditionKind;
}

export interface GitSandboxDiff {
  repo_path: string;
  worktree_path: string;
  branch_name: string;
  base_commit: string;
  changed_files: string[];
  diff_stat: string;
  patch_hash?: string;
  unified_diff: string;
  status: 'pending' | 'applied' | 'discarded' | string;
  workspace_was_dirty?: boolean;
}

export interface NodeConfig {
  input_text: string;
  attachments?: InputAttachment[];
  provider_id?: string | null;
  model?: string | null;
  fallback_provider_id?: string | null;
  fallback_model?: string | null;
  temperature?: number | null;
  max_tokens?: number | null;
  system_prompt: string;
  user_template: string;
  guardrails: string[];
  output_schema?: string | null;
  context_dialect: ContextDialect;
  few_shot_examples: FewShotExample[];
  prompt_versions: PromptVersion[];
  routes: RouteRule[];
  arena_candidates?: ArenaCandidate[];
  arena_mode?: ArenaMode;
  arena_judge_provider_id?: string | null;
  arena_judge_model?: string | null;
  sandbox_mode: SandboxMode;
  code_template: string;
  sandbox_command?: string | null;
  sandbox_workdir?: string | null;
  timeout_secs?: number | null;
  git_sandbox_enabled?: boolean;
  git_repo_path?: string | null;
  git_base_branch?: string | null;
  tool_mode?: ToolCallMode;
  tool_endpoint?: string | null;
  tool_method?: string | null;
  tool_args_json?: string | null;
  mcp_command?: string | null;
  mcp_args?: string[];
  mcp_tool_name?: string | null;
  subflow_workflow_id?: string | null;
  subflow_inline_graph?: WorkflowGraph | null;
  subflow_boundary_edges?: WorkflowEdge[];
  max_iterations?: number | null;
  pass_score_threshold?: number | null;
  retry_target_node_id?: string | null;
  review_criteria: string;
  hitl_instructions: string;
  enable_cache: boolean;
}

export interface WorkflowNode {
  id: string;
  label: string;
  kind: NodeKind;
  domain_tag: string;
  position: { x: number; y: number };
  config: NodeConfig;
}

export interface WorkflowEdge {
  id: string;
  source: string;
  target: string;
  source_handle?: string | null;
  target_handle?: string | null;
  label?: string | null;
  is_feedback: boolean;
  condition?: string | null;
}

export interface WorkflowGraph {
  id: string;
  name: string;
  description: string;
  nodes: WorkflowNode[];
  edges: WorkflowEdge[];
  max_budget_usd: number;
  created_at: string;
  updated_at: string;
}

export type NodeRunStatus =
  | 'idle'
  | 'pending'
  | 'running'
  | 'cached'
  | 'stale'
  | 'waiting_human'
  | 'passed'
  | 'revision_requested'
  | 'skipped'
  | 'failed';

export type RunStatus = 'running' | 'waiting_human' | 'completed' | 'failed' | 'cancelled';

export interface UsageStats {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  estimated_cost_usd: number;
  latency_ms: number;
}

export interface Artifact {
  node_id: string;
  content: string;
  structured_data?: unknown;
  cache_key: string;
  provider_used?: string | null;
  model_used?: string | null;
  usage: UsageStats;
  iteration: number;
  created_at: string;
}

export interface ModelUsageSummary {
  model: string;
  calls: number;
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  estimated_cost_usd: number;
  total_latency_ms: number;
}

export interface NodeRunState {
  node_id: string;
  status: NodeRunStatus;
  output?: Artifact | null;
  history?: Artifact[];
  error?: string | null;
  rendered_prompt?: string | null;
  iteration: number;
  review_feedback?: string | null;
  streaming_text?: string;
}

export interface WorkflowRun {
  id: string;
  workflow_snapshot?: WorkflowGraph | null;
  parent_run_id?: string | null;
  workflow_id: string;
  status: RunStatus;
  node_states: Record<string, NodeRunState>;
  progress_total?: number;
  total_cost_usd: number;
  total_tokens: number;
  cached_tokens_saved?: number;
  cached_cost_saved_usd?: number;
  cache_hits?: number;
  total_nodes_executed?: number;
  per_model_usage?: Record<string, ModelUsageSummary>;
  started_at: string;
  updated_at: string;
}

export type RunEvent =
  | { type: 'run_started'; run_id: string; workflow_id: string }
  | {
      type: 'node_status_changed';
      run_id: string;
      node_id: string;
      status: NodeRunStatus;
      iteration: number;
      message?: string | null;
    }
  | { type: 'node_token_delta'; run_id: string; node_id: string; delta: string }
  | {
      type: 'node_completed';
      run_id: string;
      node_id: string;
      status: NodeRunStatus;
      artifact: Artifact;
      rendered_prompt?: string | null;
    }
  | { type: 'node_failed'; run_id: string; node_id: string; error: string }
  | {
      type: 'human_input_required';
      run_id: string;
      node_id: string;
      instructions: string;
      draft_content: string;
    }
  | {
      type: 'critic_revision_triggered';
      run_id: string;
      critic_node_id: string;
      target_node_id: string;
      iteration: number;
      feedback: string;
    }
  | {
      type: 'run_completed';
      run_id: string;
      status: RunStatus;
      total_cost_usd: number;
      total_tokens: number;
    };

export interface StartRunRequest {
  base_run_id?: string | null;
  start_node_id?: string | null;
  only_node_id?: string | null;
  force_rerun?: boolean;
  input_overrides?: Record<string, string>;
}

export interface HitlResumeRequest {
  node_id: string;
  expected_updated_at?: string;
  action: 'approve' | 'reject_and_revise' | 'reject_and_discard';
  edited_content?: string | null;
  feedback?: string | null;
  reject_to_node_id?: string | null;
  budget_increase_usd?: number | null;
}

export interface PromptPreset {
  id: string;
  name: string;
  category: string;
  domain_tag: string;
  recommended_models: string[];
  system_prompt: string;
  user_template: string;
  guardrails: string[];
  output_schema?: string | null;
  context_dialect: ContextDialect;
}

export interface PromptPreviewResponse {
  system_prompt: string;
  user_prompt: string;
  estimated_tokens: number;
}

export interface ProviderTestResponse {
  ok: boolean;
  latency_ms: number;
  discovered_models: string[];
  message: string;
}

export interface WorkspaceFileEntry {
  rel_path: string;
  abs_path: string;
  size_bytes: number;
  token_estimate: number;
}

export interface WorkspaceScanResponse {
  dir_path: string;
  files: WorkspaceFileEntry[];
  total_tokens: number;
}

export interface GenerateWorkflowResponse {
  workflow: WorkflowGraph;
  rationale: string;
  used_model: string;
}

export interface ExtractedCodeFile {
  path: string;
  language: string;
  source_node_id: string;
  content: string;
}

export interface ExportRunBundleResponse {
  filename: string;
  markdown_report: string;
  extracted_files: ExtractedCodeFile[];
}

export interface ExportSanitizationReport {
  redacted_secrets: number;
  normalized_paths: number;
  findings: string[];
}

export interface SafeExportWorkflowResponse {
  workflow: WorkflowGraph;
  report: ExportSanitizationReport;
}
