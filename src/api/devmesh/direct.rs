use super::{Host, MeshJobs, benchmark};
use anyhow::{Context, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

impl Host {
    async fn direct(&self, args: &str) -> anyhow::Result<Value> {
        let (action, args) = args.split_once(' ').unwrap_or((args, ""));
        let token = self.run_token.as_deref().context("Missing run token")?;
        let command = format!(
            "python3 {}/mesh_direct.py {} {action} {token} {args}",
            self.dir, self.stack
        );
        Ok(serde_json::from_str(&self.script(command).await?)?)
    }

    fn roles(&self, manager: &Host) -> String {
        let mut roles = vec![
            if self.ip == manager.ip {
                "manager"
            } else {
                "worker"
            },
            "nullnet-client",
        ];
        if self.proxy {
            roles.push("nullnet-proxy");
        }
        if self.server {
            roles.push("nullnet-server");
        }
        roles.join(" ")
    }
}

#[derive(Deserialize, PartialEq)]
struct Endpoint {
    ip: std::net::Ipv4Addr,
    task: String,
}

async fn endpoint(host: &Host, service: &str) -> anyhow::Result<Endpoint> {
    Ok(serde_json::from_value(
        host.direct(&format!("endpoint {service}")).await?,
    )?)
}

pub(super) async fn release(manager: &Host, worker: &Host) -> anyhow::Result<()> {
    let a = format!("released {}", manager.roles(manager));
    let b = format!("released {}", worker.roles(manager));
    let (a, b) = tokio::join!(manager.direct(&a), worker.direct(&b));
    a?;
    b?;
    Ok(())
}

pub(super) async fn run(
    manager: &Host,
    worker: &Host,
    server: &Host,
    proxy: &Host,
    jobs: &MeshJobs,
    id: &str,
    rate: u32,
) -> anyhow::Result<Value> {
    let (other, near, far) = if manager.ip == proxy.ip {
        (worker, "web", "api")
    } else {
        (manager, "api", "web")
    };
    benchmark::clean(server, manager, worker).await?;
    let (local, remote) = tokio::try_join!(endpoint(proxy, near), endpoint(other, far))?;
    let node = proxy.direct("node").await?;
    let node = node.as_str().context("Missing Docker node ID")?;
    let roles_a = manager.roles(manager);
    let roles_b = worker.roles(manager);
    let arm_a = format!("arm {roles_a}");
    let arm_b = format!("arm {roles_b}");
    tokio::try_join!(manager.direct(&arm_a), worker.direct(&arm_b))?;
    manager
        .direct(&format!("create {node} {near} {far}"))
        .await?;
    let pid = proxy
        .direct("namespace")
        .await?
        .as_u64()
        .context("Missing generator namespace")?;
    jobs.line(id, "Stopping Nullnet on both nodes for direct HTTPS");
    let pause_a = format!("pause {roles_a}");
    let pause_b = format!("pause {roles_b}");
    tokio::try_join!(manager.direct(&pause_a), worker.direct(&pause_b))?;
    let start = proxy
        .start_time(Instant::now() + Duration::from_secs(8))
        .await?;
    let token = proxy.run_token.as_deref().context("Missing run token")?;
    let load = |service: &str, target: &Endpoint| {
        format!(
            "nsenter -t {pid} -n python3 {}/mesh_direct.py {} load {token} {service} {} {} {} {start}",
            proxy.dir,
            proxy.stack,
            target.ip,
            target.task,
            rate / 2
        )
    };
    jobs.line(id, format!("Direct HTTPS · {rate}/s · 50% per path · 120s"));
    let monitor_a = format!("monitor {roles_a}");
    let monitor_b = format!("monitor {roles_b}");
    let sends = async {
        tokio::try_join!(
            proxy.script(load(near, &local)),
            proxy.script(load(far, &remote))
        )
    };
    let (a, b) = tokio::select! {
        result = sends => result?,
        result = manager.direct(&monitor_a) => anyhow::bail!("Manager monitor stopped: {result:?}"),
        result = worker.direct(&monitor_b) => anyhow::bail!("Worker monitor stopped: {result:?}"),
    };
    let (after_a, after_b) = tokio::try_join!(endpoint(proxy, near), endpoint(other, far))?;
    ensure!(
        local == after_a && remote == after_b,
        "Workload tasks changed during direct HTTPS"
    );
    let a: Value = serde_json::from_str(&a)?;
    let b: Value = serde_json::from_str(&b)?;
    let windows = |v: &Value| -> anyhow::Result<Vec<f64>> {
        ensure!(
            v["warm"]["failed"] == 0 && v["missed"] == 0,
            "Direct HTTPS missed requests"
        );
        let bins = v["warm"]["windows"]
            .as_array()
            .context("Missing direct HTTPS windows")?;
        ensure!(bins.len() == 24, "Incomplete direct HTTPS measurement");
        bins.iter()
            .map(|n| {
                n.as_f64()
                    .filter(|n| *n > 0.0)
                    .context("Empty direct HTTPS window")
            })
            .collect()
    };
    let combined: Vec<_> = windows(&a)?
        .into_iter()
        .zip(windows(&b)?)
        .map(|(a, b)| a + b)
        .collect();
    Ok(
        json!({"phase":"direct", "rate":rate, "complete":true, "drained":true,
        "paths":{"Same-host":a, "Cross-host":b},
        "warm":{"rps":combined.iter().sum::<f64>()/combined.len() as f64,
                "min_window_rps":combined.into_iter().fold(f64::INFINITY, f64::min)}}),
    )
}
