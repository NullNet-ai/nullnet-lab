"""Read-only network inventory and Swarm task identity checks for restart trials."""
import collections
import concurrent.futures
import ctypes
import ctypes.util
import ipaddress
import json
import os
from pathlib import Path
import re
import socket
import struct
import sys
import time

import devmesh as mesh
from mesh_profile import nft


def tasks():
    ids = [container for _, container, _ in mesh.local_tasks()]
    result = {}
    for row in json.loads(mesh.cmd("docker", "inspect", *ids)):
        labels = row["Config"]["Labels"]
        task = labels["com.docker.swarm.task.id"]
        result[task] = {"service": labels["com.docker.swarm.service.name"], "container": row["Id"],
                           "started": row["State"]["StartedAt"], "restarts": row["RestartCount"],
                           "pid": row["State"]["Pid"], "hosts": row["HostsPath"]}
    return result


def direct_pairs():
    lib = ctypes.CDLL("libbpf.so.1", use_errno=True)
    encrypted = collections.defaultdict(set)
    for _, fd in mesh.leaf_maps(lib, {"POLICY_OUT"}):
        mesh.check_map_layout(lib, fd, 1, 8, 56)
        for keys, values, count in mesh.map_batches(lib, fd, ctypes.c_uint64, 56):
            for i in range(count):
                gen, net, own, peer, local, remote, transport, _, output, enabled = struct.unpack_from("=Q9I", values, i * 56)
                _, destination = struct.unpack_from("=II", keys, i * 8)
                if enabled and local == remote and transport and output and destination == peer:
                    side = "c" if own > peer else "s"
                    try:
                        device = socket.if_indextoname(transport)
                    except OSError:
                        continue
                    if re.fullmatch(r"nnp_m[0-9a-f]+" + side, device):
                        encrypted[net, gen].add((own, peer))
    return {net for (net, _), pairs in encrypted.items()
            if any(a != b and (b, a) in pairs for a, b in pairs)}


def bpf_objects():
    lib = ctypes.CDLL(ctypes.util.find_library("bpf") or "libbpf.so.1", use_errno=True)
    inventory = collections.Counter()
    map_names = {"PEERS", "CT", "ALLOW_PORTS", "ENDPOINT_CONFIG", "POLICY_IN", "POLICY_OUT",
                 "POLICY_DEADLINE", "POLICY_FLOWS", "EVENT_COUNTS", "EVENT_OWNED",
                 "EVENT_LEASE", "EVENT_SOCKETS", "TX", "RX", "TX_BINDINGS", "RX_BINDINGS", "STAGES", "SCRATCH"} | mesh.POLICY_DIRECTORIES
    for kind in ("prog", "map"):
        previous = 0
        while True:
            ident = ctypes.c_uint()
            status = getattr(lib, "bpf_" + kind + "_get_next_id")(previous, ctypes.byref(ident))
            if status:
                if ctypes.get_errno() == 2:
                    break
                raise OSError(ctypes.get_errno(), f"enumerating BPF {kind}s")
            previous = ident.value
            fd = getattr(lib, "bpf_" + kind + "_get_fd_by_id")(ident)
            if fd < 0:
                if ctypes.get_errno() == 2:
                    continue
                raise OSError(ctypes.get_errno(), f"opening BPF {kind}")
            try:
                buf = ctypes.create_string_buffer(256)
                length = ctypes.c_uint(len(buf))
                if lib.bpf_obj_get_info_by_fd(fd, buf, ctypes.byref(length)):
                    raise OSError(ctypes.get_errno(), "reading BPF metadata")
                offset = 24 if kind == "map" else 64
                name = buf.raw[offset:offset+16].split(b"\0")[0].decode()
                if name in map_names or name.startswith(("nullnet_", "edge_", "policy_")):
                    inventory[f"{kind} {name}"] += 1
                if kind == "map" and name in {"ENDPOINT_CONFIG", "POLICY_IN", "POLICY_OUT", "TX", "RX", "TX_BINDINGS", "RX_BINDINGS", "POLICY_TX", "POLICY_RX"}:
                    key = ctypes.create_string_buffer(struct.unpack_from("=I", buf.raw, 8)[0])
                    if lib.bpf_map_get_next_key(fd, None, key) == 0:
                        raise RuntimeError(f"Retired edge remains in BPF map {name}")
                    if ctypes.get_errno() != 2:
                        raise OSError(ctypes.get_errno(), f"checking {name}")
            finally:
                os.close(fd)
    return dict(inventory)


def device_name(name):
    return re.sub(r"^nnp_([ad])\d+$", r"nnp_\1#", name)


def traffic_filters():
    filters = collections.Counter()
    for q in json.loads(mesh.cmd("tc", "-j", "qdisc", "show")):
        if q["kind"] not in ("clsact", "ingress"):
            continue
        dev = q["dev"]
        filters[f"{device_name(dev)} {q['kind']}"] += 1
        for side in ("ingress", "egress"):
            for rule in json.loads(mesh.cmd("tc", "-j", "filter", "show", "dev", dev, side)):
                opts = rule.get("options", {})
                if opts:
                    filters[f"{device_name(dev)} {side} {rule['kind']} {opts.get('name','')}"] += 1
    return dict(filters)


def task_networks(members):
    inventory = {}
    for name, task in members.items():
        prefix = ["nsenter", "-t", str(task["pid"]), "-n"]
        devices = json.loads(mesh.cmd(*prefix, "ip", "-j", "-4", "addr", "show"))
        links = {}
        for dev in devices:
            interface = dev["ifname"]
            if re.fullmatch(r"ns_\d+_[cs]-in", interface):
                raise RuntimeError(f"{name} retained {interface}")
            links[interface] = sorted(a["local"] for a in dev["addr_info"])
        routes = json.loads(mesh.cmd(*prefix, "ip", "-j", "-4", "route", "show", "table", "all"))
        firewall = mesh.cmd(*prefix, "iptables-save").splitlines()
        inventory[name] = {"interfaces": links,
            "egress rules": sorted(x for x in firewall if "NN_TASK_EGRESS" in x or "0x4e6e0001" in x),
            "policy rules": json.loads(mesh.cmd(*prefix, "ip", "-j", "-4", "rule", "show")),
            "routes": sorted(
            [str(r.get("table","main")), r.get("dst","default"), r.get("dev",""), r.get("gateway","")]
            for r in routes)}
    return inventory


def inventory():
    members = tasks()
    fw = []
    firewall = mesh.cmd("iptables-save").splitlines()
    check_idle_nat(firewall)
    for line in firewall:
        if line.startswith("*"):
            table = line[1:]
        elif line.startswith(("-A ", ":")):
            rule = re.sub(r"\[\d+:\d+\]", "[0:0]", line)
            if (line.startswith("-A NULLNET_DNAT ") or "nullnet-local-egress-" in line
                    or re.search(r"\bbr_\d+_[cs]\b", line)):
                raise RuntimeError(f"Retired edge rule remains in {table}: {rule}")
            fw.append(f"{table} {rule}")
    iprules = json.loads(mesh.cmd("ip", "-j", "-N", "-4", "rule", "show"))
    if any(str(r.get("protocol")) == "242" for r in iprules):
        raise RuntimeError("Retired Nullnet egress policy-routing rule")
    routes = json.loads(mesh.cmd("ip", "-j", "-4", "route", "show", "table", "all"))
    ipsets = [re.sub(r" initval 0x[0-9a-f]+", "", line) for line in mesh.cmd("ipset", "save").splitlines()
              if line.split()[1].startswith("nullnet_")]
    hosts = [Path("/etc/hosts"), *(Path(m["hosts"]) for m in members.values())]
    mappings = sorted(line for p in hosts for line in p.read_text().splitlines() if line.endswith("# nullnet"))
    pins = sorted(str(p.relative_to("/sys/fs/bpf")) for root in Path("/sys/fs/bpf").glob("nullnet*")
                  for p in [root, *root.rglob("*")])
    devices = collections.Counter(device_name(d["ifname"]) for d in json.loads(mesh.cmd("ip", "-j", "link"))
                                  if d["ifname"].startswith(("nn", "br_", "macsec-", "veth-")))
    queues = [line.split()[0] for line in Path("/proc/net/netfilter/nfnetlink_queue").read_text().splitlines()]
    if not {"0", "1"} <= set(queues):
        raise RuntimeError("Missing backend or egress NFQUEUE binding")
    return {"task networking": task_networks(members), "NFQUEUE bindings": sorted(queues), "tasks": members, "docker": invocation("docker"), "iptables": sorted(fw),
            "policy rules": iprules,
            "policy routes": sorted(str(r.get("table")) + " " + r.get("dst", "") + " " + device_name(r.get("dev", ""))
                                    for r in routes if str(r.get("table","")).isdigit()),
            "ipsets": sorted(ipsets), "host mappings": mappings, "interfaces": dict(devices),
            "BPF pins": pins, "BPF objects": bpf_objects(), "TC filters": traffic_filters(),
            "network namespaces": sorted(s.split()[0] for s in mesh.cmd("ip", "netns", "list").splitlines())}


def invocation(unit):
    return mesh.cmd("systemctl", "show", unit, "-p", "InvocationID", "--value")


def translations(ids):
    for line in mesh.cmd("conntrack", "-L", "-f", "ipv4").splitlines():
        tuples = re.findall(r"\b(?:src|dst)=(\d+\.\d+\.\d+\.\d+)", line)
        if len(tuples) != 4 or tuples[:2] == tuples[2:][::-1]:
            continue
        for addr in tuples:
            if addr.startswith("10.") and (int(ipaddress.IPv4Address(addr)) - 0x0a000000)//8 in ids:
                return True
    return False


def active_edges(service, remote, proxy):
    request = mesh.api()
    def sample():
        rows = json.loads(request(f"sessions/{mesh.stack}/history?active=true&limit=500"))["sessions"]
        rows = [r for r in rows if not r["blocked"] and r["service"] == mesh.domain(service)]
        gateway = [r["net_id"] for r in rows if r["direction"] == "egress" and r["peer_ip"] == mesh.SINK
                   and r["detail"]["node_ip"] == remote]
        held = [r["id"] for r in rows if r["direction"] == "ingress" and r["peer_ip"] == proxy and r["id"] > 0]
        if gateway and len(held) == 1 and any(r["direction"] == "backend" for r in rows):
            return sorted({r["net_id"] for r in rows}), sorted(set(gateway)), held[0]
    end = time.monotonic() + 15
    while time.monotonic() < end:
        result = sample()
        if result:
            return result
        time.sleep(0.25)
    raise RuntimeError(f"Missing simultaneous ingress, backend or cross-host egress for {service}")


def native_nat(firewall):
    for direction in ("src", "dst"):
        rule = f"-A FORWARD -m devgroup --{direction}-group 0x4e000000/0xffc00000 -j ACCEPT"
        if rule not in firewall:
            raise RuntimeError(f"Missing shared forwarding rule: {rule}")
    objects = nft("list table ip nullnet_nat", read_json=True)
    elements = {}
    for kind, name in (("map", "backend"), ("map", "fallback"), ("map", "outbound"), ("set", "gateways")):
        entry = next((o[kind] for o in objects if o.get(kind, {}).get("name") == name), None)
        if entry is None:
            raise RuntimeError(f"Missing nullnet_nat {kind} {name}")
        elements[name] = entry.get("elem", [])
    source = {"payload": {"protocol": "ip", "field": "saddr"}}
    match = {"match": {"op": "==", "left": {"&": [source, "255.255.255.248"]}, "right": "@gateways"}}
    if not any(r.get("chain") == "post" and r["expr"] == [match, {"masquerade": None}]
               for r in (o["rule"] for o in objects if "rule" in o)):
        raise RuntimeError("Missing nullnet_nat gateway /29 masquerade rule")
    return elements


def check_idle_nat(firewall):
    for name, entries in native_nat(firewall).items():
        if entries:
            raise RuntimeError(f"Retired nullnet_nat {name} entries ({len(entries)}): {entries[:3]}")


def check_gateway(net, live):
    bridge = f"br_{net}_s"
    subnet = str(ipaddress.IPv4Address(0x0a000000 + 8 * net))
    gateways = native_nat(mesh.cmd("iptables-save").splitlines())["gateways"]
    links = json.loads(mesh.cmd("ip", "-j", "-N", "link", "show"))
    link = next((d for d in links if d["ifname"] == bridge), None)
    wrong = []
    if (subnet in gateways) != live:
        wrong.append(f"gateways {subnet}/29")
    if (link is not None) != live:
        wrong.append(bridge)
    elif live and int(link["group"]) != (0x4e000000 | (net << 1)):
        raise RuntimeError(f"Incorrect gateway link group for {bridge}: {link['group']}")
    if wrong:
        reason = "missing before restart" if live else "survived retirement"
        raise RuntimeError(f"Egress network {net}: {reason}: " + ", ".join(wrong))


def inventory_differences(before, after, path):
    if before == after:
        return
    if isinstance(before, dict) and isinstance(after, dict):
        for key in sorted(before.keys() | after.keys()):
            yield from inventory_differences(before.get(key), after.get(key), f"{path}/{key}")
    elif isinstance(before, list) and isinstance(after, list):
        old, new = list(before), list(after)
        for value in before:
            if value in new:
                old.remove(value)
                new.remove(value)
        if not old and not new:
            index = next(i for i, values in enumerate(zip(before, after)) if values[0] != values[1])
            yield f"{path} changed order at {index}: {before[index]} -> {after[index]}"
        for value in old:
            yield f"{path} removed {value}"
        for value in new:
            yield f"{path} added {value}"
    else:
        yield f"{path}: {before!r} -> {after!r}"


def replace_task(proxy, client, trace):
    # Audit is a single manager-pinned leaf, so this update replaces exactly one task.
    service = mesh.stack + "_audit"
    def current():
        ids = mesh.cmd("docker", "ps", "-q", "--filter", f"label=com.docker.swarm.service.name={service}").split()
        if len(ids) == 1:
            row, = json.loads(mesh.cmd("docker", "inspect", ids[0]))
            if row["State"]["Running"]:
                return row["Config"]["Labels"]["com.docker.swarm.task.id"], row["State"]["Pid"]

    original = current()
    if not original:
        raise RuntimeError(f"Expected one running task for {service}")
    old, pid = original
    namespace = os.stat(f"/proc/{pid}/ns/net")
    unit = "nullnet-client"
    invocation_id = invocation(unit)
    agent = mesh.cmd("systemctl", "show", unit, "-p", "MainPID", "--value")
    def holds_namespace():
        for fd in Path(f"/proc/{agent}/fd").iterdir():
            try:
                if os.path.samestat(fd.stat(), namespace):
                    return True
            except FileNotFoundError:
                pass
        return False

    link, = json.loads(mesh.cmd("nsenter", "-t", str(pid), "-n", "ip", "-j", "link", "show", "dev", "nnp_app"))
    outer = link["link_index"]
    if not holds_namespace() or not invocation_id:
        raise RuntimeError(f"Nullnet has no live namespace handle for old task {old}")
    def attached():
        return any(link["ifindex"] == outer for link in json.loads(mesh.cmd("ip", "-j", "link")))
    if not attached():
        raise RuntimeError(f"Old task {old} has no host veth at ifindex {outer}")
    mesh.cmd("docker", "service", "update", "--detach", "--no-resolve-image", "--force", service)
    def replaced():
        new = current()
        return new and new[0] != old and not os.path.samestat(os.stat(f"/proc/{new[1]}/ns/net"), namespace)
    mesh.wait_for(replaced, 20, f"a new task and namespace for {service}", interval=0.4)
    new, _ = current()
    def cleanup():
        try:
            mesh.wait_for(lambda: not holds_namespace() and not attached(), 15, "retired task cleanup", interval=0.4)
        except mesh.WaitTimeout as error:
            remaining = []
            if holds_namespace():
                remaining.append(f"client namespace descriptor for inode {namespace.st_ino}")
            if attached():
                remaining.append(f"host veth ifindex {outer}")
            if remaining:
                raise RuntimeError(f"Old task {old} retained " + " and ".join(remaining)) from error

    def probe():
        deadline = time.monotonic() + 15
        while True:
            seen = set()
            try:
                mesh.ingress("audit", proxy, client, trace, "health", observed=seen, timeout=3)
                if ("ingress", client, new) not in seen:
                    raise RuntimeError(f"Expected replacement task {new}, observed {seen}")
                return
            except (RuntimeError, ValueError, mesh.subprocess.TimeoutExpired) as error:
                if time.monotonic() >= deadline:
                    raise RuntimeError(f"Replacement task {new} failed HTTPS: {error}") from error
                time.sleep(0.4)
    failures = []
    with concurrent.futures.ThreadPoolExecutor(max_workers=2) as pool:
        results = [(name, pool.submit(check)) for name, check in [("cleanup", cleanup), ("HTTPS", probe)]]
        for name, future in results:
            try:
                future.result()
            except Exception as error:
                failures.append(f"{name}: {error}")
    if failures:
        raise RuntimeError(f"Replacement {old} -> {new}: " + "; ".join(failures))
    if invocation(unit) != invocation_id:
        raise RuntimeError("Nullnet client restarted during task replacement")
    return f"{service}: {old} replaced by {new}; released netns inode {namespace.st_ino} and veth {outer}; HTTPS 200"


def main():
    mesh.root = Path(__file__).resolve().parent
    mesh.stack, action, *args = sys.argv[1:]
    baseline = mesh.root / "restart-baseline.json"
    if action == "baseline":
        state = inventory()
        baseline.write_text(json.dumps(state))
        members = state["task networking"]
        return (all("nnp_app" in task["interfaces"] for task in members.values())
                and (args != ["proxy"] or "nnp_app" in state["interfaces"]))
    elif action == "replace-task":
        return replace_task(*args)
    elif action == "direct":
        direct = direct_pairs()
        return sorted(direct)
    elif action == "watermark":
        rows = json.loads(mesh.api()(f"sessions/{mesh.stack}/history?limit=1"))["sessions"]
        return [int(time.time()), max((r["id"] for r in rows), default=0)]
    elif action == "pending":
        rows = json.loads(mesh.api()(f"sessions/{mesh.stack}/history?active=true&limit=20"))["sessions"]
        return [(r["net_id"], r["direction"], r["service"]) for r in rows]
    elif action == "active":
        return active_edges(*args)
    elif action in ("gateway-live", "gateway-retired"):
        networks = [int(n) for n in args]
        if not networks:
            raise ValueError("Missing egress gateway IDs")
        if action == "gateway-retired":
            mesh.wait_for(lambda: all(not Path(f"/sys/class/net/br_{net}_s").exists() for net in networks),
                          50, f"retirement of gateway bridges {networks}", interval=0.5)
        for net in networks:
            check_gateway(net, action == "gateway-live")
    elif action == "ingress-retired":
        row = int(args[0])
        request = mesh.api()
        def closed():
            rows = json.loads(request(f"sessions/{mesh.stack}/history?before_id={row+1}&limit=1"))["sessions"]
            return rows and rows[0]["id"] == row and rows[0].get("ended_at") is not None
        mesh.wait_for(closed, 50, f"held ingress session {row} to close", interval=0.5)
    elif action in ("restart", "deploy-restart"):
        units = list(args)
        allowed = {"nullnet-client", "nullnet-proxy", "nullnet-server"}
        if not units or set(units) - allowed:
            raise ValueError("Unknown Nullnet component")
        if action == "restart":
            groups = [units]
        else:
            groups = [[u for u in units if u != "nullnet-client"], ["nullnet-client"]]
        for group in filter(None, groups):
            before = {unit: invocation(unit) for unit in group}
            mesh.cmd("systemctl", "restart", *group, timeout=60)
            if action == "deploy-restart":
                time.sleep(3)
            for unit in group:
                mesh.cmd("systemctl", "is-active", "--quiet", unit)
                after = invocation(unit)
                if not before[unit] or not after or before[unit] == after:
                    raise RuntimeError(f"{unit} did not start a new invocation")
    elif action == "identity":
        if tasks() != json.loads(baseline.read_text())["tasks"]:
            raise RuntimeError("A Swarm task or container changed during restart")
    elif action in ("retired", "verify"):
        old_ids = set(json.loads((mesh.root / "restart-edges.json").read_text()))
        mesh.wait_for(lambda: not translations(old_ids), 150, "retired edge NAT conntrack entries")
        before, after = json.loads(baseline.read_text()), inventory()
        # Policy attachments are created on first use after startup. Compare the full
        # warmed inventory after replay, and verify every per-edge invariant now.
        keys = before if action == "verify" else ("tasks", "docker", "iptables", "policy rules",
                "policy routes", "ipsets", "host mappings", "BPF pins", "NFQUEUE bindings", "network namespaces")
        changed = [key for key in keys if before[key] != after[key]]
        if changed:
            differences = [item for key in changed for item in inventory_differences(before[key], after[key], key)]
            print("\n".join(differences), file=sys.stderr, flush=True)
            raise RuntimeError(f"Idle state changed ({', '.join(changed)}). First difference: {differences[0]}")
    else:
        raise ValueError(action)
    return True


if __name__ == "__main__":
    print(json.dumps(main()))
