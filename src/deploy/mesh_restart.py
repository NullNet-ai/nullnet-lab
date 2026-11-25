"""Read-only network inventory and Swarm task identity checks for restart trials."""
import collections
import ctypes
import ctypes.util
import ipaddress
import json
import os
from pathlib import Path
import re
import struct
import sys
import time

import devmesh as mesh


def tasks():
    ids = mesh.cmd("docker", "ps", "-q", "--filter", f"label=com.docker.stack.namespace={mesh.stack}").splitlines()
    if len(ids) != 5:
        raise RuntimeError(f"Expected five local running mesh tasks, found {len(ids)}")
    result = {}
    for row in json.loads(mesh.cmd("docker", "inspect", *ids)):
        labels = row["Config"]["Labels"]
        service = labels["com.docker.swarm.service.name"]
        result[service] = {"task": labels["com.docker.swarm.task.id"], "container": row["Id"],
                           "started": row["State"]["StartedAt"], "restarts": row["RestartCount"],
                           "pid": row["State"]["Pid"], "hosts": row["HostsPath"]}
    return result


def bpf_objects():
    # Enumerate kernel objects using the libbpf shipped with iproute2. No map values are read.
    lib = ctypes.CDLL(ctypes.util.find_library("bpf") or "libbpf.so.1", use_errno=True)
    inventory = collections.Counter()
    map_names = {"PEERS", "CT", "ALLOW_PORTS", "ENDPOINT_CONFIG", "POLICY_IN", "POLICY_OUT",
                 "POLICY_DEADLINE", "POLICY_FLOWS", "EVENT_COUNTS", "EVENT_OWNED",
                 "EVENT_LEASE", "EVENT_SOCKETS"}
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
                if name in map_names or name.startswith("nullnet_"):
                    inventory[f"{kind} {name}"] += 1
                if kind == "map" and name in {"ENDPOINT_CONFIG", "POLICY_IN", "POLICY_OUT"}:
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
        inventory[name] = {"interfaces": links, "routes": sorted(
            [str(r.get("table","main")), r.get("dst","default"), r.get("dev",""), r.get("gateway","")]
            for r in routes)}
    return inventory


def inventory():
    members = tasks()
    fw = []
    for line in mesh.cmd("iptables-save").splitlines():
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


def active_ids():
    page = json.loads(mesh.api()(f"sessions/{mesh.stack}/history?active=true&limit=500"))
    edges = {k: set() for k in ("backend", "ingress", "egress")}
    for r in page["sessions"]:
        if not r["blocked"]:
            edges[r["direction"]].add(r["net_id"])
    if not all(edges.values()):
        raise RuntimeError("Restart requires active ingress, backend and egress networks")
    return sorted(set.union(*edges.values()))


def main():
    mesh.root = Path(__file__).resolve().parent
    mesh.stack, action, *args = sys.argv[1:]
    baseline = mesh.root / "restart-baseline.json"
    if action == "baseline":
        baseline.write_text(json.dumps(inventory()))
    elif action == "watermark":
        rows = json.loads(mesh.api()(f"sessions/{mesh.stack}/history?limit=1"))["sessions"]
        return [int(time.time()), max((r["id"] for r in rows), default=0)]
    elif action == "active":
        return active_ids()
    elif action == "restart":
        unit, = args
        if unit not in {"nullnet-client", "nullnet-proxy", "nullnet-server"}:
            raise ValueError("Unknown Nullnet component")
        before = invocation(unit)
        mesh.cmd("systemctl", "restart", unit, timeout=60)
        mesh.cmd("systemctl", "is-active", "--quiet", unit)
        after = invocation(unit)
        if not before or not after or before == after:
            raise RuntimeError(f"{unit} did not start a new invocation")
    elif action == "identity":
        if tasks() != json.loads(baseline.read_text())["tasks"]:
            raise RuntimeError("A Swarm task or container changed during restart")
    elif action == "verify":
        old_ids = set(json.loads((mesh.root / "restart-edges.json").read_text()))
        mesh.wait_for(lambda: not translations(old_ids), 150, "retired edge NAT conntrack entries")
        before, after = json.loads(baseline.read_text()), inventory()
        changed = [key for key in before if before[key] != after[key]]
        if changed:
            raise RuntimeError("Idle state differs after restart: " + ", ".join(changed))
    else:
        raise ValueError(action)
    return True


if __name__ == "__main__":
    print(json.dumps(main()))
