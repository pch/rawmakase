"""How far a Fujifilm body's JPEGs sit above the film looks' exposure.

    exposure_offsets.py <rawmakase> <raf>...

Each RAF must be shot with Provia, Velvia, Astia, Classic Chrome or Pro Neg at DR100,
Highlight and Shadow Tone and Color 0: its embedded JPEG is the camera's own render.
The RAF is rendered with the matching look at Exposure −0.5 to +1.0 EV and compared
with that JPEG (median CIEDE2000 at 300 pixels); the best step, refined by a parabola,
is printed as JSON per file. The build already adds `film_looks::EXPOSURE`, so this
is what is still missing: a body's median is added to its entry.
"""

import io
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import numpy as np
from PIL import Image
from skimage.color import deltaE_ciede2000, rgb2lab

FILM = {
    "F0/Standard (Provia)": "Provia-ish",
    "F2/Fujichrome (Velvia)": "Velvia-ish",
    "F1b/Studio Portrait Smooth Skin Tone (Astia)": "Astia-ish",
    "Classic Chrome": "Classic Chrome-ish",
    "Pro Neg. Std": "Pro Neg Std-ish",
    "Pro Neg. Hi": "Pro Neg Hi-ish",
}
STEPS = np.round(np.arange(-0.5, 1.01, 0.1), 2)
UUIDS = {}  # look name -> UUID, from the built-in assets
ASSETS = Path(__file__).resolve().parents[2] / "assets/looks/fuji-ish"


def exif(path):
    out = subprocess.run(["exiftool", "-j", "-Model", "-FilmMode", str(path)], capture_output=True, text=True)
    return json.loads(out.stdout)[0]


def preview(raw):
    for tag in ("JpgFromRaw", "PreviewImage"):
        data = subprocess.run(["exiftool", "-b", f"-{tag}", str(raw)], capture_output=True).stdout
        if len(data) > 100_000:
            return np.asarray(Image.open(io.BytesIO(data)).convert("RGB"), np.float32) / 255
    raise RuntimeError(f"{raw}: no preview")


def small(a, w, h):
    return np.asarray(Image.fromarray((np.clip(a, 0, 1) * 255).astype(np.uint8)).resize((w, h), Image.BOX), np.float32) / 255


def preset(look, folder):
    """A preset choosing the built-in look by name, as a sidecar would."""
    import re

    if not UUIDS:
        for f in ASSETS.glob("*.xmp"):
            t = f.read_text()
            name = re.search(r'<rdf:li xml:lang="x-default">([^<]+)</rdf:li></rdf:Alt></crs:Name>', t).group(1)
            UUIDS[name] = re.search(r'crs:UUID="([0-9A-F]+)"', t).group(1)
    path = Path(folder) / f"{look}.xmp"
    path.write_text(f"""<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#">
<rdf:Description rdf:about="" xmlns:crs="http://ns.adobe.com/camera-raw-settings/1.0/" crs:PresetType="Normal"
 crs:UUID="00000000000000000000000000000001" crs:ProcessVersion="11.0" crs:CameraProfile="RAWmakase Standard" crs:HasSettings="True">
<crs:Name><rdf:Alt><rdf:li xml:lang="x-default">{look}</rdf:li></rdf:Alt></crs:Name>
<crs:Look><rdf:Description crs:Name="{look}" crs:Amount="1" crs:UUID="{UUIDS[look]}"/></crs:Look>
</rdf:Description></rdf:RDF></x:xmpmeta>""")
    return path


def score(binary, raw, folder):
    info = exif(raw)
    look = FILM.get(info.get("FilmMode", ""))
    if not look:
        return None
    jpeg = preview(raw)
    xmp = preset(look, folder)
    scores = []
    for ev in STEPS:
        out = Path(folder) / f"{raw.stem}_{ev:+.1f}.tif"
        subprocess.run([binary, "render", str(raw), str(out), "--max-edge", "800", "--overwrite", "--xmp", str(xmp),
                        f"--exposure={ev}"], check=True, capture_output=True, env=os.environ)
        a = np.asarray(Image.open(out), np.float32)
        a = a / (65535 if a.max() > 255 else 255)
        best = None
        for k in range(4):
            j = np.rot90(jpeg, k)
            if (j.shape[0] > j.shape[1]) != (a.shape[0] > a.shape[1]):
                continue
            h = 300
            w = round(h * a.shape[1] / a.shape[0])
            de = float(np.median(deltaE_ciede2000(rgb2lab(small(a, w, h)), rgb2lab(small(j, w, h)))))
            best = de if best is None else min(best, de)
        scores.append(best)
    s = np.array(scores)
    i = int(np.argmin(s))
    ev = float(STEPS[i])
    if 0 < i < len(s) - 1 and s[i - 1] - 2 * s[i] + s[i + 1] > 1e-9:
        ev += 0.05 * (s[i - 1] - s[i + 1]) / (s[i - 1] - 2 * s[i] + s[i + 1])
    return {"file": raw.name, "model": info["Model"], "look": look, "ev": round(ev, 2),
            "de_best": round(float(s[i]), 2), "de_zero": round(float(s[list(STEPS).index(0.0)]), 2)}


def main(binary, raws):
    with tempfile.TemporaryDirectory() as folder:
        for raw in map(Path, raws):
            row = score(binary, raw, folder)
            if row:
                print(json.dumps(row), flush=True)


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2:])
