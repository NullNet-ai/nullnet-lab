use super::{Host, MeshJobs, benchmark};
use anyhow::{Context, ensure};
use serde_json::Value;

impl Host {
    async fn sources(&self, args: &str) -> anyhow::Result<String> {
        self.script(format!(
            "python3 {}/mesh_sources.py {} {args}",
            self.dir, self.stack
        ))
        .await
    }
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
    jobs.check(id, "mixed", "running");
    let nodes = format!("{} {}", manager.ip, worker.ip);
    let sink = format!("{token}-sources");
    proxy.call(&format!("start-sink {sink}")).await?;
    server.sources(&format!("install {token} {nodes}")).await?;
    let left = format!("serve {token} {nodes} manager");
    let right = format!("serve {token} {} {} worker", worker.ip, manager.ip);
    let checks = async {
        let ready = format!("listening {token}");
        tokio::try_join!(manager.sources(&ready), worker.sources(&ready))?;
        server.sources(&format!("ready {token}")).await?;
        let [since, row]: [u64; 2] =
            serde_json::from_str(&server.restart_check("watermark").await?)?;
        let collect = |host: &Host| format!("collect {token} {} {}", host.ip, proxy.ip);
        let (a, b) = (collect(manager), collect(worker));
        let (a, b) = tokio::try_join!(manager.sources(&a), worker.sources(&b))?;
        let reports: [Value; 2] = [serde_json::from_str(&a)?, serde_json::from_str(&b)?];
        server
            .write(
                &format!("sources-{token}.report"),
                &serde_json::to_string(&reports)?,
            )
            .await?;
        let verify = format!("verify {token} {nodes} {} {since} {row}", proxy.ip);
        jobs.line(id, server.sources(&format!("{verify} traffic")).await?);
        jobs.check(id, "mixed", "passed");
        jobs.check(id, "mixed_egress", "running");
        let go = format!("sources-{token}.egress");
        tokio::try_join!(manager.write(&go, "go"), worker.write(&go, "go"))?;
        Ok::<_, anyhow::Error>(verify)
    };
    // On early exit the outer run guard stops outstanding units and restores the snapshot.
    let (a, b, verify) = tokio::try_join!(manager.sources(&left), worker.sources(&right), checks)?;
    let mut failures: Vec<String> = serde_json::from_str(&a)?;
    failures.extend(serde_json::from_str::<Vec<String>>(&b)?);
    match server.sources(&format!("{verify} egress")).await {
        Ok(line) => jobs.line(id, line),
        Err(error) => failures.push(format!("{error:#}")),
    }
    if failures.is_empty() {
        jobs.check(id, "mixed_egress", "passed");
    } else {
        jobs.fail(id, "mixed_egress", failures.join("\n"));
    }

    jobs.check(id, "mixed_restore", "running");
    let restore = format!("restore {token}");
    tokio::try_join!(manager.sources(&restore), worker.sources(&restore))?;
    proxy.call(&format!("stop-sink {sink}")).await?;
    server
        .call("ready")
        .await
        .context("Restoring Swarm placement")?;
    proxy.call("listeners").await?;
    benchmark::clean(server, manager, worker).await?;
    tokio::try_join!(manager.sources("retired"), worker.sources("retired"))?;
    jobs.check(id, "mixed_restore", "passed");
    ensure!(
        failures.is_empty(),
        "Mixed egress failed: {}",
        failures.join(", ")
    );
    Ok(())
}
