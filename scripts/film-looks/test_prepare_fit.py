import tempfile
import unittest
from pathlib import Path

import numpy as np

from prepare_fit import load_lattice


class LatticeModelTests(unittest.TestCase):
    def test_x100vi_capture_cannot_supply_an_x100f_fit(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "lattice.npz"
            np.savez(path, provia=[0], eterna=[0])
            with self.assertRaisesRegex(ValueError, "simulations an X100F lacks: eterna"):
                load_lattice(path, ["provia"], "X100F")

    def test_recorded_model_must_match(self):
        with tempfile.TemporaryDirectory() as folder:
            path = Path(folder) / "lattice.npz"
            np.savez(path, model="X100F", provia=[0], kind=[0], wb=[0], levels=[0])
            with self.assertRaisesRegex(ValueError, "captured on an X100F, expected X100VI"):
                load_lattice(path, ["provia"], "X100VI")
            self.assertIn("provia", load_lattice(path, ["provia"], "X100F"))

    def test_both_committed_lattices_load(self):
        here = Path(__file__).parent
        load_lattice(here / "x100f/lattice.npz", ["provia"], "X100F")
        load_lattice(here / "x100vi/lattice.npz", ["eterna"], "X100VI")
