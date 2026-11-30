#!/usr/bin/env python3
"""Run the same preset as the dashboard and report its result to CI."""
import argparse
import json
import os
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.request import Request, urlopen

def run(url, action, ref):
    base = url.rstrip("/") + "/api/ci"
    request = Request(base + "/" + action, data=json.dumps({"git_ref": ref}).encode(),
                      headers={"Content-Type": "application/json"})
    with urlopen(request, timeout=30) as response:
        run_id = json.load(response)["run_id"]
    last = None
    while True:
        with urlopen(base, timeout=30) as response:
            report = json.load(response)["report"]
        if report.get("run_id") != run_id:
            raise RuntimeError("Controller restarted or another run replaced this report")
        message = report["lines"][-1] if report["lines"] else report["status"]
        if message != last:
            print(message, file=sys.stderr, flush=True)
            last = message
        if report["status"] not in ("running", "stopping"):
            print(json.dumps(report))
            return 0 if report["status"] == "passed" else 1
        time.sleep(3)

if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=["run", "benchmark"])
    parser.add_argument("ref")
    parser.add_argument("--url", default=os.getenv("NULLNET_LAB_URL", "http://127.0.0.1:8085"))
    args = parser.parse_args()
    try:
        sys.exit(run(args.url, args.action, args.ref))
    except HTTPError as e:
        sys.exit(f"HTTP {e.code}: {e.read().decode()}")
    except (RuntimeError, URLError, TimeoutError) as e:
        sys.exit(str(e))
