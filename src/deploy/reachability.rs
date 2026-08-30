//! Pairwise network reachability between candidate Topology nodes — SSHes
//! into each node and asks it to open a raw TCP connection to every other
//! node's IP on port 22 (always open on every node this app manages — it's
//! how `deploy::ssh` itself reaches them), rather than depending on
//! `ping`/`nc` being installed on the golden image. Backs the
//! topology-creation wizard's "verify these nodes can reach each other"
//! step: `deploy::run`'s own `validate_topology` only ever checks that the
//! server/proxy nodes are individually up, never that the whole group can
//! actually talk to one another — that's a real prerequisite for nullnet's
//! own traffic (proxy <-> server, client <-> server) that a botched network
//! config (backend firewall rules, a node put on the wrong VLAN, ...) can
//! violate independently of any single node being "up".

use std::collections::HashMap;

use serde::Serialize;

use super::{node_key, ssh};
use crate::db::Db;
use crate::db::models::Node;

/// One directed check: could `from` reach `to`'s IP. `error` is only set
/// when the check itself couldn't even run (the node has no IP/SSH key
/// yet, or the SSH round-trip to `from` failed outright) — a probe that
/// ran but found the connection refused/timed out just leaves it `None`,
/// since `ok: false` already says everything that case needs to.
#[derive(Serialize, Clone, Debug)]
pub(crate) struct PairResult {
    pub(crate) from_node_id: String,
    pub(crate) to_node_id: String,
    pub(crate) ok: bool,
    pub(crate) error: Option<String>,
}

/// Checks every node in `nodes` can reach every other node — `nodes.len() *
/// (nodes.len() - 1)` directed pairs. One SSH round trip per source node (a
/// single remote script probes all of that node's targets at once, rather
/// than one round trip per pair), and every source node's round trip runs
/// concurrently with the others since none of it needs to be sequential.
pub(crate) async fn check_all(db: &Db, nodes: &[Node]) -> Vec<PairResult> {
    let mut tasks = tokio::task::JoinSet::new();
    for from in nodes {
        let from = from.clone();
        let targets: Vec<(String, String)> = nodes
            .iter()
            .filter(|n| n.id != from.id)
            .filter_map(|n| n.ip.clone().map(|ip| (n.id.clone(), ip)))
            .collect();
        let db = db.clone();
        tasks.spawn(async move { check_from(&db, &from, &targets).await });
    }

    let mut results = Vec::new();
    while let Some(joined) = tasks.join_next().await {
        match joined {
            Ok(pairs) => results.extend(pairs),
            // A task panicking is a bug in this module, not a real
            // "unreachable" verdict worth reporting per-pair — surface it
            // once rather than silently dropping that node's results.
            Err(e) => eprintln!("reachability check task panicked: {e}"),
        }
    }
    results
}

async fn check_from(db: &Db, from: &Node, targets: &[(String, String)]) -> Vec<PairResult> {
    if targets.is_empty() {
        return Vec::new();
    }
    let Some(from_ip) = from.ip.as_deref() else {
        return fail_all(from, targets, "this node has no IP yet");
    };

    let key = match node_key(db, from).await {
        Ok(k) => k,
        Err(e) => return fail_all(from, targets, &e.to_string()),
    };

    let script = build_probe_script(targets);
    match ssh::exec(from_ip, key.path(), &script).await {
        Ok(output) => parse_probe_output(&from.id, targets, &output),
        Err(e) => fail_all(from, targets, &e.to_string()),
    }
}

fn fail_all(from: &Node, targets: &[(String, String)], error: &str) -> Vec<PairResult> {
    targets
        .iter()
        .map(|(to_id, _)| PairResult {
            from_node_id: from.id.clone(),
            to_node_id: to_id.clone(),
            ok: false,
            error: Some(error.to_string()),
        })
        .collect()
}

/// One line per target: `timeout 3 bash -c 'cat < /dev/null > /dev/tcp/<ip>/22'`
/// opens (and immediately closes) a raw TCP connection to port 22, printing
/// `<node_id>:OK`/`<node_id>:FAIL` so the caller can line the output back up
/// with `targets` without depending on line order. Explicitly wrapped in
/// `bash -c` regardless of the remote's own default shell (Ubuntu/Debian's
/// is often `dash`, which doesn't understand `/dev/tcp`), and in `timeout`
/// so a node that's up but firewalled can't hang the whole check.
fn build_probe_script(targets: &[(String, String)]) -> String {
    targets
        .iter()
        .map(|(id, ip)| {
            format!(
                "timeout 3 bash -c 'cat < /dev/null > /dev/tcp/{ip}/22' 2>/dev/null && echo '{id}:OK' || echo '{id}:FAIL'"
            )
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn parse_probe_output(
    from_id: &str,
    targets: &[(String, String)],
    output: &str,
) -> Vec<PairResult> {
    let verdicts: HashMap<&str, bool> = output
        .lines()
        .filter_map(|line| {
            let (id, verdict) = line.trim().split_once(':')?;
            Some((id, verdict == "OK"))
        })
        .collect();
    targets
        .iter()
        .map(|(to_id, _)| {
            let reported = verdicts.get(to_id.as_str());
            PairResult {
                from_node_id: from_id.to_string(),
                to_node_id: to_id.clone(),
                ok: reported.copied().unwrap_or(false),
                error: match reported {
                    Some(true) => None,
                    Some(false) => Some("connection to port 22 failed or timed out".to_string()),
                    None => Some(
                        "no result reported for this node — the probe script may not have finished"
                            .to_string(),
                    ),
                },
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets() -> Vec<(String, String)> {
        vec![
            ("node-b".to_string(), "10.0.0.2".to_string()),
            ("node-c".to_string(), "10.0.0.3".to_string()),
        ]
    }

    #[test]
    fn parses_ok_and_fail_lines_regardless_of_order() {
        let output = "node-c:FAIL\nnode-b:OK\n";
        let results = parse_probe_output("node-a", &targets(), output);
        assert_eq!(results.len(), 2);
        let b = results.iter().find(|r| r.to_node_id == "node-b").unwrap();
        assert!(b.ok);
        assert!(b.error.is_none());
        let c = results.iter().find(|r| r.to_node_id == "node-c").unwrap();
        assert!(!c.ok);
        assert!(c.error.is_some());
    }

    #[test]
    fn treats_a_missing_line_as_a_failure_with_its_own_reason() {
        let output = "node-b:OK\n";
        let results = parse_probe_output("node-a", &targets(), output);
        let c = results.iter().find(|r| r.to_node_id == "node-c").unwrap();
        assert!(!c.ok);
        assert!(c.error.as_deref().unwrap().contains("no result reported"));
    }

    #[test]
    fn probe_script_wraps_each_target_in_bash_dash_c_with_a_timeout() {
        let script = build_probe_script(&targets());
        assert!(script.contains("timeout 3 bash -c 'cat < /dev/null > /dev/tcp/10.0.0.2/22'"));
        assert!(script.contains("node-b:OK"));
        assert!(script.contains("node-c:FAIL"));
    }
}
