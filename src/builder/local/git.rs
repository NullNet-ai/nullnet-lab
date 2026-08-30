use std::path::Path;
use std::process::{Command, Output};

/// Clones `repo_url` into `workspace` if it isn't already a checkout there.
/// Returns the captured output text (empty if it was already cloned) — see
/// `run_git`'s doc comment for why every git call here returns this rather
/// than `()`.
pub(crate) fn ensure_cloned(repo_url: &str, workspace: &Path) -> anyhow::Result<String> {
    if workspace.join(".git").exists() {
        return Ok("already cloned".to_string());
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
pub(crate) fn fetch(workspace: &Path) -> anyhow::Result<String> {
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
/// differences from the previous checkout. Pair with `clean` (see its doc
/// comment) to also discard untracked leftovers — `checkout --force` alone
/// doesn't touch those.
pub(crate) fn checkout(workspace: &Path, sha: &str) -> anyhow::Result<String> {
    run_git(Some(workspace), &["checkout", "--force", "--detach", sha])
}

/// Removes every untracked file/directory from the workspace, *including*
/// gitignored ones (`-x`) — most importantly `target/` (both the root
/// workspace's and `ebpf/`'s own, separate one), plus anything a prior
/// build left half-written if it was interrupted. Run before every
/// `checkout` so each build starts from a truly clean tree rather than
/// reusing incremental compile state across commits — this trades away
/// incremental-build speed for not carrying forward whatever put a
/// previous build in a broken state.
pub(crate) fn clean(workspace: &Path) -> anyhow::Result<String> {
    run_git(Some(workspace), &["clean", "-fdx"])
}

/// Runs `git`, capturing stdout+stderr instead of inheriting the parent
/// process's (as `.status()` would) — every caller here feeds this text
/// into its build step's `output` column (see `builder::local::run_step`),
/// so an operator can see exactly what a step did without going to the
/// server's own console.
fn run_git(cwd: Option<&Path>, args: &[&str]) -> anyhow::Result<String> {
    let mut cmd = Command::new("git");
    if let Some(cwd) = cwd {
        cmd.current_dir(cwd);
    }
    let output = cmd.args(args).output()?;
    let text = combined_output(&output);
    anyhow::ensure!(
        output.status.success(),
        "git {} failed:\n{text}",
        args.join(" ")
    );
    Ok(text)
}

/// stdout followed by stderr, both lossily decoded — good enough for a
/// human-readable step log, not meant to be parsed back.
pub(crate) fn combined_output(output: &Output) -> String {
    let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
    let stderr = String::from_utf8_lossy(&output.stderr);
    if !stderr.is_empty() {
        if !text.is_empty() {
            text.push('\n');
        }
        text.push_str(&stderr);
    }
    text
}
