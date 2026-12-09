"""Fixed-rate HTTPS against the existing Swarm tasks while Nullnet is stopped."""
import asyncio
import ipaddress
import json
import re
import sys
import time
from pathlib import Path

import devmesh as mesh
import mesh_benchmark as bench


def units_in_state(units, state):
    for unit in units:
        output = mesh.cmd("systemctl", "show", unit, "-p", "ActiveState", "-p", "MainPID")
        props = dict(line.split("=", 1) for line in output.splitlines())
        if state == "active":
            if props["ActiveState"] != "active" or props["MainPID"] == "0":
                return False
        elif props["ActiveState"] not in ("inactive", "failed") or props["MainPID"] != "0":
            return False
    return True


def endpoint(service):
    [(container, task)] = [(cid, task) for name, cid, task in mesh.local_tasks() if name == service]
    row, = json.loads(mesh.cmd("docker", "inspect", container))
    network = row["NetworkSettings"]["Networks"][f"{mesh.stack}_{service}"]
    return {"ip": str(ipaddress.IPv4Address(network["IPAddress"])), "task": task}


def main():
    mesh.root = Path(__file__).resolve().parent
    mesh.stack, action, token, *args = sys.argv[1:]
    if not re.fullmatch(r"[a-f0-9]{32}", token):
        raise ValueError("Invalid run token")
    helper = "nnlab-direct-" + token
    guard = helper + ".service"
    if action == "endpoint":
        return endpoint(args[0])
    if action in ("arm", "pause", "recover", "monitor", "released"):
        manager, *units = args
        if not units or set(units) - {"nullnet-client", "nullnet-proxy", "nullnet-server"}:
            raise ValueError("Invalid Nullnet units")
        if action == "arm":
            if not units_in_state(units, "active"):
                raise RuntimeError("The direct trial requires all assigned Nullnet services active")
            bench.available_memory(bench.PREFLIGHT_MEMORY_MIB)
            # systemd restores this host even if the controller or its SSH connection disappears.
            hook = " ".join([sys.executable, str(Path(__file__).resolve()), mesh.stack,
                             "recover", token, *args])
            mesh.cmd("systemd-run", "--quiet", "--collect", "--unit=" + guard,
                     "--property=ExecStopPost=" + hook, "/bin/sleep", "300")
        elif action == "pause":
            mesh.cmd("systemctl", "stop", *units)
            if not units_in_state(units, "inactive"):
                raise RuntimeError("Nullnet did not stop on the workload node")
        elif action == "recover":
            try:
                if manager == "manager" and mesh.cmd("docker", "service", "ls", "-q",
                                                      "--filter", "name=" + helper):
                    mesh.cmd("docker", "service", "rm", helper)
            finally:
                mesh.cmd("systemctl", "start", *units)
        elif action == "released":
            if mesh.cmd("systemctl", "list-units", "--all", "--plain", "--no-legend", guard):
                mesh.cmd("systemctl", "stop", guard)
            if not units_in_state(units, "active"):
                raise RuntimeError("Nullnet did not return to active state")
            if manager == "manager" and mesh.cmd("docker", "service", "ls", "-q", "--filter", "name=" + helper):
                raise RuntimeError("The direct benchmark generator service still exists")
            def removed():
                return not mesh.cmd("docker", "ps", "-aq", "--filter",
                                    "label=com.docker.swarm.service.name=" + helper)
            mesh.wait_for(removed, 30, "temporary generator namespace to retire")
        else:
            while True:
                bench.available_memory(bench.RUNNING_MEMORY_MIB)
                if not units_in_state(units, "inactive"):
                    raise RuntimeError("A Nullnet service resumed during the direct benchmark")
                time.sleep(1)
        return True
    if action == "create":
        proxy, near, far = args
        mesh.cmd("docker", "service", "create", "--quiet", "--detach=true", "--no-resolve-image",
                 "--name", helper, "--constraint", "node.id==" + proxy,
                 "--network", f"{mesh.stack}_{near}", "--network", f"{mesh.stack}_{far}",
                 "--restart-condition", "none", mesh.IMAGE, "sleep", "300")
        return True
    if action == "node":
        return mesh.cmd("docker", "info", "-f", "{{.Swarm.NodeID}}")
    if action == "namespace":
        def lookup():
            return mesh.cmd("docker", "ps", "-q", "--filter", "label=com.docker.swarm.service.name=" + helper)
        mesh.wait_for(lookup, 45, "generator namespace on the proxy host")
        return int(mesh.cmd("docker", "inspect", "-f", "{{.State.Pid}}", lookup()))
    if action == "load":
        service, address, task, rate, start = args
        route, = json.loads(mesh.cmd("ip", "-j", "route", "get", address))
        source = route["prefsrc"]
        return asyncio.run(bench.load(address, service, None, int(rate), 120, float(start),
                                      warm=True, fixed=True, direct=(source, task)))
    raise ValueError(action)


if __name__ == "__main__":
    try:
        print(json.dumps(main()))
    except bench.FixedTrialFailed as error:
        sys.exit(str(error))
