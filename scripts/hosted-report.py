"""Follow one hosted run across Actions steps and write an aggregate job summary."""
import argparse
import html
import json
import os
from pathlib import Path
import time
from urllib.request import Request, urlopen

URL = "http://127.0.0.1:8085/api/ci"
STATE = Path(os.environ.get("RUNNER_TEMP", "/tmp")) / "nullnet-e2e-run"
MODES = {"cold": "normal", "cold multiplexed": "overflow_only", "warm": "complete"}


def read_report():
    with urlopen(URL, timeout=15) as r:
        report = json.load(r)["report"]
    if report.get("run_id") != STATE.read_text().strip():
        raise RuntimeError("Controller no longer has the selected CI run")
    return report


def sustained(report, mode):
    return [row for row in report["results"] if row["phase"] == mode and row.get(MODES[mode])
            and (mode != "cold" or row.get("confirmed_cps", row.get("cps")) is not None)]


def capacity(row, mode):
    if mode == "warm":
        return row["warm"]["min_window_rps"]
    return row.get("confirmed_cps", row["cps"])


def summary(report):
    lines = [f"## Nullnet E2E · {report['action']}", "", f"Commit `{report['commit_sha'] or report['git_ref']}`", ""]
    ok = report["status"] == "passed"
    if report['action'] == 'run':
        checks = json.loads((Path(__file__).resolve().parents[1] / "ui/src/trafficChecks.json").read_text())
        lines += ["| Traffic check | Result |", "|---|---|"]
        labels = {"passed": "✅ passed", "failed": "❌ failed", "not run": "⏭️ not run"}
        for key, name, _ in checks:
            state = report["checks"].get(key, "not run")
            result = labels.get(state, state)
            if state == "failed":
                reason = report.get("failures", {}).get(key)
                if reason:
                    detail = html.escape(" ".join(reason.splitlines())).replace("|", "&#124;")
                    result += f" — {detail}"
            lines.append(f"| {name} | {result} |")
            ok &= state == "passed"
    else:
        lines += ["Aggregate across both paths, with an equal offered rate per path.", "",
                  "| Regime | Confirmed offered load | Combined sustained | Same-host sustained | Cross-host sustained |", "|---|---:|---:|---:|---:|"]
        fixed = report.get("fixed")
        selected = {"multiplexed": "cold multiplexed"}.get(fixed["mode"], fixed["mode"]) if fixed else None
        for mode in ([selected] if selected else MODES):
            confirmed = sustained(report, mode)
            if confirmed:
                best = max(confirmed, key=lambda r: capacity(r, mode))
                unit = "HTTPS requests/s (5 s)" if mode == "warm" else "network cycles/s (20 s)"
                metric = f"{capacity(best, mode):.2f} {unit}"
                path_rates = [capacity(best["paths"][name], mode) for name in ("Same-host", "Cross-host")]
                lines.append(f"| {mode} | {best['rate']} requests/s ({best['rate']//2}/path) | {metric} | {path_rates[0]:.2f} | {path_rates[1]:.2f} |")
            else:
                lines.append(f"| {mode} | Unconfirmed | — | — | — |")
                ok = False
        lines += ["", "| Trial | Offered/s | Skipped | HTTPS errors | Deadline misses | Max HTTPS latency | Drained |", "|---|---:|---:|---:|---:|---:|---|"]
        for row in report['results']:
            paths = row['paths'].values()
            skips = sum(sum(p.get('skipped', {}).values()) for p in paths)
            errors = sum(sum(p.get('failures', {}).values()) for p in paths)
            delays = [p.get("latency") for p in paths]
            maximum = "—"
            over = "—"
            if delays and all(d is not None for d in delays):
                seconds = 2 if all("over_2s" in d for d in delays) else 1
                key = f"over_{seconds}s"
                if all(key in d for d in delays):
                    over = f"{sum(d[key] for d in delays)} over {seconds} s"
                measured = [d["max_ms"] for d in delays if d["max_ms"] is not None]
                if measured:
                    maximum = f"{max(measured):.2f} ms"
            lines.append(f"| {row['phase']} | {row['rate']} | {skips} | {errors} | {over} | {maximum} | {row['drained']} |")
    lines += ["", "**PASS**" if ok else "**FAIL**"]
    if report.get("run_failure"):
        lines += ["", report["run_failure"]]
    return ok, "\n".join(lines) + "\n"


def wait_for(kind, name):
    while True:
        r = read_report()
        if kind == "check":
            status = r["checks"].get(name)
            if status == "passed":
                print(name, status)
                return True
            if status == "failed":
                print(r["failures"].get(name, name + " failed"))
                return False
        elif kind == "phase":
            # Scouts and fallback trials can still add a confirmation until the next regime starts.
            next_modes = list(MODES)[list(MODES).index(name) + 1:]
            if r["status"] not in ("running", "stopping") or any(row["phase"].removesuffix(" scout") in next_modes for row in r["results"]) or any(
                    line.startswith(mode + " scout ·") for line in r["lines"] for mode in next_modes):
                rows = sustained(r, name)
                print(name, "confirmed" if rows else "unconfirmed", [row["rate"] for row in rows])
                return bool(rows)
        elif kind == "ready" and any(line.startswith("All ten services registered") for line in r["lines"]):
            return True
        if r["status"] not in ("running", "stopping"):
            if kind == "summary":
                Path("lab-result.json").write_text(json.dumps(r, indent=2))
                ok, body = summary(r)
                print(body)
                with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as f:
                    f.write(body)
                return ok
            print(r.get("run_failure") or f"{name} was not completed")
            return False
        time.sleep(2)


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("command", choices=["start", "ready", "check", "phase", "summary"])
    parser.add_argument("name", nargs="?", default="")
    arg = parser.parse_args()
    if arg.command == "start":
        req = Request(URL + "/" + arg.name, data=json.dumps({"git_ref": os.environ["NULLNET_SHA"]}).encode(),
                      headers={"Content-Type": "application/json"})
        with urlopen(req, timeout=30) as response:
            STATE.write_text(json.load(response)["run_id"])
    else:
        raise SystemExit(0 if wait_for(arg.command, arg.name) else 1)
