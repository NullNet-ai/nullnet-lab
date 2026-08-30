//! Lists branches/tags available upstream — no local clone needed, unlike
//! `builder::local::git` (which operates on an existing checkout to
//! actually run a build). Backs the UI's git-ref picker (`GET /api/
//! git-refs`, `api::builds::list_git_refs`) so operators pick a real ref
//! instead of typing one from memory, and works even before any builder
//! kind has been chosen or any build has ever run.

use std::process::Command;

pub(crate) struct GitRefs {
    pub(crate) branches: Vec<String>,
    pub(crate) tags: Vec<String>,
}

/// Runs `git ls-remote --heads --tags <repo_url>` and parses out branch/tag
/// names. Genuinely blocking (`Command::output`) — callers run this inside
/// `spawn_blocking`.
pub(crate) fn list(repo_url: &str) -> anyhow::Result<GitRefs> {
    let output = Command::new("git")
        .args(["ls-remote", "--heads", "--tags", repo_url])
        .output()?;
    anyhow::ensure!(
        output.status.success(),
        "git ls-remote failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    let mut branches = Vec::new();
    let mut tags = Vec::new();
    for line in String::from_utf8(output.stdout)?.lines() {
        let Some((_, reference)) = line.split_once('\t') else {
            continue;
        };
        if let Some(name) = reference.strip_prefix("refs/heads/") {
            branches.push(name.to_string());
        } else if let Some(name) = reference.strip_prefix("refs/tags/") {
            // Annotated tags list twice — the tag object itself, and its
            // `^{}`-suffixed peel to the commit it points at. Strip the
            // suffix so both collapse to the same entry (`dedup` below).
            tags.push(name.strip_suffix("^{}").unwrap_or(name).to_string());
        }
    }
    branches.sort();
    branches.dedup();
    tags.sort();
    tags.dedup();
    Ok(GitRefs { branches, tags })
}
