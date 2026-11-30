#!/bin/sh
# Walks the iPad and iPhone app through each state a user meets (no photo,
# an error, a photo open, sliders moved, the curve, Undo, Save and Export)
# in both orientations, with App/UITests, and saves a screenshot of each in
# OUT/<device>/. They are for looking at, not references.
#
#     scripts/screenshots.sh OUT [device…]
#
# Devices are simulators' names or their starts, as scripts/simulator.py
# takes them; by default an iPad Pro (or any iPad) and an iPhone. Run
# scripts/build.sh first.
set -eu
[ $# -ge 1 ] || { echo "usage: $0 OUT [device…]" >&2; exit 2; }
mkdir -p "$1"
out=$(cd "$1" && pwd)
shift
cd "$(dirname "$0")/.."
[ $# -gt 0 ] || set -- "" "iPhone"
for want in "$@"; do
    picked=$(python3 scripts/simulator.py "$want")
    id=$(echo "$picked" | cut -f1)
    device=$(echo "$picked" | cut -f2)
    results=build/screenshots/$device.xcresult
    rm -rf "$results" "$out/$device"
    mkdir -p "$out/$device"
    xcodebuild test -project App/RAWmakase.xcodeproj -scheme RAWmakase \
        -destination "platform=iOS Simulator,id=$id" -derivedDataPath build/DerivedData \
        -resultBundlePath "$results" -quiet
    xcrun xcresulttool export attachments --path "$results" --output-path "$out/$device" >/dev/null
    for name in $(python3 - "$out/$device" <<'PY'
# The export names each file by a UUID; its manifest says which step it is.
import json, os, sys
folder = sys.argv[1]
for test in json.load(open(os.path.join(folder, "manifest.json"))):
    for attachment in test["attachments"]:
        name = attachment["suggestedHumanReadableName"].split("_")[0]
        os.rename(os.path.join(folder, attachment["exportedFileName"]),
                  os.path.join(folder, name + ".png"))
        print(name)
os.remove(os.path.join(folder, "manifest.json"))
PY
    ); do
        case "$name" in
        landscape-*)
            # The screen is captured as the device is held upright, with an
            # orientation saying how to turn it: turn the pixels and drop the
            # orientation, so every viewer shows it the same way.
            sips -r 270 "$out/$device/$name.png" >/dev/null
            python3 - "$out/$device/$name.png" <<'PY'
import struct, sys
path = sys.argv[1]
data = open(path, "rb").read()
out, at = bytearray(data[:8]), 8
while at < len(data):
    length, kind = struct.unpack(">I4s", data[at:at + 8])
    end = at + 12 + length
    # The orientation is in an EXIF chunk or in the XMP packet.
    xmp = kind == b"iTXt" and data[at + 8:at + 26] == b"XML:com.adobe.xmp\0"
    if kind != b"eXIf" and not xmp:
        out += data[at:end]
    at = end
open(path, "wb").write(out)
PY
            ;;
        esac
    done
done
