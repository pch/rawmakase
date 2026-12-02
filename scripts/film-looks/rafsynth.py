"""Write synthetic sensor data into an verified uncompressed Fujifilm RAF container."""
import struct
import numpy as np
import rawpy

class RafTemplate:
    def __init__(self, path):
        self.bytes = bytearray(open(path, 'rb').read())
        self.model = self.bytes[28:60].split(b'\0', 1)[0].decode('ascii')
        if self.model not in ('X100F', 'X100VI'):
            raise ValueError(f'Unsupported RAF model: {self.model}')
        cfa_off, cfa_len = struct.unpack('>II', self.bytes[0x64:0x6C])
        r = rawpy.imread(str(path))
        self.h, self.w = r.raw_image.shape
        self.pattern = r.raw_pattern.copy()          # 0=R 1=G 2=B
        self.black = r.black_level_per_channel[0]
        self.white = r.white_level
        wb = np.array(r.camera_whitebalance[:3], float)
        self.wb = wb / wb[1]                          # as-shot multipliers, G = 1
        n = self.h * self.w * 2
        self.data_off = cfa_off + cfa_len - n
        orig = np.frombuffer(bytes(self.bytes[self.data_off:self.data_off + n]), '<u2').reshape(self.h, self.w)
        assert np.array_equal(orig, r.raw_image), 'raw data offset mismatch'
        rows, cols = self.pattern.shape
        self.cfa = self.pattern[np.arange(self.h)[:, None] % rows, np.arange(self.w) % cols]

    def mosaic(self, rgb):
        """rgb: HxWx3 white-balanced camera RGB, 1.0 = raw clipping for green."""
        lin = np.take_along_axis(rgb, self.cfa[..., None], 2)[..., 0]
        lin = lin / self.wb[self.cfa]
        raw = self.black + lin * (self.white - self.black)
        return np.clip(np.rint(raw), 0, self.white).astype('<u2')

    def build(self, raw):
        out = bytearray(self.bytes)
        out[self.data_off:self.data_off + raw.nbytes] = raw.tobytes()
        return bytes(out)
