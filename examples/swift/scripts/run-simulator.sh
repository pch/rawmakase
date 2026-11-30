#!/bin/sh
# Builds the iPad and iPhone app (App/RAWmakase.xcodeproj) with the Rust side,
# boots a simulator, brings the Simulator app's window up, and installs and
# launches the app there, which opens its sample chart DNG.
#
#     scripts/run-simulator.sh [device]
#
# `device` is a simulator's name or the start of one ("iPhone", "iPad Air");
# by default an iPad Pro if one is installed (scripts/simulator.py picks it).
# Set SKIP_RUST=1 to reuse the Rust side scripts/build.sh built last.
set -eu
cd "$(dirname "$0")/.."
want=${1:-}

# A plain assignment, so that a missing simulator stops the script.
picked=$(python3 scripts/simulator.py "$want")
device=$(echo "$picked" | cut -f1)

[ "${SKIP_RUST:-}" = 1 ] || scripts/build.sh
xcodebuild build -project App/RAWmakase.xcodeproj -scheme RAWmakase \
    -destination "platform=iOS Simulator,id=$device" -derivedDataPath build/DerivedData -quiet
app=build/DerivedData/Build/Products/Debug-iphonesimulator/RAWmakase.app

# Boots the simulator unless it is booted, and waits until it is.
xcrun simctl bootstatus "$device" -b >/dev/null
# Xcode 27 shows simulators in its DeviceHub app, earlier ones in Simulator.
open -a Simulator --args -CurrentDeviceUDID "$device" 2>/dev/null ||
    open -a "$(xcode-select -p)/../Applications/DeviceHub.app"
xcrun simctl install "$device" "$app"
xcrun simctl launch --terminate-running-process "$device" org.rawmakase.examples.editor
