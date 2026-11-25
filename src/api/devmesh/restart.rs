use super::{Host, MeshJobs, benchmark, ssh};
use anyhow::{Context, ensure};
use std::time::{Duration, Instant};
use uuid::Uuid;

impl Host {
    async fn restart_check(&self, args: &str) -> anyhow::Result<String> {
        let command = format!(
            "timeout -k 3s 200s python3 {}/mesh_restart.py {} {args}",
            self.dir, self.stack
        );
        tokio::time::timeout(
            Duration::from_secs(205),
            ssh::exec(&self.ip.to_string(), self.key.path(), &command),
        )
        .await
        .context("Restart verification exceeded its deadline")?
    }
}

async fn exercise(manager: &Host, worker: &Host, proxy: &Host) -> anyhow::Result<()> {
    let trace = Uuid::new_v4().simple().to_string();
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
) -> anyhow::Result<()> {
    tokio::try_join!(
        manager.restart_check("baseline"),
        worker.restart_check("baseline")
    )?;
    for (host, unit, label) in [
        (manager, "nullnet-client", "restart_manager"),
        (worker, "nullnet-client", "restart_worker"),
        (proxy, "nullnet-proxy", "restart_proxy"),
        (server, "nullnet-server", "restart_server"),
    ] {
        jobs.check(id, label, "running");
        let trial = async {
            exercise(manager, worker, proxy).await?;
            let ids = server.restart_check("active").await?;
            let ids: Vec<u32> = serde_json::from_str(&ids)?;
            ensure!(!ids.is_empty(), "Missing live networks at restart");
            let data = serde_json::to_string(&ids)?;
            tokio::try_join!(
                manager.write("restart-edges.json", &data),
                worker.write("restart-edges.json", &data)
            )?;
            jobs.line(
                id,
                format!(
                    "Restarting {unit} on {} with {} distinct live networks",
                    host.ip,
                    ids.len()
                ),
            );
            host.restart_check(&format!("restart {unit}")).await?;
            let deadline = Instant::now() + Duration::from_secs(120);
            loop {
                match server.call("ready").await {
                    Ok(_) => break,
                    Err(e) if Instant::now() >= deadline => return Err(e),
                    Err(_) => tokio::time::sleep(Duration::from_secs(2)).await,
                }
            }
            tokio::try_join!(
                manager.restart_check("identity"),
                worker.restart_check("identity")
            )?;
            // Verify retirement before new traffic can cover up a stale route or old network.
            benchmark::clean(server, manager, worker).await?;
            let mark: [u64; 2] = serde_json::from_str(&server.restart_check("watermark").await?)?;
            exercise(manager, worker, proxy).await?;
            server
                .call(&format!(
                    "evidence {} {} {} {} {}",
                    mark[0], manager.ip, worker.ip, proxy.ip, mark[1]
                ))
                .await?;
            let mut all_ids = ids;
            all_ids.extend(serde_json::from_str::<Vec<u32>>(
                &server.restart_check("active").await?,
            )?);
            all_ids.sort_unstable();
            all_ids.dedup();
            let data = serde_json::to_string(&all_ids)?;
            tokio::try_join!(
                manager.write("restart-edges.json", &data),
                worker.write("restart-edges.json", &data)
            )?;
            Ok(())
        }
        .await;
        let idle = benchmark::clean(server, manager, worker).await;
        trial?;
        idle?;
        let (a, b) = tokio::join!(
            manager.restart_check("verify"),
            worker.restart_check("verify")
        );
        a?;
        b?;
        jobs.check(id, label, "passed");
    }
    Ok(())
}
