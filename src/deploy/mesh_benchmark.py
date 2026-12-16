"""Ingress-only benchmark roles, executed on the two assigned mesh nodes."""
import asyncio
import bisect
import collections
import contextlib
import fcntl
from functools import partial
import ipaddress
import json
import os
import shutil
import signal
from pathlib import Path
import ssl
import sys
import time
import tomllib
from urllib.parse import urlencode

import devmesh as mesh

# The bounded rate search fits in one IPv4 /16 per stage.
COLD_LEAD = 60
COLD_DEADLINE_S = 2
PENDING_GROWTH_ALLOWANCE = 4
DRAIN = 110
MAX_IN_FLIGHT = 96
PREFLIGHT_MEMORY_MIB = 1024
RUNNING_MEMORY_MIB = 256


def available_memory(required_mib):
    for line in Path("/proc/meminfo").read_text().splitlines():
        if line.startswith("MemAvailable:"):
            mib = int(line.split()[1]) // 1024
            if mib < required_mib:
                raise RuntimeError(f"Insufficient benchmark memory: {mib} MiB available, "
                                   f"{required_mib} MiB required")
            return mib
    raise RuntimeError("MemAvailable missing from /proc/meminfo")


def require_free_prefix(pool):
    # Refuse existing specific routes in any table, including interface addresses.
    for row in json.loads(mesh.cmd("ip", "-j", "-4", "route", "show", "table", "all")):
        dst = row.get("dst", "default")
        if dst != "default" and ipaddress.ip_network(dst, strict=False).overlaps(pool):
            raise RuntimeError(f"Benchmark prefix {pool} overlaps {dst}")


@contextlib.contextmanager
def source_route(pool, via=None):
    if pool.is_loopback:
        yield
        return
    require_free_prefix(pool)
    args = ([str(pool), "via", via] if via else ["local", str(pool), "dev", "lo"])
    if owner := os.environ.get("NNLAB_ROLE_UNIT"):
        # systemd removes the route even if the load process is killed.
        ip = shutil.which("ip")
        mesh.cmd("systemd-run", "--quiet", "--collect", "--unit=nnlab-route-" + owner,
                 "--property=Type=oneshot", "--property=RemainAfterExit=yes",
                 "--property=BindsTo=" + owner, "--property=After=" + owner,
                 "--property=ExecStop=" + " ".join([ip, "-4", "route", "del", *args]),
                 ip, "-4", "route", "add", *args)
        yield
        return
    mesh.cmd("ip", "-4", "route", "add", *args)
    try:
        yield
    finally:
        mesh.cmd("ip", "-4", "route", "del", *args)


async def https(proxy, service, name, context, source, trace, direct_task=None):
    writer = None
    try:
        async with asyncio.timeout(8):
            reader, writer = await asyncio.open_connection(
                proxy, mesh.PORT[service] if direct_task else mesh.INGRESS[service], local_addr=(source, 0), ssl=context, server_hostname=name)
            writer.write(f"GET /health HTTP/1.0\r\nHost: {name}\r\nX-Lab-Trace: {trace}\r\nConnection: close\r\n\r\n".encode())
            await writer.drain()
            head = await reader.readuntil(b"\r\n\r\n")
            size = next(int(line.split(b":", 1)[1]) for line in head.splitlines()
                        if line.lower().startswith(b"content-length:"))
            body = json.loads(await reader.readexactly(size))
            if body.get("tls") is not bool(direct_task):
                raise ValueError("Unexpected TLS termination on the benchmark path")
            if direct_task and body.get("task") != direct_task:
                raise ValueError("The original Swarm task did not serve this request")
            if head.split()[1] != b"200" or body.get("service") != name or body.get("trace") != trace:
                raise ValueError("Unexpected HTTPS response")
    finally:
        if writer:
            writer.close()


def cold_latency(samples):
    ordered = sorted(samples)
    return {"count": len(ordered), "over_2s": sum(s > COLD_DEADLINE_S for s in ordered),
            "p95_ms": round(1000 * ordered[(95 * len(ordered) - 1) // 100], 2) if ordered else None,
            "max_ms": round(1000 * ordered[-1], 2) if ordered else None}


class FixedTrialFailed(RuntimeError):
    pass


async def load(proxy, service, pool, rate, duration, start, warm=False, offset=0, fixed=False, direct=None):
    context = ssl.create_default_context(cafile=mesh.root / "public-ca.pem")
    name = mesh.domain(service)
    pending, ok, errors = set(), [], []
    skipped = collections.Counter()
    failures = collections.Counter()
    bins = [0] * duration
    latencies = []
    fixed_source, task_id = direct or (str(pool.network_address + 1), None)
    send = partial(https, direct_task=task_id) if direct else https
    async def request(i, scheduled):
        try:
            source = fixed_source if warm else str(pool.network_address + offset + i + 1)
            if fixed and not warm:
                async with asyncio.timeout_at(scheduled + COLD_DEADLINE_S):
                    await https(proxy, service, name, context, source, f"{start}-{i}")
            else:
                await send(proxy, service, name, context, source, f"{start}-{i}")
            finished = time.monotonic()
            if fixed and not warm and finished - scheduled > COLD_DEADLINE_S:
                raise TimeoutError()
            slot = int(finished - start)
            if 0 <= slot < duration:
                bins[slot] += 1
            ok.append(i)
        except Exception as error:
            if fixed:
                reason = f"missed {COLD_DEADLINE_S}s HTTPS deadline" if not warm and isinstance(error, TimeoutError) else repr(error)
                raise FixedTrialFailed(f"{service}: request {i+1} at +{scheduled-start:.2f}s: {reason}") from error
            failures[type(error).__name__] += 1
            if len(errors) < 3:
                errors.append(repr(error))
        finally:
            if not warm:
                latencies.append(time.monotonic() - scheduled)

    with contextlib.nullcontext() if direct else source_route(pool):
        if warm:
            await asyncio.sleep(max(0, start - time.monotonic() - 4))
            await send(proxy, service, name, context, fixed_source, "prime")
            if time.monotonic() >= start:
                raise RuntimeError("Warm network setup missed the measurement start")
        try:
            async with asyncio.TaskGroup() if fixed else contextlib.nullcontext() as group:
                spawn = group.create_task if fixed else asyncio.create_task
                for i in range(rate * duration):
                    deadline = start + i / rate
                    await asyncio.sleep(max(0, deadline - time.monotonic()))
                    if fixed and warm and i and i % (5 * rate) == 0:
                        end = i // rate
                        if not any(bins[end-5:end]):
                            raise FixedTrialFailed(f"{service}: zero warm HTTPS completions from {end-5}s to {end}s")
                    if len(pending) >= MAX_IN_FLIGHT or time.monotonic() - deadline > 0.25:
                        reason = "concurrency cap" if len(pending) >= MAX_IN_FLIGHT else "scheduler late"
                        if fixed:
                            raise FixedTrialFailed(f"{service}: skipped request {i+1} at +{i/rate:.2f}s ({reason})")
                        skipped[reason] += 1
                        continue
                    task = spawn(request(i, deadline))
                    pending.add(task)
                    task.add_done_callback(pending.discard)
                if pending:
                    await asyncio.gather(*pending)
            if fixed and warm and not any(bins[-5:]):
                raise FixedTrialFailed(f"{service}: zero warm HTTPS completions in final 5s")
        except* FixedTrialFailed as errors_group:
            raise errors_group.exceptions[0] from None
    missed = sum(skipped.values())
    if warm:
        windows = [sum(bins[i:i+5])/5 for i in range(0,duration,5)]
        return {"warm": {"windows": windows, "rps": sum(bins)/duration, "min_window_rps": min(windows),
                         "failed": rate*duration-len(ok)}, "ok": [0], "missed": missed, "skipped": dict(skipped), "failures": dict(failures), "errors": errors}
    return {"ok": ok, "latency": cold_latency(latencies), "in_window": sum(bins), "missed": missed, "skipped": dict(skipped), "failures": dict(failures), "errors": errors}


def route_ids(prefix):
    routes = json.loads(mesh.cmd(*prefix, "ip", "-j", "-4", "route", "show"))
    base = int(ipaddress.IPv4Address("10.0.0.0"))
    found = set()
    for row in routes:
        dst = row.get("dst", "")
        if dst.startswith("10.") and "/" not in dst:
            net = (int(ipaddress.IPv4Address(dst)) - base) // 8
            if row.get("dev") in ("nnp_app", f"nnp_{net}c", f"nnp_{net}s", f"br_{net}_c", f"br_{net}_s"):
                found.add(net)
    return found


def watch(side, service, pool, remote, duration, start, monitor_memory=False, sample_crypto=False):
    prefix = []
    if side == "task":
        containers = mesh.cmd("docker", "ps", "-q", "--filter",
                              f"label=com.docker.swarm.service.name={mesh.stack}_{service}").splitlines()
        if len(containers) != 1:
            raise RuntimeError(f"Expected one local {service} task")
        pid = mesh.cmd("docker", "inspect", "-f", "{{.State.Pid}}", containers[0])
        prefix = ["nsenter", "-t", pid, "-n"]
    route = source_route(pool, remote) if side == "proxy" and not pool.is_loopback else contextlib.nullcontext()
    with route:
        previous = route_ids(prefix)
        opened, closed = {}, {}
        encrypted = None
        if sample_crypto:
            baseline = mesh.crypto_snapshot()
        while True:
            elapsed = time.monotonic() - start
            if monitor_memory:
                available_memory(RUNNING_MEMORY_MIB)
            current = route_ids(prefix)
            if sample_crypto and encrypted is None and elapsed >= 15:
                encrypted = sorted(mesh.endpoint_pairs(mesh.advancing_links(baseline, mesh.crypto_snapshot())))
            for net in current - previous:
                opened[net] = round(elapsed, 3)
                closed.pop(net, None)
            for net in previous - current:
                if net in opened:
                    closed[net] = round(time.monotonic() - start, 3)
            previous = current
            if elapsed >= duration + DRAIN or (elapsed > duration + 12 and opened and opened.keys() == closed.keys()):
                break
            time.sleep(0.5)
    return {"opened": opened, "closed": closed, "encrypted": encrypted}


def pending_limit(baseline, retirements_keep_pace):
    allowance = max(PENDING_GROWTH_ALLOWANCE, baseline / 2) if retirements_keep_pace else PENDING_GROWTH_ALLOWANCE
    return baseline + allowance


def mean_pending(waits, setups, elapsed, begin, end):
    """Estimate concurrency from operation time in the server's pressure history."""
    work_us = 0
    for windows, count, latency in ((waits, "arrivals", "mean_wait_us"),
                                    (setups, "completions", "mean_setup_us")):
        covered = False
        for w in windows:
            stop = elapsed * 1000 - w["age_ms"]
            length = w["duration_ms"]
            overlap = min(stop, end * 1000) - max(stop - length, begin * 1000)
            if overlap > 0:
                covered = True
                work_us += w[count] * w[latency] * overlap / length
        if not covered:
            return None
    return work_us / ((end - begin) * 1_000_000)


def observe(host, proxy, duration, start, guard=None):
    request = mesh.api()
    samples = []
    pending = {"20": [], "30": []}
    transitions = set()
    normal_in_window = False
    since = int(time.time() + start - time.monotonic()) - 8
    while True:
        nodes = {n["ip"]: n for n in json.loads(request("nodes/" + mesh.stack))}
        node = nodes[host]
        elapsed = time.monotonic() - start
        control = node["ingress_control"]
        groups = node["ingress_groups"]
        for state in control["recent_states"]:
            changed = elapsed - state["age_ms"] / 1000
            if 0 <= changed <= duration:
                transitions.add(state["state"])
                if changed >= COLD_LEAD and state["state"] == "normal":
                    normal_in_window = True
        waits = sorted(nodes[proxy]["pressure_windows"], key=lambda w: w["age_ms"])
        setups = sorted(node["setup_pressure_windows"], key=lambda w: w["age_ms"])
        samples.append([round(elapsed, 3), control["state"],
                        waits[0]["waiters"] if waits and waits[0]["age_ms"] < 2500 else 0,
                        setups[0]["in_flight"] if setups and setups[0]["age_ms"] < 2500 else 0, groups["multiplexed"], groups["dedicated"]])
        if guard == "cold" and (transitions - {"normal"} or
                (0 <= elapsed <= duration and (control["state"] != "normal" or groups["multiplexed"]))):
            raise FixedTrialFailed(f"{host}: dedicated control left normal or admitted multiplexed ingress at +{elapsed:.1f}s")
        if guard == "multiplexed" and COLD_LEAD <= elapsed < duration and (
                groups["dedicated"] or not groups["multiplexed"]):
            raise FixedTrialFailed(f"{host}: missing multiplexed-only ingress during overlap at +{elapsed:.1f}s")
        # Read each interval once, while it fits in the server's 60-window history.
        for width in (20, 30):
            means = pending[str(width)]
            end = COLD_LEAD + width * (len(means) + 1)
            if end <= min(elapsed, duration):
                means.append(mean_pending(waits, setups, elapsed, end - width, end))
        if guard in ("cold", "multiplexed") and len(pending["20"]) == 2 and None not in pending["20"]:
            first, second = (round(m, 2) for m in pending["20"])
            if second > pending_limit(first, True):
                raise FixedTrialFailed(f"{host}: mean pending work rose from {first} to {second} in the second overlap window")
        idle = not sum(groups.values())
        if elapsed >= duration + DRAIN or (elapsed > duration + 12 and idle):
            break
        time.sleep(1)
    return {"samples": samples, "pending": pending, "since": since, "idle": idle, "transitions": sorted(transitions), "normal_in_window": normal_in_window}


def minimum_active(ids, proxy, task, begin, end):
    """Minimum distinct IDs present at both endpoints over [begin, end)."""
    active = 0
    changes = collections.Counter()
    for net in ids:
        opened = max(proxy["opened"][net], task["opened"][net])
        closed = min(proxy["closed"][net], task["closed"][net])
        if closed <= max(opened, begin) or opened >= end:
            continue
        if opened <= begin:
            active += 1
        else:
            changes[opened] += 1
        if closed < end:
            changes[closed] -= 1
    minimum = active
    for instant in sorted(changes):
        active += changes[instant]
        minimum = min(minimum, active)
    return minimum


def lifecycle_windows(starts, ends, samples, duration, pending):
    windows = []
    for begin in range(COLD_LEAD, duration - 19, 20):
        end = begin + 20
        opened = bisect.bisect_right(starts, end) - bisect.bisect_right(starts, begin)
        retired = bisect.bisect_right(ends, end) - bisect.bisect_right(ends, begin)
        times = [s for s in samples if begin <= s[0] < end]
        if not times:
            continue
        def active(t):
            return bisect.bisect_right(starts, t) - bisect.bisect_right(ends, t)
        windows.append({"end_s": end, "opened": opened, "retired": retired, "live": active(end),
                        "mean_live": round(sum(active(s[0]) for s in times) / len(times), 2),
                        "mean_pending": round(pending[(begin - COLD_LEAD) // 20], 2)})
    return windows


def bounded_lifecycle(windows, expected, rate):
    if not windows or len(windows) != expected:
        return False
    first = windows[0]
    return all(w["mean_live"] <= first["mean_live"] + max(2, rate)
               and w["mean_pending"] <= pending_limit(first["mean_pending"], w["retired"] >= w["opened"])
               for w in windows[1:])


def summarize(service, pool, rate, duration, path):
    load_data, proxy, task, telemetry = json.loads(path.read_text())
    request = mesh.api()
    ok = {str(pool.network_address + i + 1) for i in load_data["ok"]}
    rows, cursor = {}, None
    all_ids, unclosed = set(), set()
    while True:
        query = {"direction": "ingress", "service": mesh.domain(service),
                 "since": telemetry["since"], "limit": 500}
        if cursor is not None:
            query["before_id"] = cursor
        page = json.loads(request(f"sessions/{mesh.stack}/history?" + urlencode(query)))
        for r in page["sessions"]:
            if (ipaddress.ip_address(r["peer_ip"]) in pool and not r["blocked"]
                    and r["started_at"] >= telemetry["since"]):
                all_ids.add(str(r["net_id"]))
                if r["ended_at"] is None:
                    unclosed.add(str(r["net_id"]))
                if r["peer_ip"] in ok:
                    rows[r["peer_ip"]] = r
        cursor = page["next_before_id"]
        if cursor is None:
            break
    ids = {str(r["net_id"]) for r in rows.values()}
    open_ids = {str(r["net_id"]) for r in rows.values() if r["ended_at"] is None}
    cycles = {}
    for net in ids - open_ids:
        if all(net in endpoint["opened"] and net in endpoint["closed"] for endpoint in (proxy, task)):
            opened = min(proxy["opened"][net], task["opened"][net])
            closed = max(proxy["closed"][net], task["closed"][net])
            if closed > opened and (opened >= 0 or "warm" in load_data):
                cycles[net] = (opened, closed)
    retired = set(proxy["closed"]) & set(task["closed"])
    drained = not unclosed and all_ids <= retired and telemetry["idle"]
    if duration < 120 and "warm" not in load_data:
        return {"scout": True, "skipped": load_data.get("skipped", {}), "failures": load_data.get("failures", {}), "rate": rate, "clients": len(ok), "cycles": len(cycles),
                "delivered_rate": load_data["in_window"]/duration,
                "delivered": len(ok) == rate*duration and len(rows) == len(ok), "drained": drained, "modes": sorted(
                    {s[1] for s in telemetry["samples"] if 0 <= s[0] < duration})}
    if "warm" in load_data:
        drained = (len(all_ids) == 1 and not unclosed and set(cycles) == all_ids and telemetry["idle"])
        continuous = drained and minimum_active(cycles, proxy, task, 0, duration) == 1
        return {"skipped": load_data.get("skipped", {}), "failures": load_data.get("failures", {}), "warm": load_data["warm"], "networks": len(all_ids),
                "drained": drained, "complete": bool(load_data["warm"]["failed"] == 0 and load_data["warm"]["min_window_rps"] > 0 and continuous and len(rows) == 1)}
    starts = sorted(begin for begin, _ in cycles.values())
    ends = sorted(end for _, end in cycles.values())
    start_window = COLD_LEAD
    measured = duration - start_window
    samples = telemetry["samples"]
    modes = sorted({s[1] for s in samples if 0 <= s[0] < duration} | set(telemetry["transitions"]))
    by_mode = {}
    observed = 0
    assisted_seconds = 0
    overflow_only_seconds = 0
    for left, right in zip(samples, samples[1:]):
        lo, hi = max(start_window, left[0]), min(duration, right[0])
        if hi <= lo or right[0] - left[0] > 4:
            continue
        observed += hi-lo
        if left[4] and right[4] and left[5] == right[5] == 0:
            overflow_only_seconds += hi-lo
        if (left[1] in ("multiplexing", "recovery") and right[1] in ("multiplexing", "recovery")
                and left[4] > 0 and right[4] > 0):
            assisted_seconds += hi-lo
        if left[1] != right[1]:
            continue
        bucket = by_mode.setdefault(left[1], {"seconds": 0, "cycles": 0})
        bucket["seconds"] += hi - lo
        bucket["cycles"] += bisect.bisect_right(ends, hi) - bisect.bisect_right(ends, lo)
    pending = telemetry["pending"]
    for width in (20, 30):
        means = pending[str(width)]
        if len(means) != measured // width or None in means:
            raise RuntimeError(f"{service}: missing pressure history during overlap")
    def pressure(begin):
        values = [s for s in samples if begin <= s[0] < begin + 30]
        if len(values) < 10:
            return None
        # Networks still awaiting retirement and work still awaiting setup.
        return [pending["30"][(begin - start_window) // 30],
                sum(bisect.bisect_right(starts, s[0]) - bisect.bisect_right(ends, s[0])
                    for s in values) / len(values)]
    first, last = pressure(start_window), pressure(duration-30)
    deltas = [round(b-a, 2) for a,b in zip(first,last)] if first and last else []
    # Report the slowest 20-second interval after the idle timeout.
    buckets = [(bisect.bisect_right(ends, t+20) - bisect.bisect_right(ends, t))/20
               for t in range(start_window, duration, 20)]
    completion_count = bisect.bisect_right(ends, duration) - bisect.bisect_right(ends, start_window)
    retired = set(proxy["closed"]) & set(task["closed"])
    drained = (bool(all_ids) and not unclosed and all_ids <= retired
               and telemetry["idle"])
    complete = (len(ok) == rate*duration and len(rows) == len(ok)
                and len(cycles) == len(all_ids) and drained)
    lifecycle = lifecycle_windows(starts, ends, samples, duration, pending["20"])
    bounded = bounded_lifecycle(lifecycle, measured // 20, rate)
    latency = load_data.get("latency")
    on_time = bool(latency and latency["count"] == rate * duration and latency["over_2s"] == 0)
    def final_window_count(times):
        return bisect.bisect_right(times, duration) - bisect.bisect_right(times, duration - 30)
    pending_ok = first and last and last[0] <= pending_limit(first[0], final_window_count(ends) >= final_window_count(starts))
    stable = bool(on_time and bounded and complete and pending_ok and observed >= measured - 2
                  and deltas[1] <= max(2, rate) and (min(buckets) > 0 or modes != ["normal"]))
    return {"skipped": load_data.get("skipped", {}), "failures": load_data.get("failures", {}), "rate": rate, "offered": rate*duration, "clients": len(ok), "networks": len(all_ids),
            "cycles": len(cycles), "seconds": measured, "window_cycles": completion_count, "lifecycle": lifecycle,
            "bounded_inventory": bounded, "latency": latency,
            "min_active": minimum_active(cycles, proxy, task, start_window, duration),
            "windows": buckets, "cps": min(buckets), "mean_cps": round(completion_count/measured, 3),
            "assisted": (stable and assisted_seconds >= measured - 0.001 and not telemetry["normal_in_window"]
                         ), "assisted_seconds": round(assisted_seconds, 2),
            "overflow_only": stable and overflow_only_seconds >= measured - 0.001, "modes": modes, "by_mode": by_mode,
            "queue_delta": deltas, "peak_queue": max(s[2]+s[3] for s in samples),
            "missed": load_data["missed"], "drained": drained, "complete": complete,
            "encrypted_networks_sampled": len(set(task.get("encrypted") or []) & cycles.keys()),
            "stable": stable, "normal": stable and len(ids) == len(ok) and modes == ["normal"] and all(s[4] == 0 for s in samples if 0 <= s[0] <= duration), "errors": load_data["errors"]}


def retry_rate(paths, offered, warm):
    if offered <= 1:
        return None
    rates = []
    for path in paths.values():
        if warm:
            rates.append(path["warm"]["min_window_rps"])
        else:
            windows = path.get("lifecycle", [])
            if len(windows) != 3:
                return None
            # The middle window rate discounts a single burst or stall.
            rates.append(sorted(min(w["opened"], w["retired"]) / 20 for w in windows)[1])
    return max(1, int(0.9 * min(offered, *rates)))


def combine(paths, rate, duration, warm):
    left, right = paths.values()
    row = {"paths": paths, "rate": 2*rate, "drained": all(p["drained"] for p in paths.values()),
           "modes": sorted(set(left.get("modes", [])) | set(right.get("modes", [])))}
    if not warm and duration < 120:
        row.update(delivered_rate=min(p["delivered_rate"] for p in paths.values()),
                   delivered=all(p["delivered"] for p in paths.values()))
    else:
        row["complete"] = all(p["complete"] for p in paths.values())
        values = [p["warm"] if warm else p for p in paths.values()]
        windows = [a+b for a,b in zip(values[0]["windows"], values[1]["windows"], strict=True)]
        if warm:
            row["warm"] = {"rps": sum(windows)/len(windows), "min_window_rps": min(windows)}
        else:
            row.update(encrypted_networks_sampled=paths["Same-host"].get("encrypted_networks_sampled", 0),
                       cps=min(windows), stable=all(p["stable"] for p in paths.values()),
                       overflow_only=all(p["overflow_only"] for p in paths.values()),
                       normal=all(p["normal"] for p in paths.values()),
                       assisted=all(p["assisted"] for p in paths.values()),
                       peak_queue=max(p["peak_queue"] for p in paths.values()))
            # Rate × idle timeout is a reference occupancy for evenly paced cold traffic.
            row["reference_active_per_path"] = row["cps"] * COLD_LEAD / 2
            row["overflow_only"] &= row["cps"] > 0
    if duration < 120:
        achieved = min(p["warm"]["rps"] if warm else p["delivered_rate"] for p in paths.values())
        row["candidate_per_path"] = max(1, min(rate, int(achieved)))
    else:
        row["retry_per_path"] = retry_rate(paths, rate, warm)
    return row


def clean_control(*hosts):
    request = mesh.api()
    def quiet():
        page = json.loads(request(f"sessions/{mesh.stack}/history?active=true&limit=1"))
        nodes = {n["ip"]: n for n in json.loads(request("nodes/" + mesh.stack))}
        if page["sessions"] or any(ip not in nodes for ip in hosts):
            return False
        for ip in hosts:
            n = nodes[ip]
            if sum(n["ingress_groups"].values()):
                return False
            for windows, counter in (("pressure_windows", "waiters"), ("setup_pressure_windows", "in_flight")):
                latest = min(n[windows], key=lambda w: w["age_ms"], default=None)
                if latest and latest["age_ms"] < 2500 and latest[counter]:
                    return False
        return True
    mesh.wait_for(quiet, 200, "mesh sessions, ingress groups and pending work to drain", interval=1)
    return True


def closed_networks(since):
    request = mesh.api()
    networks = {direction: set() for direction in ("ingress", "backend", "egress")}
    query = {"since": since, "limit": 500}
    while True:
        page = json.loads(request(f"sessions/{mesh.stack}/history?" + urlencode(query)))
        for row in page["sessions"]:
            if not row["blocked"] and row["started_at"] >= since and row["direction"] in networks:
                if row["ended_at"] is None:
                    raise RuntimeError(f'{row["direction"]} network {row["net_id"]} still open')
                networks[row["direction"]].add(row["net_id"])
        if page["next_before_id"] is None:
            break
        query["before_id"] = page["next_before_id"]
    if any(not ids for ids in networks.values()):
        raise RuntimeError("Missing teardown history for " + ", ".join(k for k,v in networks.items() if not v))
    return {k: len(v) for k,v in networks.items()}


def clean_kernel():
    def quiet():
        if route_ids([]):
            return False
        if not mesh.crypto_quiet():
            return False
        links = json.loads(mesh.cmd("ip", "-j", "link", "show"))
        if any(mesh.re.fullmatch(r"(?:macsec-\d+[cs]|br_\d+_[cs]|veth-\d+-[cs]|nnv_\d+_[cs]|nnp_(?:g[0-9a-f]+|t[0-9a-f]+|m[0-9a-f]+[cs]|w\d+[cs]|(?:plain|esp)\d+))", x["ifname"])
               for x in links):
            return False
        if any(g["vnis"] for g in json.loads(mesh.cmd("bridge", "-j", "vni", "show"))
               if g["ifname"].startswith(("nng_", "nnp_g"))):
            return False
        names = mesh.cmd("docker", "ps", "-q", "--filter", f"label=com.docker.stack.namespace={mesh.stack}").splitlines()
        if not names:
            raise RuntimeError("Mesh tasks unavailable during recovery check")
        for pid in mesh.cmd("docker", "inspect", "-f", "{{.State.Pid}}", *names).splitlines():
            prefix = ["nsenter", "-t", pid, "-n"]
            if route_ids(prefix):
                return False
            if any(mesh.re.fullmatch(r"nnp_\d+[cs]", link["ifname"])
                   for link in json.loads(mesh.cmd(*prefix, "ip", "-j", "link", "show"))):
                return False
        return True
    mesh.wait_for(quiet, 200, "Nullnet kernel networks and endpoint routes to drain", interval=1)
    if os.environ.get("NNLAB_ROLE_UNIT"):
        require_free_prefix(CHECK_POOLS[1])
    return True


def finish_trial(token):
    if not mesh.re.fullmatch(r"[0-9a-f]{32}", token):
        raise ValueError("Invalid benchmark operation ID")
    for service in ("web", "api"):
        (mesh.root / f"benchmark-{token}-{service}.json").unlink(missing_ok=True)
    lease = mesh.root / "benchmark-limits.json"
    if lease.exists() and json.loads(lease.read_text())[0] == token:
        raise RuntimeError("Benchmark still owns the forced service limits")
    # A stop can land between scheduling the watchdog and writing its lease.
    timer = f"nnlab-bench-restore-{token}.timer"
    if mesh.cmd("systemctl", "list-units", "--no-legend", "--plain", timer):
        mesh.cmd("systemctl", "stop", timer)
    patterns = [f"nnlab-op-{token}-*.service", f"nnlab-route-nnlab-op-{token}-*.service",
                f"nnlab-bench-restore-{token}.timer", f"nnlab-bench-restore-{token}.service"]
    def units_gone():
        return not mesh.cmd("systemctl", "list-units", "--no-legend", "--plain",
                            "--state=activating,active,deactivating,failed", *patterns)
    mesh.wait_for(units_gone, 10, "benchmark workers, source routes and policy watchdog to retire", interval=0.25)
    from mesh_restart import bpf_objects
    bpf_objects()  # Shared idle-map checks used by the traffic suite.
    return True


def service_limits(text, limits, field="max_networks"):
    """Edit only the selected limits in a server-exported TOML document."""
    parts = mesh.re.split(r"(?m)(?=^\[\[services\]\]\s*$)", text)
    for i, block in enumerate(parts):
        match = mesh.re.search(r'(?m)^name = "([^"]+)"$', block)
        if not block.startswith("[[services]]") or not match or match[1] not in limits:
            continue
        value = limits[match[1]]
        block = mesh.re.sub(rf"(?m)^{field} = \d+\n", "", block)
        if value is not None:
            block = block.replace(match[0], f"{match[0]}\n{field} = {value}", 1)
        parts[i] = block
    result = "".join(parts)
    check = {s["name"]: s.get(field) for s in tomllib.loads(result)["services"]}
    if any(name not in check or check[name] != v for name,v in limits.items()):
        raise RuntimeError("Unable to update the selected mesh service limits")
    return result


def policy_lease(action, token):
    lease = mesh.root / "benchmark-limits.json"
    unit = "nnlab-bench-restore-" + token
    with (mesh.root / "benchmark-limits.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        if action == "restore" and not lease.exists():
            return True
        request = mesh.api()
        url = f"service-config/{mesh.stack}"
        config = request(url + "/export").decode()
        if action in ("limit", "limit-all"):
            if lease.exists():
                raise RuntimeError("An earlier mesh benchmark still owns the service limits")
            names = {mesh.domain(n) for n in (mesh.ENTRIES if action == "limit-all" else ("api", "web"))}
            original = {s["name"]: s.get("max_networks") for s in tomllib.loads(config)["services"] if s["name"] in names}
            forced = service_limits(config, dict.fromkeys(names, 0))
            # Schedule recovery before changing the policy, including controller disconnects.
            mesh.cmd("systemd-run", "--quiet", "--collect", "--on-active=20m", "--unit=" + unit,
                     "python3", str(Path(__file__).resolve()), mesh.stack, "restore", token)
            lease.write_text(json.dumps([token, original]))
            request(url + "/import", forced.encode(), "application/toml")
        else:
            owner, original = json.loads(lease.read_text())
            if owner != token:
                return True
            current = {s["name"]: s.get("max_networks") for s in tomllib.loads(config)["services"]}
            restore = {n:v for n,v in original.items() if current.get(n) == 0}
            if restore:
                request(url + "/import", service_limits(config, restore).encode(), "application/toml")
            exported = {s["name"]: s.get("max_networks") for s in tomllib.loads(request(url + "/export").decode())["services"]}
            if any(exported.get(n) != v for n, v in original.items()):
                raise RuntimeError("Mesh ingress limits differ from the original policy")
            lease.unlink()
            # An elapsed watchdog timer might already have been collected.
            mesh.subprocess.run(["systemctl", "stop", unit + ".timer"], capture_output=True)
        return True


CHECK_POOLS = [ipaddress.ip_network("127.80.0.0/16"), ipaddress.ip_network("198.19.0.0/16")]


async def check_load(service, placement, proxy, offset, rate, duration):
    pool = CHECK_POOLS[{"same": 0, "cross": 1}[placement]]
    start = time.monotonic() + 0.25
    row = await load(proxy, service, pool, rate, duration, start, offset=offset)
    await asyncio.sleep(max(0, start + duration - time.monotonic()))
    return {"complete": len(row["ok"]) == rate * duration, "succeeded": len(row["ok"]), "errors": row["errors"]}


def return_route(action, token, *args):
    unit = "nnlab-check-return-" + token
    if action == "start-return":
        mesh.cmd("systemd-run", "--quiet", "--collect", "--unit=" + unit, "--property=Type=notify",
                 "--property=NotifyAccess=all", "--property=KillMode=mixed", "--property=TimeoutStartSec=10", "--property=RuntimeMaxSec=15min",
                 sys.executable, str(Path(__file__).resolve()), mesh.stack, "serve-return", token, *args)
    elif action == "stop-return":
        mesh.cmd("systemctl", "stop", unit)
    else:
        mesh.signal.signal(mesh.signal.SIGTERM, lambda *_: sys.exit(0))
        with source_route(CHECK_POOLS[1], args[0]):
            mesh.cmd("systemd-notify", "--ready")
            mesh.signal.pause()
    return True


def check_history(near, far, count, since, after):
    request = mesh.api()
    networks = []
    for service, pool in zip((near, far), CHECK_POOLS, strict=True):
        rows = json.loads(request(f"sessions/{mesh.stack}/history?" + urlencode(
            {"service": mesh.domain(service), "direction": "ingress", "since": since, "limit": 500})))["sessions"]
        clients = {str(pool.network_address + i + 1) for i in range(count)}
        rows = [r for r in rows if r["id"] > after and r["peer_ip"] in clients]
        if (len(rows) != count or {r["peer_ip"] for r in rows} != clients or
                len({r["net_id"] for r in rows}) != count or any(r["ended_at"] is None or r["blocked"] for r in rows)):
            raise RuntimeError(f"{service}: missing distinct completed ingress sessions")
        networks.append(sorted(r["net_id"] for r in rows))
    return networks


def recovery_states(control, elapsed_ms, proxy):
    recent = sorted(control["recent_states"], key=lambda s: -s["age_ms"])
    states = [s["state"] for s in recent if s["source_proxy"] == proxy and s["age_ms"] <= elapsed_ms]
    return states


def recovery_result(rows, now, start, light_start, light_seconds, proxy):
    activated = False
    failures = []
    states = {}
    for row in rows:
        control = row["ingress_control"]
        path = recovery_states(control, (now - start) * 1000, proxy)
        light = recovery_states(control, (now - light_start) * 1000, proxy)
        host = row["ip"]
        states[host] = path
        if "multiplexing" in path:
            activated = True
            if path[-3:] != ["multiplexing", "recovery", "normal"]:
                failures.append(f"{host} did not complete the recovery sequence")
            elif now - (control["state_age_ms"] or 0) / 1000 > light_start + light_seconds - 8:
                failures.append(f"{host} spent less than 8 seconds in normal mode")
        if control["state"] != "normal":
            failures.append(f"{host} ended in {control['state']}")
        saw_activation = False
        saw_recovery = False
        for index, state in enumerate(path):
            if state == "multiplexing":
                if saw_recovery and index >= len(path) - len(light):
                    failures.append(f"{host} re-entered multiplexing during light load")
                    break
                saw_activation = True
            elif state == "normal" and saw_activation:
                saw_recovery = True
    if not activated:
        failures.append("Neither node entered multiplexing")
    return {"states": states, "failures": failures, "recovered": not failures}


def check_modes(action, hosts, start=None, light_start=None, light_seconds=None):
    request = mesh.api()
    def nodes():
        rows = {r["ip"]: r for r in json.loads(request("nodes/" + mesh.stack))}
        return [rows[h] for h in hosts]
    if action == "check-recovery":
        rows = nodes()
        return recovery_result(rows, time.monotonic(), start, light_start, light_seconds, hosts[0])
    mode, other = ("multiplexed", "dedicated") if action == "check-groups" else ("dedicated", "multiplexed")
    mesh.wait_for(lambda: all(r["ingress_groups"][mode] > 0 and r["ingress_groups"][other] == 0
                              for r in nodes()), 12, f"live {mode}-only ingress on both task hosts")
    return True


def main():
    mesh.root = Path(__file__).resolve().parent
    mesh.stack, action, *args = sys.argv[1:]
    if action in ("start-return", "stop-return", "serve-return"):
        return return_route(action, *args)
    if action == "delay-setup":
        # A short setup stall gives even a fast host growing pressure windows. systemd
        # owns the resume action if the controller disconnects during the test.
        token, = args
        unit = "nnlab-check-delay-" + token
        mesh.cmd("systemd-run", "--quiet", "--wait", "--collect", "--unit=" + unit,
                 "--property=RuntimeMaxSec=12", "--property=ExecStopPost=/bin/systemctl kill --kill-whom=main -s CONT nullnet-client.service",
                 "/bin/sh", "-ec", "sleep 1; systemctl kill --kill-whom=main -s STOP nullnet-client.service; sleep 8")
        return True
    if action == "check-load":
        return asyncio.run(check_load(*args[:3], *map(int, args[3:])))
    if action == "check-ingress-idle":
        request = mesh.api()
        mesh.wait_for(lambda: all(not sum(n["ingress_groups"].values())
                                  for n in json.loads(request("nodes/" + mesh.stack))), 30, "ingress groups to retire")
        return True
    if action == "check-history":
        return check_history(*args[:2], *map(int, args[2:]))
    if action == "check-recovery":
        return check_modes(action, args[3:], float(args[0]), float(args[1]), int(args[2]))
    if action in ("check-groups", "check-dedicated"):
        return check_modes(action, args)
    if action in ("limit", "limit-all", "restore"):
        return policy_lease(action, args[0])
    if action == "closed-networks":
        return closed_networks(int(args[0]))
    if action == "controllers-normal":
        nodes = {n["ip"]: n for n in json.loads(mesh.api()("nodes/" + mesh.stack))}
        return all(nodes[ip]["ingress_control"]["state"] == "normal" for ip in args)
    if action == "finish":
        return finish_trial(*args)
    if action == "clean-control":
        return clean_control(*args)
    if action == "clean-kernel":
        return clean_kernel()
    if action == "memory":
        return available_memory(PREFLIGHT_MEMORY_MIB)
    if action == "timeout":
        services = tomllib.loads(mesh.api()("service-config/" + mesh.stack + "/export").decode())["services"]
        if {s["name"] for s in services if s.get("timeout") == 60} != {mesh.domain(n) for n in mesh.MESH}:
            raise RuntimeError("The mesh benchmark requires a 60-second timeout on all ten services")
        return True
    if action == "clock":
        return time.monotonic()
    if action == "summary-mixed":
        local_service, remote_service, rate, duration, phase, *tokens = args
        prefix = f"benchmark-{tokens[0]}" if tokens else "benchmark"
        rate, duration = int(rate), int(duration)
        paths = {}
        for label, service, subnet in (("Same-host", local_service, "127.64.0.0/16"),
                                       ("Cross-host", remote_service, "198.19.0.0/16")):
            paths[label] = summarize(service, ipaddress.ip_network(subnet), rate, duration,
                                     mesh.root / f"{prefix}-{service}.json")
        return combine(paths, rate, duration, phase == "warm")
    service, proxy, remote, subnet, rate, duration, start, *guards = args
    pool = ipaddress.ip_network(subnet)
    rate, duration, start = int(rate), int(duration), float(start)
    if action in ("warm", "load"):
        return asyncio.run(load(proxy, service, pool, rate, duration, start, warm=action == "warm", fixed=bool(guards)))
    if action in ("proxy", "task", "benchmark-task", "crypto-task"):
        monitor_memory = action in ("benchmark-task", "crypto-task")
        return watch("task" if monitor_memory else action, service, pool, remote, duration, start,
                     monitor_memory=monitor_memory, sample_crypto=action == "crypto-task")
    if action == "observe":
        return observe(remote, proxy, duration, start, *guards)
    if action == "summary":
        return summarize(service, pool, rate, duration, mesh.root / f"benchmark-{service}.json")
    raise ValueError(action)


if __name__ == "__main__":
    # systemctl stop must unwind source_route() on a cancelled load.
    signal.signal(signal.SIGTERM, lambda *_: sys.exit(128 + signal.SIGTERM))
    try:
        print(json.dumps(main()))
    except FixedTrialFailed as error:
        sys.exit(str(error))
