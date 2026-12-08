use super::{Host, MeshJobs};
use anyhow::{Context, ensure};
use serde_json::Value;

async fn load(
    proxy: &Host,
    other: &Host,
    near: &str,
    far: &str,
    offset: u32,
    rate: u32,
    seconds: u32,
) -> anyhow::Result<Value> {
    let same = format!(
        "check-load {near} same {} {offset} {rate} {seconds}",
        proxy.ip
    );
    let cross = format!(
        "check-load {far} cross {} {offset} {rate} {seconds}",
        proxy.ip
    );
    let (a, b) = tokio::join!(proxy.bench(&same), other.bench(&cross));
    let (a, b) = (a?, b?);
    Ok(
        serde_json::json!({"complete": a["complete"] == true && b["complete"] == true, "same": a, "cross": b}),
    )
}

#[derive(Clone, Copy)]
pub(super) enum Mode {
    Forced,
    Adaptive,
}

pub(super) async fn run(
    server: &Host,
    proxy: &Host,
    [manager, worker]: [&Host; 2],
    jobs: &MeshJobs,
    id: &str,
    token: &str,
    mode: Mode,
) -> anyhow::Result<()> {
    let other = if proxy.ip == manager.ip {
        worker
    } else {
        manager
    };

    let check = match mode {
        Mode::Forced => "multiplexed",
        Mode::Adaptive => "adaptive",
    };
    jobs.check(id, check, "running");
    let outcome = async {
        proxy
            .bench(&format!("start-return {token} {}", other.ip))
            .await?;
        let result = trials(
            server,
            [proxy, other],
            proxy.ip == manager.ip,
            jobs,
            id,
            token,
            mode,
        )
        .await;
        proxy.bench(&format!("stop-return {token}")).await?;
        result
    }
    .await;
    match &outcome {
        Ok(()) => jobs.check(id, check, "passed"),
        Err(error) => jobs.fail(id, check, format!("{error:#}")),
    }
    outcome
}

async fn trials(
    server: &Host,
    [proxy, other]: [&Host; 2],
    proxy_is_manager: bool,
    jobs: &MeshJobs,
    id: &str,
    token: &str,
    mode: Mode,
) -> anyhow::Result<()> {
    let (near, far) = if proxy_is_manager {
        ("web", "api")
    } else {
        ("api", "web")
    };

    server.bench("check-ingress-idle").await?;
    if matches!(mode, Mode::Forced) {
        let forced = async {
        server.bench(&format!("limit {token}")).await?;
        let mark: [u64; 2] = serde_json::from_str(&server.restart_check("watermark").await?)?;
        let m = format!("multiplexed-snapshot {} {}", proxy.ip, other.ip);
        let w = format!("multiplexed-snapshot {} {}", other.ip, proxy.ip);
        let (mb, wb) = tokio::try_join!(proxy.call(&m), other.call(&w))?;
        let delivered = load(proxy, other, near, far, 0, 2, 4).await?;
        ensure!(
            delivered["complete"] == true,
            "Forced multiplexed HTTPS failed: {delivered}"
        );
        server
            .bench(&format!("check-groups {} {}", proxy.ip, other.ip))
            .await?;
        let (ma, wa, direct) = tokio::try_join!(proxy.call(&m), other.call(&w), proxy.restart_check("direct"))?;
        let snapshots = serde_json::json!({
            proxy.ip.to_string(): [serde_json::from_str::<Value>(&mb)?, serde_json::from_str::<Value>(&ma)?],
            other.ip.to_string(): [serde_json::from_str::<Value>(&wb)?, serde_json::from_str::<Value>(&wa)?],
        });
        server.write("multiplexed-samples.json", &snapshots.to_string()).await?;
        server.bench("check-ingress-idle").await?;
        let networks = server.bench(&format!("check-history {near} {far} 8 {} {}", mark[0], mark[1])).await?;
        let ids: [Vec<u32>; 2] = serde_json::from_value(networks)?;
        let direct: Vec<u32> = serde_json::from_str(&direct)?;
        ensure!(ids[0].iter().all(|net| direct.contains(net)), "Missing bidirectional same-host policy redirects for {ids:?}");
        server.write("multiplexed-ids.json", &serde_json::to_string(&ids)?).await?;
        server.call(&format!("verify-multiplexed {} {}", proxy.ip, other.ip)).await?;
        Ok(())
    }
    .await;
        server.bench(&format!("restore {token}")).await?;
        return forced;
    }

    let adaptive = async {
        let start = server
            .bench("clock")
            .await?
            .as_f64()
            .context("Missing server clock")?;
        let delay = format!("delay-setup {token}");
        let (a, b, pressure) = tokio::join!(
            proxy.bench(&delay),
            other.bench(&delay),
            load(proxy, other, near, far, 256, 8, 12)
        );
        a?;
        b?;
        jobs.line(
            id,
            format!("Adaptive ingress during bounded setup delay: {}", pressure?),
        );
        // Both paths get an uninterrupted, fixed light-load window. A fast poll
        // between two congestion episodes must never turn a regression green.
        let light_start = server.bench("clock").await?.as_f64().context("Missing server clock")?;
        let light_seconds = 35;
        let delivered = load(proxy, other, near, far, 512, 1, light_seconds).await?;
        ensure!(delivered["complete"] == true, "Recovery HTTPS failed: {delivered}");
        let status = format!("check-recovery {start} {light_start} {light_seconds} {} {}", proxy.ip, other.ip);
        let observed = server.bench(&status).await?;
        ensure!(
            observed["recovered"] == true,
            "Recovery failed during {light_seconds}s at one fresh client/s per placement: {observed}"
        );
        server.bench("check-ingress-idle").await?;
        let delivered = load(proxy, other, near, far, 512 + light_seconds, 1, 2).await?;
        ensure!(
            delivered["complete"] == true,
            "Post-recovery HTTPS failed: {delivered}"
        );
        server
            .bench(&format!("check-dedicated {} {}", proxy.ip, other.ip))
            .await?;
        Ok(())
    }
    .await;
    server.bench("check-ingress-idle").await?;
    adaptive
}
