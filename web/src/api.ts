import type {
  AgentCliStatus,
  ApplyProfileResponse,
  ExportRunBundleResponse,
  GenerateWorkflowResponse,
  HitlResumeRequest,
  InputAttachment,
  InstalledDesktopApp,
  LaunchAgentRequest,
  LaunchAgentResponse,
  ModelRoutingProfile,
  NodeConfig,
  PromptPreset,
  PromptPreviewResponse,
  ProviderConfig,
  ProviderTestResponse,
  RunEvent,
  SafeExportWorkflowResponse,
  StartRunRequest,
  WorkflowGraph,
  WorkflowRun,
  WorkspaceScanResponse,
} from './types';

async function request<T>(url: string, init?: RequestInit): Promise<T> {
  const res = await fetch(url, {
    headers: { 'Content-Type': 'application/json' },
    ...init,
  });
  if (!res.ok) {
    const text = await res.text();
    throw new Error(text || `HTTP ${res.status}`);
  }
  if (res.status === 204) return undefined as T;
  const text = await res.text();
  try {
    return JSON.parse(text) as T;
  } catch {
    const snippet = text.slice(0, 120).replace(/\s+/g, ' ');
    throw new Error(
      `接口 ${url} 返回了无法解析的响应 (HTTP ${res.status}, content-type=${res.headers.get('content-type') || 'none'}): ${snippet}`
    );
  }
}

export const api = {
  listAgents: () => request<AgentCliStatus[]>('/api/agents'),
  listDesktopApps: () => request<InstalledDesktopApp[]>('/api/agents/desktop-apps'),

  listProviders: () => request<ProviderConfig[]>('/api/providers'),
  upsertProvider: (provider: ProviderConfig) =>
    request<ProviderConfig>('/api/providers', {
      method: 'POST',
      body: JSON.stringify(provider),
    }),
  testProvider: (provider: ProviderConfig) =>
    request<ProviderTestResponse>('/api/providers/test', {
      method: 'POST',
      body: JSON.stringify(provider),
    }),
  deleteProvider: (id: string) =>
    request<void>(`/api/providers/${encodeURIComponent(id)}`, { method: 'DELETE' }),

  importFile: (payload: {
    name: string;
    mime_type: string;
    content_text?: string | null;
    base64_data?: string | null;
  }) =>
    request<InputAttachment>('/api/workspace/import-file', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),
  scanWorkspaceDir: (dir_path: string, extensions: string[] = []) =>
    request<WorkspaceScanResponse>('/api/workspace/scan-dir', {
      method: 'POST',
      body: JSON.stringify({ dir_path, extensions }),
    }),
  bundleWorkspaceFiles: (dir_path: string, rel_paths: string[]) =>
    request<InputAttachment>('/api/workspace/bundle-files', {
      method: 'POST',
      body: JSON.stringify({ dir_path, rel_paths }),
    }),

  generateWorkflow: (payload: {
    goal: string;
    provider_id?: string | null;
    model?: string | null;
    routing_profile_id?: string | null;
  }) =>
    request<GenerateWorkflowResponse>('/api/workflows/generate', {
      method: 'POST',
      body: JSON.stringify(payload),
    }),

  exportRunBundle: (runId: string) =>
    request<ExportRunBundleResponse>(`/api/runs/${encodeURIComponent(runId)}/export`),
  exportRunZipUrl: (runId: string) => `/api/runs/${encodeURIComponent(runId)}/export.zip`,

  listRoutingProfiles: () => request<ModelRoutingProfile[]>('/api/routing-profiles'),
  upsertRoutingProfile: (profile: ModelRoutingProfile) =>
    request<ModelRoutingProfile>('/api/routing-profiles', {
      method: 'POST',
      body: JSON.stringify(profile),
    }),
  deleteRoutingProfile: (id: string) =>
    request<void>(`/api/routing-profiles/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  applyRoutingProfile: (
    workflowId: string,
    profileId: string,
    updateContextDialect = true
  ) =>
    request<ApplyProfileResponse>(
      `/api/workflows/${encodeURIComponent(workflowId)}/apply-profile`,
      {
        method: 'POST',
        body: JSON.stringify({
          profile_id: profileId,
          update_context_dialect: updateContextDialect,
        }),
      }
    ),

  launchAgent: (workflowId: string, body: LaunchAgentRequest) =>
    request<LaunchAgentResponse>(
      `/api/workflows/${encodeURIComponent(workflowId)}/launch-agent`,
      {
        method: 'POST',
        body: JSON.stringify(body),
      }
    ),

  listPromptPresets: () => request<PromptPreset[]>('/api/prompt-presets'),
  upsertPromptPreset: (preset: PromptPreset) =>
    request<PromptPreset>('/api/prompt-presets', {
      method: 'POST',
      body: JSON.stringify(preset),
    }),
  deletePromptPreset: (id: string) =>
    request<void>(`/api/prompt-presets/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  previewPrompt: (
    config: NodeConfig,
    sampleInputs: Record<string, string>,
    revisionFeedback?: string
  ) =>
    request<PromptPreviewResponse>('/api/prompt/preview', {
      method: 'POST',
      body: JSON.stringify({
        config,
        sample_inputs: sampleInputs,
        revision_feedback: revisionFeedback ?? null,
      }),
    }),

  listWorkflows: () => request<WorkflowGraph[]>('/api/workflows'),
  saveWorkflow: (wf: WorkflowGraph) =>
    request<WorkflowGraph>(`/api/workflows/${encodeURIComponent(wf.id)}`, {
      method: 'PUT',
      body: JSON.stringify(wf),
    }),
  createWorkflow: (wf: WorkflowGraph) =>
    request<WorkflowGraph>('/api/workflows', {
      method: 'POST',
      body: JSON.stringify(wf),
    }),
  deleteWorkflow: (id: string) =>
    request<void>(`/api/workflows/${encodeURIComponent(id)}`, { method: 'DELETE' }),
  exportWorkflow: (id: string, opts?: { workspace?: string; raw?: boolean }) => {
    const params = new URLSearchParams();
    if (opts?.workspace) params.set('workspace', opts.workspace);
    if (opts?.raw) params.set('raw', 'true');
    const qs = params.toString();
    return request<SafeExportWorkflowResponse>(
      `/api/workflows/${encodeURIComponent(id)}/export${qs ? `?${qs}` : ''}`
    );
  },
  exportWorkflowDraft: (workflow: WorkflowGraph) =>
    request<SafeExportWorkflowResponse>(`/api/workflows/${encodeURIComponent(workflow.id)}/export`, {
      method: 'POST',
      body: JSON.stringify(workflow),
    }),

  listRuns: (workflowId: string) =>
    request<WorkflowRun[]>(`/api/workflows/${encodeURIComponent(workflowId)}/runs`),
  startRun: (workflowId: string, body: StartRunRequest) =>
    request<WorkflowRun>(`/api/workflows/${encodeURIComponent(workflowId)}/runs`, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  getRun: (runId: string) => request<WorkflowRun>(`/api/runs/${encodeURIComponent(runId)}`),
  cancelRun: (runId: string) =>
    request<{ run_id: string; cancelled: boolean }>(
      `/api/runs/${encodeURIComponent(runId)}/cancel`,
      { method: 'POST' }
    ),
  resumeHitl: (runId: string, body: HitlResumeRequest) =>
    request<{ status: string; run_id: string }>(
      `/api/runs/${encodeURIComponent(runId)}/resume`,
      {
        method: 'POST',
        body: JSON.stringify(body),
      }
    ),
  clearCache: () => request<{ cleared: number }>('/api/cache', { method: 'DELETE' }),

  subscribeRunEvents: (runId: string, onEvent: (ev: RunEvent) => void): EventSource => {
    const es = new EventSource(`/api/runs/${encodeURIComponent(runId)}/events`);
    es.onmessage = (msg) => {
      try {
        const parsed = JSON.parse(msg.data) as RunEvent;
        onEvent(parsed);
      } catch {
        // ignore keepalive parse issues
      }
    };
    return es;
  },
};
