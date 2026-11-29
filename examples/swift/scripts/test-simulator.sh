#!/bin/sh
# Runs the Swift tests in the iOS simulator, after scripts/build.sh: on an
# iPad Pro when there is one, as the app that started the library is an iPad
# app, or else on any iPad or iPhone, of the newest iOS runtime that has one,
# at least iOS 18 as Package.swift asks.
set -eu
cd "$(dirname "$0")/.."
device=$(xcrun simctl list runtimes available --json | python3 -c '
import json, subprocess, sys
runtimes = [r for r in json.load(sys.stdin)["runtimes"]
            if r.get("platform") == "iOS" and int(r["version"].split(".")[0]) >= 18]
runtimes.sort(key=lambda r: [int(n) for n in r["version"].split(".")], reverse=True)
devices = json.loads(subprocess.run(["xcrun", "simctl", "list", "devices", "available", "--json"],
                                    capture_output=True, check=True, text=True).stdout)["devices"]
for prefix in ("iPad Pro", "iPad", "iPhone"):
    for runtime in runtimes:
        found = [d for d in devices.get(runtime["identifier"], []) if d["name"].startswith(prefix)]
        if found:
            print(found[0]["udid"])
            sys.exit()')
[ -n "$device" ] || { echo "No simulator of iOS 18 or later is installed" >&2; exit 1; }
xcodebuild test -scheme RawmakaseSwift-Package -destination "platform=iOS Simulator,id=$device" "$@"
