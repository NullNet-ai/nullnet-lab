use super::{Host, MeshJobs, benchmark, ingress};
use anyhow::Context;
use std::time::{Duration, Instant};
use uuid::Uuid;

impl Host {
    pub(super) async fn restart_check(&self, args: &str) -> anyhow::Result<String> {
        let command = format!(
            "timeout -k 3s 200s python3 {}/mesh_restart.py {} {args}",
            self.dir, self.stack
        );
        tokio::time::timeout(Duration::from_secs(205), self.script(command))
            .await
            .context("Restart verification exceeded its deadline")?
    }
}

// The client can interrupt the SSH connection that launched its own restart.
async fn restart_units(host: &Host, token: &str, action: &str) -> anyhow::Result<()> {
    let job = format!("nnlab-op-{token}-{}", Uuid::new_v4().simple());
    let command = format!(
        "systemd-run --quiet --collect --remain-after-exit --unit={job} --property=RuntimeMaxSec=90s python3 {}/mesh_restart.py {} {action}",
        host.dir, host.stack
    );
    let ip = host.ip.to_string();
    // A lost launch reply is ambiguous. Query the named job without submitting it twice.
    let launch = tokio::time::timeout(
        Duration::from_secs(3),
        super::ssh::exec(&ip, host.key.path(), &command),
    )
    .await;
    let query = format!("systemctl show {job}.service -p SubState --value");
    loop {
        if let Ok(Ok(state)) = tokio::time::timeout(
            Duration::from_secs(3),
            super::ssh::exec(&ip, host.key.path(), &query),
        )
        .await
        {
            match state.trim() {
                "exited" => {
                    let stop = format!("systemctl stop {job}.service");
                    super::ssh::exec(&ip, host.key.path(), &stop).await?;
                    return Ok(());
                }
                "running" | "start" => {}
                other => {
                    let journal = format!("journalctl -u {job}.service -n 6 --no-pager");
                    let log = super::ssh::exec(&ip, host.key.path(), &journal).await?;
                    anyhow::bail!(
                        "Restart job on {ip} ended in {other}: {log}; launch: {launch:?}"
                    );
                }
            }
        }
        tokio::time::sleep(Duration::from_millis(300)).await;
    }
}

async fn exercise(manager: &Host, worker: &Host, proxy: &Host, token: &str) -> anyhow::Result<()> {
    let trace = format!("{token}-{}", Uuid::new_v4().simple());
    proxy.call(&format!("start-sink {trace}")).await?;
    let m = format!("warmup manager {} {trace} {}", proxy.ip, manager.ip);
    let w = format!("warmup worker {} {trace} {}", proxy.ip, worker.ip);
    let (a, b) = tokio::join!(manager.call(&m), worker.call(&w));
    proxy.call(&format!("stop-sink {trace}")).await?;
    a?;
    b?;
    Ok(())
}

pub(super) async fn run(
    server: &Host,
    proxy: &Host,
    manager: &Host,
    worker: &Host,
    jobs: &MeshJobs,
    id: &str,
    token: &str,
) -> anyhow::Result<()> {
    let forced_check = || {
        ingress::run(
            server,
            proxy,
            [manager, worker],
            jobs,
            id,
            token,
            ingress::Mode::Forced,
        )
    };
    let mut forced = None;
    let mut failures = Vec::new();
    let mut replay_ids = Vec::<u32>::new();
    let clients = if proxy.ip == worker.ip {
        [
            (manager, "nullnet-client", "restart_manager"),
            (worker, "nullnet-client", "restart_worker"),
        ]
    } else {
        [
            (worker, "nullnet-client", "restart_worker"),
            (manager, "nullnet-client", "restart_manager"),
        ]
    };
    let trials = [
        clients[0],
        (proxy, "nullnet-proxy", "restart_proxy"),
        (server, "nullnet-server", "restart_server"),
        clients[1],
        (server, "deployment", "restart_deploy"),
    ];
    for (index, (host, unit, label)) in trials.into_iter().enumerate() {
        jobs.check(id, label, "running");
        let mut stage = "establish live ingress, backend and egress";
        let mut progress = |next: &'static str| {
            stage = next;
            jobs.line(id, format!("{label}: {next}"));
        };
        let trial = async {
            let (source, service) = if manager.ip == proxy.ip {
                (
                    worker,
                    ["api", "orders", "search", "orders", "ledger"][index],
                )
            } else {
                (
                    manager,
                    ["web", "catalog", "inventory", "catalog", "audit"][index],
                )
            };
            let trace = format!("{token}-{}", Uuid::new_v4().simple());
            proxy
                .call(&format!("start-sink {trace} {} {service}", proxy.ip))
                .await?;
            let restart = async {
                source.call(&format!("restart-traffic {service} {} {} {trace}", proxy.ip, source.ip)).await?;
                let edges = server.restart_check(&format!("active {service} {} {}", source.ip, proxy.ip)).await?;
                let (ids, gateways, held): (Vec<u32>, Vec<u32>, i64) = serde_json::from_str(&edges)?;
                let gateway = gateways.iter().map(u32::to_string).collect::<Vec<_>>().join(" ");
                proxy.restart_check(&format!("gateway-live {gateway}")).await?;
                jobs.line(id, format!("Restarting {unit} on {} with live ingress, backend and egress gateway {gateway}", host.ip));
                progress("restart systemd units");
                if unit == "deployment" {
                    for node in [server, if server.ip == manager.ip { worker } else { manager }] {
                        let mut units = Vec::new();
                        if node.server { units.push("nullnet-server"); }
                        if node.proxy { units.push("nullnet-proxy"); }
                        units.push("nullnet-client");
                        restart_units(node, token, &format!("deploy-restart {}", units.join(" "))).await?;
                    }
                } else {
                    restart_units(host, token, &format!("restart {unit}")).await?;
                }
                Ok::<_, anyhow::Error>((ids, gateway, held))
            }.await;
            proxy.call(&format!("stop-sink {trace}")).await?;
            let (mut ids, gateway, held) = restart?;
            progress("service registration and Swarm identity");
            let deadline = Instant::now() + Duration::from_secs(120);
            loop {
                match server.call("ready").await {
                    Ok(_) => break,
                    Err(e) if Instant::now() >= deadline => return Err(e),
                    Err(_) => tokio::time::sleep(Duration::from_secs(2)).await,
                }
            }
            tokio::try_join!(
                proxy.call("listeners"),
                manager.restart_check("identity"),
                worker.restart_check("identity")
            )?;
            // Verify retirement before new traffic can cover up a stale route or old network.
            if unit == "nullnet-proxy" {
                progress("retire the held proxy ingress session");
                server
                    .restart_check(&format!("ingress-retired {held}"))
                    .await?;
                // The proxy is back. Exercise multiplexing while the previous backend and
                // egress flows consume their normal idle grace. Check global drain afterwards.
                progress("verify multiplexed ingress during backend and egress drain");
                forced = Some(forced_check().await);
            }
            progress("retire gateway rules and bridge");
            proxy
                .restart_check(&format!("gateway-retired {gateway}"))
                .await?;
            progress("drain control-plane sessions and both kernels");
            benchmark::clean(server, manager, worker).await?;
            ids.append(&mut replay_ids);
            let data = serde_json::to_string(&ids)?;
            tokio::try_join!(
                manager.write("restart-edges.json", &data),
                worker.write("restart-edges.json", &data)
            )?;
            tokio::try_join!(
                manager.restart_check("retired"),
                worker.restart_check("retired")
            )?;
            // The regular ten-service workload follows the deployment restart immediately.
            if unit == "deployment" {
                return Ok(());
            }
            progress("replay HTTPS on both nodes");
            let mark: [u64; 2] = serde_json::from_str(&server.restart_check("watermark").await?)?;
            exercise(manager, worker, proxy, token).await?;
            progress("verify replay session history");
            let evidence = server
                .call(&format!(
                    "evidence-ids {} {} {} {} {}",
                    mark[0], manager.ip, worker.ip, proxy.ip, mark[1]
                ))
                .await?;
            replay_ids = serde_json::from_str(&evidence)?;
            Ok::<(), anyhow::Error>(())
        };
        if let Err(error) = trial.await {
            jobs.fail(id, label, format!("{stage}: {error:#}"));
            let (a, b) = tokio::join!(manager.stop_work(token), worker.stop_work(token));
            a?;
            b?;
            if let Ok(active) = server.restart_check("pending").await {
                jobs.line(id, format!("{label} pending sessions: {active}"));
            }
            failures.push(label);
            tokio::try_join!(
                manager.restart_check("identity"),
                worker.restart_check("identity")
            )?;
        }
        if unit != "deployment" && !failures.contains(&label) {
            jobs.check(id, label, "passed");
        }
    }
    // A failed proxy restart must not silently skip the independent multiplexing check.
    if let Err(error) = match forced {
        Some(result) => result,
        None => forced_check().await,
    } {
        jobs.fail(id, "multiplexed", format!("{error:#}"));
        failures.push("multiplexed");
    }
    anyhow::ensure!(
        failures.is_empty(),
        "Failed restart checks: {}",
        failures.join(", ")
    );
    Ok(())
}
