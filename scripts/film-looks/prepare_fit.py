"""Unpack a camera's lattice (`capture.py`) into the work folder the fit reads.

    prepare_fit.py <capture dir> <work dir>

Writes the lattice's white-balanced camera RGB, the camera's render per film
simulation, the white balance, and `sims.txt`; with `tungsten.npz` beside the lattice,
the tungsten renders too, which the fit checks the looks against.
"""

import sys
from pathlib import Path

import numpy as np

sys.path.insert(0, str(Path(__file__).parent))
from fujiptp import FILM_SIMS  # noqa: E402

MONO = {"monochrome", "monochrome-ye", "monochrome-r", "monochrome-g", "sepia", "acros", "acros-ye", "acros-r", "acros-g"}


def unpack(npz, work, suffix=""):
    d = np.load(npz)
    kind = d["kind"]
    lattice = kind >= 0
    order = np.argsort(kind[lattice])
    for sim in FILM_SIMS.values():
        if sim in d:
            means = d[sim][lattice][order].astype(np.float32) / 256 / 255
            means.astype("<f4").tofile(work / f"{sim}{suffix}.f32")
    d["wb"].astype("<f4").tofile(work / f"wb{suffix}.f32")
    return d


def main(capture, work):
    capture, work = Path(capture), Path(work)
    work.mkdir(parents=True, exist_ok=True)
    d = unpack(capture / "lattice.npz", work)
    levels = d["levels"]
    n = len(levels)
    r, g, b = np.unravel_index(np.arange(n**3), (n, n, n))
    np.stack([levels[r], levels[g], levels[b]], 1).astype("<f4").tofile(work / "camera_rgb.f32")
    sims = [s for s in FILM_SIMS.values() if s in d]
    (work / "sims.txt").write_text("".join(f"{s} {'mono' if s in MONO else 'colour'}\n" for s in sims))
    if (capture / "tungsten.npz").exists():
        unpack(capture / "tungsten.npz", work, ".tungsten")
    print(f"{len(sims)} film simulations, {n}^3 patches")


if __name__ == "__main__":
    main(*sys.argv[1:3])
