use std::path::Path;
use std::process::Command;

/// Clones `repo_url` into `workspace` if it isn't already a checkout there.
pub(crate) fn ensure_cloned(repo_url: &str, workspace: &Path) -> anyhow::Result<()> {
    if workspace.join(".git").exists() {
        return Ok(());
    }
    if let Some(parent) = workspace.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let workspace_str = workspace
        .to_str()
        .ok_or_else(|| anyhow::anyhow!("workspace path is not valid UTF-8"))?;
    run_git(None, &["clone", repo_url, workspace_str])
}

/// Fetches every branch and tag from `origin`, so a ref that only exists
/// upstream can be resolved locally.
pub(crate) fn fetch(workspace: &Path) -> anyhow::Result<()> {
    run_git(Some(workspace), &["fetch", "--prune", "--tags", "origin"])
}

/// Resolves `git_ref` (a branch, tag, or commit sha) to a full commit sha,
/// trying each interpretation in turn.
pub(crate) fn resolve_commit(workspace: &Path, git_ref: &str) -> anyhow::Result<String> {
    for candidate in [
        format!("origin/{git_ref}"),
        format!("refs/tags/{git_ref}"),
        git_ref.to_string(),
    ] {
        if let Ok(sha) = rev_parse(workspace, &format!("{candidate}^{{commit}}")) {
            return Ok(sha);
        }
    }
    anyhow::bail!("could not resolve git ref '{git_ref}' as a branch, tag, or commit")
}

fn rev_parse(workspace: &Path, rev: &str) -> anyhow::Result<String> {
    let output = Command::new("git")
        .current_dir(workspace)
        .args(["rev-parse", "--verify", rev])
        .output()?;
    anyhow::ensure!(output.status.success(), "git rev-parse failed for {rev}");
    Ok(String::from_utf8(output.stdout)?.trim().to_string())
}

/// Checks the workspace out to `sha` (detached), discarding any tracked-file
/// differences from the previous checkout. Untracked files (notably `target/`)
/// are left alone, so incremental builds across successive commits stay fast.
pub(crate) fn checkout(workspace: &Path, sha: &str) -> anyhow::Result<()> {
    run_git(Some(workspace), &["checkout", "--force", "--detach", sha])
}

fn run_git(cwd: Option<&Path>, args: &[&str]) -> anyhow::Result<()> {
    let mut cmd = Command::new("git");
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let status = cmd.args(args).status()?;
    anyhow::ensure!(status.success(), "git {} failed", args.join(" "));
    Ok(())
}
