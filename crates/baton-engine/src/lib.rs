pub mod launcher;

use anyhow::{anyhow, Result};
use baton_prompt::{format_upstream_by_dialect, render_node_prompt};
use baton_providers::{CompletionRequest, ImageInput, ModelGateway};
use baton_sandbox::{git_worktree, run_sandbox_extended, run_tool_call};
use baton_schema::{
    ArenaCandidate, ArenaMode, Artifact, AttachmentKind, GitSandboxDiff, HitlAction,
    HitlResumeRequest, ModelUsageSummary, NodeKind, NodeRunState, NodeRunStatus, ProviderConfig,
    RouteConditionKind, RunEvent, RunStatus, StartRunRequest, UsageStats, WorkflowEdge,
    WorkflowGraph, WorkflowNode, WorkflowRun,
};
use chrono::Utc;
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use tokio::sync::{broadcast, mpsc, watch};
use tokio::task::JoinSet;

/// Persistence callbacks injected by the server layer (SQLite / Postgres / In-memory).
pub trait EngineStore: Send + Sync {
    fn get_cached_artifact(&self, cache_key: &str) -> Result<Option<Artifact>>;
    fn put_cached_artifact(&self, cache_key: &str, artifact: &Artifact) -> Result<()>;
    fn save_run(&self, run: &WorkflowRun) -> Result<()>;
    fn load_run(&self, run_id: &str) -> Result<Option<WorkflowRun>>;
    fn load_workflow(&self, _workflow_id: &str) -> Result<Option<WorkflowGraph>> {
        Ok(None)
    }
}

/// Core Baton Orchestration Engine:
/// - True parallel wave execution via `tokio::task::JoinSet` for independent branches
/// - Instant in-flight cancellation via `tokio::sync::watch`
/// - Bounded Critic Loop back-edges without disturbing completed sibling branches
/// - BLAKE3 content-addressed node caching & partial/single-node replay
/// - Human-in-the-Loop checkpoint suspend & resume + budget circuit breaker
#[derive(Clone)]
pub struct HarnessEngine {
    gateway: ModelGateway,
    store: Arc<dyn EngineStore>,
}

struct NodeTaskOutput {
    node_id: String,
    rendered_prompt: String,
    cache_key: String,
    enable_cache: bool,
    kind: NodeKind,
    result: Result<(Artifact, NodeRunStatus, Option<String>)>,
}

impl HarnessEngine {
    pub fn new(store: Arc<dyn EngineStore>) -> Self {
        Self {
            gateway: ModelGateway::new(),
            store,
        }
    }

    pub fn gateway(&self) -> &ModelGateway {
        &self.gateway
    }

    /// Compute topological execution order ignoring feedback back-edges.
    pub fn topo_sort(graph: &WorkflowGraph) -> Result<Vec<String>> {
        let mut in_degree: HashMap<String, usize> = HashMap::new();
        let mut adj: HashMap<String, Vec<String>> = HashMap::new();

        for node in &graph.nodes {
            if node.id.trim().is_empty() || in_degree.insert(node.id.clone(), 0).is_some() {
                return Err(anyhow!("Node IDs must be unique and nonempty: '{}'", node.id));
            }
            adj.insert(node.id.clone(), Vec::new());
        }

        for edge in &graph.edges {
            if !in_degree.contains_key(&edge.source) || !in_degree.contains_key(&edge.target) {
                return Err(anyhow!(
                    "Edge '{}' refers to a missing node ({} -> {})",
                    edge.id, edge.source, edge.target
                ));
            }
            if edge.is_feedback {
                continue;
            }
            if let (Some(list), Some(deg)) =
                (adj.get_mut(&edge.source), in_degree.get_mut(&edge.target))
            {
                list.push(edge.target.clone());
                *deg += 1;
            }
        }

        let mut initial: Vec<String> = in_degree
            .iter()
            .filter(|(_, &deg)| deg == 0)
            .map(|(id, _)| id.clone())
            .collect();
        initial.sort();
        let mut queue: VecDeque<String> = initial.into();

        let mut order = Vec::new();
        while let Some(curr) = queue.pop_front() {
            order.push(curr.clone());
            if let Some(neighbors) = adj.get(&curr) {
                let mut next_ready = Vec::new();
                for n in neighbors {
                    if let Some(deg) = in_degree.get_mut(n) {
                        *deg -= 1;
                        if *deg == 0 {
                            next_ready.push(n.clone());
                        }
                    }
                }
                next_ready.sort();
                queue.extend(next_ready);
            }
        }

        if order.len() != graph.nodes.len() {
            return Err(anyhow!(
                "Workflow contains an unmarked cycle! Mark Critic Loop back-edges with is_feedback=true."
            ));
        }

        Ok(order)
    }

    /// Collect all downstream nodes reachable from `start_id` along forward edges.
    pub fn reachable_downstream(graph: &WorkflowGraph, start_id: &str) -> HashSet<String> {
        let mut visited = HashSet::new();
        let mut q = VecDeque::new();
        visited.insert(start_id.to_string());
        q.push_back(start_id.to_string());
        while let Some(curr) = q.pop_front() {
            for edge in &graph.edges {
                if !edge.is_feedback && edge.source == curr && visited.insert(edge.target.clone()) {
                    q.push_back(edge.target.clone());
                }
            }
        }
        visited
    }

    /// Initialize a new `WorkflowRun` snapshot (optionally seeding prior artifacts from `base_run_id`).
    pub fn prepare_run(
        &self,
        graph: &WorkflowGraph,
        req: &StartRunRequest,
    ) -> Result<(WorkflowRun, HashSet<String>)> {
        self.prepare_snapshot(graph, req, None)
    }

    fn prepare_snapshot(
        &self,
        graph: &WorkflowGraph,
        req: &StartRunRequest,
        parent_run_id: Option<String>,
    ) -> Result<(WorkflowRun, HashSet<String>)> {
        Self::topo_sort(graph)?;
        for target in req.only_node_id.iter().chain(req.start_node_id.iter()) {
            if !graph.nodes.iter().any(|n| n.id == *target) {
                return Err(anyhow!("Unknown target node '{target}'"));
            }
        }
        let run_id = uuid::Uuid::new_v4().to_string();
        let now = Utc::now();

        let base_run = match &req.base_run_id {
            Some(base_id) => {
                let prior = self.store.load_run(base_id)?
                    .ok_or_else(|| anyhow!("Base run '{base_id}' not found"))?;
                if prior.workflow_id != graph.id {
                    return Err(anyhow!("Cannot reuse a run from a different workflow"));
                }
                Some(prior)
            }
            None => None,
        };

        let target_set: HashSet<String> = if let Some(only) = &req.only_node_id {
            HashSet::from([only.clone()])
        } else if let Some(start) = &req.start_node_id {
            Self::reachable_downstream(graph, start)
        } else {
            graph.nodes.iter().map(|n| n.id.clone()).collect()
        };

        let mut node_states = HashMap::new();
        for node in &graph.nodes {
            if let Some(base) = &base_run {
                if !target_set.contains(&node.id) {
                    if let Some(prev_state) = base.node_states.get(&node.id).filter(|s| {
                        matches!(s.status, NodeRunStatus::Passed | NodeRunStatus::Cached | NodeRunStatus::Skipped)
                    }) {
                        node_states.insert(node.id.clone(), prev_state.clone());
                        continue;
                    }
                }
            }
            node_states.insert(
                node.id.clone(),
                NodeRunState {
                    node_id: node.id.clone(),
                    status: if target_set.contains(&node.id) {
                        NodeRunStatus::Pending
                    } else {
                        NodeRunStatus::Idle
                    },
                    output: None,
                    history: Vec::new(),
                    error: None,
                    rendered_prompt: None,
                    iteration: 0,
                    review_feedback: None,
                },
            );
        }

        let mut snapshot = graph.clone();
        for node in &mut snapshot.nodes {
            if node.kind == NodeKind::Input {
                if let Some(text) = req.input_overrides.get(&node.id) {
                    node.config.input_text = text.clone();
                }
                if target_set.contains(&node.id)
                    && node.config.input_text.trim().is_empty()
                    && !node.config.attachments.iter().any(|attachment| match attachment.kind {
                        AttachmentKind::Image => attachment.base64_data.as_deref()
                            .is_some_and(|data| !data.trim().is_empty()),
                        _ => !attachment.content_text.trim().is_empty(),
                    })
                {
                    return Err(anyhow!("请在“{}”填写任务输入或添加附件后再运行。", node.label));
                }
            }
        }
        let run = WorkflowRun {
            id: run_id,
            workflow_id: graph.id.clone(),
            workflow_snapshot: Some(snapshot),
            parent_run_id,
            pending_node_ids: None,
            status: RunStatus::Running,
            node_states,
            progress_total: None,
            total_cost_usd: 0.0,
            total_tokens: 0,
            cached_tokens_saved: 0,
            cached_cost_saved_usd: 0.0,
            cache_hits: 0,
            total_nodes_executed: 0,
            per_model_usage: HashMap::new(),
            started_at: now,
            updated_at: now,
        };

        self.store.save_run(&run)?;
        Ok((run, target_set))
    }

    /// Execute a prepared run (non-cancellable convenience wrapper).
    pub async fn execute_run(
        &self,
        graph: WorkflowGraph,
        providers: HashMap<String, ProviderConfig>,
        run: WorkflowRun,
        target_set: HashSet<String>,
        req: StartRunRequest,
        event_tx: broadcast::Sender<RunEvent>,
    ) -> Result<WorkflowRun> {
        let (_tx, cancel_rx) = watch::channel(false);
        self.execute_run_cancellable(graph, providers, run, target_set, req, event_tx, cancel_rx)
            .await
    }

    /// Type-erased wrapper breaking the Rust mutually-recursive async opaque-type cycle for Subflow nodes.
    #[allow(clippy::too_many_arguments)]
    fn execute_run_boxed(
        self,
        graph: WorkflowGraph,
        providers: HashMap<String, ProviderConfig>,
        run: WorkflowRun,
        target_set: HashSet<String>,
        req: StartRunRequest,
        event_tx: broadcast::Sender<RunEvent>,
        cancel_rx: watch::Receiver<bool>,
    ) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<WorkflowRun>> + Send>> {
        Box::pin(async move {
            self.execute_run_cancellable(
                graph, providers, run, target_set, req, event_tx, cancel_rx,
            )
            .await
        })
    }

    /// Execute a prepared run with true parallel branch fan-out and real-time cancellation.
    #[allow(clippy::too_many_arguments)]
    pub async fn execute_run_cancellable(
        &self,
        graph: WorkflowGraph,
        providers: HashMap<String, ProviderConfig>,
        mut run: WorkflowRun,
        target_set: HashSet<String>,
        req: StartRunRequest,
        event_tx: broadcast::Sender<RunEvent>,
        mut cancel_rx: watch::Receiver<bool>,
    ) -> Result<WorkflowRun> {
        let _ = event_tx.send(RunEvent::RunStarted {
            run_id: run.id.clone(),
            workflow_id: graph.id.clone(),
        });

        let order = match Self::topo_sort(&graph) {
            Ok(o) => o,
            Err(e) => {
                run.status = RunStatus::Failed;
                run.updated_at = Utc::now();
                let _ = self.store.save_run(&run);
                let _ = event_tx.send(RunEvent::RunCompleted {
                    run_id: run.id.clone(),
                    status: RunStatus::Failed,
                    total_cost_usd: run.total_cost_usd,
                    total_tokens: run.total_tokens,
                });
                return Err(e);
            }
        };

        let node_map: HashMap<String, WorkflowNode> = graph
            .nodes
            .iter()
            .cloned()
            .map(|n| (n.id.clone(), n))
            .collect();

        let mut parent_edges: HashMap<String, Vec<&WorkflowEdge>> = HashMap::new();
        for edge in graph.edges.iter().filter(|e| !e.is_feedback) {
            parent_edges.entry(edge.target.clone()).or_default().push(edge);
        }

        let mut force_nodes: HashSet<String> = if req.force_rerun {
            target_set.clone()
        } else {
            HashSet::new()
        };

        let mut pending: HashSet<String> = target_set.clone();
        let mut completed_in_pass: HashSet<String> = graph
            .nodes
            .iter()
            .map(|n| n.id.clone())
            .filter(|id| !pending.contains(id))
            .collect();

        let mut guard_steps: usize = 0;
        // Each accepted revision may requeue up to one full pass over the DAG.
        let max_passes = graph.nodes.iter().fold(1usize, |passes, node| {
            let limit = match node.kind {
                NodeKind::CriticGate => node.config.max_iterations.unwrap_or(2).clamp(1, 20),
                NodeKind::CodeSandbox | NodeKind::ToolCall if has_repair_loop(&graph, node) =>
                    node.config.max_iterations.unwrap_or(3).clamp(1, 20),
                _ => 1,
            };
            passes.saturating_add((limit - 1) as usize)
        });
        let max_total_steps = order.len().saturating_mul(max_passes.max(6)).max(20);

        while !pending.is_empty() {
            if *cancel_rx.borrow() {
                return Ok(self.mark_run_cancelled(&mut run, &event_tx));
            }

            guard_steps += 1;
            if guard_steps > max_total_steps {
                let id = pending.iter().min().cloned().unwrap_or_default();
                self.mark_node_failed(&mut run, &id, "Execution exceeded maximum loop guard steps", &event_tx);
                return Ok(run);
            }

            // Determine all pending nodes whose forward parents are already satisfied.
            let mut ready: Vec<String> = pending
                .iter()
                .filter(|nid| {
                    let parents = parent_edges.get(*nid);
                    match parents {
                        None => true,
                        Some(list) => list.iter().all(|edge| completed_in_pass.contains(&edge.source)),
                    }
                })
                .cloned()
                .collect();
            ready.sort();

            if ready.is_empty() {
                let id = pending.iter().min().cloned().unwrap_or_default();
                let error = format!("Workflow scheduler stalled with pending nodes: {pending:?}");
                self.mark_node_failed(&mut run, &id, &error, &event_tx);
                return Ok(run);
            }

            // Partition ready nodes: regular nodes run in parallel; Critic/Repair/HITL run deterministically.
            let mut regular_ready = Vec::new();
            let mut interactive_ready = Vec::new();
            let mut repair_ready = Vec::new();
            let mut critic_ready = Vec::new();
            let mut hitl_ready = Vec::new();

            for nid in ready {
                if let Some(node) = node_map.get(&nid) {
                    // Check routing before dispatching any kind, including critics and checkpoints.
                    // The selected port is part of the artifact, including on cache hits and resume.
                    let inactive = parent_edges.get(&nid).is_some_and(|edges| {
                        edges.iter().all(|e| !edge_active(e, &node_map, &run))
                    });
                    if inactive {
                        if let Some(st) = run.node_states.get_mut(&nid) {
                            st.status = NodeRunStatus::Skipped;
                            st.output = None;
                            st.error = None;
                        }
                        let _ = event_tx.send(RunEvent::NodeStatusChanged {
                            run_id: run.id.clone(),
                            node_id: nid.clone(),
                            status: NodeRunStatus::Skipped,
                            iteration: 0,
                            message: Some("Skipped by upstream Router branch".into()),
                        });
                        pending.remove(&nid);
                        completed_in_pass.insert(nid);
                        continue;
                    }
                    match node.kind {
                        NodeKind::Subflow => interactive_ready.push(nid),
                        NodeKind::LlmExpert if may_handoff(node, &providers) => {
                            interactive_ready.push(nid);
                        }
                        NodeKind::ModelArena if node.config.arena_mode == ArenaMode::ManualSelect => {
                            interactive_ready.push(nid);
                        }
                        NodeKind::CodeSandbox | NodeKind::ToolCall
                            if has_repair_loop(&graph, node) =>
                        {
                            repair_ready.push(nid);
                        }
                        NodeKind::HumanCheckpoint => hitl_ready.push(nid),
                        NodeKind::CriticGate => critic_ready.push(nid),
                        _ => regular_ready.push(nid),
                    }
                } else {
                    pending.remove(&nid);
                    completed_in_pass.insert(nid);
                }
            }

            // A pausable task must not abort a sibling or create two pending human decisions.
            if regular_ready.is_empty() {
                if let Some(nid) = interactive_ready.into_iter().next() {
                    regular_ready.push(nid);
                }
            }
            if !regular_ready.is_empty() {
                // Check the entire wave first. Otherwise a sibling may already have
                // run a command before the budget pause aborts and requeues it.
                if run.total_cost_usd >= graph.max_budget_usd {
                    if let Some(id) = regular_ready.iter().find(|id| matches!(
                        node_map[*id].kind, NodeKind::LlmExpert | NodeKind::ModelArena | NodeKind::Subflow
                    )) {
                        self.pause_for_budget(&mut run, id, graph.max_budget_usd, &pending, &event_tx)?;
                        return Ok(run);
                    }
                }
                let mut join_set: JoinSet<NodeTaskOutput> = JoinSet::new();

                for node_id in regular_ready {
                    let mut node = node_map[&node_id].clone();
                    if let Err(err) = validate_provider_bindings(&node, &providers) {
                        join_set.abort_all();
                        self.mark_node_failed(&mut run, &node_id, &err.to_string(), &event_tx);
                        return Ok(run);
                    }
                    let (direct_parent_ids, upstream_snapshot) =
                        node_inputs(&node_id, &parent_edges, &node_map, &run);
                    if node.kind == NodeKind::Subflow {
                        // Drop mappings for crossing edges removed after packing.
                        node.config.subflow_boundary_edges.retain(|original| {
                            graph.edges.iter().any(|e| e.id == original.id &&
                                (e.source == node_id || e.target == node_id))
                        });
                        for original in &mut node.config.subflow_boundary_edges {
                            let Some(edge) = graph.edges.iter().find(|e| {
                                e.id == original.id && e.target == node_id
                            }) else { continue };
                            if !edge_active(edge, &node_map, &run) {
                                // The same router may have more than one port into the pack.
                                original.source = format!("_inactive_{}", edge.id);
                            } else if let Some(mapped) = run.node_states[&edge.source]
                                .output.as_ref().and_then(|a| a.structured_data.as_ref())
                                .and_then(|data| data["boundary_outputs"].get(&edge.id))
                                .and_then(|v| v["node_id"].as_str())
                            {
                                original.source = mapped.into();
                            }
                        }
                    }
                    let next_iter = run
                        .node_states
                        .get(&node_id)
                        .map(|s| s.iteration + 1)
                        .unwrap_or(1);
                    let revision_feedback = run
                        .node_states
                        .get(&node_id)
                        .and_then(|s| s.review_feedback.clone());

                    let rendered = match render_node_prompt(
                        &node.config,
                        &upstream_snapshot,
                        &direct_parent_ids,
                        revision_feedback.as_deref(),
                    ) {
                        Ok(r) => r,
                        Err(e) => {
                            join_set.abort_all();
                            self.mark_node_failed(&mut run, &node_id, &e.to_string(), &event_tx);
                            return Ok(run);
                        }
                    };

                    let cache_key = compute_cache_key(
                        &node,
                        &providers,
                        &direct_parent_ids,
                        &upstream_snapshot,
                        &rendered.system_prompt,
                        &rendered.user_prompt,
                        revision_feedback.as_deref(),
                    );

                    // A wrapper must load the current child graph and honor any nested
                    // approvals. Cache the eligible child nodes, never the whole wrapper.
                    let enable_cache = node.config.enable_cache
                        && !node.config.git_sandbox_enabled
                        // An inherited worktree belongs to this particular run, even
                        // when the node forwarding its metadata is just a router.
                        && !upstream_snapshot.values().any(|art| art.structured_data.as_ref()
                            .is_some_and(|data| data["git_sandbox"]["status"] == "pending"))
                        && !may_handoff(&node, &providers)
                        && !matches!(node.kind, NodeKind::Input | NodeKind::Subflow)
                        && !(node.kind == NodeKind::ModelArena
                            && node.config.arena_mode == ArenaMode::ManualSelect);
                    let forced = force_nodes.contains(&node_id);
                    let bypass_cache = forced || !enable_cache || revision_feedback.is_some();

                    if !bypass_cache {
                        if let Ok(Some(mut cached)) = self.store.get_cached_artifact(&cache_key) {
                            cached.node_id = node_id.clone();
                            record_artifact_telemetry(&mut run, &cached, true);
                            if let Some(st) = run.node_states.get_mut(&node_id) {
                                st.status = NodeRunStatus::Cached;
                                st.iteration = next_iter;
                                st.history.push(cached.clone());
                                st.output = Some(cached.clone());
                                st.rendered_prompt = Some(rendered.user_prompt.clone());
                            }
                            run.updated_at = Utc::now();
                            let _ = self.store.save_run(&run);
                            let _ = event_tx.send(RunEvent::NodeCompleted {
                                run_id: run.id.clone(),
                                node_id: node_id.clone(),
                                status: NodeRunStatus::Cached,
                                artifact: cached,
                                rendered_prompt: Some(rendered.user_prompt),
                            });
                            pending.remove(&node_id);
                            completed_in_pass.insert(node_id);
                            continue;
                        }
                    }

                    if let Some(st) = run.node_states.get_mut(&node_id) {
                        st.status = NodeRunStatus::Running;
                        st.iteration = next_iter;
                        st.error = None;
                    }
                    let _ = event_tx.send(RunEvent::NodeStatusChanged {
                        run_id: run.id.clone(),
                        node_id: node_id.clone(),
                        status: NodeRunStatus::Running,
                        iteration: next_iter,
                        message: None,
                    });

                    let allow_nonzero_exit = has_exit_code_downstream(&graph, &node_id);
                    let engine_clone = self.clone();
                    let providers_clone = providers.clone();
                    let upstream_clone = upstream_snapshot;
                    let child_cancel = cancel_rx.clone();
                    let overrides_clone = req.input_overrides.clone();
                    let run_id_clone = run.id.clone();
                    let tx_clone = event_tx.clone();
                    let kind = node.kind.clone();
                    let user_prompt_copy = rendered.user_prompt.clone();
                    let cache_key_copy = cache_key.clone();

                    join_set.spawn(async move {
                        let result = engine_clone
                            .execute_single_node(
                                &node,
                                &providers_clone,
                                &upstream_clone,
                                &direct_parent_ids,
                                &rendered.system_prompt,
                                &rendered.user_prompt,
                                &cache_key,
                                next_iter,
                                &overrides_clone,
                                &run_id_clone,
                                &tx_clone,
                                forced,
                                allow_nonzero_exit,
                                child_cancel,
                            )
                            .await;
                        NodeTaskOutput {
                            node_id,
                            rendered_prompt: user_prompt_copy,
                            cache_key: cache_key_copy,
                            enable_cache,
                            kind,
                            result,
                        }
                    });
                }

                // Persist the active wave so an interrupted service can identify unfinished nodes.
                if !join_set.is_empty() {
                    run.updated_at = Utc::now();
                    self.store.save_run(&run)?;
                }
                // Collect parallel branch results while listening for instant cancellation!
                while !join_set.is_empty() {
                    let next_item = tokio::select! {
                        biased;
                        res = cancel_rx.changed() => {
                            if res.is_ok() && *cancel_rx.borrow() {
                                join_set.abort_all();
                                return Ok(self.mark_run_cancelled(&mut run, &event_tx));
                            }
                            continue;
                        }
                        joined = join_set.join_next() => joined,
                    };

                    let Some(joined) = next_item else {
                        break;
                    };

                    let task_out = match joined {
                        Ok(out) => out,
                        Err(e) => {
                            join_set.abort_all();
                            let id = run.node_states.values().find(|s| s.status == NodeRunStatus::Running)
                                .map(|s| s.node_id.clone()).unwrap_or_default();
                            self.mark_node_failed(&mut run, &id, &format!("Parallel node task panicked: {e}"), &event_tx);
                            return Ok(run);
                        }
                    };

                    match task_out.result {
                        Ok((artifact, status, _)) => {
                            record_artifact_telemetry(&mut run, &artifact, false);

                            if status == NodeRunStatus::WaitingHuman {
                                if let Some(st) = run.node_states.get_mut(&task_out.node_id) {
                                    st.status = NodeRunStatus::WaitingHuman;
                                    st.history.push(artifact.clone());
                                    st.output = Some(artifact.clone());
                                    st.rendered_prompt = Some(task_out.rendered_prompt.clone());
                                }
                                self.pause(&mut run, &task_out.node_id, &pending, &event_tx)?;
                                return Ok(run);
                            }

                            if task_out.enable_cache && task_out.kind != NodeKind::Input {
                                let _ = self
                                    .store
                                    .put_cached_artifact(&task_out.cache_key, &artifact);
                            }

                            if let Some(st) = run.node_states.get_mut(&task_out.node_id) {
                                st.status = status.clone();
                                st.history.push(artifact.clone());
                                st.output = Some(artifact.clone());
                                st.rendered_prompt = Some(task_out.rendered_prompt.clone());
                            }
                            run.updated_at = Utc::now();
                            let _ = self.store.save_run(&run);
                            let _ = event_tx.send(RunEvent::NodeCompleted {
                                run_id: run.id.clone(),
                                node_id: task_out.node_id.clone(),
                                status,
                                artifact,
                                rendered_prompt: Some(task_out.rendered_prompt),
                            });
                            pending.remove(&task_out.node_id);
                            completed_in_pass.insert(task_out.node_id);
                        }
                        Err(e) => {
                            join_set.abort_all();
                            self.mark_node_failed(
                                &mut run,
                                &task_out.node_id,
                                &e.to_string(),
                                &event_tx,
                            );
                            return Ok(run);
                        }
                    }
                }
                continue;
            }

            // 1.5. Run CodeSandbox / ToolCall participating in a controlled auto-repair loop.
            if let Some(node_id) = repair_ready.first().cloned() {
                let node = node_map.get(&node_id).unwrap();
                let (direct_parent_ids, upstream_artifacts) =
                    node_inputs(&node_id, &parent_edges, &node_map, &run);

                if run.total_cost_usd >= graph.max_budget_usd {
                    self.pause_for_budget(
                        &mut run,
                        &node_id,
                        graph.max_budget_usd,
                        &pending,
                        &event_tx,
                    )?;
                    return Ok(run);
                }

                let next_iter = run
                    .node_states
                    .get(&node_id)
                    .map(|s| s.iteration + 1)
                    .unwrap_or(1);

                if let Some(st) = run.node_states.get_mut(&node_id) {
                    st.status = NodeRunStatus::Running;
                    st.iteration = next_iter;
                    st.error = None;
                }
                let _ = event_tx.send(RunEvent::NodeStatusChanged {
                    run_id: run.id.clone(),
                    node_id: node_id.clone(),
                    status: NodeRunStatus::Running,
                    iteration: next_iter,
                    message: None,
                });

                let rendered = match render_node_prompt(
                    &node.config,
                    &upstream_artifacts,
                    &direct_parent_ids,
                    None,
                ) {
                    Ok(r) => r,
                    Err(e) => {
                        self.mark_node_failed(&mut run, &node_id, &e.to_string(), &event_tx);
                        return Ok(run);
                    }
                };
                let cache_key = compute_cache_key(
                    node,
                    &providers,
                    &direct_parent_ids,
                    &upstream_artifacts,
                    &rendered.system_prompt,
                    &rendered.user_prompt,
                    None,
                );

                run.updated_at = Utc::now();
                self.store.save_run(&run)?;
                let repair_cancel = cancel_rx.clone();
                let exec_res = tokio::select! {
                    biased;
                    res = cancel_rx.changed() => {
                        if res.is_ok() && *cancel_rx.borrow() {
                            return Ok(self.mark_run_cancelled(&mut run, &event_tx));
                        }
                        Err(anyhow!("Cancelled"))
                    }
                    out = self.execute_single_node(
                        node,
                        &providers,
                        &upstream_artifacts,
                        &direct_parent_ids,
                        &rendered.system_prompt,
                        &rendered.user_prompt,
                        &cache_key,
                        next_iter,
                        &req.input_overrides,
                        &run.id,
                        &event_tx,
                        true,
                        true,
                        repair_cancel,
                    ) => out,
                };

                match exec_res {
                    Ok((artifact, _status, _)) => {
                        record_artifact_telemetry(&mut run, &artifact, false);
                        let passed = artifact
                            .structured_data
                            .as_ref()
                            .and_then(|v| v["passed"].as_bool())
                            .unwrap_or(true);
                        let exit_code = artifact
                            .structured_data
                            .as_ref()
                            .and_then(|v| v["exit_code"].as_i64())
                            .unwrap_or(if passed { 0 } else { 1 });

                        if !passed {
                            let max_retries = node.config.max_iterations.unwrap_or(3).clamp(1, 20);
                            let retry_target = node
                                .config
                                .retry_target_node_id
                                .clone()
                                .or_else(|| find_feedback_target(&graph, &node_id))
                                .filter(|id| {
                                    id != &node_id
                                        && upstream_artifacts.contains_key(id)
                                        && Self::reachable_downstream(&graph, id).contains(&node_id)
                                });

                            let feedback_text = format!(
                                "检查节点 `{node_id}` 执行失败 (exit_code={exit_code})，请根据以下错误日志修复：\n{}",
                                artifact.content
                            );

                            if let Some(target_id) = retry_target.filter(|_| {
                                next_iter < max_retries && run.total_cost_usd < graph.max_budget_usd
                            }) {
                                if let Some(st) = run.node_states.get_mut(&node_id) {
                                    st.status = NodeRunStatus::RevisionRequested;
                                    st.history.push(artifact.clone());
                                    st.output = Some(artifact.clone());
                                    st.review_feedback = Some(feedback_text.clone());
                                }
                                let _ = event_tx.send(RunEvent::NodeCompleted {
                                    run_id: run.id.clone(),
                                    node_id: node_id.clone(),
                                    status: NodeRunStatus::RevisionRequested,
                                    artifact: artifact.clone(),
                                    rendered_prompt: Some(rendered.user_prompt.clone()),
                                });
                                let _ = event_tx.send(RunEvent::CriticRevisionTriggered {
                                    run_id: run.id.clone(),
                                    critic_node_id: node_id.clone(),
                                    target_node_id: target_id.clone(),
                                    iteration: next_iter,
                                    feedback: format!(
                                        "自动修复循环第 {next_iter}/{max_retries} 轮（exit_code={exit_code}），回流 `{target_id}` 修复"
                                    ),
                                });
                                if let Some(target_st) = run.node_states.get_mut(&target_id) {
                                    target_st.review_feedback = Some(feedback_text);
                                }
                                let loop_nodes = Self::reachable_downstream(&graph, &target_id);
                                for ln in &loop_nodes {
                                    completed_in_pass.remove(ln);
                                    pending.insert(ln.clone());
                                    force_nodes.insert(ln.clone());
                                }
                                run.updated_at = Utc::now();
                                let _ = self.store.save_run(&run);
                                continue;
                            }

                            // Circuit breaker tripped (max retries or budget cap): suspend cleanly for human confirmation.
                            let reason = if run.total_cost_usd >= graph.max_budget_usd {
                                format!(
                                    "单次运行成本已达上限 (${:.4} >= ${:.2})",
                                    run.total_cost_usd, graph.max_budget_usd
                                )
                            } else if next_iter >= max_retries {
                                format!("已达最大自动修复次数（{max_retries} 次）")
                            } else {
                                "没有可用的上游修复目标节点".to_string()
                            };
                            let mut suspended_art = artifact.clone();
                            let mut meta = suspended_art
                                .structured_data
                                .take()
                                .and_then(|v| v.as_object().cloned())
                                .unwrap_or_default();
                            meta.insert("repair_circuit_breaker".into(), json!(true));
                            meta.insert(
                                "instructions".into(),
                                json!(format!(
                                    "自动修复循环已触发熔断：{reason}（exit_code={exit_code}）。请审阅错误日志与代码变更后决定放行、定向打回或回滚终止。"
                                )),
                            );
                            if run.total_cost_usd >= graph.max_budget_usd {
                                meta.insert("budget_exceeded".into(), json!(true));
                                meta.insert("spent_usd".into(), json!(run.total_cost_usd));
                                meta.insert("budget_cap_usd".into(), json!(graph.max_budget_usd));
                            }
                            suspended_art.structured_data = Some(Value::Object(meta));
                            if let Some(st) = run.node_states.get_mut(&node_id) {
                                st.status = NodeRunStatus::WaitingHuman;
                                st.history.push(suspended_art.clone());
                                st.output = Some(suspended_art);
                                st.rendered_prompt = Some(rendered.user_prompt);
                                st.review_feedback = Some(format!(
                                    "自动修复未通过，{reason}。请人工审核确认。\n{feedback_text}"
                                ));
                            }
                            self.pause(&mut run, &node_id, &pending, &event_tx)?;
                            return Ok(run);
                        }

                        if let Some(st) = run.node_states.get_mut(&node_id) {
                            st.status = NodeRunStatus::Passed;
                            st.history.push(artifact.clone());
                            st.output = Some(artifact.clone());
                            st.rendered_prompt = Some(rendered.user_prompt.clone());
                        }
                        run.updated_at = Utc::now();
                        let _ = self.store.save_run(&run);
                        let _ = event_tx.send(RunEvent::NodeCompleted {
                            run_id: run.id.clone(),
                            node_id: node_id.clone(),
                            status: NodeRunStatus::Passed,
                            artifact,
                            rendered_prompt: Some(rendered.user_prompt),
                        });
                        pending.remove(&node_id);
                        completed_in_pass.insert(node_id);
                    }
                    Err(e) => {
                        self.mark_node_failed(&mut run, &node_id, &e.to_string(), &event_tx);
                        return Ok(run);
                    }
                }
                continue;
            }

            // 2. Run CriticGate node (sequentially after its upstream waves complete).
            if let Some(node_id) = critic_ready.first().cloned() {
                let node = node_map.get(&node_id).unwrap();
                if let Err(e) = validate_provider_bindings(node, &providers) {
                    self.mark_node_failed(&mut run, &node_id, &e.to_string(), &event_tx);
                    return Ok(run);
                }
                let (direct_parent_ids, upstream_artifacts) =
                    node_inputs(&node_id, &parent_edges, &node_map, &run);

                if run.total_cost_usd >= graph.max_budget_usd {
                    self.pause_for_budget(
                        &mut run,
                        &node_id,
                        graph.max_budget_usd,
                        &pending,
                        &event_tx,
                    )?;
                    return Ok(run);
                }

                let next_iter = run
                    .node_states
                    .get(&node_id)
                    .map(|s| s.iteration + 1)
                    .unwrap_or(1);

                if let Some(st) = run.node_states.get_mut(&node_id) {
                    st.status = NodeRunStatus::Running;
                    st.iteration = next_iter;
                    st.error = None;
                }
                let _ = event_tx.send(RunEvent::NodeStatusChanged {
                    run_id: run.id.clone(),
                    node_id: node_id.clone(),
                    status: NodeRunStatus::Running,
                    iteration: next_iter,
                    message: None,
                });

                let rendered = match render_node_prompt(
                    &node.config,
                    &upstream_artifacts,
                    &direct_parent_ids,
                    None,
                ) {
                    Ok(r) => r,
                    Err(e) => {
                        self.mark_node_failed(&mut run, &node_id, &e.to_string(), &event_tx);
                        return Ok(run);
                    }
                };
                let cache_key = compute_cache_key(
                    node,
                    &providers,
                    &direct_parent_ids,
                    &upstream_artifacts,
                    &rendered.system_prompt,
                    &rendered.user_prompt,
                    None,
                );

                run.updated_at = Utc::now();
                self.store.save_run(&run)?;
                let critic_cancel = cancel_rx.clone();
                let exec_res = tokio::select! {
                    biased;
                    res = cancel_rx.changed() => {
                        if res.is_ok() && *cancel_rx.borrow() {
                            return Ok(self.mark_run_cancelled(&mut run, &event_tx));
                        }
                        Err(anyhow!("Cancelled"))
                    }
                    out = self.execute_single_node(
                        node,
                        &providers,
                        &upstream_artifacts,
                        &direct_parent_ids,
                        &rendered.system_prompt,
                        &rendered.user_prompt,
                        &cache_key,
                        next_iter,
                        &req.input_overrides,
                        &run.id,
                        &event_tx,
                        true,
                        false,
                        critic_cancel,
                    ) => out,
                };

                match exec_res {
                    Ok((artifact, status, _)) => {
                        record_artifact_telemetry(&mut run, &artifact, false);

                        let (passed, score, feedback_text) = evaluate_critic_artifact(
                            &artifact,
                            node.config.pass_score_threshold.unwrap_or(8.0),
                        );

                        if !passed {
                            let max_iter = node.config.max_iterations.unwrap_or(2);
                            let retry_target = node
                                .config
                                .retry_target_node_id
                                .clone()
                                .or_else(|| find_feedback_target(&graph, &node_id))
                                .filter(|id| {
                                    id != &node_id && upstream_artifacts.contains_key(id)
                                        && Self::reachable_downstream(&graph, id).contains(&node_id)
                                });

                            if let Some(target_id) = retry_target.filter(|_| next_iter < max_iter) {
                                if let Some(st) = run.node_states.get_mut(&node_id) {
                                    st.status = NodeRunStatus::RevisionRequested;
                                    st.history.push(artifact.clone());
                                    st.output = Some(artifact.clone());
                                    st.review_feedback = Some(feedback_text.clone());
                                }
                                let _ = event_tx.send(RunEvent::NodeCompleted {
                                    run_id: run.id.clone(),
                                    node_id: node_id.clone(),
                                    status: NodeRunStatus::RevisionRequested,
                                    artifact: artifact.clone(),
                                    rendered_prompt: Some(rendered.user_prompt.clone()),
                                });
                                let _ = event_tx.send(RunEvent::CriticRevisionTriggered {
                                    run_id: run.id.clone(),
                                    critic_node_id: node_id.clone(),
                                    target_node_id: target_id.clone(),
                                    iteration: next_iter,
                                    feedback: format!(
                                        "审稿评分 {:.1} 未达标，第 {} 轮自动打回修订：\n{}",
                                        score, next_iter, feedback_text
                                    ),
                                });
                                if let Some(target_st) = run.node_states.get_mut(&target_id) {
                                    target_st.review_feedback = Some(feedback_text);
                                }
                                // Re-queue ONLY the revision path from target_id downstream!
                                let loop_nodes = Self::reachable_downstream(&graph, &target_id);
                                for ln in &loop_nodes {
                                    completed_in_pass.remove(ln);
                                    pending.insert(ln.clone());
                                    force_nodes.insert(ln.clone());
                                }
                                run.updated_at = Utc::now();
                                let _ = self.store.save_run(&run);
                                continue;
                            }

                            // No valid retry path (or out of attempts) is never a passing vote.
                            let reason = if next_iter >= max_iter {
                                format!("已达最大迭代次数（{max_iter} 轮）")
                            } else {
                                "没有可用的上游打回目标".to_string()
                            };
                            if let Some(st) = run.node_states.get_mut(&node_id) {
                                st.status = NodeRunStatus::WaitingHuman;
                                st.history.push(artifact.clone());
                                st.output = Some(artifact);
                                st.rendered_prompt = Some(rendered.user_prompt);
                                st.review_feedback = Some(format!(
                                    "审稿未通过，评分 {score:.1}，{reason}。请人工裁决。\n{feedback_text}"
                                ));
                            }
                            self.pause(&mut run, &node_id, &pending, &event_tx)?;
                            return Ok(run);
                        }

                        if let Some(st) = run.node_states.get_mut(&node_id) {
                            st.status = status.clone();
                            st.history.push(artifact.clone());
                            st.output = Some(artifact.clone());
                            st.rendered_prompt = Some(rendered.user_prompt.clone());
                        }
                        run.updated_at = Utc::now();
                        let _ = self.store.save_run(&run);
                        let _ = event_tx.send(RunEvent::NodeCompleted {
                            run_id: run.id.clone(),
                            node_id: node_id.clone(),
                            status,
                            artifact,
                            rendered_prompt: Some(rendered.user_prompt),
                        });
                        pending.remove(&node_id);
                        completed_in_pass.insert(node_id);
                    }
                    Err(e) => {
                        self.mark_node_failed(&mut run, &node_id, &e.to_string(), &event_tx);
                        return Ok(run);
                    }
                }
                continue;
            }

            // 3. Pause cleanly at Human-in-the-Loop checkpoint once all upstream parallel branches finished.
            if let Some(node_id) = hitl_ready.first().cloned() {
                let (direct_parent_ids, upstream_artifacts) =
                    node_inputs(&node_id, &parent_edges, &node_map, &run);

                let draft = combine_parent_text(&direct_parent_ids, &upstream_artifacts);
                let next_iter = run
                    .node_states
                    .get(&node_id)
                    .map(|s| s.iteration + 1)
                    .unwrap_or(1);

                let mut structured = serde_json::Map::new();
                if let Some(mut git_diff) =
                    find_upstream_pending_git_sandbox(&direct_parent_ids, &upstream_artifacts)
                {
                    if let Err(err) = git_worktree::capture_worktree_diff(&mut git_diff).await {
                        self.mark_node_failed(&mut run, &node_id, &err.to_string(), &event_tx);
                        return Ok(run);
                    }
                    structured.insert("git_sandbox".into(), serde_json::to_value(&git_diff)?);
                }
                let structured_data = if structured.is_empty() {
                    None
                } else {
                    Some(Value::Object(structured))
                };

                if let Some(st) = run.node_states.get_mut(&node_id) {
                    st.status = NodeRunStatus::WaitingHuman;
                    st.iteration = next_iter;
                    st.output = Some(Artifact {
                        node_id: node_id.clone(),
                        content: draft.clone(),
                        structured_data,
                        cache_key: String::new(),
                        provider_used: None,
                        model_used: None,
                        usage: UsageStats::default(),
                        iteration: next_iter,
                        created_at: Utc::now(),
                    });
                }
                self.pause(&mut run, &node_id, &pending, &event_tx)?;
                return Ok(run);
            }
        }

        run.status = RunStatus::Completed;
        run.updated_at = Utc::now();
        let _ = self.store.save_run(&run);
        let _ = event_tx.send(RunEvent::RunCompleted {
            run_id: run.id.clone(),
            status: RunStatus::Completed,
            total_cost_usd: run.total_cost_usd,
            total_tokens: run.total_tokens,
        });

        Ok(run)
    }

    fn pause_for_budget(
        &self,
        run: &mut WorkflowRun,
        node_id: &str,
        budget_cap_usd: f64,
        pending: &HashSet<String>,
        event_tx: &broadcast::Sender<RunEvent>,
    ) -> Result<()> {
        let spent = run.total_cost_usd;
        let instructions = format!(
            "单次运行预算熔断已触发：已花费 ${spent:.4}，达到上限 ${budget_cap_usd:.2}。已挂起转为人工审核确认，可提高预算放行继续或拒绝停止。"
        );
        if let Some(st) = run.node_states.get_mut(node_id) {
            st.status = NodeRunStatus::WaitingHuman;
            // Keep any pending revision feedback intact for the resumed prompt.
            // The checkpoint UI reads instructions from the artifact below.
            st.output = Some(Artifact {
                node_id: node_id.to_string(),
                content: instructions.clone(),
                structured_data: Some(json!({
                    "budget_exceeded": true,
                    "spent_usd": spent,
                    "budget_cap_usd": budget_cap_usd,
                    "instructions": instructions,
                })),
                cache_key: String::new(),
                provider_used: Some("baton-guard".into()),
                model_used: Some("budget-cap".into()),
                usage: UsageStats::default(),
                iteration: st.iteration,
                created_at: Utc::now(),
            });
        }
        self.pause(run, node_id, pending, event_tx)
    }

    fn pause(
        &self,
        run: &mut WorkflowRun,
        node_id: &str,
        pending: &HashSet<String>,
        event_tx: &broadcast::Sender<RunEvent>,
    ) -> Result<()> {
        run.status = RunStatus::WaitingHuman;
        let mut remaining: Vec<_> = pending.iter().cloned().collect();
        remaining.sort();
        run.pending_node_ids = Some(remaining);
        run.updated_at = Utc::now();
        self.store.save_run(run)?;
        let draft = run.node_states[node_id].output.as_ref()
            .map(|a| a.content.clone()).unwrap_or_default();
        let _ = event_tx.send(RunEvent::HumanInputRequired {
            run_id: run.id.clone(),
            node_id: node_id.to_string(),
            instructions: review_instructions(run, node_id),
            draft_content: draft,
        });
        Ok(())
    }

    /// Resume a run directly (used by CLI integrations and nested workflows).
    pub async fn resume_hitl(
        &self,
        graph: WorkflowGraph,
        providers: HashMap<String, ProviderConfig>,
        run_id: &str,
        resume: HitlResumeRequest,
        event_tx: broadcast::Sender<RunEvent>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<WorkflowRun> {
        self.resume_checkpoint(graph, providers, run_id, resume, event_tx, cancel_rx, false).await
    }

    /// The server has atomically moved this run to Running before dispatching the task.
    pub async fn resume_hitl_preclaimed(
        &self,
        graph: WorkflowGraph,
        providers: HashMap<String, ProviderConfig>,
        run_id: &str,
        resume: HitlResumeRequest,
        event_tx: broadcast::Sender<RunEvent>,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<WorkflowRun> {
        self.resume_checkpoint(graph, providers, run_id, resume, event_tx, cancel_rx, true).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn resume_checkpoint(
        &self,
        graph: WorkflowGraph,
        providers: HashMap<String, ProviderConfig>,
        run_id: &str,
        resume: HitlResumeRequest,
        event_tx: broadcast::Sender<RunEvent>,
        cancel_rx: watch::Receiver<bool>,
        preclaimed: bool,
    ) -> Result<WorkflowRun> {
        let mut run = self.store.load_run(run_id)?
            .ok_or_else(|| anyhow!("Run '{run_id}' not found"))?;
        let expected = if preclaimed { RunStatus::Running } else { RunStatus::WaitingHuman };
        let node_id = resume.node_id.clone();
        if run.workflow_id != graph.id || run.status != expected ||
            !run.node_states.get(&node_id).is_some_and(|n| n.status == NodeRunStatus::WaitingHuman)
        {
            return Err(anyhow!("Run '{run_id}' is not waiting for node '{node_id}'"));
        }
        validate_handoff(&run, &resume)?;
        let mut graph = run.workflow_snapshot.clone().unwrap_or(graph);
        let node = graph.nodes.iter().find(|n| n.id == node_id)
            .ok_or_else(|| anyhow!("Checkpoint '{node_id}' not in workflow"))?.clone();
        // Old records did not persist the pending set. Reconstruct it from unfinished states.
        let mut targets: HashSet<String> = run.pending_node_ids.take()
            .map(|ids| ids.into_iter().collect())
            .unwrap_or_else(|| run.node_states.values().filter(|st| matches!(st.status,
                NodeRunStatus::Pending | NodeRunStatus::Running | NodeRunStatus::RevisionRequested
            )).map(|st| st.node_id.clone()).collect());
        targets.remove(&node_id);
        let state = run.node_states[&node_id].clone();
        let previous_data = state
            .output
            .as_ref()
            .and_then(|a| a.structured_data.as_ref())
            .and_then(Value::as_object)
            .cloned()
            .unwrap_or_default();
        let is_budget_pause = previous_data.get("budget_exceeded") == Some(&Value::Bool(true));

        let mut approved_feedback: Option<String> = None;

        let completion = if node.kind == NodeKind::Subflow
            && (!is_budget_pause || previous_data.contains_key("subflow_run_id"))
        {
            let previous = state.output.as_ref().ok_or_else(|| anyhow!("Missing subflow state"))?;
            let meta = previous.structured_data.as_ref().ok_or_else(|| anyhow!("Missing subflow metadata"))?;
            let child_id = meta["subflow_run_id"].as_str().ok_or_else(|| anyhow!("Missing nested run ID"))?;
            let child = self.store.load_run(child_id)?.ok_or_else(|| anyhow!("Nested run not found"))?;
            if child.parent_run_id.as_deref() != Some(run_id) {
                return Err(anyhow!("Mismatched nested run"));
            }
            let child_graph = child.workflow_snapshot.ok_or_else(|| anyhow!("Missing nested workflow snapshot"))?;
            let mut decision = resume;
            decision.node_id = meta["waiting_node_id"].as_str()
                .ok_or_else(|| anyhow!("Missing nested checkpoint ID"))?.into();
            let (tx, _) = broadcast::channel(32);
            let finished = Box::pin(self.resume_hitl(
                child_graph.clone(), providers.clone(), child_id, decision, tx, cancel_rx.clone()
            )).await?;
            if finished.status == RunStatus::Cancelled {
                // The child already discarded the worktree mirrored on its parent.
                if let Some(path) = meta["git_sandbox"]["worktree_path"].as_str() {
                    mark_worktree_status_in_run(&mut run, path, "discarded");
                }
                discard_all_pending_worktrees(&mut run).await;
                return Ok(self.mark_run_cancelled(&mut run, &event_tx));
            }
            let (artifact, status, _) = match subflow_result(&node, &child_graph, &finished,
                &previous.cache_key, state.iteration)
            {
                Ok(result) => result,
                Err(err) => {
                    self.mark_node_failed(&mut run, &node_id, &err.to_string(), &event_tx);
                    return Ok(run);
                }
            };
            // The parent accounted for all child work through the previous pause.
            let tokens = artifact.usage.total_tokens.saturating_sub(previous.usage.total_tokens);
            let cost = (artifact.usage.estimated_cost_usd - previous.usage.estimated_cost_usd).max(0.0);
            run.total_tokens += tokens;
            run.total_cost_usd += cost;
            if let Some(totals) = artifact.model_used.as_ref().and_then(|m| run.per_model_usage.get_mut(m)) {
                totals.total_tokens += tokens as u64;
                totals.estimated_cost_usd += cost;
            }
            if status == NodeRunStatus::WaitingHuman {
                let st = run.node_states.get_mut(&node_id).unwrap();
                st.output = Some(artifact.clone());
                st.history.push(artifact);
                targets.insert(node_id.clone());
                self.pause(&mut run, &node_id, &targets, &event_tx)?;
                return Ok(run);
            }
            Some(artifact)
        } else {
            match resume.action {
                HitlAction::Approve if is_budget_pause => {
                    // User approved increasing budget cap: raise limit on snapshot and re-run this node.
                    let bump = resume
                        .budget_increase_usd
                        .filter(|v| v.is_finite() && *v > 0.0)
                        .unwrap_or_else(|| graph.max_budget_usd.max(1.0));
                    graph.max_budget_usd = (run.total_cost_usd + bump).max(graph.max_budget_usd + bump);
                    run.workflow_snapshot = Some(graph.clone());
                    targets.insert(node_id.clone());
                    None
                }
                HitlAction::Approve => {
                    let previous = state.output.as_ref();
                    let mut data = previous_data;
                    if data.get("desktop_handoff") == Some(&Value::Bool(true)) {
                        data.remove("desktop_handoff");
                        data.remove("instructions");
                    }
                    if let Some(mut git_diff) = data
                        .get("git_sandbox")
                        .and_then(|v| serde_json::from_value::<GitSandboxDiff>(v.clone()).ok())
                        .filter(|d| d.status == "pending")
                    {
                        let apply_summary = git_worktree::apply_worktree_changes(&git_diff).await?;
                        git_diff.status = "applied".into();
                        data.insert("git_sandbox".into(), serde_json::to_value(&git_diff)?);
                        data.insert("git_apply_summary".into(), json!(apply_summary));
                        mark_worktree_status_in_run(&mut run, &git_diff.worktree_path, "applied");
                    }
                    if let Some(fb) = resume.feedback.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
                        data.insert("human_feedback".into(), json!(fb));
                        approved_feedback = Some(fb.to_string());
                    }
                    data.insert("human_approved".into(), json!(true));
                    Some(Artifact {
                        node_id: node_id.clone(),
                        content: resume.edited_content.unwrap_or_else(||
                            previous.map(|a| a.content.clone()).unwrap_or_default()),
                        structured_data: Some(Value::Object(data)),
                        cache_key: uuid::Uuid::new_v4().to_string(),
                        provider_used: Some("human".into()),
                        model_used: Some("human-checkpoint".into()),
                        usage: UsageStats::default(),
                        iteration: state.iteration,
                        created_at: Utc::now(),
                    })
                }
                HitlAction::RejectAndRevise => {
                    let target_id = resume.reject_to_node_id.or_else(|| {
                        graph.edges.iter().find(|e| !e.is_feedback && e.target == node_id
                            && run.node_states.get(&e.source).is_some_and(|s| s.output.is_some()))
                            .map(|e| e.source.clone())
                    }).ok_or_else(|| anyhow!("No upstream node found to reject back to"))?;
                    let path = Self::reachable_downstream(&graph, &target_id);
                    if target_id == node_id || !path.contains(&node_id) {
                        return Err(anyhow!("Cannot revise a node outside the upstream path"));
                    }
                    let target = run.node_states.get_mut(&target_id)
                        .filter(|st| st.output.is_some())
                        .ok_or_else(|| anyhow!("Missing or inactive revision target"))?;
                    target.review_feedback = Some(resume.feedback
                        .unwrap_or_else(|| "人工审阅要求修订此节点输出".into()));
                    // Keep the pending diff available if the revision request is invalid.
                    if let Some(git_diff) = previous_data
                        .get("git_sandbox")
                        .and_then(|v| serde_json::from_value::<GitSandboxDiff>(v.clone()).ok())
                        .filter(|d| d.status == "pending")
                    {
                        git_worktree::discard_worktree(&git_diff).await?;
                        mark_worktree_status_in_run(&mut run, &git_diff.worktree_path, "discarded");
                    }
                    targets.extend(path);
                    None
                }
                HitlAction::RejectAndDiscard => {
                    discard_all_pending_worktrees(&mut run).await;
                    if let Some(st) = run.node_states.get_mut(&node_id) {
                        st.review_feedback = resume.feedback.clone().or_else(|| {
                            Some("人工审核拒绝并已回滚清理沙盒工作区".into())
                        });
                    }
                    return Ok(self.mark_run_cancelled(&mut run, &event_tx));
                }
            }
        };

        if let Some(artifact) = completion {
            let st = run.node_states.get_mut(&node_id).unwrap();
            st.status = NodeRunStatus::Passed;
            if approved_feedback.is_some() {
                st.review_feedback = approved_feedback;
            }
            st.history.push(artifact.clone());
            st.output = Some(artifact.clone());
            let _ = event_tx.send(RunEvent::NodeCompleted {
                run_id: run.id.clone(),
                node_id,
                status: NodeRunStatus::Passed,
                artifact,
                rendered_prompt: st.rendered_prompt.clone(),
            });
        }
        for id in &targets {
            if let Some(st) = run.node_states.get_mut(id) {
                st.status = NodeRunStatus::Pending;
                st.output = None;
                st.error = None;
            }
        }
        run.status = RunStatus::Running;
        run.updated_at = Utc::now();
        self.store.save_run(&run)?;
        let req = StartRunRequest { force_rerun: true, ..Default::default() };
        self.execute_run_cancellable(graph, providers, run, targets, req, event_tx, cancel_rx).await
    }

    #[allow(clippy::too_many_arguments)]
    async fn execute_single_node(
        &self,
        node: &WorkflowNode,
        providers: &HashMap<String, ProviderConfig>,
        upstream_artifacts: &HashMap<String, Artifact>,
        direct_parent_ids: &[String],
        system_prompt: &str,
        user_prompt: &str,
        cache_key: &str,
        iteration: u32,
        input_overrides: &HashMap<String, String>,
        run_id: &str,
        event_tx: &broadcast::Sender<RunEvent>,
        force_rerun: bool,
        allow_nonzero_exit: bool,
        cancel_rx: watch::Receiver<bool>,
    ) -> Result<(Artifact, NodeRunStatus, Option<String>)> {
        match node.kind {
            NodeKind::Input => {
                let mut text = input_overrides
                    .get(&node.id)
                    .cloned()
                    .unwrap_or_else(|| node.config.input_text.clone());
                let mut image_entries = Vec::new();
                for att in &node.config.attachments {
                    if att.kind == AttachmentKind::Image {
                        if let Some(b64) = &att.base64_data {
                            image_entries.push(json!({
                                "name": att.name,
                                "mime_type": if att.mime_type.is_empty() { "image/png" } else { &att.mime_type },
                                "base64_data": b64,
                            }));
                        }
                        text.push_str(&format!("\n\n[Attached Image: {} ({})]", att.name, att.mime_type));
                    } else if !att.content_text.trim().is_empty() {
                        text.push_str(&format!(
                            "\n\n=== ATTACHMENT: {} ({:?}) ===\n{}\n=== END ATTACHMENT ===",
                            att.name, att.kind, att.content_text
                        ));
                    }
                }
                let structured = if image_entries.is_empty() && node.config.attachments.is_empty() {
                    None
                } else {
                    Some(json!({
                        "attachment_count": node.config.attachments.len(),
                        "attachments_images": image_entries,
                    }))
                };
                Ok((
                    Artifact {
                        node_id: node.id.clone(),
                        content: text,
                        structured_data: structured,
                        cache_key: cache_key.to_string(),
                        provider_used: None,
                        model_used: None,
                        usage: UsageStats::default(),
                        iteration,
                        created_at: Utc::now(),
                    },
                    NodeRunStatus::Passed,
                    None,
                ))
            }
            NodeKind::PromptTemplate => Ok((
                Artifact {
                    node_id: node.id.clone(),
                    content: user_prompt.to_string(),
                    structured_data: Some(json!({
                        "dialect": node.config.context_dialect,
                        "system_prompt": system_prompt,
                    })),
                    cache_key: cache_key.to_string(),
                    provider_used: Some("prompt-engine".into()),
                    model_used: Some("minijinja".into()),
                    usage: UsageStats::default(),
                    iteration,
                    created_at: Utc::now(),
                },
                NodeRunStatus::Passed,
                None,
            )),
            NodeKind::Merge => {
                let items: Vec<(&str, &str)> = direct_parent_ids
                    .iter()
                    .filter_map(|id| {
                        upstream_artifacts
                            .get(id)
                            .map(|a| (id.as_str(), a.content.as_str()))
                    })
                    .collect();
                let merged = if !node.config.user_template.trim().is_empty() {
                    user_prompt.to_string()
                } else {
                    format_upstream_by_dialect(&items, &node.config.context_dialect)
                };
                Ok((
                    Artifact {
                        node_id: node.id.clone(),
                        content: merged,
                        structured_data: Some(json!({ "merged_sources": direct_parent_ids })),
                        cache_key: cache_key.to_string(),
                        provider_used: Some("baton".into()),
                        model_used: Some("artifact-merger".into()),
                        usage: UsageStats::default(),
                        iteration,
                        created_at: Utc::now(),
                    },
                    NodeRunStatus::Passed,
                    None,
                ))
            }
            NodeKind::Router => {
                let primary_parent_art = direct_parent_ids
                    .iter()
                    .find_map(|id| upstream_artifacts.get(id));
                let selected = node
                    .config
                    .routes
                    .iter()
                    .find(|rule| evaluate_route_rule(rule, user_prompt, primary_parent_art))
                    .or_else(|| node.config.routes.first());

                let (handle, label) = match selected {
                    Some(r) => (r.target_handle.clone(), r.label.clone()),
                    None => ("default".into(), "Default Route".into()),
                };

                let mut structured = json!({
                    "selected_handle": handle,
                    "selected_label": label
                });
                if let Some(git_diff) =
                    find_upstream_pending_git_sandbox(direct_parent_ids, upstream_artifacts)
                {
                    structured["git_sandbox"] = serde_json::to_value(git_diff)?;
                }

                let content = format!(
                    "Router selected branch `{label}` (handle: `{handle}`)\n\n---\n{user_prompt}"
                );
                Ok((
                    Artifact {
                        node_id: node.id.clone(),
                        content,
                        structured_data: Some(structured),
                        cache_key: cache_key.to_string(),
                        provider_used: Some("baton".into()),
                        model_used: Some("router".into()),
                        usage: UsageStats::default(),
                        iteration,
                        created_at: Utc::now(),
                    },
                    NodeRunStatus::Passed,
                    Some(handle),
                ))
            }
            NodeKind::CodeSandbox => {
                let input_text = combine_parent_text(direct_parent_ids, upstream_artifacts);
                let resolved_cmd = node
                    .config
                    .sandbox_command
                    .as_deref()
                    .map(baton_providers::secrets::resolve_env_placeholders);
                let resolved_workdir = node
                    .config
                    .sandbox_workdir
                    .as_deref()
                    .map(baton_providers::secrets::resolve_env_placeholders);

                let mut active_git_sandbox =
                    find_upstream_pending_git_sandbox(direct_parent_ids, upstream_artifacts);
                let created_here = active_git_sandbox.is_none() && node.config.git_sandbox_enabled;
                if created_here {
                    let repo = node
                        .config
                        .git_repo_path
                        .as_deref()
                        .or(resolved_workdir.as_deref())
                        .map(baton_providers::secrets::resolve_env_placeholders)
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            anyhow!("开启 Git Worktree 沙盒需要配置本地 Git 仓库路径")
                        })?;
                    active_git_sandbox = Some(
                        git_worktree::prepare_worktree(
                            &repo,
                            node.config.git_base_branch.as_deref(),
                            run_id,
                            &node.id,
                            iteration,
                        )
                        .await?,
                    );
                }
                let result = async {
                    let workdir = match active_git_sandbox.as_ref() {
                        Some(diff) => Some(git_worktree::resolve_workdir(diff, resolved_workdir.as_deref())?),
                        None => resolved_workdir,
                    };
                    let res = run_sandbox_extended(
                        &node.config.sandbox_mode,
                        &input_text,
                        &node.config.code_template,
                        resolved_cmd.as_deref(),
                        workdir.as_deref(),
                        node.config.timeout_secs.unwrap_or(20),
                    ).await?;
                    if !res.passed && !allow_nonzero_exit {
                        return Err(anyhow!(res.summary));
                    }
                    Ok(res)
                }.await;
                let res = finish_sandbox_step(active_git_sandbox.as_mut(), created_here, result).await?;
                let mut structured = serde_json::to_value(&res)?;
                if let Some(diff) = active_git_sandbox {
                    if let Some(obj) = structured.as_object_mut() {
                        obj.insert("git_sandbox".into(), serde_json::to_value(&diff)?);
                    }
                }
                let artifact = Artifact {
                    node_id: node.id.clone(),
                    content: res.summary.clone(),
                    structured_data: Some(structured),
                    cache_key: cache_key.to_string(),
                    provider_used: Some("baton-sandbox".into()),
                    model_used: Some(format!("{:?}", node.config.sandbox_mode)),
                    usage: UsageStats {
                        latency_ms: res.duration_ms,
                        ..Default::default()
                    },
                    iteration,
                    created_at: Utc::now(),
                };
                Ok((artifact, NodeRunStatus::Passed, None))
            }
            NodeKind::ToolCall => {
                let input_text = combine_parent_text(direct_parent_ids, upstream_artifacts);
                let resolved_endpoint = node
                    .config
                    .tool_endpoint
                    .as_deref()
                    .map(baton_providers::secrets::resolve_env_placeholders);
                let resolved_args = node
                    .config
                    .tool_args_json
                    .as_deref()
                    .map(baton_providers::secrets::resolve_env_placeholders);
                let resolved_mcp_cmd = node
                    .config
                    .mcp_command
                    .as_deref()
                    .map(baton_providers::secrets::resolve_env_placeholders);
                let resolved_mcp_args: Vec<String> = node
                    .config
                    .mcp_args
                    .iter()
                    .map(|a| baton_providers::secrets::resolve_env_placeholders(a))
                    .collect();
                let res = run_tool_call(
                    &node.config.tool_mode,
                    &input_text,
                    resolved_endpoint.as_deref(),
                    node.config.tool_method.as_deref(),
                    resolved_args.as_deref(),
                    resolved_mcp_cmd.as_deref(),
                    &resolved_mcp_args,
                    node.config.mcp_tool_name.as_deref(),
                    node.config.timeout_secs.unwrap_or(25),
                )
                .await?;
                let artifact = Artifact {
                    node_id: node.id.clone(),
                    content: res.summary.clone(),
                    structured_data: Some(serde_json::to_value(&res)?),
                    cache_key: cache_key.to_string(),
                    provider_used: Some("baton-tool".into()),
                    model_used: Some(format!("{:?}", node.config.tool_mode)),
                    usage: UsageStats {
                        latency_ms: res.duration_ms,
                        ..Default::default()
                    },
                    iteration,
                    created_at: Utc::now(),
                };
                if !res.passed && !allow_nonzero_exit {
                    return Err(anyhow!(res.summary));
                }
                Ok((artifact, NodeRunStatus::Passed, None))
            }
            NodeKind::ModelArena => {
                let images = collect_upstream_images(upstream_artifacts);
                let candidates: Vec<ArenaCandidate> = if node.config.arena_candidates.is_empty() {
                    vec![
                        ArenaCandidate {
                            label: "A · Claude Opus 5.6".into(),
                            provider_id: "mock-demo".into(),
                            model: "claude-opus-5.6-demo".into(),
                            temperature: node.config.temperature,
                        },
                        ArenaCandidate {
                            label: "B · GPT-6.3 Astra".into(),
                            provider_id: "mock-demo".into(),
                            model: "gpt-6.3-astra-demo".into(),
                            temperature: node.config.temperature,
                        },
                        ArenaCandidate {
                            label: "C · Gemini Neon".into(),
                            provider_id: "mock-demo".into(),
                            model: "gemini-neon-demo".into(),
                            temperature: node.config.temperature,
                        },
                    ]
                } else {
                    node.config.arena_candidates.clone()
                };

                let mut join = JoinSet::new();
                for (idx, cand) in candidates.into_iter().enumerate() {
                    let gw = self.gateway.clone();
                    let prov = providers
                        .get(&cand.provider_id)
                        .filter(|p| p.enabled)
                        .cloned();
                    let sys = system_prompt.to_string();
                    let usr = user_prompt.to_string();
                    let hint = format!("{} {} {}", node.domain_tag, node.label, cand.model);
                    let imgs = images.clone();
                    join.spawn(async move {
                        let Some(provider) = prov else {
                            return (
                                idx,
                                cand,
                                Err(anyhow!("Provider not found")),
                            );
                        };
                        let req = CompletionRequest {
                            model: cand.model.clone(),
                            system_prompt: sys,
                            user_prompt: usr,
                            temperature: cand.temperature,
                            max_tokens: None,
                            domain_hint: hint,
                            iteration,
                            images: imgs,
                            workdir: None,
                        };
                        let res = gw.complete_with_fallback(&provider, &req, None, None).await;
                        (idx, cand, res)
                    });
                }

                let mut ordered = Vec::new();
                while let Some(joined) = join.join_next().await {
                    if let Ok(item) = joined {
                        ordered.push(item);
                    }
                }
                ordered.sort_by_key(|(idx, _, _)| *idx);

                let mut total_usage = UsageStats::default();
                let mut arena_results = Vec::new();
                let mut first_success_content = String::new();
                let mut first_success_label = String::new();

                for (_idx, cand, res) in &ordered {
                    match res {
                        Ok(resp) => {
                            total_usage.prompt_tokens += resp.usage.prompt_tokens;
                            total_usage.completion_tokens += resp.usage.completion_tokens;
                            total_usage.total_tokens += resp.usage.total_tokens;
                            total_usage.estimated_cost_usd += resp.usage.estimated_cost_usd;
                            total_usage.latency_ms = total_usage.latency_ms.max(resp.usage.latency_ms);
                            if first_success_content.is_empty() {
                                first_success_content = resp.content.clone();
                                first_success_label = cand.label.clone();
                            }
                            arena_results.push(json!({
                                "label": cand.label,
                                "provider_id": resp.provider_id,
                                "model": resp.model,
                                "content": resp.content,
                                "usage": resp.usage,
                                "error": Value::Null,
                            }));
                        }
                        Err(e) => {
                            arena_results.push(json!({
                                "label": cand.label,
                                "provider_id": cand.provider_id,
                                "model": cand.model,
                                "content": "",
                                "usage": UsageStats::default(),
                                "error": e.to_string(),
                            }));
                        }
                    }
                }

                if first_success_content.is_empty() {
                    return Err(anyhow!("All ModelArena candidates failed"));
                }

                let (final_content, final_status, winner_note) = match node.config.arena_mode {
                    ArenaMode::ManualSelect => {
                        (first_success_content.clone(), NodeRunStatus::WaitingHuman, first_success_label)
                    }
                    ArenaMode::AutoJudge | ArenaMode::SynthesizeBest => {
                        let judge_prov_id = node
                            .config
                            .arena_judge_provider_id
                            .as_deref()
                            .unwrap_or("mock-demo");
                        if let Some(judge_prov) = providers.get(judge_prov_id).filter(|p| p.kind != baton_schema::ProviderKind::Mock) {
                            let judge_model = node
                                .config
                                .arena_judge_model
                                .clone()
                                .or_else(|| judge_prov.default_models.first().cloned())
                                .unwrap_or_else(|| "claude-opus-5.6".into());
                            let bundle: String = arena_results
                                .iter()
                                .map(|r| format!("### Candidate: {} ({})\n{}\n", r["label"].as_str().unwrap_or(""), r["model"].as_str().unwrap_or(""), r["content"].as_str().unwrap_or("")))
                                .collect::<Vec<_>>()
                                .join("\n---\n");
                            let judge_sys = if node.config.arena_mode == ArenaMode::SynthesizeBest {
                                "You are a Principal Multi-Model Synthesizer. Combine the strongest parts of every candidate into one authoritative, superior output."
                            } else {
                                "You are a Principal Judge. Pick the strongest candidate and output its refined final answer cleanly."
                            };
                            let jreq = CompletionRequest {
                                model: judge_model,
                                system_prompt: judge_sys.into(),
                                user_prompt: bundle,
                                temperature: Some(0.2),
                                max_tokens: node.config.max_tokens,
                                domain_hint: node.domain_tag.clone(),
                                iteration,
                                images: vec![],
                                workdir: None,
                            };
                            {
                                let jresp = self.gateway.complete_with_fallback(judge_prov, &jreq, None, None).await?;
                                total_usage.prompt_tokens += jresp.usage.prompt_tokens;
                                total_usage.completion_tokens += jresp.usage.completion_tokens;
                                total_usage.total_tokens += jresp.usage.total_tokens;
                                total_usage.estimated_cost_usd += jresp.usage.estimated_cost_usd;
                                (jresp.content, NodeRunStatus::Passed, format!("Judge ({})", jresp.model))
                            }
                        } else {
                            // Deterministic synthesis/pick for Mock Demo
                            let mut combined = format!(
                                "## A/B 竞技场自动裁决 ({:?} · 胜出基准: {})\n\n{}",
                                node.config.arena_mode, first_success_label, first_success_content
                            );
                            if node.config.arena_mode == ArenaMode::SynthesizeBest && arena_results.len() > 1 {
                                combined.push_str("\n\n---\n### 多模型交叉融合摘要\n");
                                for r in &arena_results {
                                    combined.push_str(&format!(
                                        "- **{}** (`{}`): {} tokens, {}ms\n",
                                        r["label"].as_str().unwrap_or(""),
                                        r["model"].as_str().unwrap_or(""),
                                        r["usage"]["total_tokens"].as_u64().unwrap_or(0),
                                        r["usage"]["latency_ms"].as_u64().unwrap_or(0),
                                    ));
                                }
                            }
                            (combined, NodeRunStatus::Passed, first_success_label)
                        }
                    }
                };

                Ok((
                    Artifact {
                        node_id: node.id.clone(),
                        content: final_content,
                        structured_data: Some(json!({
                            "arena_mode": node.config.arena_mode,
                            "winner": winner_note,
                            "arena_results": arena_results,
                        })),
                        cache_key: cache_key.to_string(),
                        provider_used: Some("model-arena".into()),
                        model_used: Some(format!("arena({} models)", arena_results.len())),
                        usage: total_usage,
                        iteration,
                        created_at: Utc::now(),
                    },
                    final_status,
                    None,
                ))
            }
            NodeKind::Subflow => {
                let mut sub_graph = if let Some(inline) = &node.config.subflow_inline_graph {
                    (**inline).clone()
                } else if let Some(wf_id) = node.config.subflow_workflow_id.as_deref().filter(|s| !s.trim().is_empty()) {
                    self.store
                        .load_workflow(wf_id)?
                        .ok_or_else(|| anyhow!("Subflow target workflow '{wf_id}' not found"))?
                } else {
                    return Err(anyhow!("Subflow node '{}' has neither subflow_workflow_id nor subflow_inline_graph configured", node.label));
                };

                let upstream_text = if !user_prompt.trim().is_empty() {
                    user_prompt.to_string()
                } else {
                    combine_parent_text(direct_parent_ids, upstream_artifacts)
                };

                let mut ancestor = Some(run_id.to_string());
                let mut seen = HashSet::new();
                while let Some(id) = ancestor {
                    let parent = self.store.load_run(&id)?.ok_or_else(|| anyhow!("Parent run not found"))?;
                    if parent.workflow_id == sub_graph.id || !seen.insert(id) {
                        return Err(anyhow!("Recursive subflow reference to '{}'", sub_graph.id));
                    }
                    ancestor = parent.parent_run_id;
                }
                let mut sub_req = StartRunRequest { force_rerun, ..Default::default() };
                let injected = prepare_child_inputs(
                    node, &mut sub_graph, &mut sub_req, upstream_artifacts,
                    direct_parent_ids, &upstream_text,
                )?;
                let (mut child, mut targets) =
                    self.prepare_snapshot(&sub_graph, &sub_req, Some(run_id.to_string()))?;
                for (id, output) in injected {
                    targets.remove(&id);
                    let st = child.node_states.get_mut(&id).unwrap();
                    st.status = if output.is_some() { NodeRunStatus::Passed } else { NodeRunStatus::Skipped };
                    st.output = output;
                }
                let (sub_tx, _) = broadcast::channel(128);
                let finished = self.clone().execute_run_boxed(
                    sub_graph.clone(), providers.clone(), child, targets, sub_req, sub_tx, cancel_rx,
                ).await?;
                subflow_result(node, &sub_graph, &finished, cache_key, iteration)
            }
            NodeKind::LlmExpert | NodeKind::CriticGate => {
                let provider_id = node
                    .config
                    .provider_id
                    .as_deref()
                    .unwrap_or("mock-demo");
                let provider = providers
                    .get(provider_id)
                    .filter(|p| p.enabled)
                    .ok_or_else(|| anyhow!("Provider '{provider_id}' missing or disabled"))?;

                let model = node
                    .config
                    .model
                    .clone()
                    .filter(|m| !m.trim().is_empty())
                    .or_else(|| provider.default_models.first().cloned())
                    .unwrap_or_else(|| "mock-expert".into());

                let fallback = match (
                    node.config.fallback_provider_id.as_deref(),
                    node.config.fallback_model.as_deref(),
                ) {
                    (Some(fp_id), Some(fm)) if !fp_id.is_empty() && !fm.is_empty() => {
                        providers.get(fp_id).filter(|p| p.enabled).map(|fp| (fp, fm))
                    }
                    _ => None,
                };

                let (delta_tx, mut delta_rx) = mpsc::unbounded_channel::<String>();
                let ev_tx = event_tx.clone();
                let rid = run_id.to_string();
                let nid = node.id.clone();
                let forward_task = tokio::spawn(async move {
                    while let Some(delta) = delta_rx.recv().await {
                        let _ = ev_tx.send(RunEvent::NodeTokenDelta {
                            run_id: rid.clone(),
                            node_id: nid.clone(),
                            delta,
                        });
                    }
                });

                let mut active_git_sandbox = if node.config.git_sandbox_enabled {
                    find_upstream_pending_git_sandbox(direct_parent_ids, upstream_artifacts)
                } else {
                    None
                };
                let created_here = node.config.git_sandbox_enabled && active_git_sandbox.is_none();
                if created_here {
                    let repo = node
                        .config
                        .git_repo_path
                        .as_deref()
                        .map(baton_providers::secrets::resolve_env_placeholders)
                        .filter(|s| !s.trim().is_empty())
                        .ok_or_else(|| {
                            anyhow!("开启 Git Worktree 沙盒保护需要填写本地 Git 仓库路径（可使用 ${{WORKSPACE}}）")
                        })?;
                    active_git_sandbox = Some(git_worktree::prepare_worktree(
                        &repo, node.config.git_base_branch.as_deref(), run_id, &node.id, iteration,
                    ).await?);
                }

                let images = collect_upstream_images(upstream_artifacts);
                let mut domain_hint = format!("{} {}", node.domain_tag, node.label);
                if node.kind == NodeKind::CriticGate {
                    domain_hint.insert_str(0, "critic ");
                }
                let req = CompletionRequest {
                    model: model.clone(),
                    system_prompt: system_prompt.to_string(),
                    user_prompt: user_prompt.to_string(),
                    temperature: node.config.temperature,
                    max_tokens: node.config.max_tokens,
                    domain_hint,
                    iteration,
                    images,
                    workdir: active_git_sandbox
                        .as_ref()
                        .map(|d| std::path::PathBuf::from(&d.worktree_path)),
                };

                let response = self
                    .gateway
                    .complete_with_fallback(provider, &req, fallback, Some(delta_tx))
                    .await;
                let _ = forward_task.await;
                let resp = finish_sandbox_step(active_git_sandbox.as_mut(), created_here, response).await?;

                // A desktop application provides a handoff receipt, not a completion.
                // Keep the draft empty until a human supplies the actual output.
                let handoff = providers.get(&resp.provider_id)
                    .is_some_and(|p| p.kind == baton_schema::ProviderKind::AgentDesktop);
                let mut structured_data = if handoff {
                    Some(json!({ "desktop_handoff": true, "instructions": resp.content }))
                } else {
                    extract_json_object(&resp.content)
                };
                if let Some(diff) = active_git_sandbox {
                    let mut map = structured_data
                        .take()
                        .and_then(|v| v.as_object().cloned())
                        .unwrap_or_default();
                    map.insert("git_sandbox".into(), serde_json::to_value(&diff)?);
                    structured_data = Some(Value::Object(map));
                }
                Ok((
                    Artifact {
                        node_id: node.id.clone(),
                        content: if handoff { String::new() } else { resp.content },
                        structured_data,
                        cache_key: cache_key.to_string(),
                        provider_used: Some(resp.provider_id),
                        model_used: Some(resp.model),
                        usage: resp.usage,
                        iteration,
                        created_at: Utc::now(),
                    },
                    if handoff { NodeRunStatus::WaitingHuman } else { NodeRunStatus::Passed },
                    None,
                ))
            }
            NodeKind::HumanCheckpoint => unreachable!("handled before execution"),
        }
    }

    fn mark_node_failed(
        &self,
        run: &mut WorkflowRun,
        node_id: &str,
        error: &str,
        event_tx: &broadcast::Sender<RunEvent>,
    ) {
        if let Some(st) = run.node_states.get_mut(node_id) {
            st.status = NodeRunStatus::Failed;
            st.error = Some(error.to_string());
        }
        run.status = RunStatus::Failed;
        run.updated_at = Utc::now();
        let _ = self.store.save_run(run);
        let _ = event_tx.send(RunEvent::NodeFailed {
            run_id: run.id.clone(),
            node_id: node_id.to_string(),
            error: error.to_string(),
        });
        let _ = event_tx.send(RunEvent::RunCompleted {
            run_id: run.id.clone(),
            status: RunStatus::Failed,
            total_cost_usd: run.total_cost_usd,
            total_tokens: run.total_tokens,
        });
    }

    fn mark_run_cancelled(
        &self,
        run: &mut WorkflowRun,
        event_tx: &broadcast::Sender<RunEvent>,
    ) -> WorkflowRun {
        run.pending_node_ids = None;
        run.progress_total = Some(
            run.node_states
                .values()
                .filter(|st| st.status != NodeRunStatus::Idle)
                .count(),
        );
        for st in run.node_states.values_mut() {
            if matches!(st.status, NodeRunStatus::Running | NodeRunStatus::Pending | NodeRunStatus::WaitingHuman) {
                st.status = NodeRunStatus::Idle;
                let _ = event_tx.send(RunEvent::NodeStatusChanged {
                    run_id: run.id.clone(),
                    node_id: st.node_id.clone(),
                    status: NodeRunStatus::Idle,
                    iteration: st.iteration,
                    message: Some("Cancelled by user".into()),
                });
            }
        }
        run.status = RunStatus::Cancelled;
        run.updated_at = Utc::now();
        let _ = self.store.save_run(run);
        let _ = event_tx.send(RunEvent::RunCompleted {
            run_id: run.id.clone(),
            status: RunStatus::Cancelled,
            total_cost_usd: run.total_cost_usd,
            total_tokens: run.total_tokens,
        });
        run.clone()
    }
}

fn may_handoff(node: &WorkflowNode, providers: &HashMap<String, ProviderConfig>) -> bool {
    node.config.provider_id.iter().chain(node.config.fallback_provider_id.iter())
        .any(|id| providers.get(id).is_some_and(|p| p.kind == baton_schema::ProviderKind::AgentDesktop))
}

pub fn validate_handoff(run: &WorkflowRun, decision: &HitlResumeRequest) -> Result<()> {
    let is_handoff = run.node_states.get(&decision.node_id)
        .and_then(|st| st.output.as_ref())
        .and_then(|a| a.structured_data.as_ref())
        .is_some_and(|v| v["desktop_handoff"] == true);
    if is_handoff && decision.action == HitlAction::Approve
        && decision.edited_content.as_deref().is_none_or(|s| s.trim().is_empty())
    {
        return Err(anyhow!("请粘贴桌面端的实际回复后再放行。"));
    }
    Ok(())
}

fn validate_provider_bindings(node: &WorkflowNode, providers: &HashMap<String, ProviderConfig>) -> Result<()> {
    let require = |id: &str| {
        if providers.get(id).is_some_and(|p| p.enabled) {
            Ok(())
        } else {
            Err(anyhow!("Provider '{id}' missing or disabled"))
        }
    };
    match node.kind {
        NodeKind::LlmExpert | NodeKind::CriticGate => {
            if node.kind == NodeKind::CriticGate && may_handoff(node, providers) {
                return Err(anyhow!("自动审稿需要能直接返回评分的接入源。请将桌面端设为上游专家，在回填后进行审稿。"));
            }
            require(node.config.provider_id.as_deref().unwrap_or("mock-demo"))?;
        }
        NodeKind::ModelArena => {
            if node.config.arena_candidates.is_empty() {
                require("mock-demo")?;
            }
            let require_result = |id: &str| -> Result<()> {
                require(id)?;
                if providers[id].kind == baton_schema::ProviderKind::AgentDesktop {
                    return Err(anyhow!("模型对比需要直接返回结果。请将桌面端设为独立专家节点并回填回复。"));
                }
                Ok(())
            };
            for candidate in &node.config.arena_candidates {
                require_result(&candidate.provider_id)?;
            }
            if node.config.arena_mode != ArenaMode::ManualSelect {
                require_result(node.config.arena_judge_provider_id.as_deref().unwrap_or("mock-demo"))?;
            }
        }
        _ => {}
    }
    Ok(())
}

pub fn review_instructions(run: &WorkflowRun, id: &str) -> String {
    let Some(state) = run.node_states.get(id) else { return String::new() };
    if let Some(instructions) = state.output.as_ref().and_then(|a| a.structured_data.as_ref())
        .and_then(|v| v["instructions"].as_str())
    {
        return instructions.to_string();
    }
    let node = run.workflow_snapshot.as_ref().and_then(|g| g.nodes.iter().find(|n| n.id == id));
    match node.map(|n| &n.kind) {
        Some(NodeKind::ModelArena) => "请对比各候选模型的输出，选择胜出方案继续执行。".into(),
        Some(NodeKind::CriticGate) => state.review_feedback.clone().unwrap_or_default(),
        _ => node.map(|n| n.config.hitl_instructions.clone()).filter(|s| !s.trim().is_empty())
            .unwrap_or_else(|| "请审阅中间产物，确认放行或提出意见打回上游重写。".into()),
    }
}

fn edge_active(
    edge: &WorkflowEdge,
    nodes: &HashMap<String, WorkflowNode>,
    run: &WorkflowRun,
) -> bool {
    let Some(state) = run.node_states.get(&edge.source) else { return false };
    if state.status == NodeRunStatus::Skipped {
        return false;
    }
    let meta = state.output.as_ref().and_then(|a| a.structured_data.as_ref());
    let base_active = match nodes.get(&edge.source).map(|n| &n.kind) {
        Some(NodeKind::Router) => match edge.source_handle.as_deref().filter(|h| !h.is_empty()) {
            Some(handle) => meta.and_then(|v| v["selected_handle"].as_str()) == Some(handle),
            None => true,
        },
        Some(NodeKind::Subflow) => !meta.and_then(|v| v["boundary_outputs"].get(&edge.id))
            .is_some_and(Value::is_null),
        _ => true,
    };
    if !base_active {
        return false;
    }
    if let Some(cond) = edge.condition.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        return evaluate_edge_condition(cond, state);
    }
    true
}

fn has_repair_loop(graph: &WorkflowGraph, node: &WorkflowNode) -> bool {
    node.config
        .retry_target_node_id
        .as_deref()
        .is_some_and(|s| !s.trim().is_empty())
        || graph
            .edges
            .iter()
            .any(|e| e.is_feedback && e.source == node.id)
}

fn has_exit_code_downstream(graph: &WorkflowGraph, node_id: &str) -> bool {
    graph.edges.iter().any(|e| {
        if e.is_feedback || e.source != node_id {
            return false;
        }
        if e.condition
            .as_deref()
            .is_some_and(|c| !c.trim().is_empty())
        {
            return true;
        }
        graph.nodes.iter().any(|n| {
            n.id == e.target
                && n.kind == NodeKind::Router
                && n.config
                    .routes
                    .iter()
                    .any(|r| r.condition_kind == RouteConditionKind::ExitCode)
        })
    })
}

/// A failed step may discard only the worktree it created. Inherited changes
/// still belong to an upstream node and must survive for inspection.
async fn finish_sandbox_step<T>(
    sandbox: Option<&mut GitSandboxDiff>,
    created_here: bool,
    result: Result<T>,
) -> Result<T> {
    let Some(diff) = sandbox else { return result };
    let result = match result {
        Ok(value) => git_worktree::capture_worktree_diff(diff).await.map(|_| value),
        Err(err) => Err(err),
    };
    if created_here && result.is_err() {
        git_worktree::discard_worktree(diff).await?;
    }
    result
}

fn find_upstream_pending_git_sandbox(
    direct_parent_ids: &[String],
    upstream: &HashMap<String, Artifact>,
) -> Option<GitSandboxDiff> {
    let extract = |art: &Artifact| -> Option<GitSandboxDiff> {
        art.structured_data
            .as_ref()
            .and_then(|v| v.get("git_sandbox"))
            .and_then(|v| serde_json::from_value::<GitSandboxDiff>(v.clone()).ok())
            .filter(|d| d.status == "pending")
    };
    for id in direct_parent_ids {
        if let Some(art) = upstream.get(id) {
            if let Some(diff) = extract(art) {
                return Some(diff);
            }
        }
    }
    let mut keys: Vec<_> = upstream.keys().collect();
    keys.sort();
    for id in keys {
        if let Some(diff) = extract(&upstream[id]) {
            return Some(diff);
        }
    }
    None
}

fn mark_worktree_status_in_run(run: &mut WorkflowRun, worktree_path: &str, new_status: &str) {
    for st in run.node_states.values_mut() {
        if let Some(art) = st.output.as_mut() {
            if let Some(obj) = art.structured_data.as_mut().and_then(Value::as_object_mut) {
                if let Some(gs) = obj.get_mut("git_sandbox").and_then(Value::as_object_mut) {
                    if gs.get("worktree_path").and_then(Value::as_str) == Some(worktree_path) {
                        gs.insert("status".into(), json!(new_status));
                    }
                }
            }
        }
    }
}

async fn discard_all_pending_worktrees(run: &mut WorkflowRun) {
    let mut seen = HashSet::new();
    let mut to_discard = Vec::new();
    for st in run.node_states.values() {
        if let Some(diff) = st
            .output
            .as_ref()
            .and_then(|a| a.structured_data.as_ref())
            .and_then(|v| v.get("git_sandbox"))
            .and_then(|v| serde_json::from_value::<GitSandboxDiff>(v.clone()).ok())
            .filter(|d| d.status == "pending")
        {
            if seen.insert(diff.worktree_path.clone()) {
                to_discard.push(diff);
            }
        }
    }
    for diff in to_discard {
        let _ = git_worktree::discard_worktree(&diff).await;
        mark_worktree_status_in_run(run, &diff.worktree_path, "discarded");
    }
}

fn evaluate_route_rule(
    rule: &baton_schema::RouteRule,
    user_prompt: &str,
    upstream_artifact: Option<&Artifact>,
) -> bool {
    let pattern = rule.keyword_pattern.trim();
    match rule.condition_kind {
        RouteConditionKind::Keyword => {
            let input_lower = user_prompt.to_lowercase();
            pattern
                .split('|')
                .map(|s| s.trim().to_lowercase())
                .filter(|s| !s.is_empty())
                .any(|kw| input_lower.contains(&kw))
        }
        RouteConditionKind::ExitCode => {
            let exit_code = upstream_artifact
                .and_then(|a| a.structured_data.as_ref())
                .and_then(|v| v.get("exit_code"))
                .and_then(|v| v.as_i64())
                .unwrap_or(0);
            compare_exit_code(pattern, exit_code)
        }
        RouteConditionKind::Regex => {
            if pattern.is_empty() {
                return false;
            }
            regex::Regex::new(pattern)
                .map(|re| re.is_match(user_prompt))
                .unwrap_or(false)
        }
        RouteConditionKind::JsonField => {
            let data = upstream_artifact.and_then(|a| a.structured_data.as_ref());
            evaluate_json_condition(pattern, data)
        }
    }
}

fn evaluate_edge_condition(cond: &str, state: &NodeRunState) -> bool {
    let trimmed = cond.trim();
    let lower = trimmed.to_lowercase();
    let data = state.output.as_ref().and_then(|a| a.structured_data.as_ref());
    let content = state
        .output
        .as_ref()
        .map(|a| a.content.as_str())
        .unwrap_or("");

    if lower == "pass" || lower == "ok" || lower == "success" {
        if let Some(passed) = data.and_then(|v| v.get("passed")).and_then(Value::as_bool) {
            return passed;
        }
        if let Some(code) = data.and_then(|v| v.get("exit_code")).and_then(Value::as_i64) {
            return code == 0;
        }
        return matches!(state.status, NodeRunStatus::Passed | NodeRunStatus::Cached);
    }
    if lower == "fail" || lower == "error" {
        if let Some(passed) = data.and_then(|v| v.get("passed")).and_then(Value::as_bool) {
            return !passed;
        }
        if let Some(code) = data.and_then(|v| v.get("exit_code")).and_then(Value::as_i64) {
            return code != 0;
        }
        return state.status == NodeRunStatus::Failed;
    }
    if let Some(expr) = trimmed
        .strip_prefix("exit_code")
        .or_else(|| trimmed.strip_prefix("EXIT_CODE"))
    {
        let code = data
            .and_then(|v| v.get("exit_code"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        return compare_exit_code(expr.trim(), code);
    }
    if let Some(pat) = trimmed.strip_prefix("regex:") {
        return regex::Regex::new(pat.trim())
            .map(|re| re.is_match(content))
            .unwrap_or(false);
    }
    if let Some(expr) = trimmed.strip_prefix("json:") {
        return evaluate_json_condition(expr.trim(), data);
    }
    if let Some(sub) = trimmed.strip_prefix("contains:") {
        return content.to_lowercase().contains(&sub.trim().to_lowercase());
    }
    // Fallback: keyword substring check
    content.to_lowercase().contains(&lower)
}

fn compare_exit_code(expr: &str, code: i64) -> bool {
    let e = expr.trim();
    if let Some(rhs) = e.strip_prefix("==") {
        rhs.trim().parse::<i64>().is_ok_and(|n| code == n)
    } else if let Some(rhs) = e.strip_prefix("!=") {
        rhs.trim().parse::<i64>().is_ok_and(|n| code != n)
    } else if let Some(rhs) = e.strip_prefix(">=") {
        rhs.trim().parse::<i64>().is_ok_and(|n| code >= n)
    } else if let Some(rhs) = e.strip_prefix("<=") {
        rhs.trim().parse::<i64>().is_ok_and(|n| code <= n)
    } else if let Some(rhs) = e.strip_prefix('>') {
        rhs.trim().parse::<i64>().is_ok_and(|n| code > n)
    } else if let Some(rhs) = e.strip_prefix('<') {
        rhs.trim().parse::<i64>().is_ok_and(|n| code < n)
    } else if let Ok(n) = e.parse::<i64>() {
        code == n
    } else {
        false
    }
}

fn evaluate_json_condition(expr: &str, data: Option<&Value>) -> bool {
    let Some(root) = data else {
        return false;
    };
    let ops = ["==", "!=", ">=", "<=", ">", "<"];
    for op in ops {
        if let Some((lhs, rhs)) = expr.split_once(op) {
            let field_val = lookup_json_path(root, lhs.trim());
            let Some(val) = field_val else {
                return op == "!=";
            };
            let rhs = rhs.trim().trim_matches('"').trim_matches('\'');
            return match op {
                "==" => match val {
                    Value::String(s) => s.eq_ignore_ascii_case(rhs),
                    Value::Bool(b) => rhs.eq_ignore_ascii_case(if *b { "true" } else { "false" }),
                    Value::Number(n) => rhs
                        .parse::<f64>()
                        .ok()
                        .and_then(|r| n.as_f64().map(|l| (l - r).abs() < 1e-9))
                        .unwrap_or(false),
                    _ => val.to_string() == rhs,
                },
                "!=" => !evaluate_json_condition(&format!("{}=={}", lhs.trim(), rhs), data),
                ">=" | "<=" | ">" | "<" => {
                    let (Some(l), Ok(r)) = (val.as_f64(), rhs.parse::<f64>()) else {
                        return false;
                    };
                    match op {
                        ">=" => l >= r,
                        "<=" => l <= r,
                        ">" => l > r,
                        "<" => l < r,
                        _ => false,
                    }
                }
                _ => false,
            };
        }
    }
    match lookup_json_path(root, expr.trim()) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|x| x != 0.0),
        Some(Value::String(s)) => !s.trim().is_empty(),
        Some(Value::Null) | None => false,
        Some(_) => true,
    }
}

fn lookup_json_path<'a>(root: &'a Value, path: &str) -> Option<&'a Value> {
    let mut cur = root;
    for part in path.split('.').filter(|p| !p.is_empty()) {
        cur = cur.get(part)?;
    }
    Some(cur)
}

/// Templates may name an indirect parent, but unrelated completed branches, including
/// their images, must never enter this node's request or its cache identity.
fn node_inputs(
    node_id: &str,
    parents: &HashMap<String, Vec<&WorkflowEdge>>,
    nodes: &HashMap<String, WorkflowNode>,
    run: &WorkflowRun,
) -> (Vec<String>, HashMap<String, Artifact>) {
    let mut direct = Vec::new();
    let mut artifacts = HashMap::new();
    let mut queue = VecDeque::from([node_id.to_owned()]);
    let mut seen = HashSet::new();
    while let Some(current) = queue.pop_front() {
        if !seen.insert(current.clone()) {
            continue;
        }
        for edge in parents.get(&current).into_iter().flatten() {
            if !edge_active(edge, nodes, run) {
                continue;
            }
            let src = &edge.source;
            let mut id = src.clone();
            if let Some(art) = run.node_states.get(src).and_then(|s| s.output.as_ref()) {
                let mapped = if nodes[src].kind == NodeKind::Subflow {
                    art.structured_data.as_ref().and_then(|data| data["boundary_outputs"].get(&edge.id))
                        .and_then(|v| serde_json::from_value::<Artifact>(v.clone()).ok())
                } else { None };
                if let Some(inner) = mapped {
                    id = inner.node_id.clone();
                    artifacts.insert(id.clone(), inner);
                } else {
                    artifacts.insert(src.clone(), art.clone());
                    queue.push_back(src.clone());
                }
            }
            if current == node_id && !direct.contains(&id) {
                direct.push(id);
            }
        }
    }
    (direct, artifacts)
}

fn prepare_child_inputs(
    node: &WorkflowNode,
    graph: &mut WorkflowGraph,
    req: &mut StartRunRequest,
    upstream: &HashMap<String, Artifact>,
    direct: &[String],
    text: &str,
) -> Result<HashMap<String, Option<Artifact>>> {
    let mut injected = HashMap::new();
    let inner: HashSet<_> = graph.nodes.iter().map(|n| n.id.clone()).collect();
    for e in &node.config.subflow_boundary_edges {
        if e.is_feedback || !inner.contains(&e.target) || inner.contains(&e.source) {
            continue;
        }
        let active = direct.contains(&e.source);
        injected.insert(e.source.clone(), upstream.get(&e.source).filter(|_| active).cloned());
        graph.edges.push(e.clone());
    }
    if injected.is_empty() && !direct.is_empty() {
        let mut roots = Vec::new();
        for child in &graph.nodes {
            if child.kind == NodeKind::Input {
                req.input_overrides.insert(child.id.clone(), text.to_owned());
            } else if !graph.edges.iter().any(|e| !e.is_feedback && e.target == child.id) {
                roots.push(child.id.clone());
            }
        }
        if !roots.is_empty() {
            let mut id = "_subflow_input".to_string();
            while inner.contains(&id) { id.push('_'); }
            let images: Vec<_> = collect_upstream_images(upstream).into_iter()
                .map(|img| json!({"mime_type":img.mime_type,"base64_data":img.base64_data})).collect();
            injected.insert(id.clone(), Some(Artifact {
                node_id: id.clone(), content: text.to_owned(),
                structured_data: Some(json!({"attachments_images":images})),
                cache_key: blake3::hash(text.as_bytes()).to_hex().to_string(),
                provider_used: None, model_used: None, usage: UsageStats::default(),
                iteration: 1, created_at: Utc::now(),
            }));
            for root in roots {
                graph.edges.push(WorkflowEdge {
                    id: format!("{id}_{root}"), source: id.clone(), target: root,
                    source_handle: None, target_handle: None, label: None, is_feedback: false,
                    condition: None,
                });
            }
        }
    }
    // These placeholder parents are seeded with the exact original outputs, not re-executed.
    for (id, output) in &injected {
        let mut config = baton_schema::NodeConfig::default();
        config.input_text = output.as_ref().map(|a| a.content.clone()).unwrap_or_default();
        graph.nodes.push(WorkflowNode {
            id: id.clone(), label: id.clone(), kind: NodeKind::Input, domain_tag: "input".into(),
            position: Default::default(), config,
        });
    }
    Ok(injected)
}

fn subflow_result(
    node: &WorkflowNode,
    graph: &WorkflowGraph,
    finished: &WorkflowRun,
    cache_key: &str,
    iteration: u32,
) -> Result<(Artifact, NodeRunStatus, Option<String>)> {
    let mut data = json!({
        "subflow_id": graph.id,
        "subflow_name": graph.name,
        "subflow_run_id": finished.id,
        "subflow_status": finished.status,
        "subflow_nodes": graph.nodes.len(),
    });
    let (content, status) = match finished.status {
        RunStatus::WaitingHuman => {
            let waiting = finished.node_states.values().find(|s| s.status == NodeRunStatus::WaitingHuman)
                .ok_or_else(|| anyhow!("Nested workflow has no pending checkpoint"))?;
            let draft = waiting.output.as_ref().ok_or_else(|| anyhow!("Missing nested review draft"))?;
            data["waiting_node_id"] = json!(waiting.node_id);
            data["instructions"] = json!(review_instructions(finished, &waiting.node_id));
            if let Some(meta) = draft.structured_data.as_ref() {
                for field in [
                    "arena_results", "arena_mode", "winner", "desktop_handoff",
                    "git_sandbox", "repair_circuit_breaker", "budget_exceeded",
                    "spent_usd", "budget_cap_usd",
                ] {
                    if let Some(value) = meta.get(field) {
                        data[field] = value.clone();
                    }
                }
            }
            (draft.content.clone(), NodeRunStatus::WaitingHuman)
        }
        RunStatus::Completed => {
            let sources: HashSet<_> = graph.edges.iter().filter(|e| !e.is_feedback)
                .map(|e| e.source.as_str()).collect();
            let mut outputs = Vec::new();
            for n in &graph.nodes {
                if !sources.contains(n.id.as_str()) {
                    if let Some(art) = finished.node_states.get(&n.id).and_then(|s| s.output.as_ref()) {
                        outputs.push(format!("### Subflow Output: {} (`{}`)\n{}", n.label, n.id, art.content));
                    }
                }
            }
            let mut boundary = serde_json::Map::new();
            for edge in &node.config.subflow_boundary_edges {
                if finished.node_states.contains_key(&edge.target) { continue; }
                let Some(state) = finished.node_states.get(&edge.source) else { continue };
                let active = graph.nodes.iter().find(|n| n.id == edge.source)
                    .is_none_or(|n| n.kind != NodeKind::Router || edge.source_handle.as_deref()
                        .filter(|h| !h.is_empty()).is_none_or(|handle| {
                            state.output.as_ref().and_then(|a| a.structured_data.as_ref())
                                .and_then(|v| v["selected_handle"].as_str()) == Some(handle)
                        }));
                boundary.insert(edge.id.clone(), if active { json!(state.output) } else { Value::Null });
            }
            data["boundary_outputs"] = Value::Object(boundary);
            let text = if outputs.is_empty() {
                format!("Subflow '{}' completed ({} tokens).", graph.name, finished.total_tokens)
            } else { outputs.join("\n\n---\n\n") };
            (text, NodeRunStatus::Passed)
        }
        _ => return Err(anyhow!("Subflow '{}' ended with status {:?}", graph.name, finished.status)),
    };
    Ok((Artifact {
        node_id: node.id.clone(), content, structured_data: Some(data),
        cache_key: cache_key.to_string(), provider_used: Some("subflow".into()),
        model_used: Some(graph.name.clone()),
        usage: UsageStats {
            total_tokens: finished.total_tokens,
            estimated_cost_usd: finished.total_cost_usd,
            ..Default::default()
        },
        iteration, created_at: Utc::now(),
    }, status, None))
}

fn record_artifact_telemetry(run: &mut WorkflowRun, artifact: &Artifact, cached: bool) {
    if cached {
        run.cache_hits += 1;
        run.cached_tokens_saved += artifact.usage.total_tokens as u64;
        run.cached_cost_saved_usd += artifact.usage.estimated_cost_usd;
        return;
    }
    run.total_nodes_executed += 1;
    run.total_cost_usd += artifact.usage.estimated_cost_usd;
    run.total_tokens += artifact.usage.total_tokens;
    if let Some(model) = artifact.model_used.as_deref().filter(|s| !s.is_empty()) {
        let entry = run
            .per_model_usage
            .entry(model.to_string())
            .or_insert_with(|| ModelUsageSummary {
                model: model.to_string(),
                ..Default::default()
            });
        entry.calls += 1;
        entry.prompt_tokens += artifact.usage.prompt_tokens as u64;
        entry.completion_tokens += artifact.usage.completion_tokens as u64;
        entry.total_tokens += artifact.usage.total_tokens as u64;
        entry.estimated_cost_usd += artifact.usage.estimated_cost_usd;
        entry.total_latency_ms += artifact.usage.latency_ms;
    }
}

fn collect_upstream_images(upstream: &HashMap<String, Artifact>) -> Vec<ImageInput> {
    let mut images = Vec::new();
    let mut ids: Vec<_> = upstream.keys().collect();
    ids.sort();
    for id in ids {
        let art = &upstream[id];
        if let Some(arr) = art
            .structured_data
            .as_ref()
            .and_then(|v| v.get("attachments_images"))
            .and_then(|v| v.as_array())
        {
            for item in arr {
                if let (Some(mime), Some(b64)) = (
                    item.get("mime_type").and_then(|v| v.as_str()),
                    item.get("base64_data").and_then(|v| v.as_str()),
                ) {
                    images.push(ImageInput {
                        mime_type: mime.to_string(),
                        base64_data: b64.to_string(),
                    });
                }
            }
        }
    }
    images
}

fn combine_parent_text(
    direct_parent_ids: &[String],
    upstream: &HashMap<String, Artifact>,
) -> String {
    direct_parent_ids
        .iter()
        .filter_map(|id| upstream.get(id).map(|a| a.content.as_str()))
        .collect::<Vec<_>>()
        .join("\n\n---\n\n")
}

fn compute_cache_key(
    node: &WorkflowNode,
    providers: &HashMap<String, ProviderConfig>,
    direct_parent_ids: &[String],
    upstream: &HashMap<String, Artifact>,
    system_prompt: &str,
    user_prompt: &str,
    revision_feedback: Option<&str>,
) -> String {
    let mut hasher = blake3::Hasher::new();
    // Length-delimited JSON includes all execution settings (route rules, arena mode,
    // tools, fallback, image bytes) and distinguishes empty values from missing values.
    let mut update = |value: Value| {
        let bytes = value.to_string();
        hasher.update(&(bytes.len() as u64).to_le_bytes());
        hasher.update(bytes.as_bytes());
    };
    update(json!(["baton-cache-v2", node.id, node.kind, node.domain_tag, node.label,
        node.config, system_prompt, user_prompt, revision_feedback, direct_parent_ids]));
    for id in node.config.provider_id.iter()
        .chain(node.config.fallback_provider_id.iter())
        .chain(node.config.arena_judge_provider_id.iter())
        .chain(node.config.arena_candidates.iter().map(|c| &c.provider_id))
    {
        if let Some(p) = providers.get(id) {
            if matches!(p.kind, baton_schema::ProviderKind::AgentCli | baton_schema::ProviderKind::AgentDesktop) {
                update(json!("agent-output-v3"));
            }
            update(json!([id, p.kind, p.enabled, p.base_url, p.default_models, p.cli_command, p.cli_args_template, p.desktop_app]));
        }
    }
    for pid in direct_parent_ids {
        if let Some(art) = upstream.get(pid) {
            update(json!([pid, art.cache_key, art.content]));
        }
    }
    for image in collect_upstream_images(upstream) {
        update(json!([image.mime_type, image.base64_data]));
    }
    hasher.finalize().to_hex().to_string()
}

fn find_feedback_target(graph: &WorkflowGraph, critic_node_id: &str) -> Option<String> {
    graph
        .edges
        .iter()
        .find(|e| e.is_feedback && e.source == critic_node_id)
        .map(|e| e.target.clone())
}

fn extract_json_object(text: &str) -> Option<Value> {
    if let Ok(v) = serde_json::from_str::<Value>(text.trim()) {
        return Some(v);
    }
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    if end > start {
        serde_json::from_str::<Value>(&text[start..=end]).ok()
    } else {
        None
    }
}

fn evaluate_critic_artifact(artifact: &Artifact, threshold: f32) -> (bool, f32, String) {
    if let Some(val) = &artifact.structured_data {
        let score = val["score"].as_f64().unwrap_or(0.0) as f32;
        let verdict = val["verdict"].as_str().unwrap_or("").to_lowercase();
        let issues: Vec<String> = val["issues"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| format!("- {s}")))
                    .collect()
            })
            .unwrap_or_default();
        let summary = val["summary"].as_str().unwrap_or(&artifact.content);
        let feedback = if issues.is_empty() {
            summary.to_string()
        } else {
            format!("{summary}\n{}", issues.join("\n"))
        };
        let passed = verdict == "pass" && val["score"].is_number()
            && (0.0..=10.0).contains(&score) && score >= threshold;
        return (passed, score, feedback);
    }
    // Free-form text cannot establish a score or a reliable pass verdict.
    (false, 0.0, artifact.content.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use baton_schema::{NodeConfig, Position, ProviderKind, SandboxMode, WorkflowEdge};
    use std::sync::Mutex;
    use std::time::Duration;

    struct MemoryStore {
        cache: Mutex<HashMap<String, Artifact>>,
        runs: Mutex<HashMap<String, WorkflowRun>>,
    }

    impl MemoryStore {
        fn new() -> Self {
            Self {
                cache: Mutex::new(HashMap::new()),
                runs: Mutex::new(HashMap::new()),
            }
        }
    }

    impl EngineStore for MemoryStore {
        fn get_cached_artifact(&self, key: &str) -> Result<Option<Artifact>> {
            Ok(self.cache.lock().unwrap().get(key).cloned())
        }
        fn put_cached_artifact(&self, key: &str, artifact: &Artifact) -> Result<()> {
            self.cache.lock().unwrap().insert(key.into(), artifact.clone());
            Ok(())
        }
        fn save_run(&self, run: &WorkflowRun) -> Result<()> {
            self.runs.lock().unwrap().insert(run.id.clone(), run.clone());
            Ok(())
        }
        fn load_run(&self, run_id: &str) -> Result<Option<WorkflowRun>> {
            Ok(self.runs.lock().unwrap().get(run_id).cloned())
        }
    }

    fn mock_providers() -> HashMap<String, ProviderConfig> {
        let mut providers = HashMap::new();
        providers.insert(
            "mock-demo".into(),
            ProviderConfig {
                id: "mock-demo".into(),
                name: "Mock Demo".into(),
                kind: ProviderKind::Mock,
                base_url: String::new(),
                api_key: String::new(),
                default_models: vec!["mock-expert".into()],
                extra_headers: HashMap::new(),
                cli_command: None,
                cli_args_template: vec![],
                desktop_app: None,
                enabled: true,
            },
        );
        providers
    }

    fn sample_graph(id: &str, nodes: Vec<Value>, edges: &[(&str, &str)]) -> WorkflowGraph {
        let links: Vec<_> = edges.iter().enumerate().map(|(i, (source, target))|
            json!({"id": format!("e{i}"), "source": source, "target": target})).collect();
        serde_json::from_value(json!({
            "id": id, "name": id, "nodes": nodes, "edges": links,
            "created_at": Utc::now(), "updated_at": Utc::now()
        })).unwrap()
    }

    fn sample_node(id: &str, kind: &str, config: Value) -> Value {
        json!({"id": id, "label": id, "kind": kind, "position": {"x":0,"y":0}, "config": config})
    }

    async fn sample_run(engine: &HarnessEngine, graph: &WorkflowGraph) -> WorkflowRun {
        let req = StartRunRequest::default();
        let (run, targets) = engine.prepare_run(graph, &req).unwrap();
        engine.execute_run(
            graph.clone(), mock_providers(), run, targets, req, broadcast::channel(32).0
        ).await.unwrap()
    }

    #[test]
    fn critic_requires_a_numeric_score_and_explicit_pass() {
        let evaluate = |content: &str, threshold: f32| {
            let artifact = Artifact {
                node_id: "critic".into(),
                content: content.into(),
                structured_data: extract_json_object(content),
                cache_key: String::new(),
                provider_used: None,
                model_used: None,
                usage: UsageStats::default(),
                iteration: 1,
                created_at: Utc::now(),
            };
            evaluate_critic_artifact(&artifact, threshold).0
        };
        assert!(!evaluate(r#"{"verdict":"pass"}"#, 0.0));
        assert!(!evaluate("verdict: pass", 8.5));
        assert!(!evaluate(r#"{"score":11,"verdict":"pass"}"#, 8.5));
        assert!(!evaluate(r#"{"score":7.4,"verdict":"pass"}"#, 8.5));
        assert!(!evaluate(r#"{"score":9.0,"verdict":"revise"}"#, 8.5));
        assert!(evaluate(r#"{"score":8.5,"verdict":"pass"}"#, 8.5));
    }

    #[tokio::test]
    async fn nested_checkpoints_resume_in_order_using_snapshot() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let child = sample_graph("child", vec![
            sample_node("a", "human_checkpoint", json!({})),
            sample_node("b", "human_checkpoint", json!({})),
            sample_node("c", "prompt_template", json!({"user_template": "result={{ input }}"})),
        ], &[("a", "b"), ("b", "c")]);
        let mut outer = sample_graph("outer", vec![
            sample_node("x", "input", json!({"input_text": "draft"})),
            sample_node("pack", "subflow", json!({"subflow_inline_graph": child})),
            sample_node("end", "prompt_template", json!({})),
        ], &[("x", "pack"), ("pack", "end")]);
        let mut run = sample_run(&engine, &outer).await;
        // Later edits to the stored workflow cannot replace the graph in flight.
        outer.nodes.clear();
        outer.edges.clear();
        let (_send, cancel) = watch::channel(false);
        for (waiting, expected, edit) in [("a", "draft", "reviewed"), ("b", "reviewed", "approved")] {
            assert_eq!(run.status, RunStatus::WaitingHuman);
            assert!(run.node_states["end"].output.is_none());
            let draft = run.node_states["pack"].output.as_ref().unwrap();
            assert_eq!(draft.content, expected);
            assert_eq!(draft.structured_data.as_ref().unwrap()["waiting_node_id"], waiting);
            let resume = HitlResumeRequest {
                action: HitlAction::Approve, node_id: "pack".into(),
                edited_content: Some(edit.into()), feedback: None, reject_to_node_id: None, budget_increase_usd: None };
            run = engine.resume_hitl(outer.clone(), mock_providers(), &run.id, resume,
                broadcast::channel(16).0, cancel.clone()).await.unwrap();
        }
        assert_eq!(run.status, RunStatus::Completed);
        assert!(run.node_states["end"].output.as_ref().unwrap().content.contains("result=approved"));
        assert_eq!(run.total_nodes_executed, 3);
    }

    #[tokio::test]
    async fn folded_branches_keep_their_original_inputs_and_outputs() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let template = |id| sample_node(id, "prompt_template", json!({"user_template": "{{ input }}"}));
        let child = sample_graph("inner", vec![template("a"), template("b")], &[]);
        let edges = sample_graph("mapping", vec![], &[("x","a"), ("u","b"), ("a","y"), ("b","v")]).edges;
        let pack = sample_node("pack", "subflow", json!({
            "subflow_inline_graph": child, "subflow_boundary_edges": edges,
        }));
        let graph = sample_graph("outer", vec![
            sample_node("x", "input", json!({"input_text": "only-x"})),
            sample_node("u", "input", json!({"input_text": "only-u"})),
            pack, template("y"), template("v")
        ], &[("x","pack"), ("u","pack"), ("pack","y"), ("pack","v")]);
        for _ in 0..2 {
            let run = sample_run(&engine, &graph).await;
            assert_eq!(run.status, RunStatus::Completed);
            assert_eq!(run.node_states["y"].output.as_ref().unwrap().content, "only-x");
            assert_eq!(run.node_states["v"].output.as_ref().unwrap().content, "only-u");
        }
    }

    #[tokio::test]
    async fn images_follow_only_active_ancestor_paths_in_stable_order() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let picture = |id: &str| sample_node(id, "input", json!({
            "attachments": [{"id": id, "kind":"image", "name":id, "base64_data":id}]
        }));
        let graph = sample_graph("pictures", vec![
            picture("x"), picture("y"), picture("z"),
            sample_node("mid", "prompt_template", json!({})),
            sample_node("end", "prompt_template", json!({})),
        ], &[("z","mid"), ("mid","end"), ("x","end")]);
        let run = sample_run(&engine, &graph).await;
        let nodes = graph.nodes.iter().cloned().map(|n| (n.id.clone(), n)).collect();
        let mut parents: HashMap<String, Vec<&WorkflowEdge>> = HashMap::new();
        for edge in &graph.edges {
            parents.entry(edge.target.clone()).or_default().push(edge);
        }
        let (_, visible) = node_inputs("end", &parents, &nodes, &run);
        let ids: Vec<_> = collect_upstream_images(&visible).into_iter().map(|i| i.base64_data).collect();
        assert_eq!(ids, ["x", "z"]);
    }

    #[tokio::test]
    async fn executes_dag_sandbox_and_critic_loop_then_caches() {
        let store = Arc::new(MemoryStore::new());
        let engine = HarnessEngine::new(store.clone());

        let graph = WorkflowGraph {
            id: "wf-test".into(),
            name: "Test Pipeline".into(),
            description: String::new(),
            max_budget_usd: 5.0,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            nodes: vec![
                WorkflowNode {
                    id: "in".into(),
                    label: "Task Input".into(),
                    kind: NodeKind::Input,
                    domain_tag: "input".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        input_text: "Derive gradient descent convergence bound and write paper".into(),
                        ..Default::default()
                    },
                },
                WorkflowNode {
                    id: "code".into(),
                    label: "Code Generator".into(),
                    kind: NodeKind::LlmExpert,
                    domain_tag: "code".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        provider_id: Some("mock-demo".into()),
                        model: Some("claude-sonnet-mock".into()),
                        enable_cache: true,
                        ..Default::default()
                    },
                },
                WorkflowNode {
                    id: "sandbox".into(),
                    label: "Python Sandbox".into(),
                    kind: NodeKind::CodeSandbox,
                    domain_tag: "sandbox".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        sandbox_mode: SandboxMode::PythonExec,
                        enable_cache: true,
                        ..Default::default()
                    },
                },
                WorkflowNode {
                    id: "paper".into(),
                    label: "Gemini Paper".into(),
                    kind: NodeKind::LlmExpert,
                    domain_tag: "paper".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        provider_id: Some("mock-demo".into()),
                        model: Some("gemini-pro-mock".into()),
                        enable_cache: true,
                        ..Default::default()
                    },
                },
                WorkflowNode {
                    id: "critic".into(),
                    label: "质量验收".into(),
                    kind: NodeKind::CriticGate,
                    domain_tag: "research".into(),
                    position: Position::default(),
                    config: NodeConfig {
                        provider_id: Some("mock-demo".into()),
                        model: Some("claude-reviewer-mock".into()),
                        max_iterations: Some(3),
                        pass_score_threshold: Some(8.5),
                        retry_target_node_id: Some("paper".into()),
                        ..Default::default()
                    },
                },
            ],
            edges: vec![
                WorkflowEdge { id: "e1".into(), source: "in".into(), target: "code".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
                WorkflowEdge { id: "e2".into(), source: "code".into(), target: "sandbox".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
                WorkflowEdge { id: "e3".into(), source: "sandbox".into(), target: "paper".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
                WorkflowEdge { id: "e4".into(), source: "paper".into(), target: "critic".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
                WorkflowEdge { id: "e5".into(), source: "critic".into(), target: "paper".into(), source_handle: None, target_handle: None, label: Some("Revise".into()), is_feedback: true, condition: None },
            ],
        };

        let providers = mock_providers();
        let (tx, _rx) = broadcast::channel(128);
        let req = StartRunRequest::default();
        let (run, targets) = engine.prepare_run(&graph, &req).unwrap();
        let finished = engine
            .execute_run(graph.clone(), providers.clone(), run, targets, req.clone(), tx.clone())
            .await
            .unwrap();

        assert_eq!(finished.status, RunStatus::Completed);
        assert_eq!(finished.node_states["sandbox"].status, NodeRunStatus::Passed);
        assert_eq!(finished.node_states["paper"].iteration, 2);
        assert_eq!(finished.node_states["critic"].iteration, 2);
        assert_eq!(finished.node_states["critic"].status, NodeRunStatus::Passed);
        let review = finished.node_states["critic"].output.as_ref().unwrap();
        assert!(review.content.contains("公式"));

        let (run2, targets2) = engine.prepare_run(&graph, &req).unwrap();
        let finished2 = engine
            .execute_run(graph, providers, run2, targets2, req, tx)
            .await
            .unwrap();
        assert_eq!(finished2.node_states["code"].status, NodeRunStatus::Cached);
        assert_eq!(finished2.node_states["sandbox"].status, NodeRunStatus::Cached);
    }

    #[tokio::test]
    async fn executes_parallel_fanout_and_supports_midflight_cancellation() {
        let store = Arc::new(MemoryStore::new());
        let engine = HarnessEngine::new(store.clone());

        let graph = WorkflowGraph {
            id: "wf-par".into(),
            name: "Parallel Branches".into(),
            description: String::new(),
            max_budget_usd: 5.0,
            created_at: Utc::now(),
            updated_at: Utc::now(),
            nodes: vec![
                WorkflowNode {
                    id: "in".into(),
                    label: "Input".into(),
                    kind: NodeKind::Input,
                    domain_tag: "input".into(),
                    position: Position::default(),
                    config: NodeConfig { input_text: "Build app".into(), ..Default::default() },
                },
                WorkflowNode {
                    id: "fe".into(),
                    label: "Frontend".into(),
                    kind: NodeKind::LlmExpert,
                    domain_tag: "frontend".into(),
                    position: Position::default(),
                    config: NodeConfig { provider_id: Some("mock-demo".into()), model: Some("claude".into()), ..Default::default() },
                },
                WorkflowNode {
                    id: "be".into(),
                    label: "Backend".into(),
                    kind: NodeKind::LlmExpert,
                    domain_tag: "backend".into(),
                    position: Position::default(),
                    config: NodeConfig { provider_id: Some("mock-demo".into()), model: Some("gpt".into()), ..Default::default() },
                },
                WorkflowNode {
                    id: "merge".into(),
                    label: "Merge".into(),
                    kind: NodeKind::Merge,
                    domain_tag: "merge".into(),
                    position: Position::default(),
                    config: NodeConfig::default(),
                },
            ],
            edges: vec![
                WorkflowEdge { id: "e1".into(), source: "in".into(), target: "fe".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
                WorkflowEdge { id: "e2".into(), source: "in".into(), target: "be".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
                WorkflowEdge { id: "e3".into(), source: "fe".into(), target: "merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
                WorkflowEdge { id: "e4".into(), source: "be".into(), target: "merge".into(), source_handle: None, target_handle: None, label: None, is_feedback: false, condition: None },
            ],
        };

        // 1. Test parallel completion
        let providers = mock_providers();
        let (tx, _rx) = broadcast::channel(128);
        let req = StartRunRequest::default();
        let (run, targets) = engine.prepare_run(&graph, &req).unwrap();
        let done = engine
            .execute_run(graph.clone(), providers.clone(), run, targets, req.clone(), tx.clone())
            .await
            .unwrap();
        assert_eq!(done.status, RunStatus::Completed);
        assert_eq!(done.node_states["fe"].status, NodeRunStatus::Passed);
        assert_eq!(done.node_states["be"].status, NodeRunStatus::Passed);
        assert_eq!(done.node_states["merge"].status, NodeRunStatus::Passed);

        // 2. Test mid-flight cancellation aborts immediately
        let (cancel_tx, cancel_rx) = watch::channel(false);
        let force_req = StartRunRequest { force_rerun: true, ..Default::default() };
        let (run_c, targets_c) = engine.prepare_run(&graph, &force_req).unwrap();
        let cancel_trigger = tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(60)).await;
            let _ = cancel_tx.send(true);
        });
        let cancelled = engine
            .execute_run_cancellable(graph, providers, run_c, targets_c, force_req, tx, cancel_rx)
            .await
            .unwrap();
        let _ = cancel_trigger.await;
        assert_eq!(cancelled.status, RunStatus::Cancelled);
    }

    #[tokio::test]
    async fn hitl_approve_injects_feedback_and_targeted_reject_preserves_history() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let graph = sample_graph(
            "hitl-feedback",
            vec![
                sample_node("in", "input", json!({"input_text": "initial spec"})),
                sample_node("step_a", "prompt_template", json!({"user_template": "A: {{ input }} | fb={{ revision_feedback }}"})),
                sample_node("step_b", "prompt_template", json!({"user_template": "B: {{ step_a.output }}"})),
                sample_node("review", "human_checkpoint", json!({})),
                sample_node("final", "prompt_template", json!({"user_template": "FINAL: {{ review.output }}"})),
            ],
            &[("in", "step_a"), ("step_a", "step_b"), ("step_b", "review"), ("review", "final")],
        );

        let paused = sample_run(&engine, &graph).await;
        assert_eq!(paused.status, RunStatus::WaitingHuman);
        assert_eq!(paused.node_states["review"].status, NodeRunStatus::WaitingHuman);

        // 1. Targeted send-back to `step_a` (skipping over `step_b`)
        let (_cancel_tx, cancel_rx) = watch::channel(false);
        let rejected = engine
            .resume_hitl(
                graph.clone(),
                mock_providers(),
                &paused.id,
                HitlResumeRequest {
                    node_id: "review".into(),
                    action: HitlAction::RejectAndRevise,
                    edited_content: None,
                    feedback: Some("补齐安全约束".into()),
                    reject_to_node_id: Some("step_a".into()),
                    budget_increase_usd: None,
                },
                broadcast::channel(32).0,
                cancel_rx.clone(),
            )
            .await
            .unwrap();
        assert_eq!(rejected.status, RunStatus::WaitingHuman);
        assert!(rejected.node_states["step_a"].history.len() >= 2);
        assert!(rejected.node_states["step_a"]
            .output
            .as_ref()
            .unwrap()
            .content
            .contains("补齐安全约束"));

        // 2. Approve with edited content + natural-language annotation injected into downstream `final`
        let done = engine
            .resume_hitl(
                graph.clone(),
                mock_providers(),
                &rejected.id,
                HitlResumeRequest {
                    node_id: "review".into(),
                    action: HitlAction::Approve,
                    edited_content: Some("Edited Draft V2".into()),
                    feedback: Some("请突出高并发风险".into()),
                    reject_to_node_id: None,
                    budget_increase_usd: None,
                },
                broadcast::channel(32).0,
                cancel_rx,
            )
            .await
            .unwrap();
        assert_eq!(done.status, RunStatus::Completed);
        let final_out = &done.node_states["final"].output.as_ref().unwrap().content;
        assert!(final_out.contains("Edited Draft V2"), "final_out={final_out}");
        assert!(final_out.contains("请突出高并发风险"), "final_out={final_out}");
    }

    #[tokio::test]
    async fn cached_success_conditions_keep_the_same_branch() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let mut graph = sample_graph("cached-branch", vec![
            sample_node("source", "prompt_template", json!({"user_template": "ready"})),
            sample_node("end", "prompt_template", json!({"user_template": "done"})),
        ], &[("source", "end")]);
        graph.edges[0].condition = Some("success".into());
        let first = sample_run(&engine, &graph).await;
        assert_eq!(first.node_states["end"].status, NodeRunStatus::Passed);
        let second = sample_run(&engine, &graph).await;
        assert_eq!(second.node_states["source"].status, NodeRunStatus::Cached);
        assert_eq!(second.node_states["end"].status, NodeRunStatus::Cached);
    }

    #[tokio::test]
    async fn budget_pauses_before_dispatching_siblings_or_starting_a_subflow() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let child = sample_graph("child", vec![
            sample_node("inner", "llm_expert", json!({})),
        ], &[]);
        for kind in ["llm_expert", "subflow"] {
            let mut nodes = vec![sample_node("z", kind, json!({"subflow_inline_graph": child}))];
            if kind == "llm_expert" {
                nodes.push(sample_node("a", "prompt_template", json!({})));
            }
            let mut graph = sample_graph("parent", nodes, &[]);
            graph.max_budget_usd = 0.0;
            let paused = sample_run(&engine, &graph).await;
            assert_eq!(paused.status, RunStatus::WaitingHuman);
            assert_eq!(paused.node_states["z"].status, NodeRunStatus::WaitingHuman);
            if let Some(sibling) = paused.node_states.get("a") {
                assert_eq!(sibling.status, NodeRunStatus::Pending);
                assert_eq!(sibling.iteration, 0);
            }
            let (_tx, cancel) = watch::channel(false);
            let decision = HitlResumeRequest {
                node_id: "z".into(), action: HitlAction::Approve,
                edited_content: None, feedback: None, reject_to_node_id: None,
                budget_increase_usd: Some(1.0),
            };
            let finished = engine.resume_hitl(graph, mock_providers(), &paused.id, decision,
                broadcast::channel(16).0, cancel).await.unwrap();
            assert_eq!(finished.status, RunStatus::Completed);
            assert!(finished.node_states.values().all(|s| s.iteration == 1));
        }
    }

    #[tokio::test]
    async fn nested_budget_pause_reaches_the_parent_and_can_be_discarded() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let mut child = sample_graph("inner", vec![
            sample_node("model", "llm_expert", json!({})),
        ], &[]);
        child.max_budget_usd = 0.0;
        let graph = sample_graph("outer", vec![
            sample_node("pack", "subflow", json!({"subflow_inline_graph": child})),
        ], &[]);
        let paused = sample_run(&engine, &graph).await;
        assert_eq!(paused.status, RunStatus::WaitingHuman);
        let meta = paused.node_states["pack"].output.as_ref().unwrap().structured_data.as_ref().unwrap();
        assert_eq!(meta["budget_exceeded"], true);
        assert_eq!(meta["budget_cap_usd"], 0.0);
        assert_eq!(meta["spent_usd"], 0.0);
        let (_tx, cancel) = watch::channel(false);
        let decision = HitlResumeRequest {
            node_id: "pack".into(), action: HitlAction::RejectAndDiscard,
            edited_content: None, feedback: None, reject_to_node_id: None, budget_increase_usd: None,
        };
        let done = engine.resume_hitl(graph, mock_providers(), &paused.id, decision,
            broadcast::channel(16).0, cancel).await.unwrap();
        let nested = engine.store.load_run(meta["subflow_run_id"].as_str().unwrap()).unwrap().unwrap();
        for run in [done, nested] {
            assert_eq!(run.status, RunStatus::Cancelled);
            assert!(run.pending_node_ids.is_none());
            assert!(run.node_states.values().all(|s| s.status == NodeRunStatus::Idle));
        }
    }

    #[tokio::test]
    async fn conditional_routing_supports_exit_code_regex_and_json_fields() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let failing_check = if cfg!(windows) {
            "echo ERR_42 1>&2 & exit /b 2"
        } else {
            "echo 'ERR_42' >&2; exit 2"
        };
        let mut graph: WorkflowGraph = serde_json::from_value(json!({
            "id": "cond-routing",
            "name": "cond-routing",
            "nodes": [
                sample_node("check", "code_sandbox", json!({
                    "sandbox_mode": "shell_command",
                    "sandbox_command": failing_check
                })),
                sample_node("route", "router", json!({
                    "routes": [
                        {"label": "OK", "keyword_pattern": "==0", "target_handle": "ok", "condition_kind": "exit_code"},
                        {"label": "FAIL", "keyword_pattern": "!=0", "target_handle": "fail", "condition_kind": "exit_code"}
                    ]
                })),
                sample_node("on_ok", "prompt_template", json!({"user_template": "PASSED"})),
                sample_node("on_fail", "prompt_template", json!({"user_template": "FAILED_BRANCH"}))
            ],
            "edges": [
                {"id": "e1", "source": "check", "target": "route"},
                {"id": "e2", "source": "route", "target": "on_ok", "source_handle": "ok"},
                {"id": "e3", "source": "route", "target": "on_fail", "source_handle": "fail"}
            ],
            "created_at": Utc::now(),
            "updated_at": Utc::now()
        }))
        .unwrap();

        let done = sample_run(&engine, &graph).await;
        assert_eq!(done.status, RunStatus::Completed);
        assert_eq!(done.node_states["on_ok"].status, NodeRunStatus::Skipped);
        assert_eq!(done.node_states["on_fail"].status, NodeRunStatus::Passed);

        // Also test edge-level `regex:` and `json:` predicates directly
        graph.edges[1].condition = Some("regex:NONEXISTENT".into());
        assert!(!evaluate_edge_condition("exit_code==0", &done.node_states["check"]));
        assert!(evaluate_edge_condition("exit_code!=0", &done.node_states["check"]));
        assert!(evaluate_edge_condition("regex:ERR_\\d+", &done.node_states["check"]));
        assert!(evaluate_edge_condition("json:passed==false", &done.node_states["check"]));
    }

    #[tokio::test]
    async fn controlled_repair_loop_and_budget_cap_suspend_to_human_review() {
        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        // Exercise the full supported retry limit, beyond the old global scheduler guard.
        let failing_lint = if cfg!(windows) { "exit /b 1" } else { "exit 1" };
        let repair_graph: WorkflowGraph = serde_json::from_value(json!({
            "id": "repair-cap",
            "name": "repair-cap",
            "nodes": [
                sample_node("in", "input", json!({"input_text": "fix bug"})),
                sample_node("coder", "prompt_template", json!({"user_template": "attempt fb={{ revision_feedback }}"})),
                sample_node("lint", "code_sandbox", json!({
                    "sandbox_mode": "shell_command",
                    "sandbox_command": failing_lint,
                    "max_iterations": 20,
                    "retry_target_node_id": "coder"
                }))
            ],
            "edges": [
                {"id": "e1", "source": "in", "target": "coder"},
                {"id": "e2", "source": "coder", "target": "lint"},
                {"id": "e3", "source": "lint", "target": "coder", "is_feedback": true}
            ],
            "created_at": Utc::now(),
            "updated_at": Utc::now()
        }))
        .unwrap();

        let paused = sample_run(&engine, &repair_graph).await;
        assert_eq!(paused.status, RunStatus::WaitingHuman);
        assert_eq!(paused.node_states["lint"].status, NodeRunStatus::WaitingHuman);
        assert_eq!(paused.node_states["lint"].iteration, 20);
        assert_eq!(paused.node_states["coder"].history.len(), 20);

        // 2. Budget Cap exceeded suspends to WaitingHuman; approving with budget increase resumes and completes!
        let budget_graph: WorkflowGraph = serde_json::from_value(json!({
            "id": "budget-cap",
            "name": "budget-cap",
            "max_budget_usd": 0.00001,
            "nodes": [
                sample_node("in", "input", json!({"input_text": "task"})),
                sample_node("llm1", "llm_expert", json!({"provider_id": "mock-demo", "model": "gpt-6.3-astra-demo"})),
                sample_node("llm2", "llm_expert", json!({"provider_id": "mock-demo", "model": "claude-opus-5.6-demo"}))
            ],
            "edges": [
                {"id": "e1", "source": "in", "target": "llm1"},
                {"id": "e2", "source": "llm1", "target": "llm2"}
            ],
            "created_at": Utc::now(),
            "updated_at": Utc::now()
        }))
        .unwrap();
        let mut providers = mock_providers();
        // Give mock provider a tiny nonzero cost via non-mock? Actually Mock has $0 cost,
        // so seed a run with pre-spent total_cost_usd >= max_budget_usd to test budget pause deterministically.
        let req = StartRunRequest::default();
        let (mut run, targets) = engine.prepare_run(&budget_graph, &req).unwrap();
        run.total_cost_usd = 0.05;
        run.node_states.get_mut("llm1").unwrap().review_feedback = Some("keep this feedback".into());
        let budget_paused = engine
            .execute_run(budget_graph.clone(), providers.clone(), run, targets, req, broadcast::channel(32).0)
            .await
            .unwrap();
        assert_eq!(budget_paused.status, RunStatus::WaitingHuman);
        assert_eq!(budget_paused.node_states["llm1"].status, NodeRunStatus::WaitingHuman);
        assert_eq!(
            budget_paused.node_states["llm1"]
                .output
                .as_ref()
                .unwrap()
                .structured_data
                .as_ref()
                .unwrap()["budget_exceeded"],
            json!(true)
        );

        let (_tx, cancel_rx) = watch::channel(false);
        let resumed = engine
            .resume_hitl(
                budget_graph,
                providers.drain().collect(),
                &budget_paused.id,
                HitlResumeRequest {
                    node_id: "llm1".into(),
                    action: HitlAction::Approve,
                    edited_content: None,
                    feedback: None,
                    reject_to_node_id: None,
                    budget_increase_usd: Some(2.0),
                },
                broadcast::channel(32).0,
                cancel_rx,
            )
            .await
            .unwrap();
        assert_eq!(resumed.status, RunStatus::Completed);
        assert_eq!(resumed.node_states["llm1"].status, NodeRunStatus::Passed);
        assert_eq!(resumed.node_states["llm2"].status, NodeRunStatus::Passed);
        let prompt = resumed.node_states["llm1"].rendered_prompt.as_deref().unwrap();
        assert!(prompt.contains("keep this feedback"));
        assert!(!prompt.contains("预算熔断"));
    }

    #[tokio::test]
    async fn git_worktree_sandbox_diff_review_applies_and_discards_cleanly() {
        let repo = std::env::temp_dir().join(format!("baton-eng-git-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&repo).await.unwrap();
        for args in [
            vec!["init"],
            vec!["config", "user.email", "baton@local"],
            vec!["config", "user.name", "Baton"],
            vec!["config", "core.autocrlf", "false"],
        ] {
            assert!(tokio::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .status()
                .await
                .unwrap()
                .success());
        }
        let project = repo.join("project");
        tokio::fs::create_dir(&project).await.unwrap();
        tokio::fs::write(project.join("app.txt"), "v1\n").await.unwrap();
        for args in [vec!["add", "."], vec!["commit", "-m", "init"]] {
            assert!(tokio::process::Command::new("git")
                .args(&args)
                .current_dir(&repo)
                .status()
                .await
                .unwrap()
                .success());
        }

        let engine = HarnessEngine::new(Arc::new(MemoryStore::new()));
        let graph: WorkflowGraph = serde_json::from_value(json!({
            "id": "git-sandbox-wf",
            "name": "git-sandbox-wf",
            "nodes": [
                sample_node("edit", "code_sandbox", json!({
                    "sandbox_mode": "shell_command",
                    "sandbox_command": "echo v2-from-worktree>app.txt",
                    "git_sandbox_enabled": true,
                    "sandbox_workdir": project.to_string_lossy(),
                    "git_repo_path": repo.to_string_lossy()
                })),
                sample_node("route", "router", json!({})),
                sample_node("review", "human_checkpoint", json!({
                    "hitl_instructions": "审阅代码 Diff"
                }))
            ],
            "edges": [
                {"id": "e1", "source": "edit", "target": "route"},
                {"id": "e2", "source": "route", "target": "review"}
            ],
            "created_at": Utc::now(),
            "updated_at": Utc::now()
        }))
        .unwrap();

        // A bad working directory must not leave a new checkout behind.
        let mut invalid = graph.clone();
        invalid.nodes[0].config.sandbox_workdir = Some(repo.join("missing").to_string_lossy().into());
        let failed = sample_run(&engine, &invalid).await;
        assert_eq!(failed.status, RunStatus::Failed);
        let worktrees = tokio::process::Command::new("git")
            .args(["worktree", "list", "--porcelain"])
            .current_dir(&repo)
            .output().await.unwrap();
        assert!(worktrees.status.success());
        assert_eq!(String::from_utf8_lossy(&worktrees.stdout).lines()
            .filter(|line| line.starts_with("worktree ")).count(), 1);

        // 1. Run -> pauses at review with captured unified diff, main repo STILL untouched (v1)
        let paused1 = sample_run(&engine, &graph).await;
        assert_eq!(paused1.status, RunStatus::WaitingHuman);
        let diff_json = &paused1.node_states["review"]
            .output
            .as_ref()
            .unwrap()
            .structured_data
            .as_ref()
            .unwrap()["git_sandbox"];
        assert!(diff_json["unified_diff"]
            .as_str()
            .unwrap()
            .contains("v2-from-worktree"));
        assert_eq!(tokio::fs::read_to_string(project.join("app.txt")).await.unwrap(), "v1\n");

        // A stale or invalid revision target should leave the review intact.
        let (_tx, cancel_rx) = watch::channel(false);
        let bad_target = HitlResumeRequest {
            node_id: "review".into(), action: HitlAction::RejectAndRevise,
            edited_content: None, feedback: None, reject_to_node_id: Some("missing".into()),
            budget_increase_usd: None,
        };
        assert!(engine.resume_hitl(graph.clone(), mock_providers(), &paused1.id, bad_target,
            broadcast::channel(32).0, cancel_rx.clone()).await.is_err());
        assert!(std::path::Path::new(diff_json["worktree_path"].as_str().unwrap()).is_dir());

        // Reject & Discard -> cleans up worktree, main repo stays v1
        let discarded = engine
            .resume_hitl(
                graph.clone(),
                mock_providers(),
                &paused1.id,
                HitlResumeRequest {
                    node_id: "review".into(),
                    action: HitlAction::RejectAndDiscard,
                    edited_content: None,
                    feedback: Some("不要改动".into()),
                    reject_to_node_id: None,
                    budget_increase_usd: None,
                },
                broadcast::channel(32).0,
                cancel_rx.clone(),
            )
            .await
            .unwrap();
        assert_eq!(discarded.status, RunStatus::Cancelled);
        assert_eq!(discarded.node_states["review"].status, NodeRunStatus::Idle);
        assert_eq!(discarded.progress_total, Some(graph.nodes.len()));
        assert_eq!(tokio::fs::read_to_string(project.join("app.txt")).await.unwrap(), "v1\n");

        // 2. Run again -> Approve -> applies patch cleanly to main repo!
        let paused2 = sample_run(&engine, &graph).await;
        assert_eq!(paused2.status, RunStatus::WaitingHuman);
        assert_eq!(paused2.node_states["route"].status, NodeRunStatus::Passed);
        let second_diff = &paused2.node_states["review"].output.as_ref().unwrap()
            .structured_data.as_ref().unwrap()["git_sandbox"];
        assert_ne!(second_diff["worktree_path"], diff_json["worktree_path"]);
        let approved = engine
            .resume_hitl(
                graph,
                mock_providers(),
                &paused2.id,
                HitlResumeRequest {
                    node_id: "review".into(),
                    action: HitlAction::Approve,
                    edited_content: None,
                    feedback: None,
                    reject_to_node_id: None,
                    budget_increase_usd: None,
                },
                broadcast::channel(32).0,
                cancel_rx,
            )
            .await
            .unwrap();
        assert_eq!(approved.status, RunStatus::Completed);
        assert_eq!(
            tokio::fs::read_to_string(project.join("app.txt")).await.unwrap().trim_end(),
            "v2-from-worktree"
        );

        let _ = tokio::fs::remove_dir_all(&repo).await;
    }
}
