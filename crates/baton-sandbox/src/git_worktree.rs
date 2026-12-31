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
    let revision = format!("{base_ref}^{{commit}}");
    let base_commit = git_checked(&repo_root, &["rev-parse", "--verify", "--end-of-options", &revision])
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
        patch_hash: String::new(),
        status: "pending".into(),
        workspace_was_dirty,
    })
}

/// Map a repository subdirectory to its counterpart in the isolated checkout.
pub fn resolve_workdir(diff: &GitSandboxDiff, configured: Option<&str>) -> Result<String> {
    let wt = Path::new(&diff.worktree_path).canonicalize()
        .context("找不到 Git 沙盒工作区")?;
    let path = Path::new(configured.unwrap_or_default().trim());
    let mapped = if path.is_absolute() {
        let repo = Path::new(&diff.repo_path).canonicalize()?;
        let source = path.canonicalize().context("找不到配置的沙盒工作目录")?;
        let relative = source.strip_prefix(&repo).or_else(|_| source.strip_prefix(&wt))
            .context("沙盒工作目录必须位于所选 Git 仓库中")?;
        wt.join(relative)
    } else {
        wt.join(path)
    };
    let dir = mapped.canonicalize().context("工作目录在 Git 沙盒中不存在")?;
    if !dir.starts_with(&wt) || !dir.is_dir() {
        return Err(anyhow!("工作目录必须位于 Git 沙盒内"));
    }
    // Keep the original path form for cmd.exe (canonicalize adds a verbatim prefix on Windows).
    Ok(Path::new(&diff.worktree_path).join(dir.strip_prefix(&wt)?).to_string_lossy().into_owned())
}

// Do not act on a moved checkout or a branch that no longer belongs to this run.
async fn checked_worktree(diff: &GitSandboxDiff) -> Result<&Path> {
    let wt = Path::new(&diff.worktree_path);
    let tmp_root = std::env::temp_dir().join("baton-worktrees");
    if !diff.branch_name.starts_with("baton/sandbox-")
        || wt.parent() != Some(tmp_root.as_path())
        || !wt.join(".git").is_file()
        || git_checked(wt, &["symbolic-ref", "--short", "HEAD"]).await? != diff.branch_name
    {
        return Err(anyhow!("无法确认 Git 沙盒目录及临时分支，已保留工作区"));
    }
    Ok(wt)
}

async fn read_patch(wt: &Path, base_commit: &str) -> Result<Vec<u8>> {
    git_checked(wt, &["add", "-N", "."]).await?;
    let patch = git_output(wt, &[
        "diff", "--binary", "--no-ext-diff", "--no-textconv", "--no-color", base_commit, "--",
    ]).await?;
    if !patch.status.success() {
        return Err(anyhow!("导出沙盒补丁失败: {}", String::from_utf8_lossy(&patch.stderr).trim()));
    }
    Ok(patch.stdout)
}

/// Capture all tracked + untracked file changes inside the worktree as a unified diff.
pub async fn capture_worktree_diff(diff: &mut GitSandboxDiff) -> Result<()> {
    let wt = checked_worktree(diff).await?;
    let patch = read_patch(wt, &diff.base_commit).await?;
    let short_status = git_checked(wt, &["status", "--short"]).await?;
    let stat = git_checked(wt, &["diff", "--stat", &diff.base_commit, "--"]).await?;
    let preview = git_checked(wt, &[
        "diff", "--no-ext-diff", "--no-textconv", "--no-color", &diff.base_commit, "--",
    ]).await?;

    diff.changed_files = short_status.lines().map(str::trim).map(String::from).collect();
    diff.diff_stat = stat;
    diff.patch_hash = blake3::hash(&patch).to_hex().to_string();
    diff.unified_diff = if preview.chars().count() > MAX_DIFF_CHARS {
        let head: String = preview.chars().take(MAX_DIFF_CHARS).collect();
        format!("{head}\n\n... (diff truncated at {MAX_DIFF_CHARS} chars)")
    } else {
        preview
    };
    Ok(())
}

/// Apply exactly the reviewed patch without staging files or leaving conflict markers.
pub async fn apply_worktree_changes(diff: &GitSandboxDiff) -> Result<String> {
    let wt = checked_worktree(diff).await?;
    let patch = read_patch(wt, &diff.base_commit).await?;
    if blake3::hash(&patch).to_hex().as_str() != diff.patch_hash {
        return Err(anyhow!("沙盒文件与审核时的内容不一致，已保留工作区，请重新审核"));
    }
    if patch.is_empty() {
        discard_worktree(diff).await?;
        return Ok("沙盒中无文件变更，已自动清理临时 worktree。".into());
    }

    let patch_file = std::env::temp_dir().join(format!("baton-patch-{}.diff", uuid::Uuid::new_v4()));
    tokio::fs::write(&patch_file, &patch).await?;
    // A failed --3way fallback can modify both the index and the working tree.
    // A normal git apply is atomic and leaves the user's changes alone on conflict.
    let result = git_checked(
        Path::new(&diff.repo_path),
        &["apply", "--whitespace=nowarn", &patch_file.to_string_lossy()],
    ).await;
    let _ = tokio::fs::remove_file(&patch_file).await;
    result.context("将沙盒变更应用到主工作区失败，已保留临时沙盒以便手动处理")?;
    if let Err(err) = discard_worktree(diff).await {
        return Ok(format!("已应用变更，临时分支 `{}` 未能清理：{err}", diff.branch_name));
    }
    Ok(format!(
        "已将 {} 处变更应用到主工作区（{}）并清理临时分支 `{}`。",
        diff.changed_files.len().max(1),
        diff.repo_path,
        diff.branch_name
    ))
}

/// Remove only the registered temporary worktree and its own branch.
pub async fn discard_worktree(diff: &GitSandboxDiff) -> Result<()> {
    checked_worktree(diff).await?;
    let repo = Path::new(&diff.repo_path);
    git_checked(repo, &["worktree", "remove", "--force", &diff.worktree_path]).await?;
    git_checked(repo, &["branch", "-D", "--", &diff.branch_name]).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn init_temp_repo() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("baton-git-test-{}", uuid::Uuid::new_v4()));
        tokio::fs::create_dir_all(&dir).await.unwrap();
        git_checked(&dir, &["init"]).await.unwrap();
        git_checked(&dir, &["config", "core.autocrlf", "false"]).await.unwrap();
        git_checked(&dir, &["config", "user.email", "test@baton.local"]).await.unwrap();
        git_checked(&dir, &["config", "user.name", "Baton Test"]).await.unwrap();
        tokio::fs::write(dir.join("hello.txt"), "hello v1\n").await.unwrap();
        git_checked(&dir, &["add", "."]).await.unwrap();
        git_checked(&dir, &["commit", "-m", "initial"]).await.unwrap();
        dir
    }

    #[tokio::test]
    async fn worktree_maps_subdirectories_and_rejects_outside_paths() {
        let repo = init_temp_repo().await;
        let diff = prepare_worktree(&repo.to_string_lossy(), None, "paths", "test", 1).await.unwrap();
        let wt = Path::new(&diff.worktree_path);
        let subdir = repo.join("sub folder");
        tokio::fs::create_dir(&subdir).await.unwrap();
        tokio::fs::create_dir(wt.join("sub folder")).await.unwrap();
        for path in ["sub folder", subdir.to_str().unwrap()] {
            let resolved = resolve_workdir(&diff, Some(path)).unwrap();
            assert_eq!(Path::new(&resolved), wt.join("sub folder"));
        }
        assert!(resolve_workdir(&diff, Some("..")).is_err());
        assert!(resolve_workdir(&diff, repo.parent().unwrap().to_str()).is_err());
        discard_worktree(&diff).await.unwrap();
        tokio::fs::remove_dir_all(repo).await.unwrap();
    }

    #[tokio::test]
    async fn stale_or_conflicting_patch_never_changes_the_main_checkout() {
        let repo = init_temp_repo().await;
        let mut diff = prepare_worktree(&repo.to_string_lossy(), None, "review", "test", 1).await.unwrap();
        let wt = PathBuf::from(&diff.worktree_path);
        let original = repo.join("hello.txt");
        tokio::fs::write(wt.join("hello.txt"), "reviewed\n").await.unwrap();
        capture_worktree_diff(&mut diff).await.unwrap();
        tokio::fs::write(wt.join("extra.dat"), [0, 1, 2]).await.unwrap();
        assert!(apply_worktree_changes(&diff).await.is_err());
        assert_eq!(tokio::fs::read_to_string(&original).await.unwrap(), "hello v1\n");
        assert!(!repo.join("extra.dat").exists());

        capture_worktree_diff(&mut diff).await.unwrap();
        tokio::fs::write(&original, "new main change\n").await.unwrap();
        git_checked(&repo, &["add", "hello.txt"]).await.unwrap();
        git_checked(&repo, &["commit", "-m", "change base"]).await.unwrap();
        assert!(apply_worktree_changes(&diff).await.is_err());
        assert_eq!(tokio::fs::read_to_string(&original).await.unwrap(), "new main change\n");
        assert!(git_checked(&repo, &["status", "--porcelain"]).await.unwrap().is_empty());
        assert!(wt.is_dir());
        discard_worktree(&diff).await.unwrap();
        tokio::fs::remove_dir_all(repo).await.unwrap();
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
