//! Pushes a Stack's docker-compose file to a node and drives `docker
//! compose` against it — see `db::stacks` for the row this operates on and
//! `mod.rs`'s `apply_stacks_for_node`/`teardown_node` for how this gets
//! called from the deploy pipeline.
//!
//! Lives in a directory outside `/root/nullnet` (see `STACKS_ROOT`)
//! deliberately: `deploy::CLEAN_NODE_CMD` (`clean_node`/`teardown_node`)
//! `rm -rf`s that whole tree on every ordinary nullnet redeploy, and a
//! stack's compose file must survive that — nullnet's own binary/service
//! lifecycle and an operator's app-stack lifecycle are independent
//! concerns.

use std::path::Path;

use super::ssh;

pub(crate) const STACKS_ROOT: &str = "/root/nullnet-lab-stacks";

fn stack_dir(name: &str) -> String {
    format!("{STACKS_ROOT}/{name}")
}

/// A stack's `name` (also used verbatim as its on-node directory and
/// `docker compose -p` project name) and a container's `name` are the only
/// user-authored strings this module ever interpolates into a command
/// string run over SSH as root — every other `ssh::exec` caller in this
/// crate only ever passes fixed or server-generated (IP) strings. Restrict
/// both to a safe charset before they ever reach a command string; raw
/// compose YAML content is never interpolated this way — it only ever goes
/// through `ssh::write_remote_file`'s stdin-pipe path (see `apply`).
pub(crate) fn validate_name(name: &str) -> anyhow::Result<()> {
    let ok = !name.is_empty()
        && name.len() <= 63
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.' || c == '-');
    anyhow::ensure!(ok, "invalid name {name:?} — only [a-zA-Z0-9_.-] allowed");
    Ok(())
}

/// nullnet-server pauses a service's backend container(s) once idle (see
/// `members/nullnet-server`'s own timeout/reaper) to save resources
/// between proxied connections — entirely outside nullnet-lab's control or
/// knowledge. Docker refuses a plain `start` (what `docker compose up -d`
/// issues for an already-created container) against a paused container:
/// `Error response from daemon: cannot start a paused container, try
/// unpause instead`. Run before every `up -d` so a stack that happens to be
/// paused reapplies cleanly instead of erroring; harmless (and ignored via
/// `;`, not `&&`) when nothing is paused, including on a stack's very first
/// `apply` where no containers exist yet at all.
fn unpause_then_up(name: &str, dir: &str) -> String {
    format!(
        "docker compose -p {name} -f {dir}/docker-compose.yml unpause 2>/dev/null; \
         docker compose -p {name} -f {dir}/docker-compose.yml up -d --remove-orphans"
    )
}

/// Pushes `compose_yaml` and runs `docker compose up -d` — no image pull,
/// so a routine reapply (e.g. from `apply_stacks_for_node` on every
/// redeploy) never silently re-pulls a `:latest` tag. Returns combined
/// stdout for the caller's log.
pub(crate) async fn apply(
    ip: &str,
    key_path: &Path,
    name: &str,
    compose_yaml: &str,
) -> anyhow::Result<String> {
    validate_name(name)?;
    let dir = stack_dir(name);
    ssh::exec(ip, key_path, &format!("mkdir -p {dir}")).await?;
    ssh::write_remote_file(
        ip,
        key_path,
        &format!("{dir}/docker-compose.yml"),
        compose_yaml,
    )
    .await?;
    ssh::exec(ip, key_path, &unpause_then_up(name, &dir)).await
}

/// Pushes `compose_yaml` (same as `apply` — an `update` must never depend
/// on some earlier `apply` having already landed the file, or a stack
/// that's never been applied on this node yet fails with a bare "no such
/// file or directory" from `docker compose` itself), then `docker compose
/// pull` and `up -d` — for "give me whatever's newest at this image tag",
/// distinct from (and never implied by) a plain `apply`.
pub(crate) async fn update(
    ip: &str,
    key_path: &Path,
    name: &str,
    compose_yaml: &str,
) -> anyhow::Result<String> {
    validate_name(name)?;
    let dir = stack_dir(name);
    ssh::exec(ip, key_path, &format!("mkdir -p {dir}")).await?;
    ssh::write_remote_file(
        ip,
        key_path,
        &format!("{dir}/docker-compose.yml"),
        compose_yaml,
    )
    .await?;
    ssh::exec(
        ip,
        key_path,
        &format!("docker compose -p {name} -f {dir}/docker-compose.yml pull"),
    )
    .await?;
    ssh::exec(ip, key_path, &unpause_then_up(name, &dir)).await
}

/// `docker compose down` (no `-v` — named volumes survive) then removes the
/// stack's directory outright. Best-effort teardown for a stack leaving a
/// node (unpinned, or the node itself leaving its Topology — see
/// `deploy::teardown_node`). Removing the directory (not just `down`)
/// matters because `name` is only unique per-Topology: two different
/// Topologies could each have a stack called the same thing, and if both
/// ever land on the same physical node at different times, a stale
/// directory left behind by `down` alone could leak old files into the
/// next stack of that name.
pub(crate) async fn remove(ip: &str, key_path: &Path, name: &str) -> anyhow::Result<()> {
    validate_name(name)?;
    let dir = stack_dir(name);
    ssh::exec(
        ip,
        key_path,
        &format!("docker compose -p {name} -f {dir}/docker-compose.yml down"),
    )
    .await?;
    ssh::exec(ip, key_path, &format!("rm -rf {dir}")).await?;
    Ok(())
}

pub(crate) async fn restart_container(
    ip: &str,
    key_path: &Path,
    container: &str,
) -> anyhow::Result<()> {
    validate_name(container)?;
    ssh::exec(ip, key_path, &format!("docker restart {container}")).await?;
    Ok(())
}

/// One row of `docker ps -a`, tab-separated (see `list_containers`)  —
/// `stack` is the compose-project label (`com.docker.compose.project`),
/// present only for a container `docker compose up` created, empty for
/// anything started out-of-band the way `nudge_dependent_docker` already
/// tolerates.
pub(crate) struct ContainerInfo {
    pub(crate) id: String,
    pub(crate) name: String,
    pub(crate) image: String,
    pub(crate) state: String,
    pub(crate) status: String,
    pub(crate) stack: Option<String>,
}

fn parse_ps_line(line: &str) -> Option<ContainerInfo> {
    let mut fields = line.splitn(6, '\t');
    let id = fields.next()?.to_string();
    let name = fields.next()?.to_string();
    let image = fields.next()?.to_string();
    let state = fields.next()?.to_string();
    let status = fields.next()?.to_string();
    let stack = fields.next().filter(|s| !s.is_empty()).map(str::to_string);
    Some(ContainerInfo {
        id,
        name,
        image,
        state,
        status,
        stack,
    })
}

/// Every container on this node, managed by us or not — a fixed
/// `--format` string, nothing user-authored interpolated. Same
/// `if command -v docker ...; fi; true` tolerance as `deploy::
/// NUDGE_DOCKER_CMD`: no `docker` binary, or no containers at all, are both
/// fine outcomes here, not failures.
pub(crate) async fn list_containers(
    ip: &str,
    key_path: &Path,
) -> anyhow::Result<Vec<ContainerInfo>> {
    let out = ssh::exec(
        ip,
        key_path,
        r#"if command -v docker >/dev/null 2>&1; then docker ps -a --format '{{.ID}}\t{{.Names}}\t{{.Image}}\t{{.State}}\t{{.Status}}\t{{.Label "com.docker.compose.project"}}'; fi"#,
    )
    .await?;
    Ok(out
        .lines()
        .filter(|l| !l.is_empty())
        .filter_map(parse_ps_line)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validate_name_accepts_ordinary_names() {
        assert!(validate_name("my-app_1.0").is_ok());
    }

    #[test]
    fn validate_name_rejects_empty() {
        assert!(validate_name("").is_err());
    }

    #[test]
    fn validate_name_rejects_shell_metacharacters() {
        assert!(validate_name("web; rm -rf /").is_err());
        assert!(validate_name("web && cat /etc/passwd").is_err());
        assert!(validate_name("$(reboot)").is_err());
        assert!(validate_name("web/../etc").is_err());
    }

    #[test]
    fn validate_name_rejects_overlong() {
        assert!(validate_name(&"a".repeat(64)).is_err());
        assert!(validate_name(&"a".repeat(63)).is_ok());
    }

    #[test]
    fn parse_ps_line_reads_all_fields() {
        let c = parse_ps_line("abc123\tweb-1\tnginx:latest\trunning\tUp 3 hours\tmyapp").unwrap();
        assert_eq!(c.id, "abc123");
        assert_eq!(c.name, "web-1");
        assert_eq!(c.image, "nginx:latest");
        assert_eq!(c.state, "running");
        assert_eq!(c.status, "Up 3 hours");
        assert_eq!(c.stack.as_deref(), Some("myapp"));
    }

    #[test]
    fn parse_ps_line_treats_empty_project_label_as_unmanaged() {
        let c = parse_ps_line("def456\tlegacy\tsome/legacy:v1\texited\tExited (1) 2 minutes ago\t")
            .unwrap();
        assert_eq!(c.stack, None);
    }
}
