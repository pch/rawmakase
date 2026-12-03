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
from fujiptp import FILM_SIMS, MODEL_SIMS, NEW_SIMS  # noqa: E402

MONO = {"monochrome", "monochrome-ye", "monochrome-r", "monochrome-g", "sepia", "acros", "acros-ye", "acros-r", "acros-g"}


def fit_kind(sim):
    if sim in MONO:
        return "mono"
    if sim == "eterna-bleach-bypass":
        return "grey-tone"
    return "colour"


def load_lattice(path, sims, model):
    """Check that a lattice was captured on `model`. Lattices from before capture
    recorded the camera have no `model`; a simulation this model lacks then
    shows they came from another body."""
    with np.load(path) as source:
        if "model" in source.files:
            captured = str(source["model"])
            if captured != model:
                raise ValueError(f"{path} was captured on an {captured}, expected {model}")
        every_sim = {s for names in MODEL_SIMS.values() for s in names.values()}
        foreign = (every_sim - set(MODEL_SIMS[model].values())).intersection(source.files)
        if foreign:
            raise ValueError(f"{path} contains simulations an {model} lacks: {', '.join(sorted(foreign))}")
        missing = set(sims) - set(source.files)
        if missing:
            raise ValueError(f"{path} is missing simulations: {', '.join(sorted(missing))}")
        return {name: source[name] for name in ("kind", "wb", "levels", *sims)}


def unpack(d, work, sims, suffix=""):
    kind = d["kind"]
    lattice = kind >= 0
    order = np.argsort(kind[lattice])
    for sim in sims:
        means = d[sim][lattice][order].astype(np.float32) / 256 / 255
        means.astype("<f4").tofile(work / f"{sim}{suffix}.f32")
    d["wb"].astype("<f4").tofile(work / f"wb{suffix}.f32")


def main(capture, work, model="X100F", shift_ev=0.0):
    capture, work = Path(capture), Path(work)
    models = {"X100F": FILM_SIMS, "X100VI": NEW_SIMS}
    if model not in models:
        raise ValueError(f"Unsupported fit model: {model}")
    sims = tuple(models[model].values())
    d = load_lattice(capture / "lattice.npz", sims, model)
    tungsten_path = capture / "tungsten.npz"
    tungsten = load_lattice(tungsten_path, sims, model) if tungsten_path.exists() else None
    work.mkdir(parents=True, exist_ok=True)
    unpack(d, work, sims)
    levels = d["levels"] * 2 ** float(shift_ev)
    n = len(levels)
    r, g, b = np.unravel_index(np.arange(n**3), (n, n, n))
    np.stack([levels[r], levels[g], levels[b]], 1).astype("<f4").tofile(work / "camera_rgb.f32")
    (work / "sims.txt").write_text("".join(f"{s} {fit_kind(s)}\n" for s in sims))
    (work / "model.txt").write_text(model + "\n")
    if tungsten is not None:
        unpack(tungsten, work, sims, ".tungsten")
    print(f"{len(sims)} film simulations, {n}^3 patches")


if __name__ == "__main__":
    main(*sys.argv[1:])
