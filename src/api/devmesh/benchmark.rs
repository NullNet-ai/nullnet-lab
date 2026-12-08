use super::{Host, MeshJobs};
use anyhow::{Context, ensure};
use serde_json::Value;

use std::time::{Duration, Instant};

impl Host {
    pub(super) async fn bench(&self, args: &str) -> anyhow::Result<Value> {
        let deadline = if args.starts_with("clean-") {
            "timeout -k 3s 200s "
        } else {
            ""
        };
        let command = format!(
            "{deadline}python3 {}/mesh_benchmark.py {} {args}",
            self.dir, self.stack
        );
        let out = self.script(command).await?;
        Ok(serde_json::from_str(&out)?)
    }

    async fn start_time(&self, target: Instant) -> anyhow::Result<f64> {
        let begin = Instant::now();
        let clock = self
            .bench("clock")
            .await?
            .as_f64()
            .context("invalid node clock")?;
        let middle = begin + begin.elapsed() / 2;
        ensure!(
            target > middle,
            "Node clock calibration exceeded the start deadline"
        );
        Ok(clock + (target - middle).as_secs_f64())
    }
}

pub(super) async fn clean(server: &Host, first: &Host, second: &Host) -> anyhow::Result<()> {
    let control_check = format!("clean-control {} {}", first.ip, second.ip);
    let (control, a, b) = tokio::time::timeout(Duration::from_secs(200), async {
        tokio::join!(
            server.bench(&control_check),
            first.bench("clean-kernel"),
            second.bench("clean-kernel")
        )
    })
    .await
    .context("Topology did not confirm teardown on both nodes within 200 seconds")?;
    control?;
    a?;
    b?;
    Ok(())
}

struct Benchmark<'a> {
    server: &'a Host,
    proxy: &'a Host,
    other: &'a Host,
    near: &'static str,
    far: &'static str,
    jobs: &'a MeshJobs,
    id: &'a str,
}

fn close(a: u32, b: u32) -> bool {
    a.abs_diff(b) <= (a.max(b) / 5).max(1)
}

impl Benchmark<'_> {
    async fn stage(&self, rate: u32, duration: u32, kind: &str) -> anyhow::Result<Value> {
        let warm = kind == "warm";
        let phase = if duration < 120 {
            format!("{kind} scout")
        } else {
            kind.to_owned()
        };
        self.jobs
            .line(self.id, format!("{phase} · checking idle baseline"));
        clean(self.server, self.proxy, self.other).await?;
        let (local_memory, remote_memory) =
            tokio::try_join!(self.proxy.bench("memory"), self.other.bench("memory"),)?;
        self.jobs.line(
            self.id,
            format!(
                "{phase} · available memory: {} {local_memory} MiB, {} {remote_memory} MiB",
                self.proxy.ip, self.other.ip
            ),
        );
        let target = Instant::now() + Duration::from_secs(8);
        let (p, o, s) = tokio::try_join!(
            self.proxy.start_time(target),
            self.other.start_time(target),
            self.server.start_time(target)
        )?;
        let local = format!(
            "{} {} {} 127.64.0.0/16 {rate} {duration}",
            self.near, self.proxy.ip, self.proxy.ip
        );
        let remote = format!(
            "{} {} {} 198.19.0.0/16 {rate} {duration}",
            self.far, self.proxy.ip, self.other.ip
        );
        let action = if warm { "warm" } else { "load" };
        let near_observer = if phase == "cold" {
            "macsec-task"
        } else {
            "benchmark-task"
        };
        let commands = [
            format!("{action} {local} {p}"),
            format!("{action} {remote} {o}"),
            format!("proxy {remote} {p}"),
            format!("{near_observer} {local} {p}"),
            format!("benchmark-task {remote} {o}"),
            format!("observe {local} {s}"),
            format!("observe {remote} {s}"),
        ];
        self.jobs.line(
            self.id,
            format!(
                "{phase} · {} requests/s · 50% per path · {duration}s",
                rate * 2
            ),
        );
        let roles = async {
            tokio::try_join!(
                self.proxy.bench(&commands[0]),
                self.other.bench(&commands[1]),
                self.proxy.bench(&commands[2]),
                self.proxy.bench(&commands[3]),
                self.other.bench(&commands[4]),
                self.server.bench(&commands[5]),
                self.server.bench(&commands[6])
            )
        };
        // Allow the 8s start delay and the observers' 110s drain window.
        let finished = tokio::time::timeout(Duration::from_secs(u64::from(duration) + 150), roles)
            .await
            .context("Benchmark roles exceeded the trial deadline")
            .and_then(|r| r);
        let (near, far, root, near_task, far_task, near_control, far_control) = match finished {
            Ok(rows) => rows,
            Err(error) => {
                self.jobs
                    .line(self.id, format!("{phase} stopped: {error:#}"));
                let token = self
                    .proxy
                    .run_token
                    .as_deref()
                    .context("Missing benchmark operation ID")?;
                let (a, b) =
                    tokio::join!(self.proxy.stop_units(token), self.other.stop_units(token));
                for stop in [a, b] {
                    if let Err(stop) = stop {
                        self.jobs
                            .line(self.id, format!("Stopping benchmark roles: {stop:#}"));
                    }
                }
                if let Err(drain) = clean(self.server, self.proxy, self.other).await {
                    return Err(error.context(format!("Benchmark cleanup failed: {drain:#}")));
                }
                return Err(error);
            }
        };
        clean(self.server, self.proxy, self.other).await?;
        for (service, data) in [
            (self.near, [near, root.clone(), near_task, near_control]),
            (self.far, [far, root, far_task, far_control]),
        ] {
            self.server
                .write(
                    &format!("benchmark-{service}.json"),
                    &serde_json::to_string(&data)?,
                )
                .await?;
        }
        let mut row = self
            .server
            .bench(&format!(
                "summary-mixed {} {} {rate} {duration} {action}",
                self.near, self.far
            ))
            .await?;
        row["phase"] = phase.as_str().into();
        if phase == "cold" {
            row["confirmed_cps"] = if row["normal"] == true
                && row["macsec_networks_sampled"].as_u64().unwrap_or(0) > 0
            {
                row["cps"].clone()
            } else {
                Value::Null
            };
        }
        self.jobs
            .0
            .lock()
            .unwrap()
            .get_mut(self.id)
            .unwrap()
            .results
            .push(row.clone());
        ensure!(
            row["drained"] == true,
            "Missing teardown evidence for {phase}"
        );
        Ok(row)
    }

    async fn dedicated_baseline(&self) -> anyhow::Result<()> {
        let state = format!("controllers-normal {} {}", self.proxy.ip, self.other.ip);
        if self.server.bench(&state).await? == true {
            return Ok(());
        }
        // Idle queues alone cannot recover the controller: it needs successful completions.
        self.jobs
            .line(self.id, "Restoring normal control with light HTTPS traffic");
        self.stage(1, 35, "cold").await?;
        ensure!(
            self.server.bench(&state).await? == true,
            "Ingress controller did not recover to normal"
        );
        Ok(())
    }

    async fn cold(&self) -> anyhow::Result<()> {
        const CAP: u32 = 256;
        let scout = self.stage(CAP, 10, "cold").await?;
        let guess = (scout["estimate"]
            .as_u64()
            .context("missing scout estimate")? as u32)
            .clamp(1, CAP);
        let offered = (scout["delivered_rate"]
            .as_f64()
            .context("missing delivery rate")? as u32)
            .clamp(1, CAP);
        // Keep discovery to a single refinement. Every new offer costs at least one idle timeout.
        let mut normal = guess;
        if !close(guess, offered) {
            let mid = guess.midpoint(offered);
            if !close(mid, guess) && !close(mid, offered) {
                let trial = self.stage(mid, 10, "cold").await?;
                if trial["delivered"] == true && trial["modes"] == serde_json::json!(["normal"]) {
                    normal = mid;
                } else if trial["delivered"] != true {
                    normal = (trial["delivered_rate"].as_f64().unwrap_or(1.0) as u32).clamp(1, mid);
                }
            }
        }
        self.dedicated_baseline().await?;
        let trial = self.stage(normal, 120, "cold").await?;
        if trial["confirmed_cps"].is_null() && normal > 1 {
            self.dedicated_baseline().await?;
            self.stage((normal / 2).max(1), 120, "cold").await?;
        }
        Ok(())
    }

    async fn multiplexed(&self) -> anyhow::Result<()> {
        clean(self.server, self.proxy, self.other).await?;
        let token = self
            .proxy
            .run_token
            .as_deref()
            .context("Missing benchmark operation ID")?;
        let trial = async {
            self.server.bench(&format!("limit {token}")).await?;
            let scout = self.stage(256, 10, "cold multiplexed").await?;
            let rate = (scout["delivered_rate"]
                .as_f64()
                .context("Missing multiplexed scout rate")? as u32)
                .clamp(1, 256);
            let result = self.stage(rate, 120, "cold multiplexed").await?;
            if result["overflow_only"] != true && rate > 1 {
                self.stage((rate / 2).max(1), 120, "cold multiplexed")
                    .await?;
            }
            Ok(())
        }
        .await;
        self.server.bench(&format!("restore {token}")).await?;
        trial
    }

    async fn warm(&self) -> anyhow::Result<()> {
        // Each concurrency trial primes one new network, measures it, then drains it.
        let scout = self.stage(512, 10, "warm").await?;
        let slower = ["Same-host", "Cross-host"]
            .into_iter()
            .filter_map(|path| scout["paths"][path]["warm"]["rps"].as_f64())
            .reduce(f64::min)
            .context("Missing warm results")?;
        let rate = (slower as u32).clamp(1, 512);
        let result = self.stage(rate, 120, "warm").await?;
        if result["complete"] != true {
            let fallback = self.stage((rate * 3 / 4).max(1), 120, "warm").await?;
            ensure!(fallback["complete"] == true, "No confirmed warm throughput");
        }
        Ok(())
    }
}

pub(super) async fn run(
    server: &Host,
    proxy: &Host,
    manager: &Host,
    worker: &Host,
    jobs: &MeshJobs,
    id: &str,
) -> anyhow::Result<()> {
    server.bench("timeout").await?;
    let other = if proxy.ip == manager.ip {
        worker
    } else {
        manager
    };
    let (near, far) = if manager.ip == proxy.ip {
        ("web", "api")
    } else {
        ("api", "web")
    };
    let benchmark = Benchmark {
        server,
        proxy,
        other,
        near,
        far,
        jobs,
        id,
    };
    benchmark.cold().await?;
    benchmark.multiplexed().await?;
    benchmark.warm().await?;
    Ok(())
}
