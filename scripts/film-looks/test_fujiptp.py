"""Conversion profiles observed on X100F and X100VI bodies."""
import unittest
from unittest.mock import Mock

from fujiptp import Camera, neutral_profile


def profile_bytes(code, length):
    raw = bytearray(length)
    raw[:3] = bytes([(length - 509) // 4, 0, len(code)])
    raw[3:3 + 2 * len(code)] = code.encode("utf-16-le")
    return bytes(raw)


class ConversionProfileTests(unittest.TestCase):
    def test_verified_layouts(self):
        for model, code, size, sim in (
            ("X100F", "FF129504", 601, 1),
            ("X100VI", "FF179503", 625, 17),
            ("X100VI", "FA179503", 625, 17),
        ):
            with self.subTest(model=model, code=code):
                camera = Mock(model=model)
                camera.get_prop.return_value = profile_bytes(code, size)
                base = Camera.read_profile(camera)
                result = neutral_profile(base, sim)
                self.assertEqual(result.cell(8), sim)
                self.assertEqual(result.iopcode, code)
                self.assertEqual(base.cell(8), 0)

    def test_unverified_layouts(self):
        for code, size in (("FA179504", 625), ("FA179503", 601), ("FF129504", 601)):
            with self.subTest(code=code, size=size):
                camera = Mock(model="X100VI")
                camera.get_prop.return_value = profile_bytes(code, size)
                with self.assertRaisesRegex(ValueError, "Unrecognized X100VI"):
                    Camera.read_profile(camera)
