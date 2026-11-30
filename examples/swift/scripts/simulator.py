"""Prints the identifier and name of an installed iOS simulator, tab-separated:
the one named `name` (whole, else by its start: "iPhone", "iPad Air"), or by
default an iPad Pro, else any iPad, else any iPhone, of the newest iOS runtime
that has one, at least iOS 18 as Package.swift asks.

    python3 scripts/simulator.py [name]
"""
import json
import subprocess
import sys


def simctl(*args):
    return json.loads(subprocess.run(["xcrun", "simctl", "list", *args, "--json"],
                                     capture_output=True, check=True, text=True).stdout)


want = sys.argv[1] if len(sys.argv) > 1 else ""
runtimes = [r for r in simctl("runtimes", "available")["runtimes"]
            if r.get("platform") == "iOS" and int(r["version"].split(".")[0]) >= 18]
runtimes.sort(key=lambda r: [int(n) for n in r["version"].split(".")], reverse=True)
devices = simctl("devices", "available")["devices"]
# A name given whole wins over one it starts ("iPhone 18 Pro" before "iPhone 18 Pro Max").
for exact in ([True, False] if want else [False]):
    for prefix in ([want] if want else ["iPad Pro", "iPad", "iPhone"]):
        for runtime in runtimes:
            # By name, so that the same one is picked whatever order simctl lists.
            for device in sorted(devices.get(runtime["identifier"], []), key=lambda d: d["name"]):
                if device["name"] == prefix if exact else device["name"].startswith(prefix):
                    print(f'{device["udid"]}\t{device["name"]}')
                    sys.exit()
sys.exit(f"No simulator of iOS 18 or later{' named ' + want if want else ''} is installed")
