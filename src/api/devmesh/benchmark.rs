use super::{Host, MeshJobs};
use anyhow::{Context, ensure};
use serde_json::Value;

use std::time::{Duration, Instant};

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
#[serde(rename_all = "lowercase")]
pub(super) enum Mode {
    Cold,
    Multiplexed,
    Warm,
    Direct,
}

impl Mode {
    fn phase(self) -> &'static str {
        match self {
            Self::Cold => "cold",
            Self::Multiplexed => "cold multiplexed",
            Self::Warm => "warm",
            Self::Direct => "direct",
        }
    }

    fn confirmed(self, row: &Value) -> bool {
        match self {
            Self::Cold => row["confirmed_cps"].is_number(),
            Self::Multiplexed => row["overflow_only"] == true,
            Self::Warm | Self::Direct => row["complete"] == true,
        }
    }
}

#[derive(Clone, Copy, serde::Deserialize, serde::Serialize)]
pub(super) struct Fixed {
    mode: Mode,
    rate: u32,
}

impl Fixed {
    pub(super) fn direct_rate(self) -> Option<u32> {
        matches!(self.mode, Mode::Direct).then_some(self.rate)
    }

    pub(super) fn validate(self) -> anyhow::Result<()> {
        ensure!(
            self.rate >= 2 && self.rate.is_multiple_of(2),
            "Use a positive even combined rate for the 50/50 split"
        );
        // Each cold arrival needs a distinct source address from the path's /16.
        ensure!(
            matches!(self.mode, Mode::Warm | Mode::Direct) || self.rate / 2 <= 65534 / 120,
            "Cold and multiplexed trials support up to 1092 requests/s combined"
        );
        Ok(())
    }
}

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

    pub(super) async fn start_time(&self, target: Instant) -> anyhow::Result<f64> {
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

pub(super) async fn finish(
    server: &Host,
    first: &Host,
    second: &Host,
    token: &str,
) -> anyhow::Result<()> {
    let (a, b) = tokio::join!(first.stop_units(token), second.stop_units(token));
    let restore = server.bench(&format!("restore {token}")).await;
    let drain = clean(server, first, second).await;
    async fn verify(host: &Host, token: &str) -> anyhow::Result<String> {
        let cmd = format!(
            "python3 {}/mesh_benchmark.py {} finish {token}",
            host.dir, host.stack
        );
        super::ssh::exec(&host.ip.to_string(), host.key.path(), &cmd).await
    }
    let (left, right) = tokio::join!(verify(first, token), verify(second, token));
    a?;
    b?;
    restore?;
    drain?;
    left?;
    right?;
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

impl Benchmark<'_> {
    async fn stage(
        &self,
        rate: u32,
        duration: u32,
        kind: &str,
        fixed: bool,
    ) -> anyhow::Result<Value> {
        let warm = kind == "warm";
        let phase = if kind == "controller recovery" {
            kind.to_owned()
        } else if duration < 120 {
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
            "crypto-task"
        } else {
            "benchmark-task"
        };
        let guard = if fixed {
            match kind {
                "cold" => " cold",
                "cold multiplexed" => " multiplexed",
                "warm" => " warm",
                _ => unreachable!(),
            }
        } else {
            ""
        };
        let commands = [
            format!("{action} {local} {p}{guard}"),
            format!("{action} {remote} {o}{guard}"),
            format!("proxy {remote} {p}"),
            format!("{near_observer} {local} {p}"),
            format!("benchmark-task {remote} {o}"),
            format!("observe {local} {s}{guard}"),
            format!("observe {remote} {s}{guard}"),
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
                self.jobs.line(
                    self.id,
                    format!("{phase} stopped at {}/s; cleaning up: {error:#}", rate * 2),
                );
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
                return Err(error);
            }
        };
        clean(self.server, self.proxy, self.other).await?;
        let token = self
            .proxy
            .run_token
            .as_deref()
            .context("Missing benchmark operation ID")?;
        for (service, data) in [
            (self.near, [near, root.clone(), near_task, near_control]),
            (self.far, [far, root, far_task, far_control]),
        ] {
            self.server
                .write(
                    &format!("benchmark-{token}-{service}.json"),
                    &serde_json::to_string(&data)?,
                )
                .await?;
        }
        let mut row = self
            .server
            .bench(&format!(
                "summary-mixed {} {} {rate} {duration} {action} {token}",
                self.near, self.far
            ))
            .await?;
        row["phase"] = phase.as_str().into();
        if phase == "cold" {
            row["confirmed_cps"] = if row["normal"] == true
                && row["encrypted_networks_sampled"].as_u64().unwrap_or(0) > 0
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
        self.stage(1, 35, "controller recovery", false).await?;
        ensure!(
            self.server.bench(&state).await? == true,
            "Ingress controller did not recover to normal"
        );
        Ok(())
    }

    async fn measure(&self, mode: Mode, cap: u32, fixed: Option<u32>) -> anyhow::Result<()> {
        let kind = mode.phase();
        let mut rate = match fixed {
            Some(target) => target / 2,
            None => self.stage(cap, 10, kind, false).await?["candidate_per_path"]
                .as_u64()
                .context("Missing per-path scout rate")? as u32,
        };
        for attempt in 0..2 {
            if matches!(mode, Mode::Cold) {
                self.dedicated_baseline().await?;
            }
            let row = self.stage(rate, 120, kind, fixed.is_some()).await?;
            if mode.confirmed(&row) {
                return Ok(());
            }
            if let Some(target) = fixed {
                anyhow::bail!("{kind} failed confirmation at {target} requests/s combined");
            }
            if attempt == 0
                && let Some(retry) = row["retry_per_path"].as_u64()
            {
                rate = retry as u32;
                self.jobs
                    .line(self.id, format!("{kind} · retrying at {rate}/s per path"));
            } else {
                break;
            }
        }
        self.jobs.line(
            self.id,
            format!("{kind} · no confirmed sustained throughput"),
        );
        Ok(())
    }

    async fn multiplexed(&self, fixed: Option<u32>) -> anyhow::Result<()> {
        clean(self.server, self.proxy, self.other).await?;
        let token = self
            .proxy
            .run_token
            .as_deref()
            .context("Missing benchmark operation ID")?;
        let trial = async {
            self.server.bench(&format!("limit {token}")).await?;
            self.measure(Mode::Multiplexed, 256, fixed).await
        }
        .await;
        self.server.bench(&format!("restore {token}")).await?;
        trial
    }
}

pub(super) async fn run(
    server: &Host,
    proxy: &Host,
    manager: &Host,
    worker: &Host,
    jobs: &MeshJobs,
    id: &str,
    fixed: Option<Fixed>,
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
    let modes = [Mode::Cold, Mode::Multiplexed, Mode::Warm];
    let selected = fixed
        .as_ref()
        .map_or(modes.as_slice(), |f| std::slice::from_ref(&f.mode));
    for &mode in selected {
        let rate = fixed.map(|f| f.rate);
        match mode {
            Mode::Cold => benchmark.measure(mode, 256, rate).await?,
            Mode::Multiplexed => benchmark.multiplexed(rate).await?,
            Mode::Warm => benchmark.measure(mode, 512, rate).await?,
            Mode::Direct => anyhow::bail!("Direct HTTPS requires the standalone benchmark"),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn fixed_rates_split_evenly_and_fit_the_cold_address_pool() {
        for mode in [Mode::Cold, Mode::Multiplexed] {
            for rate in [2, 166, 400, 1092] {
                assert!(Fixed { mode, rate }.validate().is_ok());
            }
            for rate in [0, 1, 165, 1094] {
                assert!(Fixed { mode, rate }.validate().is_err());
            }
        }
        assert!(
            Fixed {
                mode: Mode::Warm,
                rate: 2000
            }
            .validate()
            .is_ok()
        );
    }

    #[test]
    fn only_the_requested_regime_can_confirm_a_target() {
        let row = json!({"complete": true, "overflow_only": true, "confirmed_cps": null});
        assert!(!Mode::Cold.confirmed(&row));
        assert!(Mode::Multiplexed.confirmed(&row));
        assert!(!Mode::Multiplexed.confirmed(&json!({"complete": true})));
        assert!(Mode::Warm.confirmed(&json!({"complete": true})));
    }
}
