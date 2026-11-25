"""Node-side operations for the two-node development preset (Python standard library)."""
import hashlib
import http.cookiejar
import http.server
import json
import os
from pathlib import Path
import re
import signal
import ssl
import subprocess
import sys
import time
import urllib.request

# The first five services run on the manager, the remainder on the worker.
MESH = {
    "web": ["catalog", "orders", "search"],
    "catalog": ["inventory", "cache"],
    "inventory": ["ledger", "audit"],
    "cache": ["audit"],
    "audit": [],
    "api": ["orders", "catalog", "search"],
    "orders": ["inventory", "billing", "ledger"],
    "search": ["cache", "catalog"],
    "billing": ["ledger", "audit"],
    "ledger": ["audit"],
}
PORT = {name: 18100 + i for i, name in enumerate(MESH)}
MANAGER = set(list(MESH)[:5])
ENTRIES = list(MESH)
# A local ring and a cross-node partner give even the leaves bidirectional coverage.
PEERS = {}
for i, name in enumerate(ENTRIES):
    local_next = ENTRIES[5 * (i // 5) + (i + 1) % 5]
    remote = ENTRIES[(i + 5) % 10]
    PEERS[name] = list(dict.fromkeys([*MESH[name], local_next, remote]))
SINK = "198.18.255.241"
IMAGE = "python:3.13-alpine"
INGRESS = {n: 20443 + i for i, n in enumerate(ENTRIES)}


def cmd(*args, data=None, timeout=90):
    p = subprocess.run(args, input=data, text=True, capture_output=True, timeout=timeout)
    if p.returncode:
        raise RuntimeError(p.stderr.strip() or p.stdout.strip() or f"{args[0]} exited {p.returncode}")
    return p.stdout.strip()


def domain(name):
    return f"{name}.{stack}.test"


def policy():
    lines = []
    for name, deps in PEERS.items():
        lines.extend(["[[services]]", f'name = "{domain(name)}"',
                      f'docker_container = "{stack}_{name}"', f"port = {PORT[name]}",
                      "backends = " + json.dumps([domain(d) for d in deps])])
        lines.extend(["timeout = 60", 'protocol = "tcp"', f"listen_port = {INGRESS[name]}"])
    return "\n".join(lines)


def resource(label, filename):
    path = root / filename
    digest = hashlib.sha256(path.read_bytes()).hexdigest()[:12]
    return {"file": str(path), "name": f"{stack}_{label}_{digest}"}


def compose(manager, worker):
    services, secrets = {}, {}
    for name, deps in MESH.items():
        cert, key = name + "-crt", name + "-key"
        secrets[cert] = resource(cert, cert + ".pem")
        secrets[key] = resource(key, key + ".pem")
        services[name] = {
            "image": IMAGE, "command": ["python3", "/srv/service.py"],
            "environment": {"SERVICE": domain(name), "PORT": str(PORT[name]),
                            "DEPENDENCIES": json.dumps({domain(d): PORT[d] for d in deps}),
                            "PEERS": json.dumps({domain(d): PORT[d] for d in PEERS[name]})},
            "configs": [{"source": "app", "target": "/srv/service.py"},
                        {"source": "ca", "target": "/run/configs/mesh-ca.pem"}],
            "secrets": [{"source": cert, "target": "tls.crt"}, {"source": key, "target": "tls.key"}],
            "networks": [name],
            "extra_hosts": [f"{domain(d)}:{manager if d in MANAGER else worker}" for d in PEERS[name]],
            "deploy": {"replicas": 1, "endpoint_mode": "dnsrr", "placement": {
                "constraints": ["node.id==" + node_id(manager if name in MANAGER else worker)]}},
        }
    return {"version": "3.8", "services": services, "networks": {n: {} for n in MESH},
            "secrets": secrets, "configs": {"app": resource("app", "service.py"),
                                            "ca": resource("ca", "ca.pem")}}


def certificates():
    os.umask(0o077)
    ca = root / "ca.pem"
    if not ca.exists():
        cmd("openssl", "req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
            "-addext", "basicConstraints=critical,CA:TRUE", "-addext", "keyUsage=critical,keyCertSign,cRLSign",
            "-days", "3650", "-subj", "/CN=" + stack, "-keyout", root / "ca.key", "-out", ca)
    for name in MESH:
        crt, key = root / (name + "-crt.pem"), root / (name + "-key.pem")
        if crt.exists() and key.exists() and subprocess.run(["openssl", "x509", "-in", crt, "-checkend", "86400", "-noout"], stdout=subprocess.DEVNULL).returncode == 0:
            continue
        csr = cmd("openssl", "req", "-new", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256",
                  "-nodes", "-subj", "/CN=" + domain(name), "-keyout", key, "-addext", "subjectAltName=DNS:" + domain(name),
                  "-addext", "extendedKeyUsage=serverAuth", "-addext", "basicConstraints=critical,CA:FALSE")
        cmd("openssl", "x509", "-req", "-CA", ca, "-CAkey", root / "ca.key", "-copy_extensions", "copy",
            "-days", "365", "-out", crt, data=csr)



def node_id(addr):
    return nodes[addr]["ID"]


def manager_nodes(manager, worker):
    global nodes
    ids = cmd("docker", "node", "ls", "-q").splitlines()
    nodes = {n["Status"]["Addr"]: n for n in json.loads(cmd("docker", "node", "inspect", *ids))}
    for ip, role in [(manager, "manager"), (worker, "worker")]:
        n = nodes.get(ip, {})
        if (n.get("Spec", {}).get("Role"), n.get("Spec", {}).get("Availability"),
            n.get("Status", {}).get("State")) != (role, "active", "ready"):
            raise RuntimeError(f"{ip} must be a ready, active Swarm {role}")


def api(require_probe_ports=False):
    # Loopback on the server node, reached via the controller's SSH connection.
    pid = cmd("systemctl", "show", "nullnet-server", "-p", "MainPID", "--value")
    env = dict(item.split(b"=", 1) for item in Path(f"/proc/{pid}/environ").read_bytes().split(b"\0") if b"=" in item)
    if env.get(b"NET_TYPE", b"").upper() != b"VXLAN" or env.get(b"ENCRYPTION_ENABLED", b"true").lower() in (b"false", b"no", b"0"):
        raise RuntimeError("Deploy Nullnet with encrypted VXLAN enabled first")
    if require_probe_ports:
        allowed = {p.strip() for p in env.get(b"EGRESS_ALLOW_TCP_PORTS", b"").decode().split(",")}
        if not all(str(p) in allowed for p in INGRESS.values()):
            raise RuntimeError("Add TCP 20443–20452 to the topology egress allowlist and deploy the configuration before running remote ingress probes")
    invocation = cmd("systemctl", "show", "nullnet-server", "-p", "InvocationID", "--value")
    cmd("journalctl", f"_SYSTEMD_INVOCATION_ID={invocation}", "--grep", r"\[geo\] enrichment disabled by IPINFO_DISABLED", "-n1", "--quiet")
    opener = urllib.request.build_opener(urllib.request.ProxyHandler({}),
        urllib.request.HTTPSHandler(context=ssl._create_unverified_context()),
        urllib.request.HTTPCookieProcessor(http.cookiejar.CookieJar()))

    def request(path, data=None, mime="application/json"):
        req = urllib.request.Request("https://127.0.0.1:8080/api/" + path, data=data,
                                     headers={"Content-Type": mime})
        with opener.open(req, timeout=10) as res:
            return res.read()

    login = {k: env[b"ADMIN_BOOTSTRAP_" + k.upper().encode()].decode() for k in ["username", "password"]}
    if json.loads(request("auth/login", json.dumps(login).encode()))["mfa_required"]:
        raise RuntimeError("The development preset requires a non-MFA lab admin account")
    return request


def wait_for(check, seconds, description):
    end = time.monotonic() + seconds
    while not check():
        if time.monotonic() >= end:
            raise RuntimeError("Timed out waiting for " + description)
        time.sleep(2)


def sink(run):
    cmd("ip", "addr", "add", SINK + "/32", "dev", "lo", "valid_lft", "900", "preferred_lft", "900")
    try:
        class Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(run.encode())
            def log_message(self, *args):
                pass
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
        with http.server.HTTPServer((SINK, 18080), Handler) as server:
            server.serve_forever()
    finally:
        cmd("ip", "addr", "del", SINK + "/32", "dev", "lo")


def esp_counters(local, peer):
    # Only return counters. XFRM state also contains key material.
    text = cmd("ip", "-s", "xfrm", "state", "list", "nokeys")
    counters = {}
    for entry in re.split(r"(?m)(?=^src )", text):
        header = re.match(r"src (\S+) dst (\S+)", entry)
        spi = re.search(r"proto esp spi (0x[0-9a-fA-F]+)", entry)
        count = re.search(r"lifetime current:\s*\d+\(bytes\),\s*(\d+)\(packets\)", entry)
        if header and set(header.groups()) == {local, peer} and "rfc4106(gcm(aes))" in entry and spi and count:
            # Nullnet's native XFRM SPI prefix covers dedicated and grouped transports.
            if int(spi[1], 16) >> 23 == 0x4e000000 >> 23:
                counters[header[0] + " " + spi[1]] = int(count[1])
    return counters


def snapshot(local, peer):
    links = {}
    for dev in json.loads(cmd("ip", "-j", "-s", "macsec", "show")):
        name = dev["ifname"]
        match = re.fullmatch(r"(?:macsec-(\d+)([cs])|br_(\d+)_([cs]))", name)
        if not match or not (dev["protect"] and dev["encrypt"] and dev["validate"] == "strict"
                             and dev["cipher_suite"] == "GCM-AES-256"):
            continue
        net, side = match.groups()[:2] if match[1] else match.groups()[2:]
        rx = [channel for channel in dev["rx_sc"] if channel["active"]]
        links[f"{net}/{side}"] = [dev["ifindex"], dev["OutPktsEncrypted"],
                                  sum(channel["InOctetsDecrypted"] for channel in rx)]
    vnis = {}
    groups = {}
    for dev in json.loads(cmd("ip", "-j", "-s", "-d", "link", "show", "type", "vxlan")):
        info = dev["linkinfo"]["info_data"]
        if info.get("local") == local and info.get("remote") == peer:
            stats = dev["stats64"]
            vnis[str(info["id"])] = [dev["ifindex"], stats["tx"]["packets"], stats["rx"]["packets"]]
        elif dev["ifname"].startswith("nng_") and info.get("vnifilter"):
            groups[dev["ifname"]] = dev["ifindex"]
    for dev in json.loads(cmd("bridge", "-j", "-s", "vni", "show")):
        index = groups.get(dev["ifname"])
        if index is None:
            continue
        for vni in dev["vnis"]:
            stats = vni["stats"]
            vnis[str(vni["vni"])] = [index, stats["tx_pkts"], stats["rx_pkts"]]
    return {"macsec": links, "vxlan": vnis, "esp": esp_counters(local, peer)}


def advancing_links(before, after):
    result = set()
    for key, (index, tx, rx) in after.items():
        old_index, old_tx, old_rx = before.get(key, (None, 0, 0))
        if index != old_index:
            old_tx = old_rx = 0
        if tx > old_tx and rx > old_rx:
            result.add(key)
    return result


def macsec_pairs(result):
    return {key.split("/")[0] for key in result
            if key.endswith("/c") and key[:-1] + "s" in result}


def encrypted_sessions(mode, since, manager, worker, proxy):
    samples = json.loads((root / "counter-samples.json").read_text())
    nodes = {domain(n): manager if n in MANAGER else worker for n in MESH}
    cross = mode == "vxlan"
    kind = "vxlan" if cross else "macsec"
    advanced = {host: advancing_links(pair[0][kind], pair[1][kind]) for host, pair in samples.items()}
    if cross:
        # The same VNI must carry traffic in both directions at each end.
        ids = advanced[manager] & advanced[worker]
        advanced = {manager: ids, worker: ids}
    else:
        advanced = {host: macsec_pairs(links) for host, links in advanced.items()}
    expected = set()
    for name, peers in PEERS.items():
        service = domain(name)
        host = nodes[service]
        if cross or mode == "macsec":
            expected.update(("backend", service, domain(d), host) for d in peers
                            if (nodes[domain(d)] != host) == cross)
        if (cross or mode == "egress-macsec") and (host != proxy) == cross:
            expected.add(("egress", service, SINK, host))
        if (cross or mode == "ingress-macsec") and (host != proxy) == cross:
            expected.update(("ingress", service, client, proxy) for client in (manager, worker))
    total = len(expected)
    request = api()
    def complete():
        rows = json.loads(request(f"sessions/{stack}/history?since={since}&limit=500"))["sessions"]
        for row in rows:
            detail = row["detail"]
            host = detail.get("proxy_ip" if row["direction"] == "ingress" else "node_ip")
            if not row["blocked"] and str(row["net_id"]) in advanced.get(host, set()):
                expected.discard((row["direction"], row["service"], row["peer_ip"], host))
        return not expected
    try:
        wait_for(complete, 20, f"{mode} session records")
    except RuntimeError:
        raise RuntimeError(f"Missing bidirectional {mode} counter growth: " + str(sorted(expected))) from None
    print(f"{mode}: bidirectional counters advanced at both endpoints for {total} traffic paths")


def encrypted_transport(manager, worker):
    samples = json.loads((root / "counter-samples.json").read_text())
    common = None
    for host in (manager, worker):
        before, after = samples[host]
        advanced = {sa for sa, count in after["esp"].items() if count > before["esp"].get(sa, 0)}
        common = advanced if common is None else common & advanced
    for src, dst in ((manager, worker), (worker, manager)):
        if not any(sa.startswith(f"src {src} dst {dst} ") for sa in common):
            raise RuntimeError(f"No matching AES-GCM ESP packet increase on sender and receiver: {src} -> {dst}")
    print("AES-GCM ESP counters advanced on both hosts for both traffic directions")


def check_tree(body, name, trace, fault):
    if body["service"] != domain(name) or body["trace"] != trace:
        raise ValueError(f"{name}: unexpected identity or trace")
    children = body["dependencies"]
    if set(children) != {domain(d) for d in MESH[name]}:
        raise ValueError(f"{name}: missing or unexpected dependencies")
    status = 503 if fault and name == "audit" else 200
    for child in MESH[name]:
        result = children[domain(child)]
        if "error" in result:
            raise ValueError(f"{name} -> {child}: {result['error']}")
        expected = check_tree(result["result"], child, trace, fault)
        if result["status"] != expected:
            raise ValueError(f"{name} -> {child}: expected HTTP {expected}, got {result['status']}")
        if expected != 200:
            status = 502
    return status


def ingress(entry, proxy, client, trace, path, fault=False):
    port, name = INGRESS[entry], domain(entry)
    result = cmd("curl", "--silent", "--show-error", "--noproxy", "*", "--max-time", "90",
                 "--connect-timeout", "5", "--interface", client, "--cacert", root / "public-ca.pem", "--resolve", f"{name}:{port}:{proxy}",
                 "-H", "X-Lab-Trace: " + trace, "-H", "X-Lab-Fault: " + ("audit" if fault else ""),
                 "-w", "\n%{http_code}", f"https://{name}:{port}/{path}", timeout=95)
    raw, code = result.rsplit("\n", 1)
    body = json.loads(raw)
    if path == "chain":
        expected = check_tree(body, entry, trace, fault)
    else:
        validate_leaf_or_peers(body, entry, trace, path)
        expected = 200
    if int(code) != expected:
        raise ValueError(f"{entry}: expected ingress HTTP {expected}, got {code}")
    return code


def validate_leaf_or_peers(body, name, trace, path):
    if body["service"] != domain(name) or body["trace"] != trace:
        raise ValueError(f"{name}: unexpected identity or trace")
    children = body["dependencies"]
    targets = PEERS[name] if path == "peers" else []
    if set(children) != {domain(n) for n in targets}:
        raise ValueError(f"{name}: unexpected dependencies for /{path}")
    for dest in targets:
        child = children[domain(dest)]
        if child["status"] != 200:
            raise ValueError(f"{name} -> {dest}: {child}")
        validate_leaf_or_peers(child["result"], dest, trace, "health")


def traffic(role, proxy, run, client, warmup=False):
    mine = [n for n in MESH if (n in MANAGER) == (role == "manager")]
    containers = {}
    for name in mine:
        ids = cmd("docker", "ps", "-q", "--filter", f"label=com.docker.swarm.service.name={stack}_{name}").splitlines()
        if len(ids) != 1:
            raise RuntimeError(f"Expected one running {name} task on the {role}")
        containers[name] = ids[0]
    placement = "same-host" if client == proxy else "cross-host"
    report = []
    probe = f"import urllib.request; r=urllib.request.urlopen('http://{SINK}:18080/', timeout=15); print(r.status,r.read().decode())"
    for round_id in ([0] if warmup else range(1, 4)):
        for entry in ENTRIES:
            for path in ("health", "peers", "chain"):
                trace = f"{run}-{role}-{round_id}-{entry}-{path}"
                try:
                    ingress(entry, proxy, client, trace, path)
                except Exception as error:
                    raise RuntimeError(f"{placement} ingress {client} -> {proxy} -> {entry}/{path}: {error}") from None
        for source, container in containers.items():
            reply = cmd("docker", "exec", container, "python3", "-c", probe, timeout=20)
            if reply != "200 " + run:
                raise RuntimeError(f"{source}: egress returned {reply}")
        report.append(f"Round {round_id}: {placement} client-to-proxy ingress from {client} to {proxy}: 10/10 services HTTP 200 on /health, /peers and /chain. Egress HTTP 200 from " + ", ".join(mine))
    if warmup:
        return
    code = ingress("web", proxy, client, run + role + "-fault", "chain", fault=True)
    report.append(f"{placement} ingress: audit HTTP 503 propagated to web as HTTP {code}")
    print("\n".join(report))


def evidence(since, manager, worker, proxy, after_row=0):
    request = api()
    expected = {("backend", domain(n), domain(d), manager if n in MANAGER else worker) for n, deps in PEERS.items() for d in deps}
    expected.update(("ingress", domain(n), client, proxy) for n in ENTRIES for client in (manager, worker))
    expected.update(("egress", domain(n), SINK, manager if n in MANAGER else worker) for n in ENTRIES)
    def complete():
        rows = json.loads(request(f"sessions/{stack}/history?since={since}&limit=500"))["sessions"]
        for r in rows:
            if r["blocked"] or r["id"] <= int(after_row):
                continue
            target = r["peer_ip"]
            node = r["detail"].get("proxy_ip" if r["direction"] == "ingress" else "node_ip")
            expected.discard((r["direction"], r["service"], target, node))
        return not expected
    try:
        wait_for(complete, 20, "Nullnet session records")
    except RuntimeError:
        raise RuntimeError("Missing Nullnet sessions: " + str(sorted(expected))) from None
    for name, peers in PEERS.items():
        for peer in peers:
            placement = "same-host" if (name in MANAGER) == (peer in MANAGER) else "cross-host"
            print(f"{name} -> {peer}: HTTPS 200 · {placement} backend session")
    print("Nullnet confirmed 20 ingress source/service pairs and all ten egress sources.")


def main(action, args):
    if action == "state":
        cmd("systemctl", "is-active", "--quiet", "nullnet-client")
        print(cmd("docker", "info", "-f", "{{.Swarm.LocalNodeState}} {{.Swarm.ControlAvailable}}"))
    elif action == "init":
        cmd("docker", "swarm", "init", "--advertise-addr", args[0])
    elif action == "token":
        print(cmd("docker", "swarm", "join-token", "-q", "worker"))
    elif action == "join":
        token_path = Path(__file__).with_name("join-token")
        try:
            cmd("docker", "swarm", "join", "--advertise-addr", args[1], "--token", token_path.read_text().strip(), args[0] + ":2377")
        finally:
            token_path.unlink(missing_ok=True)
    elif action == "import":
        api()(f"service-config/{stack}/import", policy().encode(), "application/toml")
    elif action == "preflight":
        api(require_probe_ports=args == ["run"])
    elif action == "install":
        wait_for(lambda: membership_ready(*args), 30, "Swarm membership and placement")
        certificates()
        cmd("docker", "stack", "deploy", "--detach=false", "--resolve-image", "never", "-c", "-", stack,
            data=json.dumps(compose(*args)), timeout=240)
    elif action == "image":
        try:
            cmd("docker", "image", "inspect", IMAGE)
        except RuntimeError:
            cmd("docker", "pull", IMAGE, timeout=180)
    elif action == "endpoints":
        for name, port in INGRESS.items():
            print(f"curl --cacert {root}/public-ca.pem --resolve {domain(name)}:{port}:{args[0]} https://{domain(name)}:{port}/chain")
    elif action == "ca":
        print((root / "ca.pem").read_text())
    elif action == "ready":
        request = api()
        def ready():
            graph = json.loads(request("graph/" + stack))
            return {n["id"] for n in graph["nodes"] if n["registered"] and n["replica_count"] == 1} == {domain(n) for n in MESH}
        wait_for(ready, 120, "registration of all ten Swarm tasks")
    elif action == "sink":
        sink(args[0])
    elif action == "start-sink":
        unit = "nnlab-sink-" + args[0]
        cmd("systemd-run", "--quiet", "--collect", "--unit=" + unit, "--property=RuntimeMaxSec=900", "--property=KillMode=mixed",
            "python3", str(Path(__file__).resolve()), stack, "sink", args[0])
        wait_for(lambda: sink_ready(args[0]), 8, "the local egress responder")
    elif action == "stop-sink":
        cmd("systemctl", "stop", "nnlab-sink-" + args[0])
    elif action == "snapshot":
        print(json.dumps(snapshot(*args)))
    elif action == "verify-esp":
        encrypted_transport(*args)
    elif action in ("verify-macsec", "verify-ingress-macsec", "verify-egress-macsec", "verify-vxlan"):
        encrypted_sessions(action.removeprefix("verify-"), int(args[0]), *args[1:])
    elif action in ("traffic", "warmup"):
        traffic(*args, warmup=action == "warmup")
    elif action == "evidence":
        evidence(int(args[0]), *args[1:])


def membership_ready(manager, worker):
    try:
        manager_nodes(manager, worker)
        return True
    except RuntimeError:
        return False


def sink_ready(run):
    try:
        return cmd("curl", "--noproxy", "*", "-fsS", "--max-time", "1", f"http://{SINK}:18080/") == run
    except RuntimeError:
        return False


if __name__ == "__main__":
    root = Path(__file__).resolve().parent
    stack, action, *args = sys.argv[1:]
    try:
        main(action, args)
    except Exception as exc:
        sys.exit(f"{action}: {exc}")
