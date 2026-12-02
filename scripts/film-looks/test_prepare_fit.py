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
            with self.assertRaisesRegex(ValueError, "contains X100VI simulations, expected X100F"):
                load_lattice(path, ["provia"], "X100F")
