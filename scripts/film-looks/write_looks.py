"""Write fitted film looks as look XMPs over RAWmakase Standard.

    write_looks.py <work dir> <assets dir>

Reads `<sim>.table.f32` (72 x 8 x 8 HSV nodes: hue shift in degrees, saturation and
value scales; value-major, then hue, then saturation; value sRGB-encoded) and
`<sim>.curve.f32` (the look curve at 4097 points). A colour look can also supply three
channel curves of 4097 points each. Sepia supplies measured channel pairs.
"""

import hashlib
import re
import struct
import sys
import zlib
from pathlib import Path

import numpy as np

ALPHABET = b"0123456789abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ.-:+=^!/*?`'|()[]{}@%$#"
DIMS = (72, 8, 8)

SIMS = {
    "provia": "Provia-ish",
    "velvia": "Velvia-ish",
    "astia": "Astia-ish",
    "pro-neg-hi": "Pro Neg Hi-ish",
    "pro-neg-std": "Pro Neg Std-ish",
    "classic-chrome": "Classic Chrome-ish",
    "monochrome": "Monochrome-ish",
    "monochrome-ye": "Monochrome +Ye-ish",
    "monochrome-r": "Monochrome +R-ish",
    "monochrome-g": "Monochrome +G-ish",
    "acros": "Acros-ish",
    "acros-ye": "Acros +Ye-ish",
    "acros-r": "Acros +R-ish",
    "acros-g": "Acros +G-ish",
    "sepia": "Sepia-ish",
}
NEW_SIMS = {"eterna": "Eterna-ish", "classic-neg": "Classic Neg-ish",
            "eterna-bleach-bypass": "Eterna Bleach Bypass-ish",
            "nostalgic-neg": "Nostalgic Neg-ish", "reala-ace": "Reala Ace-ish"}
GROUP = "Fuji-ish"
DISCLAIMER = (
    "Measured by RAWmakase from a Fujifilm X100F's own RAW conversion. Not made, "
    "affiliated with or endorsed by Fujifilm; the film names are FUJIFILM Corporation's "
    "trademarks, used only to say which camera setting this resembles."
)


def compress(data: bytes) -> str:
    packed = struct.pack("<I", len(data)) + zlib.compress(data)
    out = []
    for i in range(0, len(packed), 4):
        chunk = packed[i : i + 4]
        value = int.from_bytes(chunk.ljust(4, b"\0"), "little")
        for _ in range(len(chunk) + 1):
            out.append(chr(ALPHABET[value % 85]))
            value //= 85
    return "".join(out)


def table_bytes(table: np.ndarray) -> bytes:
    head = struct.pack("<5I", 0, 2, *DIMS)
    body = table.astype("<f4").tobytes()
    tail = struct.pack("<I", 1) + struct.pack("<dd", 0.0, 2.0)  # sRGB values; amount 0-2
    return head + body + tail


def curve_points(curve: np.ndarray) -> list[str]:
    """The 32 points (Camera Raw's limit) that follow the curve best: added one at a
    time where linear interpolation between the chosen ones is furthest off."""
    xs = np.linspace(0, 1, len(curve))
    chosen = [0, len(curve) - 1]
    while len(chosen) < 32:
        c = sorted(chosen)
        err = np.abs(np.interp(xs, xs[c], curve[c]) - curve)
        # Camera Raw's curves need inputs apart; keep 2/255 between points.
        near = np.min(np.abs(xs[:, None] - xs[c][None, :]), axis=1) < 2.0 / 255
        err[near] = -1
        chosen.append(int(np.argmax(err)))
    c = sorted(set(chosen))
    return [f"{xs[i] * 255:.3f}, {np.clip(curve[i], 0, 1) * 255:.3f}" for i in c]


def channel_curves(path: Path) -> list[np.ndarray]:
    """Sepia's tint: per channel, the camera's sRGB-encoded ProPhoto value against the
    look's grey, as monotone curves at 4097 points."""
    d = np.fromfile(path, "<f4").reshape(-1, 4)
    x, targets = d[:, 0], d[:, 1:]
    edges = np.linspace(0, 1, 65)
    centres, medians = [], []
    for lo, hi in zip(edges[:-1], edges[1:]):
        sel = (x >= lo) & (x < hi)
        if sel.sum() >= 5:
            centres.append(np.median(x[sel]))
            medians.append(np.median(targets[sel], 0))
    centres, medians = np.array(centres), np.array(medians)
    grid = np.linspace(0, 1, 4097)
    curves = []
    for c in range(3):
        y = np.maximum.accumulate(np.clip(medians[:, c], 0, 1))
        curves.append(np.interp(grid, np.r_[0, centres, 1], np.r_[0, y, y[-1] if centres[-1] > 0.99 else 1]))
    return curves


def curve_element(tag: str, curve: np.ndarray) -> str:
    points = "\n".join(f"      <rdf:li>{p}</rdf:li>" for p in curve_points(curve))
    return f"""   <crs:{tag}>
    <rdf:Seq>
{points}
    </rdf:Seq>
   </crs:{tag}>
"""


def xmp(name: str, table: np.ndarray, curve: np.ndarray, channels=None, model="X100F") -> str:
    data = table_bytes(table)
    table_id = hashlib.md5(data).hexdigest().upper()
    uuid = hashlib.md5(f"rawmakase fuji-ish {name}".encode() + data).hexdigest().upper()
    points = "\n".join(f"      <rdf:li>{p}</rdf:li>" for p in curve_points(curve))
    extra = "".join(
        curve_element(f"ToneCurvePV2012{c}", k) for c, k in zip(["Red", "Green", "Blue"], channels or [])
    )
    return f"""<x:xmpmeta xmlns:x="adobe:ns:meta/" x:xmptk="RAWmakase">
 <rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
  <rdf:Description rdf:about=""
    xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/"
   crs:PresetType="Look"
   crs:UUID="{uuid}"
   crs:SupportsAmount="True"
   crs:SupportsColor="True"
   crs:SupportsMonochrome="False"
   crs:SupportsHighDynamicRange="False"
   crs:SupportsNormalDynamicRange="True"
   crs:SupportsSceneReferred="True"
   crs:SupportsOutputReferred="False"
   crs:CameraProfile="RAWmakase Standard"
   crs:Copyright="RAWmakase contributors, MIT licence"
   crs:Version="14.0"
   crs:ProcessVersion="11.0"
   crs:LookTable="{table_id}"
   crs:Table_{table_id}="{compress(data)}">
   <crs:Name><rdf:Alt><rdf:li xml:lang="x-default">{name}</rdf:li></rdf:Alt></crs:Name>
   <crs:Group><rdf:Alt><rdf:li xml:lang="x-default">{GROUP}</rdf:li></rdf:Alt></crs:Group>
   <crs:Description><rdf:Alt><rdf:li xml:lang="x-default">{DISCLAIMER.replace("X100F", model)}</rdf:li></rdf:Alt></crs:Description>
   <crs:ToneCurvePV2012>
    <rdf:Seq>
{points}
    </rdf:Seq>
   </crs:ToneCurvePV2012>
{extra}  </rdf:Description>
 </rdf:RDF>
</x:xmpmeta>
"""


def slug(name: str) -> str:
    """`Monochrome +Ye-ish` -> `monochrome-plus-ye-ish`."""
    return re.sub(r"[^a-z0-9]+", "-", name.lower().replace("+", "plus ")).strip("-")


def main(work, assets, model="X100F"):
    work, assets = Path(work), Path(assets)
    assets.mkdir(parents=True, exist_ok=True)
    for sim, name in {"X100F": SIMS, "X100VI": NEW_SIMS}[model].items():
        table = np.fromfile(work / f"{sim}.table.f32", "<f4").reshape(-1, 3)
        assert len(table) == np.prod(DIMS)
        curve = np.fromfile(work / f"{sim}.curve.f32", "<f4")
        channel_data = work / f"{sim}.channels.f32"
        channels = None
        if sim == "sepia":
            channels = channel_curves(channel_data)
        elif channel_data.exists():
            channels = list(np.fromfile(channel_data, "<f4").reshape(3, 4097))
        (assets / f"{slug(name)}.xmp").write_text(xmp(name, table, curve, channels, model))
        print(name)


if __name__ == "__main__":
    main(*sys.argv[1:])
