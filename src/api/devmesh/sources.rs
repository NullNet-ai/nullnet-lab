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
        let mut failures = Vec::new();
        let mut isolation_passed = true;
        for phase in ["outbound", "siblings", "workers", "defaults"] {
            let check = if phase == "outbound" {
                "mixed_egress"
            } else {
                "mixed_isolation"
            };
            let verify_phase = if phase == "outbound" {
                format!("{verify} egress")
            } else {
                if phase == "siblings" {
                    jobs.check(id, check, "running");
                }
                server
                    .sources(&format!("install {token} {nodes} {phase}"))
                    .await?;
                server.sources(&format!("ready {token}")).await?;
                let [since, row]: [u64; 2] =
                    serde_json::from_str(&server.restart_check("watermark").await?)?;
                format!("verify {token} {nodes} {} {since} {row} {phase}", proxy.ip)
            };
            let command = |host: &Host| format!("phase {token} {phase} {} {}", host.ip, proxy.ip);
            let (a, b) = (command(manager), command(worker));
            let (a, b) = tokio::try_join!(manager.sources(&a), worker.sources(&b))?;
            let mut errors: Vec<String> = serde_json::from_str(&a)?;
            errors.extend(serde_json::from_str::<Vec<String>>(&b)?);
            match server.sources(&verify_phase).await {
                Ok(line) if errors.is_empty() => jobs.line(id, line),
                Ok(_) => (),
                Err(error) => errors.push(format!("{error:#}")),
            }
            if !errors.is_empty() {
                if phase != "outbound" {
                    isolation_passed = false;
                }
                jobs.fail(id, check, errors.join("\n"));
                failures.extend(errors);
            } else if phase == "outbound" {
                jobs.check(id, check, "passed");
            }
        }
        if isolation_passed {
            jobs.check(id, "mixed_isolation", "passed");
        }
        let finish = format!("sources-{token}.finish");
        tokio::try_join!(
            manager.write(&finish, "done"),
            worker.write(&finish, "done")
        )?;
        Ok::<_, anyhow::Error>(failures)
    };
    // On early exit the outer run guard stops outstanding units and restores the snapshot.
    let (_, _, failures) =
        tokio::try_join!(manager.sources(&left), worker.sources(&right), checks)?;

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
        "Mixed policy checks failed: {}",
        failures.join(", ")
    );
    Ok(())
}
