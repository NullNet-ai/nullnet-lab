"""Node-side operations for the two-node development preset (Python standard library)."""
from collections import Counter
import contextlib
import concurrent.futures
import ctypes
import errno
import hashlib
import http.client
import http.cookiejar
import http.server
import ipaddress
import json
import os
from pathlib import Path
import re
import signal
import socket
import ssl
import struct
import subprocess
import sys
import threading
import tomllib
import time
import urllib.request

# The first five services use the manager as their default node.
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
REPLICATED = {"catalog": 2, "cache": 2, "billing": 3}
SPREAD_LIMIT = {"cache": 1, "billing": 2}
ENTRIES = list(MESH)
# A local ring and a cross-node partner give even the leaves bidirectional coverage.
PEERS = {}
for i, name in enumerate(ENTRIES):
    local_next = ENTRIES[5 * (i // 5) + (i + 1) % 5]
    remote = ENTRIES[(i + 5) % 10]
    PEERS[name] = list(dict.fromkeys([*MESH[name], local_next, remote]))
SINK = "198.18.255.241"
IMAGE = "python:3.13.18-alpine3.25@sha256:45931069a444ca8586114b55e61868fea391bef37b12e01c456863a313b55e84"
PROTOCOL = {n: {"orders": "tcp", "ledger": "udp"}.get(n, "http") for n in MESH}
INGRESS = {n: {"orders": 20449, "ledger": 20452}.get(n, 443) for n in MESH}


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
        lines.extend(["timeout = 60", f'protocol = "{PROTOCOL[name]}"'])
        if PROTOCOL[name] != "http":
            lines.append(f"listen_port = {INGRESS[name]}")
    return "\n".join(lines)


def resource(label, filename):
    path = root / filename
    digest = hashlib.sha256(path.read_bytes()).hexdigest()[:12]
    return {"file": str(path), "name": f"{stack}_{label}_{digest}"}


def placed_on(name, role):
    return name in SPREAD_LIMIT or (name in MANAGER) == (role == "manager")


def validate_local_counts(counts, role):
    for name in set(MESH) | set(counts):
        total = REPLICATED.get(name, 1)
        if name in SPREAD_LIMIT:
            maximum = SPREAD_LIMIT[name]
            minimum = total - maximum
        else:
            minimum = maximum = total if name in MESH and placed_on(name, role) else 0
        if not minimum <= counts[name] <= maximum:
            raise RuntimeError(f"{role} {name}: expected {minimum}..{maximum} tasks, found {counts[name]}")


def local_tasks(role=None):
    if role is None:
        role = "manager" if cmd("docker", "info", "-f", "{{.Swarm.ControlAvailable}}") == "true" else "worker"
    rows = cmd("docker", "ps", "--filter", f"label=com.docker.stack.namespace={stack}", "--format",
               '{{.Label "com.docker.swarm.service.name"}} {{.ID}} {{.Label "com.docker.swarm.task.id"}}').splitlines()
    tasks = [(service.removeprefix(stack + "_"), container, task)
             for service, container, task in (row.split() for row in rows)]
    validate_local_counts(Counter(service for service, _, _ in tasks), role)
    return tasks


def placement(name, manager, worker):
    if name in SPREAD_LIMIT:
        return {"max_replicas_per_node": SPREAD_LIMIT[name], "constraints": [
            "node.id!=" + node_id(ip) for ip in sorted(nodes) if ip not in (manager, worker)]}
    return {"constraints": ["node.id==" + node_id(manager if name in MANAGER else worker)]}


def compose(manager, worker):
    services, secrets = {}, {}
    for name, deps in MESH.items():
        cert, key = name + "-crt", name + "-key"
        secrets[cert] = resource(cert, cert + ".pem")
        secrets[key] = resource(key, key + ".pem")
        services[name] = {
            "image": IMAGE, "command": ["python3", "/srv/service.py"],
            "environment": {"SERVICE": domain(name), "TASK_ID": "{{.Task.ID}}", "PORT": str(PORT[name]),
                            "INGRESS_PROTOCOL": PROTOCOL[name],
                            "DEPENDENCIES": json.dumps({domain(d): PORT[d] for d in deps}),
                            "PEERS": json.dumps({domain(d): PORT[d] for d in PEERS[name]})},
            "configs": [{"source": "app", "target": "/srv/service.py"},
                        {"source": "ca", "target": "/run/configs/mesh-ca.pem"}],
            "secrets": [{"source": cert, "target": "tls.crt"}, {"source": key, "target": "tls.key"}],
            "networks": [name],
            "extra_hosts": [f"{domain(d)}:{manager if d in MANAGER else worker}" for d in PEERS[name]],
            "deploy": {"replicas": REPLICATED.get(name, 1), "endpoint_mode": "dnsrr",
                       "placement": placement(name, manager, worker)},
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
    for name in [*MESH, "*"]:
        label = "ingress" if name == "*" else name
        crt, key = root / (label + "-crt.pem"), root / (label + "-key.pem")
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
    if require_probe_ports:
        for transport, required in [(b"TCP", {443, INGRESS["orders"]}), (b"UDP", {INGRESS["ledger"]})]:
            allowed = env.get(b"EGRESS_ALLOW_" + transport + b"_PORTS", b"").decode().split(",")
            if not all(str(port) in allowed for port in required):
                raise RuntimeError(f"Mesh probes require outbound {transport.decode()} ports {sorted(required)}")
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


class WaitTimeout(RuntimeError):
    pass


def wait_for(check, seconds, description, interval=2):
    end = time.monotonic() + seconds
    while not check():
        if time.monotonic() >= end:
            raise WaitTimeout("Timed out waiting for " + description)
        time.sleep(interval)


def wait_for_listeners():
    deadline = time.monotonic() + 45
    while True:
        pid = cmd("systemctl", "show", "nullnet-proxy", "-p", "MainPID", "--value")
        missing = []
        for proto, ports in (("t", {443, INGRESS["orders"]}), ("u", {INGRESS["ledger"]})):
            sockets = cmd("ss", "-H", "-lnp" + proto)
            owned = {int(row.split()[3].rsplit(":", 1)[1]) for row in sockets.splitlines()
                     if f"pid={pid}," in row}
            missing.extend(str(port) for port in sorted(ports - owned))
        if not missing:
            return
        if time.monotonic() >= deadline:
            raise RuntimeError(f"nullnet-proxy PID {pid} missing ingress listeners: {', '.join(missing)}")
        time.sleep(0.25)


def session_rows(request, since, after_row=0):
    path = f"sessions/{stack}/history?since={since}&limit=500"
    cursor = None
    while True:
        page = json.loads(request(path if cursor is None else f"{path}&before_id={cursor}"))
        for row in page["sessions"]:
            if row["id"] <= after_row:
                return
            yield row
        following = page.get("next_before_id")
        if following is None:
            return
        if cursor is not None and following >= cursor:
            raise RuntimeError(f"Session history cursor did not advance past {cursor}")
        cursor = following


def sink(run, *ingress_target):
    cmd("ip", "addr", "add", SINK + "/32", "dev", "lo", "valid_lft", "900", "preferred_lft", "900")
    try:
        release = threading.Event()
        class Responder(http.server.ThreadingHTTPServer):
            # Finish closing held sockets while the sink address is still assigned.
            daemon_threads = False

        class Handler(http.server.BaseHTTPRequestHandler):
            timeout = 3
            def do_GET(self):
                self.send_response(200)
                self.end_headers()
                self.wfile.write(run.encode())
                if self.path == "/hold" and ingress_target:
                    release.wait(120)
                    # Let the container close first, then send our FIN before removing SINK.
                    self.wfile.write(b".")
                    self.connection.recv(1)
            def log_message(self, *args):
                pass
        def stop(*_):
            release.set()
            sys.exit(0)

        signal.signal(signal.SIGTERM, stop)
        with contextlib.ExitStack() as resources:
            if ingress_target:
                proxy, service = ingress_target
                tcp = resources.enter_context(socket.create_connection((proxy, INGRESS[service]), timeout=8))
                tls = ssl.create_default_context(cafile=root / "public-ca.pem")
                held = resources.enter_context(tls.wrap_socket(tcp, server_hostname=domain(service)))
                held.sendall(f"GET /hold HTTP/1.1\r\nHost: {domain(service)}\r\nConnection: close\r\n\r\n".encode())
                reply = resources.enter_context(http.client.HTTPResponse(held))
                reply.begin()
                if reply.status != 200 or reply.read(1) != b"x":
                    raise RuntimeError("Held HTTP request did not reach the application")
            server = resources.enter_context(Responder((SINK, 18080), Handler))
            if not ingress_target:
                udp = resources.enter_context(socket.socket(socket.AF_INET, socket.SOCK_DGRAM))
                udp.setsockopt(socket.IPPROTO_IP, 8, 1)  # Linux IP_PKTINFO
                udp.bind((SINK, 18080))
                def echo():
                    while True:
                        payload, control, _, peer = udp.recvmsg(512, 128)
                        if not payload.startswith((run + ":").encode()):
                            continue
                        if payload.startswith((run + ":deny:").encode()):
                            (root / f"{run}.udp-leak").touch()
                        for level, kind, info in control:
                            if level == socket.IPPROTO_IP and kind == 8:
                                dev = socket.if_indextoname(struct.unpack_from("=I", info)[0])
                                udp.sendto(payload + b":" + dev.encode(), peer)
                threading.Thread(target=echo, daemon=True).start()
            server.serve_forever()
    finally:
        cmd("ip", "addr", "del", SINK + "/32", "dev", "lo")


DIRECTION_SIZE = {"TX": 48, "RX": 2096}
POLICY_DIRECTORIES = {"POLICY_TX", "POLICY_RX", "POLICY_IN", "POLICY_OUT"}


def client_maps():
    pid = int(cmd("systemctl", "show", "nullnet-client", "-p", "MainPID", "--value"))
    ids = set()
    for entry in Path(f"/proc/{pid}/fdinfo").iterdir():
        try:
            match = re.search(r"^map_id:\s*(\d+)$", entry.read_text(), re.M)
        except FileNotFoundError:
            continue
        if match:
            ids.add(int(match[1]))
    maps = [m for m in json.loads(cmd("bpftool", "-j", "map", "show")) if m["id"] in ids]
    if not DIRECTION_SIZE.keys() <= {m["name"] for m in maps}:
        raise RuntimeError("Running client has no readable directional eBPF crypto maps")
    return maps


@contextlib.contextmanager
def map_fd(lib, map_id):
    fd = lib.bpf_map_get_fd_by_id(map_id)
    if fd < 0:
        err = ctypes.get_errno()
        if err != errno.ENOENT:
            raise OSError(err, "Open edge map")
        yield None  # The client retired the shard during the snapshot.
        return
    try:
        yield fd
    finally:
        os.close(fd)


def check_map_layout(lib, fd, kind, key_size, value_size):
    # The kernel sizes batch writes using the actual map, including newly published shards.
    info = (ctypes.c_uint32 * 4)()  # type, id, key_size, value_size
    length = ctypes.c_uint32(ctypes.sizeof(info))
    if lib.bpf_obj_get_info_by_fd(fd, info, ctypes.byref(length)):
        raise OSError(ctypes.get_errno(), "Read edge map layout")
    if (info[0], info[2], info[3]) != (kind, key_size, value_size):
        raise RuntimeError("Unexpected eBPF edge map layout")


def map_batches(lib, fd, key_type, size, flags=0):
    class Options(ctypes.Structure):
        _fields_ = [("sz", ctypes.c_size_t), ("elem_flags", ctypes.c_uint64), ("flags", ctypes.c_uint64)]
    options = Options(ctypes.sizeof(Options), flags, 0)
    cursor = ctypes.c_uint32()
    previous = None
    capacity = 64
    while True:
        keys = (key_type * capacity)()
        values = ctypes.create_string_buffer(size * capacity)
        count = ctypes.c_uint32(capacity)
        ret = lib.bpf_map_lookup_batch(fd, previous, ctypes.byref(cursor), keys, values,
                                       ctypes.byref(count), ctypes.byref(options))
        err = ctypes.get_errno() if ret else 0
        if err == errno.ENOSPC and count.value == 0 and capacity < 65536:
            capacity *= 2
            continue
        if err not in (0, errno.ENOENT, errno.ENOSPC):
            raise OSError(err, "Read edge map batch")
        yield keys, values, count.value
        if err == errno.ENOENT:
            return
        if not count.value:
            raise RuntimeError("Edge map batch made no progress")
        previous = ctypes.byref(cursor)


def leaf_maps(lib, names):
    maps = client_maps()
    directories = {m["name"] for m in maps if m["type"] == "hash_of_maps"}
    for m in maps:
        name = m["name"]
        if name not in names or (name in directories and m["type"] == "hash"):
            continue
        with map_fd(lib, m["id"]) as fd:
            if fd is None:
                continue
            if name not in directories:
                yield name, fd
                continue
            # The directory owns every active shard. The client caches only one inner FD per table.
            check_map_layout(lib, fd, 13, 4, 4)
            for _, ids, count in map_batches(lib, fd, ctypes.c_uint32, 4):
                for i in range(count):
                    with map_fd(lib, struct.unpack_from("=I", ids, i * 4)[0]) as inner:
                        if inner is not None:
                            yield name, inner


def crypto_snapshot():
    lib = ctypes.CDLL("libbpf.so.1", use_errno=True)
    links = {}

    def read(direction, fd):
        size = DIRECTION_SIZE[direction]
        check_map_layout(lib, fd, 1, 8, size)
        # Export only the sequence word. Key material never leaves this process.
        for keys, values, count in map_batches(lib, fd, ctypes.c_uint64, size, flags=4):  # BPF_F_LOCK
            for i in range(count):
                wire = keys[i]
                if wire < 1 << 24:
                    net, client, generation = wire >> 1, bool(wire & 1), 0
                else:
                    addr = wire & 0xffffff
                    net, client, generation = addr >> 3, (addr & 7) < 3, wire >> 24
                if direction == "RX":
                    client = not client
                key = f"{net}/{'c' if client else 's'}"
                if key not in links or links[key][0] < generation:
                    links[key] = [generation, 0, 0]
                if links[key][0] == generation:
                    index = 1 if direction == "TX" else 2
                    links[key][index] = max(links[key][index], struct.unpack_from("=Q", values, i * size + 40)[0])

    for name, fd in leaf_maps(lib, {"TX", "RX", "POLICY_TX", "POLICY_RX"}):
        read(name.removeprefix("POLICY_"), fd)
    return links


def crypto_quiet():
    lib = ctypes.CDLL("libbpf.so.1", use_errno=True)
    maps = client_maps()
    directories = {m["name"] for m in maps if m["type"] == "hash_of_maps" and m["name"] in POLICY_DIRECTORIES}
    for m in maps:
        if m["name"] not in DIRECTION_SIZE and m["name"] not in POLICY_DIRECTORIES:
            continue
        if m["type"] == "hash" and m["name"] in directories:
            return False  # A cached inner FD still owns a shard.
        with map_fd(lib, m["id"]) as fd:
            if fd is None:
                continue
            key = ctypes.create_string_buffer(m["bytes_key"])
            if lib.bpf_map_get_next_key(fd, None, key) == 0:
                return False  # A flat entry or a published shard, even if the shard is empty.
            if ctypes.get_errno() != errno.ENOENT:
                raise OSError(ctypes.get_errno(), "Check edge map cleanup")
    return True


def snapshot(local, peer):
    links = crypto_snapshot()
    vnis = {}
    groups = {}
    for dev in json.loads(cmd("ip", "-j", "-s", "-d", "link", "show", "type", "vxlan")):
        info = dev["linkinfo"]["info_data"]
        if info.get("local") == local and info.get("remote") == peer:
            stats = dev["stats64"]
            vnis[str(info["id"])] = [dev["ifindex"], stats["tx"]["packets"], stats["rx"]["packets"]]
        elif dev["ifname"].startswith(("nng_", "nnp_g")) and info.get("vnifilter"):
            groups[dev["ifname"]] = dev["ifindex"]
    for dev in json.loads(cmd("bridge", "-j", "-s", "vni", "show")):
        index = groups.get(dev["ifname"])
        if index is None:
            continue
        for vni in dev["vnis"]:
            stats = vni["stats"]
            vnis[str(vni["vni"])] = [index, stats["tx_pkts"], stats["rx_pkts"]]
    return {"crypto": links, "vxlan": vnis}


def cross_crypto(left, right):
    def advanced(pair):
        before, after = pair
        return {(key, after["crypto"][key][0]) for key in advancing_links(before["crypto"], after["crypto"])}
    a, b = advanced(left), advanced(right)
    return {key.split("/")[0] for key, generation in a
            if (key[:-1] + ("s" if key.endswith("/c") else "c"), generation) in b}


def advancing_links(before, after):
    result = set()
    for key, (index, tx, rx) in after.items():
        old_index, old_tx, old_rx = before.get(key, (None, 0, 0))
        if index != old_index:
            old_tx = old_rx = 0
        if tx > old_tx and rx > old_rx:
            result.add(key)
    return result


def endpoint_pairs(result):
    return {key.split("/")[0] for key in result
            if key.endswith("/c") and key[:-1] + "s" in result}


def missing_paths(reason, missing, total):
    paths = [f"{direction} {service} → {peer} on {host}"
             for direction, service, peer, host in sorted(missing)]
    print("\n".join(paths), file=sys.stderr, flush=True)
    return RuntimeError(f"{reason} on {len(paths)} of {total} paths. First: {paths[0]}")


def encrypted_sessions(mode, since, manager, worker, proxy, first_row):
    samples = json.loads((root / "counter-samples.json").read_text())
    cross = mode == "vxlan"
    kind = "vxlan" if cross else "crypto"
    advanced = {host: set().union(*(advancing_links(a[kind], b[kind]) for a, b in zip(series, series[1:])))
                for host, series in samples.items()}
    if cross:
        # The same VNI must carry traffic in both directions at each end.
        ids = advanced[manager] & advanced[worker]
        advanced = {manager: ids, worker: ids}
    else:
        advanced = {host: endpoint_pairs(links) for host, links in advanced.items()}
    expected = set()
    for direction, service, peer, source, target in json.loads((root / "replica-transport.json").read_text()):
        if (source != target) != cross:
            continue
        if cross or (direction, mode) in (("backend", "crypto"), ("ingress", "ingress-crypto"), ("egress", "egress-crypto")):
            expected.add((direction, service, peer, source))
    if not expected:
        raise RuntimeError(f"No observed paths for {mode}")
    total = len(expected)
    matched = {path: set() for path in expected}
    request = api()
    def complete():
        for row in session_rows(request, since, int(first_row)):
            detail = row["detail"]
            host = detail.get("proxy_ip" if row["direction"] == "ingress" else "node_ip")
            path = row["direction"], row["service"], row["peer_ip"], host
            if not row["blocked"] and path in expected:
                net = str(row["net_id"])
                matched[path].add(net)
                if net in advanced.get(host, set()):
                    expected.discard(path)
        return not expected
    try:
        wait_for(complete, 3, f"{mode} session records")
    except WaitTimeout:
        # The next run replaces the sample files. Keep the failed paths, session
        # IDs and per-interface readings in this run's log for diagnosis.
        for path in sorted(expected):
            direction, service, peer, host = path
            observed = {}
            for net in sorted(matched[path]):
                keys = [net] if cross else [net + "/c", net + "/s"]
                observed[net] = {node: [[sample[kind].get(k) for k in keys] for sample in series]
                                 for node, series in samples.items() if cross or node == host}
            print(f"{direction} {service} -> {peer} on {host}, matching session counters: {observed}",
                  file=sys.stderr, flush=True)
        raise missing_paths(f"Missing bidirectional {mode} counter growth", expected, total) from None
    print(f"{mode}: bidirectional counters advanced at both endpoints for {total} traffic paths")


def encrypted_transport(manager, worker, samples=None):
    if samples is None:
        samples = json.loads((root / "counter-samples.json").read_text())
    if not any(cross_crypto(left, right) for left, right in zip(
            zip(samples[manager], samples[manager][1:]), zip(samples[worker], samples[worker][1:]))):
        raise RuntimeError("No matching edge with bidirectional eBPF sequence growth across hosts")
    print("Both hosts encrypted and authenticated traffic for the same cross-host edge")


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


def https_response(name, port, proxy, client, trace, path, fault=False, timeout=15):
    result = cmd("curl", "--silent", "--show-error", "--noproxy", "*", "--max-time", str(timeout),
                 "--connect-timeout", "5", "--interface", client, "--cacert", root / "public-ca.pem", "--resolve", f"{name}:{port}:{proxy}",
                 "-H", "X-Lab-Trace: " + trace, "-H", "X-Lab-Fault: " + ("audit" if fault else ""),
                 "-w", "\n%{http_code}", f"https://{name}:{port}/{path}", timeout=timeout + 5)
    body, _, code = result.rpartition("\n")  # cmd strips the leading newline on an empty 403.
    return body, code


def ingress(entry, proxy, client, trace, path, fault=False, observed=None, timeout=90, https_only=False):
    protocol = "http" if https_only else PROTOCOL[entry]
    port, name = (443 if https_only else INGRESS[entry]), domain(entry)
    if protocol != "http":
        payload = json.dumps({"path": "/" + path, "trace": trace, "fault": "audit" if fault else ""}).encode()
    if protocol == "tcp":
        with socket.create_connection((proxy, port), timeout, (client, 0)) as sock, sock.makefile("rb") as stream:
            sock.sendall(payload + b"\n")
            code, body = json.loads(stream.readline(65536))
    elif protocol == "udp":
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.bind((client, 0))
            sock.connect((proxy, port))
            sock.settimeout(timeout)
            sock.send(payload)
            code, body = json.loads(sock.recv(65535))
    else:
        raw, code = https_response(name, port, proxy, client, trace, path, fault, timeout)
        body = json.loads(raw)
        if body.get("tls") is not False:
            raise ValueError(f"{entry}: TLS terminated at the wrong endpoint")
    if path == "chain":
        expected = check_tree(body, entry, trace, fault)
    else:
        validate_leaf_or_peers(body, entry, trace, path)
        expected = 200
    if int(code) != expected:
        raise ValueError(f"{entry}: expected ingress HTTP {expected}, got {code}")
    if observed is not None:
        observed.add(("ingress", client, body["task"]))
        record_backends(body, observed)
    return code


def record_backends(body, observed):
    for child in body["dependencies"].values():
        result = child["result"]
        observed.add(("backend", body["task"], result["task"]))
        record_backends(result, observed)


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


def egress(container, run):
    probe = f"import urllib.request; r=urllib.request.urlopen('http://{SINK}:18080/', timeout=15); print(r.status,r.read().decode())"
    reply = cmd("docker", "exec", container, "python3", "-c", probe, timeout=20)
    if reply != "200 " + run:
        raise RuntimeError(f"{container}: egress returned {reply}")


def cold_egress(role, run):
    # IP_PKTINFO identifies where the sink received the single datagram and
    # where the task received its reply. TCP retransmission cannot mask a leak.
    probe = """import socket, struct, sys
s = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
s.settimeout(15)
s.setsockopt(socket.IPPROTO_IP, 8, 1)
s.connect((sys.argv[1],18080))
s.send(sys.argv[2].encode())
payload, control, _, _ = s.recvmsg(512, 128)
for level, kind, info in control:
    if level == socket.IPPROTO_IP and kind == 8:
        print(payload.decode(), socket.if_indextoname(struct.unpack_from("=I", info)[0]))
"""
    def check(row):
        _, container, task = row
        token = f"{run}:{task}"
        pid = cmd("docker", "inspect", "-f", "{{.State.Pid}}", container)
        routes = json.loads(cmd("nsenter", "-t", pid, "-n", "ip", "-j", "-4", "route", "show",
                                "table", "all"))
        if any(str(r.get("table")) == "51441" and r.get("dev") for r in routes):
            raise RuntimeError(f"{task}: egress route already installed before the first UDP packet")
        reply = cmd("docker", "exec", container, "python3", "-c", probe, SINK, token, timeout=20)
        match = re.fullmatch(re.escape(token) + r":br_(\d+)_s ns_\1_c-in", reply)
        if not match:
            raise RuntimeError(f"{task}: cold UDP request/reply used unexpected interfaces: {reply}")
        net = match[1]
        if net not in endpoint_pairs(advancing_links({}, crypto_snapshot())):
            raise RuntimeError(f"{task}: network {net} lacks bidirectional edge crypto evidence")
    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(check, local_tasks(role)))


def establish_backend_paths(role, run):
    # Backend edges stick to their source task. Establish them while the
    # destination replicas have no ingress load competing for selection.
    probe = """import json, sys, service
print(json.dumps({name: service.dependency(name, service.PEERS[name], sys.argv[1], "", "health")
                  for name in sys.argv[2:]}))
"""
    def establish(source):
        name, container, task = source
        targets = [domain(peer) for peer in PEERS[name] if peer in REPLICATED]
        if not targets:
            return
        trace = f"{run}-backend-{task}"
        replies = json.loads(cmd("docker", "exec", "-w", "/srv", container, "python3", "-c",
                                 probe, trace, *targets))
        for peer in targets:
            reply = replies[peer]
            if reply["status"] != 200:
                raise RuntimeError(f"{task} -> {peer}: {reply}")
            validate_leaf_or_peers(reply["result"], peer.split(".")[0], trace, "health")

    with concurrent.futures.ThreadPoolExecutor(max_workers=4) as pool:
        list(pool.map(establish, local_tasks(role)))


def hold_egress(container, run):
    # Return after verifying the response, keeping this exact TCP connection open
    # in the task until the sink stops. Its session can then be observed live.
    probe = """import subprocess, sys, urllib.request
with urllib.request.urlopen(sys.argv[1], timeout=15) as response:
    token = sys.argv[2].encode()
    if response.status != 200 or response.read(len(token)) != token:
        raise RuntimeError("Unexpected held egress response")
    subprocess.Popen([sys.executable, "-c",
        "import socket; sock = socket.socket(fileno=0); sock.settimeout(120); sock.recv(1)"],
        stdin=response.fileno(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
        start_new_session=True)
"""
    cmd("docker", "exec", container, "python3", "-c", probe, f"http://{SINK}:18080/hold", run)


def traffic(role, proxy, run, client, warmup=False):
    mine = [n for n in MESH if placed_on(n, role)]
    containers = local_tasks(role)
    placement = "same-host" if client == proxy else "cross-host"
    report = []
    observed = set()
    def check_egress():
        paths = set()
        for _, container, task in containers:
            egress(container, run)
            paths.add(("egress", task, SINK))
        return paths
    def check_entry(entry, round_id):
        paths = set()
        for path in ("health", "peers", "chain"):
            trace = f"{run}-{role}-{round_id}-{entry}-{path}"
            try:
                ingress(entry, proxy, client, trace, path, observed=paths)
            except Exception as error:
                raise RuntimeError(f"{placement} ingress {client} -> {proxy} -> {entry}/{path}: {error}") from None
        if client == proxy and entry in REPLICATED:
            # Several cold clients exercise least-loaded selection even when the
            # ordinary two client addresses already own sticky ingress sessions.
            for i in range(6):
                ingress(entry, proxy, f"127.80.128.{i+1}", f"{run}-{round_id}-{entry}-replica-{i}",
                        "peers", observed=paths)
        return paths

    # Keep independent entries moving within a fixed concurrency bound.
    with concurrent.futures.ThreadPoolExecutor(max_workers=3) as pool:
        for round_id in ([0] if warmup else range(1, 4)):
            outbound = pool.submit(check_egress)
            checks = [pool.submit(check_entry, entry, round_id) for entry in ENTRIES]
            for check in checks:
                observed.update(check.result())
            observed.update(outbound.result())
            report.append(f"Round {round_id}: {placement} client-to-proxy ingress from {client} to {proxy}: 8 HTTPS routes, 1 TCP relay and 1 UDP relay verified on /health, /peers and /chain. Egress HTTP 200 from " + ", ".join(mine))
    if warmup:
        return
    code = ingress("web", proxy, client, run + role + "-fault", "chain", fault=True)
    report.append(f"{placement} ingress: audit HTTP 503 propagated to web as HTTP {code}")
    (root / "observed-tasks.json").write_text(json.dumps([run, sorted(observed)]))
    print("\n".join(report))


def replica_paths(manager, worker, proxy):
    manager_nodes(manager, worker)
    node_ips = {node_id(ip): ip for ip in (manager, worker)}
    ids = cmd("docker", "stack", "ps", stack, "--no-trunc", "-q", "--filter", "desired-state=running").splitlines()
    tasks = {}
    for task in json.loads(cmd("docker", "inspect", "--type", "task", *ids)):
        env = dict(item.split("=", 1) for item in task["Spec"]["ContainerSpec"]["Env"])
        if task["Status"]["State"] != "running":
            raise RuntimeError(f"Task {task['ID']} is {task['Status']['State']}")
        tasks[task["ID"]] = (env["SERVICE"], node_ips[task["NodeID"]])
    counts = Counter(service for service, _ in tasks.values())
    if counts != {domain(n): REPLICATED.get(n, 1) for n in MESH}:
        raise RuntimeError(f"Unexpected running task counts: {dict(counts)}")
    for role, ip in (("manager", manager), ("worker", worker)):
        validate_local_counts(Counter(service.split(".")[0] for service, host in tasks.values() if host == ip), role)
    observations = {tuple(edge) for host in json.loads((root / "observed-both.json").read_text()) for edge in host}
    return replica_coverage(tasks, observations, proxy)


def replica_coverage(tasks, observations, proxy):
    transport = set()
    missing = []
    for task, (service, host) in tasks.items():
        name = service.split(".")[0]
        if ("egress", task, SINK) not in observations:
            missing.append(f"{service} {task} did not originate egress")
        if not any(kind == "ingress" and dst == task for kind, _, dst in observations):
            missing.append(f"{service} {task} never served ingress")
        if not any(kind == "backend" and dst == task for kind, _, dst in observations):
            missing.append(f"{service} {task} never served a backend request")
        peers = {tasks[dst][0] for kind, src, dst in observations if kind == "backend" and src == task}
        missing.extend(f"{service} {task} did not reach {domain(peer)}" for peer in PEERS[name] if domain(peer) not in peers)
    for kind, src, dst in observations:
        if kind == "ingress":
            service, target = tasks[dst]
            transport.add((kind, service, src, proxy, target))
        elif kind == "backend":
            service, source = tasks[src]
            peer, target = tasks[dst]
            transport.add((kind, service, peer, source, target))
        elif kind == "egress":
            service, source = tasks[src]
            transport.add((kind, service, SINK, source, proxy))
    return {"paths": sorted(transport), "missing": missing, "tasks": len(tasks)}


def evidence(since, manager, worker, proxy, after_row=0, ids_only=False):
    request = api()
    placements = [(n, ip) for n in ENTRIES for role, ip in (("manager", manager), ("worker", worker)) if placed_on(n, role)]
    expected = {("backend", domain(n), domain(d), ip) for n, ip in placements for d in PEERS[n]}
    expected.update(("ingress", domain(n), client, proxy) for n in ENTRIES for client in (manager, worker))
    expected.update(("egress", domain(n), SINK, ip) for n, ip in placements)
    total = len(expected)
    ids = set()
    def complete():
        for r in session_rows(request, since, int(after_row)):
            if r["blocked"]:
                continue
            ids.add(r["net_id"])
            target = r["peer_ip"]
            node = r["detail"].get("proxy_ip" if r["direction"] == "ingress" else "node_ip")
            expected.discard((r["direction"], r["service"], target, node))
        return not expected
    try:
        wait_for(complete, 20, "Nullnet session records")
    except WaitTimeout:
        raise missing_paths("Missing Nullnet session history", expected, total) from None
    if ids_only:
        print(json.dumps(sorted(ids)))
        return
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
    elif action == "current-ingress":
        rows = tomllib.loads(api()(f"service-config/{stack}/export").decode())["services"]
        expected = {domain(n): (PROTOCOL[n], None if PROTOCOL[n] == "http" else INGRESS[n]) for n in MESH}
        actual = {r["name"]: (r.get("protocol", "http"), r.get("listen_port")) for r in rows}
        cert = root / "ingress-crt.pem"
        pid = cmd("systemctl", "show", "nullnet-server", "-p", "MainPID", "--value")
        installed = Path(f"/proc/{pid}/cwd/certs") / domain("*") / "fullchain.pem"
        print(json.dumps(actual == expected and cert.exists() and installed.exists()
              and installed.read_bytes() == cert.read_bytes()
              and any((installed.parent / k).is_file() for k in ("privkey.pem", "privkey.enc"))
              and subprocess.run(["openssl", "x509", "-in", cert, "-noout", "-checkend", "86400"],
                                 stdout=subprocess.DEVNULL).returncode == 0))
    elif action == "current-fixture":
        ids = cmd("docker", "service", "ls", "-q", "--filter", "label=com.docker.stack.namespace=" + stack).split()
        expected = resource("app", "service.py")["name"]
        running = cmd("docker", "service", "ps", "-q", "--no-trunc", "--filter", "desired-state=running", *ids).split() if ids else []
        tasks = json.loads(cmd("docker", "inspect", "--type", "task", *running)) if running else []
        count = sum(REPLICATED.get(name, 1) for name in MESH)
        print(json.dumps(len(ids) == len(MESH) and len(tasks) == count and all(
            t["Status"]["State"] == "running"
            and t["Spec"]["ContainerSpec"]["Image"].endswith("@" + IMAGE.split("@")[1])
            and any(c["ConfigName"] == expected
            for c in t["Spec"]["ContainerSpec"].get("Configs", [])) for t in tasks)))
    elif action == "ingress-cert":
        print((root / "ingress-crt.pem").read_text())
    elif action == "ingress-key":
        print((root / "ingress-key.pem").read_text())
    elif action == "install-cert":
        pid = cmd("systemctl", "show", "nullnet-server", "-p", "MainPID", "--value")
        dest = Path(f"/proc/{pid}/cwd").resolve() / "certs" / domain("*")
        dest.mkdir(parents=True, exist_ok=True, mode=0o700)
        leaf = (root / "ingress-crt.pem").read_bytes()
        if not ((dest / "fullchain.pem").exists() and (dest / "fullchain.pem").read_bytes() == leaf
                and any((dest / k).is_file() for k in ("privkey.pem", "privkey.enc"))):
            os.umask(0o077)
            (dest / "privkey.enc").unlink(missing_ok=True)
            for filename, data in [("fullchain.pem", leaf), ("privkey.pem", (root / "ingress-key.pem").read_bytes())]:
                tmp = dest / (filename + ".new")
                tmp.write_bytes(data)
                tmp.replace(dest / filename)
        if args == ["transferred"]:
            (root / "ingress-key.pem").unlink(missing_ok=True)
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
            if PROTOCOL[name] != "http":
                print(f"{domain(name)}: {PROTOCOL[name].upper()} {args[0]}:{port}")
                continue
            print(f"curl --cacert {root}/public-ca.pem --resolve {domain(name)}:{port}:{args[0]} https://{domain(name)}:{port}/chain")
    elif action == "ca":
        print((root / "ca.pem").read_text())
    elif action == "baseline-ingress":
        proxy, client, token = args
        for name in ENTRIES:
            ingress(name, proxy, client, f"{token}-baseline-{client}-{name}", "health")
            if client == proxy and name in REPLICATED:
                for i in range(6):
                    ingress(name, proxy, f"127.80.128.{i+1}", f"{token}-baseline-{name}-{i}", "health")
    elif action == "observed":
        run, paths = json.loads((root / "observed-tasks.json").read_text())
        if run != args[0]:
            raise RuntimeError("Missing task observations from this workload")
        print(json.dumps(paths))
    elif action == "replica-paths":
        print(json.dumps(replica_paths(*args)))
    elif action == "listeners":
        wait_for_listeners()
    elif action == "watch-graph":
        request = api()
        while True:
            graph = json.loads(request("graph/" + stack))
            # Many benchmark networks share one visible path. Keep each poll
            # proportional to the number of paths in the UI.
            paths = Counter((edge.get("via_proxy") or edge["from"], edge["to"],
                             "egress" if edge.get("egress") else
                             "ingress" if edge.get("via_proxy") else "backend")
                            for edge in graph["edges"])
            print(json.dumps({"nodes": graph["nodes"], "proxies": graph.get("proxies", []),
                              "edges": [{"from": a, "to": b, "kind": kind, "count": count}
                                        for (a, b, kind), count in sorted(paths.items())]}), flush=True)
            time.sleep(3)
    elif action == "ready":
        request = api()
        def ready():
            graph = json.loads(request("graph/" + stack))
            return {n["id"]: n["replica_count"] for n in graph["nodes"] if n["registered"]} == {
                domain(n): REPLICATED.get(n, 1) for n in MESH}
        wait_for(ready, 120, "registration of all fourteen Swarm tasks")
    elif action == "sink":
        sink(*args)
    elif action == "stop-fixtures":
        token, = args
        if not re.fullmatch(r"[0-9a-f]{32}", token):
            raise ValueError("Invalid run token")
        for pattern in (f"nnlab-sink-{token}*.service", f"nnlab-check-return-{token}.service", f"nnlab-check-delay-{token}.service"):
            for line in cmd("systemctl", "list-units", "--plain", "--no-legend", pattern).splitlines():
                cmd("systemctl", "stop", line.split()[0])
        (root / f"{token}-sources.udp-leak").unlink(missing_ok=True)
    elif action == "start-sink":
        unit = "nnlab-sink-" + args[0]
        cmd("systemd-run", "--quiet", "--collect", "--unit=" + unit, "--property=RuntimeMaxSec=900", "--property=KillMode=mixed",
            "python3", str(Path(__file__).resolve()), stack, "sink", *args)
        try:
            wait_for(lambda: sink_ready(args[0]), 15, "the local egress responder", interval=0.2)
        except Exception:
            subprocess.run(["systemctl", "stop", unit], capture_output=True)
            raise
    elif action == "stop-sink":
        cmd("systemctl", "stop", "nnlab-sink-" + args[0])
        leak = root / f"{args[0]}.udp-leak"
        if leak.exists():
            leak.unlink()
            raise RuntimeError("Forbidden UDP packet reached the egress responder")
    elif action == "restart-traffic":
        service, proxy, client, run = args
        ingress(service, proxy, client, run, "peers")
        candidates = sorted(container for name, container, _ in local_tasks() if name == service)
        if not candidates:
            raise RuntimeError(f"No local {service} task for the held egress probe")
        for container in candidates:
            hold_egress(container, run)
    elif action == "multiplexed-snapshot":
        print(json.dumps(snapshot(*args)))
    elif action == "snapshot":
        print(json.dumps(snapshot(*args)))
    elif action == "establish-backends":
        establish_backend_paths(*args)
    elif action == "cold-egress":
        cold_egress(*args)
    elif action == "verify-multiplexed":
        samples = json.loads((root / "multiplexed-samples.json").read_text())
        local, cross = json.loads((root / "multiplexed-ids.json").read_text())
        local_ids, ids = set(map(str, local)), set(map(str, cross))
        before, after = samples[args[0]]
        missing = local_ids - endpoint_pairs(advancing_links(before["crypto"], after["crypto"]))
        if missing:
            raise RuntimeError(f"Missing bidirectional encrypted traffic on multiplexed edges: {sorted(missing)}")
        missing = ids - cross_crypto(samples[args[0]], samples[args[1]])
        if missing:
            raise RuntimeError(f"Missing cross-host edge crypto evidence for {sorted(missing)}")
        for host in args:
            before, after = samples[host]
            missing = ids - advancing_links(before["vxlan"], after["vxlan"])
            if missing:
                raise RuntimeError(f"Missing bidirectional multiplexed VNI counters on {host}: {sorted(missing)}")
    elif action == "verify-cross-crypto":
        encrypted_transport(*args)
    elif action in ("verify-crypto", "verify-ingress-crypto", "verify-egress-crypto", "verify-vxlan"):
        encrypted_sessions(action.removeprefix("verify-"), int(args[0]), *args[1:])
    elif action in ("traffic", "warmup"):
        traffic(*args, warmup=action == "warmup")
    elif action in ("evidence", "evidence-ids"):
        evidence(int(args[0]), *args[1:], ids_only=action == "evidence-ids")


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
