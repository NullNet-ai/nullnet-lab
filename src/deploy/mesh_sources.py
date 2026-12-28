"""Temporary mixed placements for the last phase of Traffic checks."""
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from contextlib import ExitStack
import json
from pathlib import Path
import re
import select
import signal
import shutil
import subprocess
import sys

import devmesh as mesh

# Container defaults, executable-specific siblings and native host services.
SIDES = (("web", "catalog", "inventory", "audit"), ("api", "orders", "search", "ledger"))
SHARED = {n: side[0] for side in SIDES for n in side[1:3]}
HOST = {"audit", "ledger", "cache"}
DENIED = {"inventory", "search"}
# Only one service in each shared container can initiate connections per round.
ALLOWED = {
    "siblings": {"inventory", "search", "cache", "billing"},
    "workers": {"catalog", "orders", "audit", "ledger", "billing"},
    "defaults": {"web", "api", "cache"},
}
ROUNDS = {phase: set(mesh.MESH) - names for phase, names in ALLOWED.items()}
EXTRA = {"catalog", "orders"}
PORT = {name: port + 100 for name, port in mesh.PORT.items()}


def executable(name, token):
    if name in HOST:
        return str(mesh.root / f"{token}-{name}")
    if name in SHARED:
        return f"/tmp/{token}-{name}"
    return "python3"


def policy(token, manager, worker, phase=None):
    denied = set() if phase is None else ROUNDS[phase]
    pins = {n: ip for side, ip in zip(SIDES, (manager, worker)) for n in side}
    lines = []
    for name in mesh.MESH:
        peers = [] if name in denied else [mesh.domain(n) for n in mesh.MESH if n != name]
        lines.extend(["[[services]]", f'name = "{mesh.domain(name)}"', f"port = {PORT[name]}",
                      "timeout = 8", "backends = " + json.dumps(peers)])
        if name in pins:
            lines.append(f'host_ip = "{pins[name]}"')
        if name not in HOST:
            lines.append(f'docker_container = "{mesh.stack}_{SHARED.get(name, name)}"')
        if name in HOST or name in SHARED:
            lines.append(f'process_path = "{executable(name, token)}"')
        if name in denied:
            lines.append('ingress_filter = { block = { groups = [[{ field = "src_ip", condition = "contains", '
                         'values = ["' + manager + '/32", "' + worker + '/32"] }]] } }')
        if name in (DENIED if phase is None else denied):
            lines.append('egress_filter = { block = { groups = [[{ field = "dst_ip", condition = "contains", '
                         'values = ["' + mesh.SINK + '/32"] }]] } }')
    return "\n".join(lines)


def marker(token, suffix):
    return mesh.root / f"sources-{token}.{suffix}"


def install(token, manager, worker, phase=None):
    request = mesh.api()
    url = "service-config/" + mesh.stack
    if phase is None:
        marker(token, "toml").write_bytes(request(url + "/export"))
    request(url + "/import", policy(token, manager, worker, phase).encode(), "application/toml")


def restore(token):
    saved = marker(token, "toml")
    if saved.exists():
        mesh.api()("service-config/" + mesh.stack + "/import", saved.read_bytes(), "application/toml")
        saved.unlink()
    for suffix in ("go", "done", "json", "listening", "report", "finish"):
        marker(token, suffix).unlink(missing_ok=True)
    for phase in ("outbound", *ROUNDS):
        for suffix in ("start", "result", "done"):
            marker(token, f"{phase}.{suffix}").unlink(missing_ok=True)


def ready(token):
    request = mesh.api()
    expected = {mesh.domain(n): {"billing": 3, "cache": 2}.get(n, 1) for n in mesh.MESH}
    def registered():
        graph = json.loads(request("graph/" + mesh.stack))
        actual = {n["id"]: n["replica_count"] for n in graph["nodes"] if n["registered"]}
        return actual == expected
    mesh.wait_for(registered, 45, "mixed process and container registration", interval=1)


def read(proc, name, seconds):
    if select.select([proc.stdout], [], [], seconds)[0]:
        line = proc.stdout.readline()
        if line:
            return line.strip()
    raise RuntimeError(f"No response from {name} (exit {proc.poll()})")


def close(proc):
    if proc.poll() is None:
        proc.stdin.close()
    proc.wait(timeout=10)
    proc.stdout.close()


def serve(token, local, remote, role):
    def terminate(*_):
        raise SystemExit(1)
    signal.signal(signal.SIGTERM, terminate)
    tasks = mesh.local_tasks(role)
    side = SIDES[role == "worker"]
    code = (mesh.root / "mesh_probe.py").read_text()
    workers = []
    with ExitStack() as cleanup:
        for name in (*side, "cache", "billing"):
            targets = [(None, local)] if name in HOST else [
                (container, task) for n, container, task in tasks if n == SHARED.get(name, name)]
            path = executable(name, token)
            for container, instance in targets:
                prefix = ["docker", "exec", "-i", container] if container else []
                if name in SHARED:
                    mesh.cmd(*prefix, "cp", "/usr/local/bin/python3.13", path)
                    cleanup.callback(mesh.cmd, *prefix, "rm", "-f", path)
                elif name in HOST:
                    shutil.copy(sys.executable, path)
                    cleanup.callback(Path(path).unlink)
                for extra in range(1 + (name in EXTRA)):
                    args = [*prefix, path, "-u", "-c", code, mesh.domain(name), instance, str(0 if extra else PORT[name]), remote, token + "-sources"]
                    proc = subprocess.Popen(args, text=True, stdin=subprocess.PIPE, stdout=subprocess.PIPE)
                    cleanup.callback(close, proc)
                    if read(proc, name, 10) != "ready":
                        raise RuntimeError(f"{name} failed to listen")
                    workers.append((name, instance, extra, proc))
        marker(token, "listening").touch()
        mesh.wait_for(marker(token, "go").exists, 60, "mixed traffic start", interval=.2)
        for name, _, _, proc in workers:
            peers = {mesh.domain(n): PORT[n] for n in mesh.MESH if n != name}
            proc.stdin.write(json.dumps([peers, mesh.SINK, name in DENIED]) + "\n")
            proc.stdin.flush()
        def result(item):
            name, instance, extra, proc = item
            return [name, instance, extra, json.loads(read(proc, name, 60))]
        with ThreadPoolExecutor(len(workers)) as pool:
            rows = list(pool.map(result, workers))
        marker(token, "json").write_text(json.dumps(rows))
        marker(token, "done").touch()

        for phase in ("outbound", *ROUNDS):
            start = marker(token, phase + ".start")
            stop = marker(token, "finish")
            mesh.wait_for(lambda: start.exists() or stop.exists(), 90, phase, interval=.2)
            if stop.exists():
                return
            for name, _, _, proc in workers:
                command = "egress" if phase == "outbound" else json.dumps(name in ROUNDS[phase])
                proc.stdin.write(command + "\n")
                proc.stdin.flush()
            errors = []
            for name, task, extra, proc in workers:
                status = read(proc, name, 30)
                if status != "ok":
                    errors.append(f"{phase} {name}/{task}{' (extra)' if extra else ''}: {status}")
            result = marker(token, phase + ".result")
            result.write_text(json.dumps(errors))
            result.rename(marker(token, phase + ".done"))
        mesh.wait_for(marker(token, "finish").exists, 90, "isolation complete", interval=.2)
        for name, _, _, proc in workers:
            proc.stdin.write("finish\n")
            proc.stdin.flush()
            status = read(proc, name, 5)
            if status != "ok":
                raise RuntimeError(status)


def billing_ready(phase=None):
    # Billing is the only whole-container source. Registration can precede its local triggers.
    expected = set(PORT.values()) - {PORT["billing"]} if phase is None or "billing" in ALLOWED[phase] else set()
    rules = mesh.cmd("ipset", "save", "nullnet_watched_ports")
    ports = {int(port) for port in re.findall(r"^add nullnet_watched_ports (\d+)$", rules, re.M)}
    return ports.intersection(PORT.values()) == expected


def wait_policy(phase):
    # Registration counts stay constant across imports. Check both local namespaces.
    default, container, _ = next(t for t in mesh.local_tasks() if t[0] in SHARED.values())
    side = next(side for side in SIDES if side[0] == default)
    pid = mesh.cmd("docker", "inspect", "-f", "{{.State.Pid}}", container)

    def matches(prefix, names):
        owner, = ALLOWED[phase].intersection(names)
        rules = mesh.cmd(*prefix, "iptables", "-w", "-t", "mangle", "-S", "NN_CLASSIFY")
        ports = {int(port) for port in re.findall(r"--dport (\d+)", rules)}
        return ports.intersection(PORT.values()) == set(PORT.values()) - {PORT[owner]}

    mesh.wait_for(lambda: matches([], [side[3], "cache"]) and
                  matches(["nsenter", "-t", pid, "-n"], side[:3]) and billing_ready(phase),
                  20, f"{phase} source trigger refresh", interval=.5)


def check_phase(token, phase, local, proxy):
    if phase in ROUNDS:
        wait_policy(phase)
    marker(token, phase + ".start").touch()
    report = marker(token, phase + ".done")
    mesh.wait_for(report.is_file, 45, phase, interval=.2)
    errors = json.loads(report.read_text())
    if phase != "outbound":
        def check(name):
            trace = f"{token}-{phase}-{local}-{name}"
            if name in ROUNDS[phase]:
                _, code = mesh.https_response(mesh.domain(name), 443, proxy, local, trace, "health")
                if code != "403":
                    return f"{local} -> {name} expected HTTP 403, got {code}"
            else:
                mesh.ingress(name, proxy, local, trace, "health", timeout=15, https_only=True)
        with ThreadPoolExecutor(4) as pool:
            errors.extend(error for error in pool.map(check, mesh.MESH) if error)
    print(json.dumps(errors))


def listening(token):
    mesh.wait_for(marker(token, "listening").exists, 45, "mixed listeners", interval=.2)


def collect(token, local, proxy):
    mesh.wait_for(billing_ready, 20, "billing backend trigger ports", interval=.2)
    marker(token, "go").touch()
    mesh.wait_for(marker(token, "done").exists, 70, "mixed backend results", interval=.2)
    rows = json.loads(marker(token, "json").read_text())
    def check(name):
        observed = set()
        clients = [local]
        if local == proxy and name in ("billing", "cache"):
            clients.extend(f"127.80.128.{i}" for i in range(1, 7))
        for client in clients:
            mesh.ingress(name, proxy, client, f"{token}-{client}-{name}", "health",
                         observed=observed, timeout=15, https_only=True)
        return name, sorted({task for _, _, task in observed})
    with ThreadPoolExecutor(4) as pool:
        ingress = dict(pool.map(check, mesh.MESH))
    print(json.dumps([rows, ingress]))


def validate(reports, manager, worker):
    endpoints = {name: set() for name in mesh.MESH}
    served = {name: set() for name in mesh.MESH}
    entered = {name: set() for name in mesh.MESH}
    for side, local, (rows, ingress) in zip(SIDES, (manager, worker), reports, strict=True):
        counts = Counter(name for name, _, extra, _ in rows if not extra)
        if counts.pop("billing", 0) not in (1, 2) or counts != Counter((*side, "cache")):
            raise RuntimeError(f"Unexpected placement on {local}: {counts}")
        extras = [n for n, _, extra, _ in rows if extra]
        if extras != [side[1]]:
            raise RuntimeError(f"Missing duplicate worker on {local}")
        shared_task = next(task for n, task, _, _ in rows if n == side[0])
        for name, task, _, replies in rows:
            if (name in HOST and task != local) or (name in SHARED and task != shared_task):
                raise RuntimeError(f"Incorrect placement of {name}/{task}")
            endpoints[name].add(task)
            if set(replies) != {mesh.domain(n) for n in mesh.MESH if n != name}:
                raise RuntimeError(f"Incomplete backend probes from {name}/{task}")
            for peer, replica in replies.items():
                served[peer.split(".")[0]].add(replica)
        for name in mesh.MESH:
            if not ingress[name]:
                raise RuntimeError(f"No ingress from {local} to {name}")
            entered[name].update(ingress[name])
    for name, replicas in endpoints.items():
        if len(replicas) != {"billing": 3, "cache": 2}.get(name, 1) or served[name] != replicas or entered[name] != replicas:
            raise RuntimeError(f"{name} replicas {replicas}, backend {served[name]}, ingress {entered[name]}")


def expected_paths(reports, manager, worker, proxy, phase):
    paths = set()
    for local, (rows, _) in zip((manager, worker), reports):
        for name, task, extra, replies in rows:
            if extra:
                continue  # Workers of one executable in a namespace share the edge.
            source = local if name in HOST else f"{local}/{task}"
            if phase == "egress":
                if name not in DENIED:
                    paths.add(("egress", mesh.domain(name), mesh.SINK, source))
            else:
                for peer in replies:
                    paths.add(("backend", mesh.domain(name), peer, source))
        if phase != "egress":
            for name in mesh.MESH:
                paths.add(("ingress", mesh.domain(name), local, proxy))
    return paths


def session_path(row):
    kind, name, peer = row["direction"], row["service"], row["peer_ip"]
    detail = row["detail"]
    if kind == "egress" and peer == mesh.SINK and name in {mesh.domain(n) for n in DENIED}:
        raise RuntimeError(f"Forbidden egress from {name}")
    if kind == "ingress":
        source = detail["proxy_ip"]
    else:
        source = detail["node_ip"]
        if detail.get("container"):
            source += "/" + detail["container"].split(".")[-1]
    return kind, name, peer, source


def verify_isolation(phase, manager, worker, since, first_row):
    denied = {mesh.domain(n) for n in ROUNDS[phase]}
    missing = {(name, node) for name in denied for node in (manager, worker)}
    request = mesh.api()

    def confirmed():
        # Repeated ingress denials update last_seen on the existing burst row.
        for row in mesh.session_rows(request, since):
            if row["service"] not in denied:
                continue
            if not row["blocked"] and row["id"] > first_row:
                raise RuntimeError(f"Forbidden {row['direction']} session for {row['service']} to {row['peer_ip']}")
            if row["blocked"] and row["direction"] == "ingress" and row["last_seen"] >= since:
                missing.discard((row["service"], row["peer_ip"]))
        return not missing

    mesh.wait_for(confirmed, 10, f"{phase} ingress denial records", interval=1)


def verify(token, manager, worker, proxy, since, first_row, phase):
    reports = json.loads(marker(token, "report").read_text())
    validate(reports, manager, worker)
    if phase in ROUNDS:
        verify_isolation(phase, manager, worker, int(since), int(first_row))
        print(f"Verified {phase} isolation across 15 workers and both ingress clients")
        return
    expected = expected_paths(reports, manager, worker, proxy, phase)
    total = len(expected)
    request = mesh.api()

    def complete():
        for row in mesh.session_rows(request, int(since), int(first_row)):
            if not row["blocked"]:
                expected.discard(session_path(row))
        return not expected

    try:
        mesh.wait_for(complete, 15, f"mixed {phase} sessions", interval=1)
    except mesh.WaitTimeout:
        raise mesh.missing_paths("Missing mixed sessions", expected, total) from None
    print(f"Verified {total} {phase} sessions across 13 endpoints and 15 workers")


def retired():
    containers = {n: c for n, c, _ in mesh.local_tasks() if n in SHARED.values()}
    scopes = {"host": []}
    for name, container in containers.items():
        pid = mesh.cmd("docker", "inspect", "-f", "{{.State.Pid}}", container)
        scopes[name] = ["nsenter", "-t", pid, "-n"]
    stale = []

    def quiet():
        stale.clear()
        for scope, prefix in scopes.items():
            for rule in json.loads(mesh.cmd(*prefix, "ip", "-j", "rule")):
                mark = rule.get("fwmark", "")
                if str(rule.get("protocol")) == "242" and mark.startswith("0x2c"):
                    stale.append(f"{scope} {mark}")
        return not stale

    try:
        mesh.wait_for(quiet, 15, "process routing rules to retire", interval=1)
    except mesh.WaitTimeout:
        raise RuntimeError("Stale process routing rules in " + ", ".join(stale)) from None


if __name__ == "__main__":
    mesh.root = Path(__file__).resolve().parent
    mesh.stack, action, *args = sys.argv[1:]
    {"listening": listening, "install": install, "serve": serve, "ready": ready, "collect": collect, "restore": restore,
     "phase": check_phase, "verify": verify, "retired": retired}[action](*args)
