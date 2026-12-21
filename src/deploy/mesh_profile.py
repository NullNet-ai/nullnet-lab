"""Scoped lifetime settings for a functional traffic run on the development mesh."""
import ctypes
import json
from pathlib import Path
import sys
import tomllib

import devmesh as mesh
from mesh_benchmark import service_limits


def nft(command, *, read_json=False):
    lib = ctypes.CDLL("libnftables.so.1")
    lib.nft_ctx_new.restype = ctypes.c_void_p
    ctx = ctypes.c_void_p(lib.nft_ctx_new(0))
    if not ctx:
        raise RuntimeError("Unable to open nftables")
    try:
        if read_json:
            lib.nft_ctx_output_set_flags(ctx, 1 << 4)  # NFT_CTX_OUTPUT_JSON
            if lib.nft_ctx_buffer_output(ctx) != 0:
                raise RuntimeError("Unable to buffer nftables output")
        if lib.nft_run_cmd_from_buffer(ctx, command.encode()) != 0:
            raise RuntimeError(f"Unable to run nftables command: {command.splitlines()[0]}")
        if read_json:
            lib.nft_ctx_get_output_buffer.restype = ctypes.c_char_p
            return json.loads(lib.nft_ctx_get_output_buffer(ctx))["nftables"]
    finally:
        lib.nft_ctx_free(ctx)


def begin(token, server, watchdog_seconds):
    table = "nnlab_" + token
    unit = "nnlab-profile-" + token
    mesh.cmd("systemd-run", "--quiet", "--collect", f"--on-active={int(watchdog_seconds)}s", "--unit=" + unit,
             sys.executable, str(Path(__file__).resolve()), mesh.stack, "finish", token, server)
    ids = [container for _, container, _ in mesh.local_tasks()]
    ips = set()
    for pid in mesh.cmd("docker", "inspect", "-f", "{{.State.Pid}}", *ids).split():
        for link in json.loads(mesh.cmd("nsenter", "-t", pid, "-n", "ip", "-j", "-4", "addr")):
            if link["ifname"] != "lo":
                ips.update(a["local"] for a in link["addr_info"] if a["scope"] == "global")
    # The UDP fixture sends one datagram and waits for its echo. Keep normal
    # TCP established lifetimes and Nullnet's liveness debounce intact.
    nft(f"""table ip {table} {{
        ct timeout closed {{ protocol tcp; l3proto ip; policy = {{ time_wait: 2, close: 2 }}; }}
        ct timeout echo {{ protocol udp; l3proto ip; policy = {{ unreplied: 15, replied: 2 }}; }}
        chain pre {{
            type filter hook prerouting priority -150; policy accept;
            ip saddr {{ {', '.join(sorted(ips))} }} tcp dport 18100-18109 ct state new ct timeout set "closed"
            ip saddr {{ {', '.join(sorted(ips))} }} ip daddr {mesh.SINK} tcp dport 18080 ct state new ct timeout set "closed"
            iifname "br_*" ip saddr 10.0.0.0/8 ip daddr {mesh.SINK} tcp dport 18080 ct state new ct timeout set "closed"
            iifname "br_*" ip saddr 10.0.0.0/8 ip daddr {mesh.SINK} udp dport 18080 ct state new ct timeout set "echo"
        }}
    }}""")
    (mesh.root / (table + ".installed")).touch()
    if server == "server":
        request = mesh.api()
        url = "service-config/" + mesh.stack
        config = request(url + "/export").decode()
        names = {mesh.domain(n) for n in mesh.MESH}
        old = {s["name"]: s["timeout"] for s in tomllib.loads(config)["services"] if s["name"] in names}
        if old.keys() != names:
            raise RuntimeError("Missing mesh timeout settings")
        (mesh.root / (table + ".json")).write_text(json.dumps(old))
        request(url + "/import", service_limits(config, dict.fromkeys(names, 8), "timeout").encode(), "application/toml")


def finish(token, server):
    from mesh_sources import restore
    restore(token)
    table = "nnlab_" + token
    flags = mesh.root / (table + ".installed")
    if flags.exists():
        nft(f"delete table ip {table}")
        flags.unlink()
    saved = mesh.root / (table + ".json")
    if server == "server" and saved.exists():
        request = mesh.api()
        url = "service-config/" + mesh.stack
        config = request(url + "/export").decode()
        original = json.loads(saved.read_text())
        request(url + "/import", service_limits(config, original, "timeout").encode(), "application/toml")
        actual = {s["name"]: s.get("timeout") for s in tomllib.loads(request(url + "/export").decode())["services"]}
        if any(actual.get(n) != v for n, v in original.items()):
            raise RuntimeError("Mesh timeouts were not restored")
        saved.unlink()
    mesh.subprocess.run(["systemctl", "stop", "nnlab-profile-" + token + ".timer"], capture_output=True)


if __name__ == "__main__":
    mesh.root = Path(__file__).resolve().parent
    mesh.stack, action, *args = sys.argv[1:]
    {"begin": begin, "finish": finish}[action](*args)
