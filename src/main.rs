mod api;
mod backend;
mod builder;
mod capability;
mod crypto;
mod db;
mod deploy;
mod preset;
mod static_files;
mod stop;

use anyhow::Context;

const DEFAULT_DATABASE_URL: &str = "nullnet-lab.db";

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if !args.is_empty() {
        anyhow::ensure!(
            args.len() == 3 && args[0] == "package",
            "Usage: nullnet-lab package CHECKOUT ARTIFACTS"
        );
        let checkout = std::path::Path::new(&args[1]);
        let output = std::process::Command::new("git")
            .current_dir(checkout)
            .args(["rev-parse", "--verify", "HEAD"])
            .output()?;
        anyhow::ensure!(
            output.status.success(),
            "Cannot identify the compiled checkout"
        );
        let sha = String::from_utf8(output.stdout)?;
        let path =
            builder::artifact::package(checkout, std::path::Path::new(&args[2]), sha.trim())?;
        println!("{}", path.display());
        return Ok(());
    }
    crypto::init_from_env().context("LAB_ENCRYPTION_KEY")?;

    let database_url =
        std::env::var("DATABASE_URL").unwrap_or_else(|_| DEFAULT_DATABASE_URL.to_string());
    let db = db::Db::open(&database_url).await?;

    if let Ok(nodes) = std::env::var("LAB_SSH_NODES") {
        let key = std::env::var_os("LAB_SSH_KEY").context("Set LAB_SSH_KEY for the SSH preset")?;
        preset::configure(&db, &nodes, std::path::Path::new(&key)).await?;
    }
    // Which builder (if any) the operator has chosen decides how strict the
    // hardware gate is: a local builder needs to be able to compile
    // nullnet; nothing chosen yet just needs to run this small server.
    let configured_builder = builder::from_db(&db).await?;
    let minimums = configured_builder
        .as_ref()
        .map(|b| b.hardware_minimums())
        .unwrap_or(capability::BASELINE);

    let hw_report = capability::check(&minimums);
    print_hardware_report(&hw_report);
    if !hw_report.ok {
        anyhow::bail!(
            "this machine does not meet the configured builder's minimum requirements — refusing to start"
        );
    }

    match &configured_builder {
        Some(b) => print_software_gate(b.as_ref()),
        None => println!(
            "no builder configured yet — choose one (POST /api/builder-config) to enable building nullnet"
        ),
    }

    let topologies = db.topologies().list().await?;
    println!(
        "nullnet-lab: database ready at {database_url} ({} topolog{} known)",
        topologies.len(),
        if topologies.len() == 1 { "y" } else { "ies" }
    );

    // Spawned once, here — not per-request like every other job type in
    // this codebase — since it owns a single persistent worker task that
    // serializes builds against whatever concurrency the configured
    // builder actually supports (`Builder::max_concurrent_builds`). See
    // `builder::queue` for why: `LocalBuilder` shares one mutable git
    // checkout across every build, so two running at once can race.
    let (build_jobs, build_queue) = builder::queue::spawn(db.clone(), configured_builder);

    let app = api::router(db, build_jobs, build_queue);

    // Unspecified (0.0.0.0), not loopback — matches nullnet-server's own
    // bind address. Loopback-only would be unreachable from outside a
    // container's network namespace (or another host on the LAN), which
    // defeats port-mapping a Docker-run nullnet-lab entirely.
    let address = std::env::var("LAB_LISTEN_ADDR").unwrap_or_else(|_| "0.0.0.0:8085".into());
    let listener = tokio::net::TcpListener::bind(&address)
        .await
        .with_context(|| format!("failed to bind {address}"))?;
    println!("nullnet-lab listening on http://{address}");
    axum::serve(listener, app).await?;
    Ok(())
}

fn print_hardware_report(report: &capability::Report) {
    let s = &report.stats;
    println!(
        "capability check: {:.1} GB RAM, {:.1} GB free disk, {} CPU core(s)",
        s.total_ram_gb, s.free_disk_gb, s.cpu_cores
    );
    if report.ok {
        println!("hardware gate: ok");
    } else {
        println!("hardware gate: FAILED — this machine is too small:");
        for reason in &report.reasons {
            println!("  - {reason}");
        }
    }
}

fn print_software_gate(active_builder: &dyn builder::Builder) {
    let missing = active_builder.preflight();
    if missing.is_empty() {
        println!(
            "software gate: ok (build capability unlocked, builder = {})",
            active_builder.kind()
        );
    } else {
        println!(
            "software gate: build capability LOCKED (builder = {}) — missing:",
            active_builder.kind()
        );
        for item in &missing {
            println!("  - {item}");
        }
    }
}
