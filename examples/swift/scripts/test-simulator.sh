#!/bin/sh
# Runs the Swift tests in the iOS simulator, after scripts/build.sh: on an
# iPad Pro when there is one, as the app that started the library is an iPad
# app, or else on any iPad or iPhone (scripts/simulator.py picks it).
set -eu
cd "$(dirname "$0")/.."
# A plain assignment, so that a missing simulator stops the script.
picked=$(python3 scripts/simulator.py)
device=$(echo "$picked" | cut -f1)
xcodebuild test -scheme RawmakaseSwift-Package -destination "platform=iOS Simulator,id=$device" "$@"
