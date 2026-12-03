"""Measure a Fujifilm camera's film simulations with its own RAW converter, over USB.

The camera must be in USB RAW CONV./BACKUP RESTORE mode, and `template` an
uncompressed RAF it shot (DR100). Every frame sent is that file with its sensor data
replaced; the camera develops it with each film simulation at neutral settings.

    capture.py flats    <template> <out>   vignetting gain and JPEG geometry
    capture.py lattice  <template> <out>   the 33^3 lattice for every film simulation
    capture.py tungsten <template> <out>   the lattice again under the camera's own
                                           illuminant-A white balance

`out` collects `flats.npz`, `lattice.npz` and `tungsten.npz`; `prepare_fit.py` reads
them. Only patch means are kept, not the camera's JPEGs.
"""

import io
import struct
import sys
from pathlib import Path

import numpy as np
from PIL import Image
from scipy.interpolate import RectBivariateSpline

sys.path.insert(0, str(Path(__file__).parent))
from fujiptp import MODEL_SIMS, Camera, neutral_profile  # noqa: E402
from rafsynth import RafTemplate  # noqa: E402

if sys.platform == "darwin":
    from macos_ptp import MacCamera as Camera

PATCH = 48  # raw pixels: a multiple of the 6 x 6 X-Trans period
SAMPLE = 24  # the centre of a patch that is averaged in the JPEG
MAX_GAIN = 1.3  # positions the camera brightens more than this are left out
LEVELS = 33
SEED = 1
# Repeated in every frame, to check that a patch's colour doesn't depend on where it is.
REFERENCES = np.array(
    [[0.1] * 3, [0.02] * 3, [0.4] * 3, [0.2, 0.05, 0.03], [0.03, 0.12, 0.04], [0.03, 0.05, 0.2], [0.15, 0.1, 0.06]],
    np.float32,
)
REF_COPIES = 12


def develop(cam, raf, sims, cells=None):
    """The camera's JPEG of `raf` for each film simulation code in `sims`."""
    cam.upload_raf(raf)
    base = cam.read_profile()
    for sim in sims:
        p = neutral_profile(base, sim, cam.model)
        for cell, value in (cells or {}).items():
            p.set_cell(cell, value)
        data, _ = cam.convert(bytes(p.raw))
        yield sim, np.asarray(Image.open(io.BytesIO(data)).convert("RGB"), np.float32)


def flats(template, out):
    """The JPEG's offset from the raw (marker grid) and the camera's vignetting gain
    (flat frames at 20 levels, inverted through the centre's tone curve)."""
    t = RafTemplate(template)
    cam = Camera()
    cam.open_session()
    try:
        if cam.model != t.model:
            raise ValueError("Template and connected camera models differ")
        rgb = np.full((t.h, t.w, 3), 0.1, np.float32)
        marks = [(x, y) for y in np.linspace(60, t.h - 60, 9).astype(int) for x in np.linspace(60, t.w - 60, 13).astype(int)]
        for x, y in marks:
            rgb[y - 6:y + 6, x - 6:x + 6] = 0.6
        _, a = next(develop(cam, t.build(t.mosaic(rgb)), [1]))
        from scipy import ndimage

        grey = a.mean(-1)
        labels, n = ndimage.label(grey > grey.mean() + 40)
        found = np.array(ndimage.center_of_mass(grey, labels, range(1, n + 1)))[:, ::-1]
        shifts = []
        for x, y in marks:
            d = ((found - [x, y]) ** 2).sum(1)
            j = np.argmin(d)
            if d[j] < 40**2:
                shifts.append(found[j] - [x, y])
        shifts = np.array(shifts)
        shift = np.median(shifts, 0)
        spread = np.abs(shifts - shift).max()
        print(f"JPEG = raw {shift[0]:+.2f}, {shift[1]:+.2f}; markers within {spread:.2f} px of that")
        if spread > 1:
            raise SystemExit("The camera corrects distortion: use a lens without corrections")
        levels = np.geomspace(0.002, 1.0, 20)
        blocks = []
        for v in levels:
            _, a = next(develop(cam, t.build(t.mosaic(np.full((t.h, t.w, 3), v, np.float32))), [1]))
            h, w = a.shape[0] // 100 * 100, a.shape[1] // 100 * 100
            blocks.append(a[:h, :w, 1].reshape(h // 100, 100, w // 100, 100).mean((1, 3)))
        np.savez(out / "flats.npz", levels=levels, blocks=np.array(blocks), shift=shift, wb=t.wb,
                 model=t.model, raw_shape=(t.h, t.w))
    finally:
        cam.close_session()


def gain_map(t, out):
    with np.load(out / "flats.npz") as d:
        model = str(d["model"]) if "model" in d else "X100F"
        if model != t.model or ("raw_shape" in d and tuple(d["raw_shape"]) != (t.h, t.w)):
            raise ValueError("Flats do not match the template camera and raw dimensions")
        levels, blocks, shift = d["levels"], d["blocks"], d["shift"]
    rows, cols = blocks.shape[1:]
    centre = blocks[:, rows // 2 - 1:rows // 2 + 1, cols // 2 - 1:cols // 2 + 1].mean((1, 2))
    ok = (centre > 15) & (centre < 235)
    g = np.median([np.exp(np.interp(blocks[k], centre, np.log(levels))) / levels[k] for k in np.flatnonzero(ok)], 0)
    ys = np.arange(rows) * 100 + 49.5 - shift[1]
    xs = np.arange(cols) * 100 + 49.5 - shift[0]
    spline = RectBivariateSpline(ys, xs, g, kx=3, ky=3, s=0)
    return spline(np.arange(t.h), np.arange(t.w)).astype(np.float32), shift


def frames(t, gain):
    """The lattice and references, shuffled into frames of patches the gain allows."""
    slots = [
        (y0, x0)
        for y0 in range(18, t.h - PATCH, PATCH)
        for x0 in range(18, t.w - PATCH, PATCH)
        if gain[y0:y0 + PATCH, x0:x0 + PATCH].max() <= MAX_GAIN
    ]
    rng = np.random.default_rng(SEED)
    levels = (np.arange(LEVELS) / (LEVELS - 1)) ** 2.2
    lattice = np.stack(np.meshgrid(levels, levels, levels, indexing="ij"), -1).reshape(-1, 3)
    order = rng.permutation(len(lattice))
    per_frame = len(slots) - len(REFERENCES) * REF_COPIES
    for start in range(0, len(lattice), per_frame):
        idx = order[start:start + per_frame]
        values = np.concatenate([lattice[idx], np.repeat(REFERENCES, REF_COPIES, 0)])
        kind = np.concatenate([idx, -1 - np.repeat(np.arange(len(REFERENCES)), REF_COPIES)])
        place = rng.permutation(len(slots))[: len(values)]
        yield values, kind, [slots[i] for i in place]


def as_shot_offsets(raf, levels):
    """Where the RAF stores its as-shot WB_GRBLevels: u32 and u16 triples."""
    found = []
    for fmt in ("<III", "<HHH"):
        pat = struct.pack(fmt, *levels)
        i = raf.find(pat)
        while i != -1:
            found.append((i, fmt))
            i = raf.find(pat, i + 1)
    return found


def tungsten_levels(template):
    """The template's as-shot WB_GRBLevels and the camera's own illuminant-A levels
    (the first triple of WB_GRBLevelsStandard), as exiftool reads them."""
    import json
    import subprocess

    tags = json.loads(
        subprocess.run(
            ["exiftool", "-j", "-WB_GRBLevels", "-WB_GRBLevelsStandard", str(template)],
            capture_output=True, text=True, check=True,
        ).stdout
    )[0]
    own = tuple(int(v) for v in str(tags["WB_GRBLevels"]).split()[:3])
    standard = [int(v) for v in str(tags["WB_GRBLevelsStandard"]).split()]
    # Triples of G, R, B, each followed by its illuminant: 17 is Standard Light A.
    for i in range(0, len(standard) - 3, 4):
        if standard[i + 3] == 17:
            return own, tuple(standard[i:i + 3])
    raise SystemExit("The template carries no illuminant-A white balance")


def lattice(template, out, name="lattice", wb_levels=None):
    t = RafTemplate(template)
    gain, shift = gain_map(t, out)
    if wb_levels:
        own, wb_levels = wb_levels
        with open(template, "rb") as f:
            head = f.read(t.data_off)
        found = as_shot_offsets(head, own)
        if not found:
            raise SystemExit("Could not find the template's white balance levels")
        for off, fmt in found:
            t.bytes[off:off + struct.calcsize(fmt)] = struct.pack(fmt, *wb_levels)
        g, r, b = wb_levels
        t.wb = np.array([r / g, 1.0, b / g])
    cam = Camera()
    cam.open_session()
    try:
        if cam.model != t.model:
            raise ValueError("Template and connected camera models differ")
        sims = MODEL_SIMS[cam.model]
        means = {s: [] for s in sims}
        kinds = []
        for n, (values, kind, pos) in enumerate(frames(t, gain)):
            rgb = np.zeros((t.h, t.w, 3), np.float32)
            for v, (y0, x0) in zip(values, pos):
                rgb[y0:y0 + PATCH, x0:x0 + PATCH] = v
            rgb /= gain[..., None]
            kinds.append(kind)
            for sim, a in develop(cam, t.build(t.mosaic(rgb)), sims):
                m = []
                for y0, x0 in pos:
                    cy, cx = y0 + PATCH / 2 + shift[1], x0 + PATCH / 2 + shift[0]
                    y1, x1 = int(round(cy - SAMPLE / 2)), int(round(cx - SAMPLE / 2))
                    m.append(a[y1:y1 + SAMPLE, x1:x1 + SAMPLE].reshape(-1, 3).mean(0))
                means[sim].append(np.array(m))
                print(f"frame {n} {sims[sim]}", flush=True)
        kind = np.concatenate(kinds)
        np.savez_compressed(
            out / f"{name}.npz",
            levels=(np.arange(LEVELS) / (LEVELS - 1)) ** 2.2,
            wb=t.wb,
            model=t.model,
            kind=kind,
            references=REFERENCES,
            **{f"{sims[s]}": np.round(np.concatenate(m) * 256).astype(np.uint16) for s, m in means.items()},
        )
    finally:
        cam.close_session()


def main():
    if len(sys.argv) != 4 or sys.argv[1] not in ("flats", "lattice", "tungsten"):
        raise SystemExit(__doc__)
    step, template, out = sys.argv[1], Path(sys.argv[2]), Path(sys.argv[3])
    out.mkdir(parents=True, exist_ok=True)
    if step == "flats":
        flats(template, out)
    elif step == "lattice":
        lattice(template, out)
    else:
        lattice(template, out, "tungsten", tungsten_levels(template))


if __name__ == "__main__":
    main()
