use super::{Host, MeshJobs, ssh};
use std::{convert::Infallible, process::Stdio, time::Duration};
use tokio::io::{AsyncBufReadExt, BufReader};

async fn stream(server: &Host, jobs: &MeshJobs, id: &str) -> anyhow::Result<()> {
    let command = format!(
        "python3 {}/devmesh.py {} watch-graph",
        server.dir, server.stack
    );
    let mut child = ssh::command(&server.ip.to_string(), server.key.path(), &command)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    while let Some(line) =
        tokio::time::timeout(Duration::from_secs(18), lines.next_line()).await??
    {
        let graph = serde_json::from_str(&line)?;
        if let Some(report) = jobs.0.lock().unwrap().get_mut(id) {
            report.graph = Some(graph);
        }
    }
    child.wait().await?;
    Ok(())
}

// The suite owns this future. Dropping it closes the SSH stream on stop or completion.
pub(super) async fn observe(server: &Host, jobs: &MeshJobs, id: &str) -> Infallible {
    loop {
        let _ = stream(server, jobs, id).await;
        if let Some(report) = jobs.0.lock().unwrap().get_mut(id) {
            report.graph = None;
        }
        tokio::time::sleep(Duration::from_secs(5)).await;
    }
}
