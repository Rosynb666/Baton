// Baton 功能回归测试。放在 crates/baton-server/tests/baton_regression.rs。
// cargo test --locked -p baton-server --test baton_regression regression::
// 直接载入二进制 crate 的原代码，在进程内调用处理函数，不需要启动 HTTP 服务。
include!("../src/main.rs");

#[cfg(test)]
mod regression {
    use super::*;
    use baton_schema::{GenerateWorkflowRequest, HitlAction, NodeRunStatus as N, WorkflowRun};
    use serde_json::Value;

    fn state() -> Arc<AppState> {
        let store = Arc::new(SqliteStore::open(":memory:").unwrap());
        Arc::new(AppState {
            engine: HarnessEngine::new(store.clone()),
            store,
            run_channels: Default::default(),
            run_cancels: Default::default(),
        })
    }

    fn node(id: &str, kind: &str, config: Value) -> Value {
        json!({
            "id": id,
            "label": id,
            "kind": kind,
            "domain_tag": kind,
            "position": {"x": 0, "y": 0},
            "config": config
        })
    }

    fn input(id: &str, text: &str) -> Value {
        node(id, "input", json!({"input_text": text}))
    }

    fn graph(id: &str, nodes: Vec<Value>, links: &[(&str, &str)]) -> WorkflowGraph {
        let edges: Vec<_> = links
            .iter()
            .enumerate()
            .map(|(i, (a, b))| json!({"id": i.to_string(), "source": a, "target": b}))
            .collect();
        serde_json::from_value(json!({
            "id": id,
            "name": id,
            "nodes": nodes,
            "edges": edges,
            "created_at": Utc::now(),
            "updated_at": Utc::now()
        }))
        .unwrap()
    }

    async fn run(s: &Arc<AppState>, g: &WorkflowGraph) -> WorkflowRun {
        let req = StartRunRequest::default();
        let (r, targets) = s.engine.prepare_run(g, &req).unwrap();
        let (tx, _) = broadcast::channel(512);
        let result = s
            .engine
            .execute_run(g.clone(), s.store.provider_map().unwrap(), r, targets, req, tx)
            .await
            .unwrap();
        s.store.load_run(&result.id).unwrap().unwrap()
    }

    async fn approve(
        s: &Arc<AppState>,
        g: &WorkflowGraph,
        r: &WorkflowRun,
        id: &str,
    ) -> WorkflowRun {
        let (tx, _) = broadcast::channel(512);
        let (_cancel, rx) = watch::channel(false);
        let decision = HitlResumeRequest {
            node_id: id.into(),
            action: HitlAction::Approve,
            feedback: None,
            reject_to_node_id: None,
            edited_content: None, budget_increase_usd: None };
        s.engine
            .resume_hitl(
                g.clone(),
                s.store.provider_map().unwrap(),
                &r.id,
                decision,
                tx,
                rx,
            )
            .await
            .unwrap()
    }

    async fn body(r: impl IntoResponse) -> Value {
        let response = r.into_response();
        assert!(response.status().is_success());
        let bytes = axum::body::to_bytes(response.into_body(), 10_000_000)
            .await
            .unwrap();
        serde_json::from_slice(&bytes).unwrap()
    }

    #[tokio::test]
    async fn blank_task_input_is_rejected_before_creating_a_run() {
        let s = state();
        let mut wf = graph("task", vec![input("idea", " \n\t")], &[]);
        wf.nodes[0].label = "产品构想输入".into();
        s.store.upsert_workflow(&wf).unwrap();

        let response = start_run(
            State(s.clone()),
            Path(wf.id.clone()),
            Json(StartRunRequest { force_rerun: true, ..Default::default() }),
        ).await.into_response();
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        let bytes = axum::body::to_bytes(response.into_body(), 4096).await.unwrap();
        let error: Value = serde_json::from_slice(&bytes).unwrap();
        assert!(error["error"].as_str().unwrap().contains("产品构想输入"));
        assert!(s.store.list_runs_for_workflow(&wf.id).unwrap().is_empty());

        let response = start_run(
            State(s.clone()),
            Path(wf.id.clone()),
            Json(StartRunRequest {
                input_overrides: [("idea".into(), "实际任务".into())].into(),
                ..Default::default()
            }),
        ).await.into_response();
        assert_eq!(response.status(), StatusCode::ACCEPTED);

        wf.nodes[0].config.attachments = vec![serde_json::from_value(json!({
            "id": "brief",
            "name": "brief.txt",
            "content_text": "需求描述"
        })).unwrap()];
        s.store.upsert_workflow(&wf).unwrap();
        let response = start_run(State(s), Path(wf.id), Json(StartRunRequest::default()))
            .await.into_response();
        assert_eq!(response.status(), StatusCode::ACCEPTED);
    }

    #[tokio::test]
    async fn draft_export_sanitizes_unsaved_edits_without_overwriting_the_saved_graph() {
        let s = state();
        let mut wf = graph("draft", vec![input("text", "saved")], &[]);
        s.store.upsert_workflow(&wf).unwrap();
        wf.nodes[0].config.input_text = "unsaved sk-proj-abcdefghijklmnopqrstuvwxyz".into();

        let response = export_workflow_draft(
            Path(wf.id.clone()),
            Query(ExportWorkflowQuery::default()),
            Json(wf.clone()),
        ).await;
        let exported = body(response).await;
        assert_eq!(exported["workflow"]["nodes"][0]["config"]["input_text"], "unsaved ${OPENAI_API_KEY}");
        assert_eq!(exported["report"]["redacted_secrets"], 1);
        let saved = s.store.get_workflow(&wf.id).unwrap().unwrap();
        assert_eq!(saved.nodes[0].config.input_text, "saved");

        let mismatch = export_workflow_draft(
            Path("another-id".into()),
            Query(ExportWorkflowQuery::default()),
            Json(wf),
        ).await;
        assert_eq!(mismatch.status(), StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn b01_low_score_needs_revision_or_review() {
        let s = state();
        let g = graph(
            "critic",
            vec![
                input("draft", "draft"),
                node(
                    "check",
                    "critic_gate",
                    json!({
                        "provider_id": "mock-demo",
                        "max_iterations": 3,
                        "pass_score_threshold": 8.5
                    }),
                ),
                node("send", "merge", json!({})),
            ],
            &[("draft", "check"), ("check", "send")],
        );
        let r = run(&s, &g).await;
        let c = &r.node_states["check"];
        assert_ne!(
            r.status,
            RunStatus::Completed,
            "check={:?}, send={:?}, verdict={:?}",
            c.status,
            r.node_states["send"].status,
            c.output.as_ref().and_then(|a| a.structured_data.as_ref())
        );
    }

    #[tokio::test]
    async fn b02_parallel_approvals_are_both_required() {
        let s = state();
        let g = graph(
            "dual",
            vec![
                input("x", "X"),
                input("y", "Y"),
                node("a", "human_checkpoint", json!({})),
                node("b", "human_checkpoint", json!({})),
                node("end", "merge", json!({})),
            ],
            &[("x", "a"), ("y", "b"), ("a", "end"), ("b", "end")],
        );
        let r = run(&s, &g).await;
        assert_eq!(r.node_states["a"].status, N::WaitingHuman);

        let next = approve(&s, &g, &r, "a").await;
        let end = &next.node_states["end"];
        assert_eq!(
            next.status,
            RunStatus::WaitingHuman,
            "b={:?}, end={:?}, output={:?}",
            next.node_states["b"].status,
            end.status,
            end.output.as_ref().map(|a| &a.content)
        );
        assert_eq!(next.node_states["b"].status, N::WaitingHuman);
        assert!(end.output.is_none());
    }

    #[tokio::test]
    async fn b03_nested_approval_stops_parent() {
        let s = state();
        let child = graph(
            "child",
            vec![
                input("x", "DRAFT"),
                node("gate", "human_checkpoint", json!({})),
            ],
            &[("x", "gate")],
        );
        s.store.upsert_workflow(&child).unwrap();
        let parent = graph(
            "parent",
            vec![
                node("sub", "subflow", json!({"subflow_workflow_id": "child"})),
                node("end", "merge", json!({})),
            ],
            &[("sub", "end")],
        );
        let r = run(&s, &parent).await;
        let sub = s.store.list_runs_for_workflow("child").unwrap();
        assert_ne!(
            r.status,
            RunStatus::Completed,
            "child={:?}, sub={:?}, end={:?}",
            sub[0].status,
            r.node_states["sub"].status,
            r.node_states["end"].status
        );
        assert!(r.node_states["end"].output.is_none());
    }

    fn branch(other_kind: &str) -> WorkflowGraph {
        let mut g = graph(
            "branches",
            vec![
                input("x", "apple"),
                node(
                    "route",
                    "router",
                    json!({
                        "enable_cache": true,
                        "routes": [
                            {"label": "A", "keyword_pattern": "apple", "target_handle": "a"},
                            {"label": "B", "keyword_pattern": "pear", "target_handle": "b"}
                        ]
                    }),
                ),
                node("chosen", "merge", json!({})),
                node("other", other_kind, json!({})),
            ],
            &[("x", "route"), ("route", "chosen"), ("route", "other")],
        );
        g.edges[1].source_handle = Some("a".into());
        g.edges[2].source_handle = Some("b".into());
        g
    }

    #[tokio::test]
    async fn b04_cached_router_preserves_branch() {
        let s = state();
        let g = branch("merge");
        let first = run(&s, &g).await;
        assert_eq!(first.node_states["other"].status, N::Skipped);
        let next = run(&s, &g).await;
        assert_eq!(
            next.node_states["other"].status,
            N::Skipped,
            "route={:?}, chosen={:?}",
            next.node_states["route"].status,
            next.node_states["chosen"].status
        );
    }

    #[tokio::test]
    async fn b05_inactive_branch_must_not_prompt() {
        let r = run(&state(), &branch("human_checkpoint")).await;
        assert_eq!(
            r.node_states["other"].status,
            N::Skipped,
            "run={:?}, chosen={:?}",
            r.status,
            r.node_states["chosen"].status
        );
    }

    #[tokio::test]
    async fn b06_manual_arena_requires_choice() {
        let s = state();
        let mut g = graph(
            "compare",
            vec![node(
                "arena",
                "model_arena",
                json!({"arena_mode": "auto_judge", "enable_cache": true}),
            )],
            &[],
        );
        let first = run(&s, &g).await;
        assert_eq!(first.status, RunStatus::Completed);
        g.nodes[0].config.arena_mode = baton_schema::ArenaMode::ManualSelect;
        let second = run(&s, &g).await;

        // 清缓存后运行相同配置，作对照。
        s.store.clear_cache().unwrap();
        let control = run(&s, &g).await;
        assert_eq!(control.status, RunStatus::WaitingHuman);
        assert_eq!(
            second.status,
            control.status,
            "arena={:?}, cache_hits={}",
            second.node_states["arena"].status,
            second.cache_hits
        );
    }

    #[tokio::test]
    async fn b07_missing_provider_must_not_pass_as_mock() {
        let s = state();
        let g = graph(
            "provider",
            vec![node(
                "expert",
                "llm_expert",
                json!({"provider_id": "deleted-provider", "model": "customer-model"}),
            )],
            &[],
        );
        let r = run(&s, &g).await;
        let n = &r.node_states["expert"];
        assert_ne!(
            r.status,
            RunStatus::Completed,
            "node={:?}, actual={:?}",
            n.status,
            n.output.as_ref().map(|a| (&a.provider_used, &a.model_used))
        );
    }

    #[tokio::test]
    async fn b08_reject_cross_workflow_base_run() {
        let s = state();
        let workflow = |id: &str, text: &str| {
            graph(
                id,
                vec![
                    input("x", text),
                    node("a", "prompt_template", json!({"user_template": "{{ input }}"})),
                ],
                &[("x", "a")],
            )
        };
        let a = run(&s, &workflow("wf1", "FROM-WF1")).await;
        let b = workflow("wf2", "FROM-WF2");
        let req = StartRunRequest {
            base_run_id: Some(a.id),
            only_node_id: Some("a".into()),
            ..Default::default()
        };

        // 拒绝不匹配的历史运行，或忽略跨工作流的旧结果，两种行为都可以。
        if let Ok((r, t)) = s.engine.prepare_run(&b, &req) {
            let (tx, _) = broadcast::channel(32);
            let out = s
                .engine
                .execute_run(b, s.store.provider_map().unwrap(), r, t, req, tx)
                .await
                .unwrap();
            let content = out.node_states["a"]
                .output
                .as_ref()
                .map(|a| a.content.as_str());
            assert_ne!(
                content,
                Some("FROM-WF1"),
                "workflow_id={}, a={content:?}",
                out.workflow_id
            );
        }
    }

    #[tokio::test]
    async fn b09_editing_child_invalidates_parent_cache() {
        let s = state();
        let child = |text: &str| graph("child", vec![input("i", text)], &[]);
        let g = graph(
            "parent",
            vec![node(
                "sub",
                "subflow",
                json!({"subflow_workflow_id": "child", "enable_cache": true}),
            )],
            &[],
        );
        s.store.upsert_workflow(&child("VERSION-A")).unwrap();
        let first = run(&s, &g).await;
        assert!(first.node_states["sub"]
            .output
            .as_ref()
            .unwrap()
            .content
            .contains("VERSION-A"));

        s.store.upsert_workflow(&child("VERSION-B")).unwrap();
        let second = run(&s, &g).await;
        let sub = &second.node_states["sub"];
        let content = &sub.output.as_ref().unwrap().content;
        assert!(
            content.contains("VERSION-B"),
            "status={:?}, output={content}",
            sub.status
        );
    }

    #[tokio::test]
    async fn b10_historical_export_preserves_removed_nodes() {
        let s = state();
        let mut g = graph(
            "report",
            vec![
                input("keep", "KEEP"),
                input("old", "MARKER\n```python\nprint(42)\n```"),
            ],
            &[],
        );
        s.store.upsert_workflow(&g).unwrap();
        let r = run(&s, &g).await;
        let before =
            body(extras::export_run_bundle_handler(State(s.clone()), Path(r.id.clone())).await)
                .await;
        assert_eq!(before["extracted_files"].as_array().unwrap().len(), 1);

        g.nodes.pop();
        s.store.upsert_workflow(&g).unwrap();
        let after = body(extras::export_run_bundle_handler(State(s), Path(r.id)).await).await;
        let marker = after["markdown_report"].as_str().unwrap().contains("MARKER");
        let files = after["extracted_files"].as_array().unwrap().len();
        assert!(
            marker && files == 1,
            "marker={marker}, files before=1, after={files}"
        );
    }

    #[test]
    fn b11_reopening_preserves_selected_model() {
        let path = std::env::temp_dir().join(format!("baton-test-{}.db", uuid::Uuid::new_v4()));
        let id = "wf-auto-router";
        {
            let store = SqliteStore::open(&path).unwrap();
            let mut g = store.get_workflow(id).unwrap().unwrap();
            let n = g.nodes.iter_mut().find(|n| n.id == "branch_backend").unwrap();
            n.config.model = Some("gpt-4o".into());
            n.config.provider_id = Some("relay-openai".into());
            store.upsert_workflow(&g).unwrap();
        }
        let g = SqliteStore::open(&path)
            .unwrap()
            .get_workflow(id)
            .unwrap()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let n = g.nodes.iter().find(|n| n.id == "branch_backend").unwrap();
        assert_eq!(n.config.model.as_deref(), Some("gpt-4o"));
    }

    async fn generate(s: &Arc<AppState>, goal: &str) -> WorkflowGraph {
        let req: GenerateWorkflowRequest = serde_json::from_value(json!({"goal": goal})).unwrap();
        let resp = body(extras::generate_workflow_handler(State(s.clone()), Json(req)).await).await;
        serde_json::from_value(resp["workflow"].clone()).unwrap()
    }

    #[tokio::test]
    async fn b12_first_generated_demo_runs() {
        let s = state();
        let g = generate(
            &s,
            "帮我做一个从金融研报与历史数据出发、完成因子回测、Python沙盒校验、数据可视化到撰写汇报PPT的工作流",
        )
        .await;
        let r = run(&s, &g).await;
        assert_eq!(
            r.status,
            RunStatus::Completed,
            "quant_sandbox error={:?}",
            r.node_states
                .get("quant_sandbox")
                .and_then(|n| n.error.as_ref())
        );
    }

    #[tokio::test]
    async fn b13_dangling_edge_cannot_leave_running_snapshot() {
        let s = state();
        let g = graph(
            "import",
            vec![node("end", "merge", json!({}))],
            &[("missing", "end")],
        );
        let req = StartRunRequest::default();
        if let Ok((r, t)) = s.engine.prepare_run(&g, &req) {
            let id = r.id.clone();
            let (tx, _) = broadcast::channel(32);
            let exec = s
                .engine
                .execute_run(g, s.store.provider_map().unwrap(), r, t, req, tx)
                .await;
            let snapshot = s.store.load_run(&id).unwrap().unwrap();
            assert_eq!(
                snapshot.status,
                RunStatus::Failed,
                "engine error={:?}, end={:?}",
                exec.err(),
                snapshot.node_states["end"].status
            );
        }
    }

    #[tokio::test]
    async fn b14_invalid_typescript_fails() {
        let g = graph(
            "typescript",
            vec![node(
                "check",
                "code_sandbox",
                json!({
                    "sandbox_mode": "node_ts_check",
                    "code_template": "const title: string = ;"
                }),
            )],
            &[],
        );
        let r = run(&state(), &g).await;
        assert_eq!(
            r.status,
            RunStatus::Failed,
            "output={:?}",
            r.node_states["check"].output.as_ref().map(|a| &a.content)
        );
    }

    #[tokio::test]
    async fn b15_mismatched_latex_environments_fail() {
        let g = graph(
            "tex",
            vec![
                input("tex", r"\begin{equation}x=1\end{align}"),
                node(
                    "check",
                    "code_sandbox",
                    json!({"sandbox_mode": "latex_syntax_check"}),
                ),
            ],
            &[("tex", "check")],
        );
        let r = run(&state(), &g).await;
        assert_eq!(
            r.status,
            RunStatus::Failed,
            "output={:?}",
            r.node_states["check"].output.as_ref().map(|a| &a.content)
        );
    }

    #[tokio::test]
    async fn b16_packing_middle_nodes_preserves_input() {
        let s = state();
        let template = |id: &str| node(id, "prompt_template", json!({"user_template": "{{ input }}"}));
        let original = graph(
            "original",
            vec![input("x", "OUTER-INPUT"), template("a"), template("b")],
            &[("x", "a"), ("a", "b")],
        );
        let before = run(&s, &original).await;
        assert_eq!(before.node_states["b"].output.as_ref().unwrap().content, "OUTER-INPUT");

        // 重建 App.tsx 中选中 a、b 后得到的内联子图，只有两个模板节点。
        let child = graph("inline", vec![template("a"), template("b")], &[("a", "b")]);
        let packed = graph(
            "packed",
            vec![
                input("x", "OUTER-INPUT"),
                node("sub", "subflow", json!({
                    "user_template": "{{ input }}", "subflow_inline_graph": child
                })),
            ],
            &[("x", "sub")],
        );
        let after = run(&s, &packed).await;
        let output = &after.node_states["sub"].output.as_ref().unwrap().content;
        assert!(output.contains("OUTER-INPUT"), "run={:?}, output={output:?}", after.status);
    }

    #[tokio::test]
    async fn b17_relative_agent_bundle_files_are_resolvable() {
        // 只在新建的相对目录中用 shell 内建 test 检查两个文件，不启动任何外部模型。
        let dir = format!("baton bundle check {}", uuid::Uuid::new_v4());
        std::fs::create_dir(&dir).unwrap();
        #[cfg(target_os = "windows")]
        let check_cmd = r#"if exist "{{runbook}}" (if exist "{{manifest}}" (exit /b 0) else (exit /b 1)) else (exit /b 1)"#;
        #[cfg(not(target_os = "windows"))]
        let check_cmd = r#"test -f "{{runbook}}" && test -f "{{manifest}}""#;

        let req = LaunchAgentRequest {
            agent: baton_schema::AgentHarnessKind::CustomCli,
            routing_profile_id: None,
            workspace_dir: Some(dir.clone()),
            launch_mode: baton_schema::AgentLaunchMode::Auto,
            desktop_app: None,
            custom_command: Some(check_cmd.into()),
            execute_now: true,
        };
        let g = graph("bundle", vec![input("x", "x")], &[]);
        let out = launch_or_export_agent(&g, &HashMap::new(), None, &req).await.unwrap();
        let created = std::path::Path::new(&out.runbook_path).is_file()
            && std::path::Path::new(&out.manifest_path).is_file();
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(created && out.executed);
        assert_eq!(
            out.execution_status, "completed",
            "created={created}, command={}, stderr={}", out.launch_command, out.stderr_preview
        );
    }

    #[test]
    fn b18_deleted_builtin_workflow_stays_deleted() {
        let path = std::env::temp_dir().join(format!("baton-test-{}.db", uuid::Uuid::new_v4()));
        let id = "wf-auto-router";
        {
            let store = SqliteStore::open(&path).unwrap();
            assert!(store.get_workflow(id).unwrap().is_some());
            store.delete_workflow(id).unwrap();
            assert!(store.get_workflow(id).unwrap().is_none());
        }
        let restored = SqliteStore::open(&path).unwrap().get_workflow(id).unwrap().is_some();
        std::fs::remove_file(&path).unwrap();
        assert!(!restored, "{id} was restored on reopen");
    }

    #[tokio::test]
    async fn control_builtin_checkpoint_resumes() {
        let s = state();
        let g = s.store.get_workflow("wf-research-flagship").unwrap().unwrap();
        let r = run(&s, &g).await;
        assert_eq!(r.status, RunStatus::WaitingHuman);
        let next = approve(&s, &g, &r, "human_gate").await;
        assert_eq!(next.status, RunStatus::Completed);
        assert_eq!(next.node_states["critic_claude"].status, N::Passed);
    }

    #[tokio::test]
    async fn control_other_generated_demos() {
        for goal in [
            "搭建一个全栈 AI Agent 知识库系统：系统架构拆解、后端与RAG评测、前端控制台并排对比（A/B竞技场盲测）、安全审计循环",
            "做一个跨学科科研论文工作流：理论公式推导+LaTeX校验、深度学习PINN实验+Python沙盒、顶刊数据图可视化、Gemini论文整合与审稿打回",
        ] {
            let s = state();
            let g = generate(&s, goal).await;
            let r = run(&s, &g).await;
            let errors: Vec<_> = r
                .node_states
                .values()
                .filter_map(|n| n.error.as_ref())
                .collect();
            assert_eq!(r.status, RunStatus::Completed, "goal={goal}, errors={errors:?}");
        }
    }

    async fn read_late_event(s: &Arc<AppState>, run_id: &str) -> Value {
        let res = stream_run_events(State(s.clone()), Path(run_id.to_owned())).await;
        assert_eq!(res.status(), StatusCode::OK);
        let bytes = tokio::time::timeout(
            std::time::Duration::from_secs(2),
            axum::body::to_bytes(res.into_body(), 100_000),
        ).await.expect("late event stream should close").unwrap();
        let line = std::str::from_utf8(&bytes).unwrap().trim().strip_prefix("data:").unwrap();
        serde_json::from_str(line.trim()).unwrap()
    }

    async fn post_approval(s: &Arc<AppState>, run_id: &str, node_id: &str) -> StatusCode {
        let decision = HitlResumeRequest {
            node_id: node_id.into(), action: HitlAction::Approve,
            feedback: None, reject_to_node_id: None, edited_content: None, budget_increase_usd: None };
        let version = s.store.load_run(run_id).unwrap().unwrap().updated_at;
        let request = CheckpointDecision { expected_updated_at: Some(version), resume: decision };
        resume_run_hitl(State(s.clone()), Path(run_id.to_owned()), Json(request))
            .await.into_response().status()
    }

    #[tokio::test]
    async fn late_sse_replays_checkpoint_and_completion_after_single_resume() {
        let s = state();
        let g = graph("approval", vec![
            input("a", "draft"),
            node("gate", "human_checkpoint", json!({"hitl_instructions":"check draft"})),
            node("end", "merge", json!({})),
        ], &[("a", "gate"), ("gate", "end")]);
        s.store.upsert_workflow(&g).unwrap();
        let r = run(&s, &g).await;
        let waiting = read_late_event(&s, &r.id).await;
        assert_eq!(waiting["type"], "human_input_required");
        assert_eq!(waiting["node_id"], "gate");
        assert_eq!(waiting["instructions"], "check draft");
        let stale: CheckpointDecision = serde_json::from_value(json!({
            "node_id": "gate", "action": "approve", "expected_updated_at": "2020-01-01T00:00:00Z"
        })).unwrap();
        let result = resume_run_hitl(State(s.clone()), Path(r.id.clone()), Json(stale)).await;
        assert_eq!(result.into_response().status(), StatusCode::CONFLICT);
        assert_eq!(post_approval(&s, &r.id, "a").await, StatusCode::CONFLICT);
        // The live graph may change between submission and approval.
        s.store.upsert_workflow(&graph("approval", vec![input("new", "new")], &[])).unwrap();
        assert_eq!(post_approval(&s, &r.id, "gate").await, StatusCode::ACCEPTED);
        assert_eq!(post_approval(&s, &r.id, "gate").await, StatusCode::CONFLICT);
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            while s.run_cancels.lock().unwrap().contains_key(&r.id) {
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        let latest = s.store.load_run(&r.id).unwrap().unwrap();
        assert_eq!(latest.status, RunStatus::Completed);
        assert_eq!(latest.node_states["end"].status, N::Passed);
        assert_eq!(latest.node_states["gate"].history.len(), r.node_states["gate"].history.len() + 1);
        let final_event = read_late_event(&s, &r.id).await;
        assert_eq!(final_event["type"], "run_completed");
        assert_eq!(final_event["status"], "completed");
        assert_eq!(final_event["run_id"], r.id);
        assert!(s.run_channels.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn nested_run_does_not_accept_an_independent_approval() {
        let s = state();
        let child = graph("inner", vec![
            input("a", "draft"), node("gate", "human_checkpoint", json!({})),
        ], &[("a", "gate")]);
        s.store.upsert_workflow(&child).unwrap();
        let parent = graph("outer", vec![
            node("sub", "subflow", json!({"subflow_workflow_id":"inner"})),
        ], &[]);
        let parent_run = run(&s, &parent).await;
        let child_run = &s.store.list_runs_for_workflow("inner").unwrap()[0];
        assert_eq!(child_run.parent_run_id.as_ref(), Some(&parent_run.id));
        assert_eq!(post_approval(&s, &child_run.id, "gate").await, StatusCode::CONFLICT);
        assert_eq!(s.store.load_run(&child_run.id).unwrap().unwrap().status, RunStatus::WaitingHuman);
    }

    #[tokio::test]
    async fn legacy_export_recovers_orphaned_artifacts_without_snapshot() {
        let s = state();
        let g = graph("old", vec![input("gone", "ORIGINAL\n```python\nprint(42)\n```")], &[]);
        let mut old = run(&s, &g).await;
        old.workflow_snapshot = None;
        s.store.save_run(&old).unwrap();
        s.store.upsert_workflow(&graph("old", vec![input("new", "new")], &[])).unwrap();
        let result = body(extras::export_run_bundle_handler(State(s), Path(old.id)).await).await;
        assert!(result["markdown_report"].as_str().unwrap().contains("ORIGINAL"));
        assert_eq!(result["extracted_files"].as_array().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn template_input_follows_graph_edge_order() {
        let s = state();
        for (first, second) in [("z", "a"), ("a", "z")] {
            let g = graph("join", vec![
                input("z", "word_z"), input("a", "word_a"),
                node("merge", "prompt_template", json!({"user_template": "{{ input }}"})),
            ], &[(first, "merge"), (second, "merge")]);
            let r = run(&s, &g).await;
            let output = &r.node_states["merge"].output.as_ref().unwrap().content;
            assert!(output.find(&format!("word_{first}")).unwrap()
                < output.find(&format!("word_{second}")).unwrap(), "{output}");
        }
    }
}

#[cfg(test)]
mod release_041 {
    use super::*;
    use baton_schema::{AgentHarnessKind, AgentLaunchMode, HitlAction, ProviderKind};

    fn fixture() -> Arc<AppState> {
        let store = Arc::new(SqliteStore::open(":memory:").unwrap());
        Arc::new(AppState {
            engine: HarnessEngine::new(store.clone()), store,
            run_channels: Default::default(), run_cancels: Default::default(),
        })
    }

    #[test]
    fn execution_lock_prevents_a_second_owner_and_releases_on_drop() {
        let path = std::env::temp_dir().join(format!("baton-{}", uuid::Uuid::new_v4()));
        let owner = lock_execution_db(&path).unwrap();
        assert!(lock_execution_db(&path).is_err());
        drop(owner);
        drop(lock_execution_db(&path).unwrap());
        std::fs::remove_file(path.with_extension("baton-lock")).unwrap();
    }

    #[test]
    fn restart_recovers_only_running_records_once() {
        let s = fixture();
        let graph = s.store.get_workflow("wf-product-strategy").unwrap().unwrap();
        for status in [RunStatus::WaitingHuman, RunStatus::Completed, RunStatus::Running] {
            let (mut run,_) = s.engine.prepare_run(&graph, &StartRunRequest::default()).unwrap();
            run.status = status.clone();
            run.node_states.get_mut("comp_gemini").unwrap().status = NodeRunStatus::Running;
            s.store.save_run(&run).unwrap();
            let interrupted = status == RunStatus::Running;
            assert_eq!(s.store.recover_interrupted_runs().unwrap(), usize::from(interrupted));
            let saved = s.store.load_run(&run.id).unwrap().unwrap();
            if interrupted {
                assert_eq!(saved.status, RunStatus::Failed);
                assert!(saved.node_states["comp_gemini"].error.as_ref().unwrap().contains("中断"));
            } else {
                assert_eq!(saved.status, status);
            }
            assert_eq!(s.store.recover_interrupted_runs().unwrap(),0);
        }
    }

    #[tokio::test]
    async fn desktop_export_ignores_hidden_cli_and_records_the_real_address() {
        let s = fixture();
        let graph = s.store.get_workflow("wf-product-strategy").unwrap().unwrap();
        let dest = std::env::temp_dir().join(format!("baton-export-{}",uuid::Uuid::new_v4()));
        let req = LaunchAgentRequest {
            agent: AgentHarnessKind::DeepseekHarness, launch_mode: AgentLaunchMode::Desktop,
            desktop_app: None, custom_command: Some("obsolete-placeholder".into()),
            routing_profile_id: None, workspace_dir: Some(dest.to_string_lossy().into_owned()),
            execute_now: false,
        };
        let result = launch_or_export_at(&graph, &HashMap::new(), None, &req,
            Some("127.0.0.1:49191".parse().unwrap())).await.unwrap();
        assert!(!result.executed && !result.clipboard_copied);
        assert_eq!(result.launch_mode_used, AgentLaunchMode::Desktop);
        assert!(!result.launch_command.contains("obsolete-placeholder"));
        assert!(result.runbook_markdown.contains("127.0.0.1:49191/api/runs/replay"));
        let manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(result.manifest_path).unwrap()).unwrap();
        assert_eq!(manifest["launch_mode"], "desktop");
        let snapshot: serde_json::Value = serde_json::from_slice(
            &std::fs::read(PathBuf::from(result.bundle_dir).join("workflow.baton.json")).unwrap()
        ).unwrap();
        std::fs::remove_dir_all(dest).unwrap();
        assert_eq!(snapshot, manifest["workflow"]);
        let api_graph: serde_json::Value = serde_json::from_slice(&serde_json::to_vec(&graph).unwrap()).unwrap();
        assert_eq!(manifest["workflow"]["nodes"], api_graph["nodes"]);
    }

    #[tokio::test]
    async fn replay_rejects_changed_graph_without_starting_a_run() {
        let s = fixture();
        let mut graph = s.store.get_workflow("wf-product-strategy").unwrap().unwrap();
        graph.nodes[0].config.input_text = "not the saved graph".into();
        let res = replay_manifest(State(s.clone()),Json(ReplayManifest {
            workflow: graph, routing_profile_id: None,
        })).await;
        assert_eq!(res.status(),StatusCode::CONFLICT);
        assert!(s.store.list_runs_for_workflow("wf-product-strategy").unwrap().is_empty());
    }

    #[tokio::test]
    async fn empty_desktop_approval_does_not_claim_checkpoint() {
        let s = fixture();
        let graph = s.store.get_workflow("wf-product-strategy").unwrap().unwrap();
        let (mut r,_) = s.engine.prepare_run(&graph, &StartRunRequest::default()).unwrap();
        let node_id = "comp_gemini".to_string();
        r.status = RunStatus::WaitingHuman;
        let st = r.node_states.get_mut(&node_id).unwrap();
        st.status = NodeRunStatus::WaitingHuman;
        st.output = Some(Artifact {node_id: node_id.clone(), content: String::new(),
            structured_data: Some(json!({"desktop_handoff": true})), cache_key: String::new(),
            provider_used: None, model_used: None, usage: UsageStats::default(), iteration: 1,
            created_at: Utc::now()});
        s.store.save_run(&r).unwrap();
        let decision = CheckpointDecision { expected_updated_at: Some(r.updated_at),
            resume: HitlResumeRequest {node_id, action: HitlAction::Approve,
                edited_content: Some("  ".into()), feedback: None, reject_to_node_id: None, budget_increase_usd: None } };
        let result = resume_run_hitl(State(s.clone()), Path(r.id.clone()), Json(decision)).await.into_response();
        assert_eq!(result.status(), StatusCode::BAD_REQUEST);
        assert_eq!(s.store.load_run(&r.id).unwrap().unwrap().status, RunStatus::WaitingHuman);
        assert_eq!(s.store.provider_map().unwrap()["cli-deepseek"].kind,ProviderKind::AgentDesktop);
    }
}
