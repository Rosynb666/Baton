use anyhow::{anyhow, Context, Result};
use baton_schema::GitSandboxDiff;
use std::path::{Path, PathBuf};
use tokio::process::Command;

const MAX_DIFF_CHARS: usize = 160_000;

async fn git_output(cwd: &Path, args: &[&str]) -> Result<std::process::Output> {
    Command::new("git")
        .args(args)
        .current_dir(cwd)
        .kill_on_drop(true)
        .output()
        .await
        .with_context(|| format!("failed to run git {:?} in {}", args, cwd.display()))
}

async fn git_checked(cwd: &Path, args: &[&str]) -> Result<String> {
    let out = git_output(cwd, args).await?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return Err(anyhow!(
            "git {} failed: {}",
            args.join(" "),
            if !stderr.is_empty() { stderr } else { stdout }
        ));
    }
    Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
}

fn sanitize_ref_segment(raw: &str) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .take(24)
        .collect();
    if cleaned.is_empty() {
        "node".into()
    } else {
        cleaned
    }
}

/// Inspect repository state and create an isolated `git worktree` + temporary branch.
pub async fn prepare_worktree(
    repo_path: &str,
    base_branch: Option<&str>,
    run_id: &str,
    node_id: &str,
    iteration: u32,
) -> Result<GitSandboxDiff> {
    let requested = PathBuf::from(repo_path.trim());
    if !requested.is_dir() {
        return Err(anyhow!(
            "Git 沙盒仓库目录不存在或不可访问: {}",
            requested.display()
        ));
    }

    let top_level = git_checked(&requested, &["rev-parse", "--show-toplevel"]).await
        .context("目标目录不是有效的 Git 仓库，无法开启 Git Worktree 沙盒保护")?;
    let repo_root = PathBuf::from(&top_level);

    // Check main working tree status before creating worktree.
    let status_out = git_checked(&repo_root, &["status", "--porcelain"]).await?;
    let workspace_was_dirty = !status_out.trim().is_empty();

    let base_ref = base_branch
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("HEAD");
    let base_commit = git_checked(&repo_root, &["rev-parse", base_ref])
        .await
        .with_context(|| format!("无法解析基准提交或分支 `{base_ref}`（请确认仓库至少有一次提交）"))?;

    let run_short = sanitize_ref_segment(&run_id.chars().take(8).collect::<String>());
    let node_seg = sanitize_ref_segment(node_id);
    let unique = &uuid::Uuid::new_v4().to_string()[..6];
    let branch_name = format!("baton/sandbox-{run_short}-{node_seg}-r{iteration}-{unique}");
    let worktree_dir = std::env::temp_dir()
        .join("baton-worktrees")
        .join(format!("{run_short}-{node_seg}-r{iteration}-{unique}"));
    if let Some(parent) = worktree_dir.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    let wt_str = worktree_dir.to_string_lossy().to_string();
    git_checked(
        &repo_root,
        &["worktree", "add", "-b", &branch_name, &wt_str, &base_commit],
    )
    .await
    .context("创建独立 git worktree 沙盒失败")?;

    Ok(GitSandboxDiff {
        repo_path: repo_root.to_string_lossy().to_string(),
        worktree_path: wt_str,
        branch_name,
        base_commit,
        changed_files: vec![],
        diff_stat: String::new(),
        unified_diff: String::new(),
        status: "pending".into(),
        workspace_was_dirty,
    })
}

/// Capture all tracked + untracked file changes inside the worktree as a unified diff.
pub async fn capture_worktree_diff(diff: &mut GitSandboxDiff) -> Result<()> {
    let wt = PathBuf::from(&diff.worktree_path);
    if !wt.is_dir() {
        return Err(anyhow!(
            "Git worktree 沙盒目录已不存在: {}",
            diff.worktree_path
        ));
    }

    // Mark newly created untracked files as intent-to-add so `git diff HEAD` includes them.
    let _ = git_output(&wt, &["add", "-N", "."]).await;

    let short_status = git_checked(&wt, &["status", "--short"]).await.unwrap_or_default();
    diff.changed_files = short_status
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(String::from)
        .collect();

    diff.diff_stat = git_checked(&wt, &["diff", "--stat", &diff.base_commit])
        .await
        .unwrap_or_default();

    let raw_diff = git_checked(&wt, &["diff", &diff.base_commit])
        .await
        .unwrap_or_default();
    if raw_diff.chars().count() > MAX_DIFF_CHARS {
        let head: String = raw_diff.chars().take(MAX_DIFF_CHARS).collect();
        diff.unified_diff = format!("{head}\n\n... (diff truncated at {MAX_DIFF_CHARS} chars)");
    } else {
        diff.unified_diff = raw_diff;
    }
    Ok(())
}

/// Apply all changes from the sandbox worktree into the main working tree, then clean up worktree & temp branch.
pub async fn apply_worktree_changes(diff: &GitSandboxDiff) -> Result<String> {
    let repo_root = PathBuf::from(&diff.repo_path);
    let wt = PathBuf::from(&diff.worktree_path);
    if !wt.is_dir() {
        return Err(anyhow!(
            "Git worktree 沙盒目录不存在，无法应用变更: {}",
            diff.worktree_path
        ));
    }

    let _ = git_output(&wt, &["add", "-N", "."]).await;
    let patch_out = git_output(&wt, &["diff", "--binary", &diff.base_commit]).await?;
    if !patch_out.status.success() {
        return Err(anyhow!(
            "导出沙盒补丁失败: {}",
            String::from_utf8_lossy(&patch_out.stderr).trim()
        ));
    }

    let patch_bytes = patch_out.stdout;
    if patch_bytes.is_empty() {
        let _ = discard_worktree(diff).await;
        return Ok("沙盒中无文件变更，已自动清理临时 worktree。".into());
    }

    let patch_file = std::env::temp_dir().join(format!("baton-patch-{}.diff", uuid::Uuid::new_v4()));
    tokio::fs::write(&patch_file, &patch_bytes).await?;
    let patch_str = patch_file.to_string_lossy().to_string();

    // Try clean apply first; fall back to 3-way merge if main working tree shifted slightly.
    let apply_direct = git_output(&repo_root, &["apply", "--whitespace=nowarn", &patch_str]).await?;
    let applied = if apply_direct.status.success() {
        Ok(())
    } else {
        let apply_3way = git_output(
            &repo_root,
            &["apply", "--3way", "--whitespace=nowarn", &patch_str],
        )
        .await?;
        if apply_3way.status.success() {
            Ok(())
        } else {
            let err_direct = String::from_utf8_lossy(&apply_direct.stderr).trim().to_string();
            let err_3way = String::from_utf8_lossy(&apply_3way.stderr).trim().to_string();
            Err(anyhow!(
                "将沙盒变更应用到主工作区时发生冲突（临时沙盒已保留以便手动处理）: {} {}",
                err_direct,
                err_3way
            ))
        }
    };
    let _ = tokio::fs::remove_file(&patch_file).await;
    applied?;

    let _ = discard_worktree(diff).await;
    Ok(format!(
        "已将 {} 处变更应用到主工作区（{}）并清理临时分支 `{}`。",
        diff.changed_files.len().max(1),
        diff.repo_path,
        diff.branch_name
    ))
}

/// Remove the temporary git worktree and delete its sandbox branch without touching the main repo.
pub async fn discard_worktree(diff: &GitSandboxDiff) -> Result<()> {
    let repo_root = PathBuf::from(&diff.repo_path);
    let wt = PathBuf::from(&diff.worktree_path);

    if repo_root.is_dir() {
        let _ = git_output(
            &repo_root,
            &["worktree", "remove", "--force", &diff.worktree_path],
        )
        .await;
        let _ = git_output(&repo_root, &["worktree", "prune"]).await;
        let _ = git_output(&repo_root, &["branch", "-D", &diff.branch_name]).await;
    }
    if wt.exists() {
        let _ = tokio::fs::remove_dir_all(&wt).await;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn init_temp_repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("baton-git-test-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        git_checked(&dir, &["init"]).await.unwrap();
        git_checked(&dir, &["config", "user.email", "test@baton.local"]).await.unwrap();
        git_checked(&dir, &["config", "user.name", "Baton Test"]).await.unwrap();
        tokio::fs::write(dir.join("hello.txt"), "hello v1\n").await.unwrap();
        git_checked(&dir, &["add", "."]).await.unwrap();
        git_checked(&dir, &["commit", "-m", "initial"]).await.unwrap();
        dir
    }

    #[tokio::test]
    async fn worktree_isolates_changes_and_supports_apply_and_discard() {
        let repo = init_temp_repo().await;
        let repo_str = repo.to_string_lossy().to_string();

        // 1. Test discard rollback leaves main repo untouched
        let mut diff1 = prepare_worktree(&repo_str, None, "run12345", "agent_a", 1)
            .await
            .unwrap();
        let wt1 = PathBuf::from(&diff1.worktree_path);
        tokio::fs::write(wt1.join("hello.txt"), "discarded edit\n").await.unwrap();
        tokio::fs::write(wt1.join("extra.txt"), "new file\n").await.unwrap();
        capture_worktree_diff(&mut diff1).await.unwrap();

        assert_eq!(diff1.changed_files.len(), 2);
        assert!(diff1.unified_diff.contains("discarded edit"));
        assert!(diff1.unified_diff.contains("new file"));
        assert_eq!(tokio::fs::read_to_string(repo.join("hello.txt")).await.unwrap(), "hello v1\n");

        discard_worktree(&diff1).await.unwrap();
        assert!(!wt1.exists());
        assert_eq!(tokio::fs::read_to_string(repo.join("hello.txt")).await.unwrap(), "hello v1\n");
        assert!(!repo.join("extra.txt").exists());

        // 2. Test approve apply merges edits cleanly into main repo and cleans up worktree
        let mut diff2 = prepare_worktree(&repo_str, None, "run67890", "agent_b", 1)
            .await
            .unwrap();
        let wt2 = PathBuf::from(&diff2.worktree_path);
        tokio::fs::write(wt2.join("hello.txt"), "approved v2\n").await.unwrap();
        tokio::fs::write(wt2.join("added.rs"), "fn ok() {}\n").await.unwrap();
        capture_worktree_diff(&mut diff2).await.unwrap();

        let msg = apply_worktree_changes(&diff2).await.unwrap();
        assert!(msg.contains("主工作区"));
        assert!(!wt2.exists());
        assert_eq!(tokio::fs::read_to_string(repo.join("hello.txt")).await.unwrap(), "approved v2\n");
        assert_eq!(tokio::fs::read_to_string(repo.join("added.rs")).await.unwrap(), "fn ok() {}\n");

        let _ = tokio::fs::remove_dir_all(&repo).await;
    }
}
