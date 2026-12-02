"""Minimal PTP-over-USB client for Fujifilm in-camera RAW conversion.

Protocol facts follow zgrimz/fujifilm-ptp-reference (docs/05, docs/06).
"""

import struct
import time

import usb.core
import usb.util

FUJI_VID = 0x04CB

# PTP container types
CMD, DATA, RESP, EVENT = 1, 2, 3, 4
OK = 0x2001

OP_GET_DEVICE_INFO = 0x1001
OP_OPEN_SESSION = 0x1002
OP_CLOSE_SESSION = 0x1003
OP_GET_OBJECT_HANDLES = 0x1007
OP_GET_OBJECT_INFO = 0x1008
OP_GET_OBJECT = 0x1009
OP_DELETE_OBJECT = 0x100B
OP_GET_PROP_DESC = 0x1014
OP_GET_PROP = 0x1015
OP_SET_PROP = 0x1016
OP_FUJI_SEND_OBJECT_INFO = 0x900C
OP_FUJI_SEND_OBJECT = 0x900D

PROP_CONV_PROFILE = 0xD185
PROP_CONV_TRIGGER = 0xD183
PROP_USB_MODE = 0xD16E
PROP_EVENTS = 0xD212

PROFILE_BASE = 0x1FD

FILM_SIMS = {
    1: "provia",
    2: "velvia",
    3: "astia",
    4: "pro-neg-hi",
    5: "pro-neg-std",
    6: "monochrome",
    7: "monochrome-ye",
    8: "monochrome-r",
    9: "monochrome-g",
    10: "sepia",
    11: "classic-chrome",
    12: "acros",
    13: "acros-ye",
    14: "acros-r",
    15: "acros-g",
}


NEW_SIMS = {16: "eterna", 17: "classic-neg", 18: "eterna-bleach-bypass",
            19: "nostalgic-neg", 20: "reala-ace"}
MODEL_SIMS = {"X100F": FILM_SIMS, "X100VI": {**FILM_SIMS, **NEW_SIMS}}
PROFILE_LAYOUTS = {"X100F": ("FF129504", 601), "X100VI": ("FF179503", 625)}


class PTPError(Exception):
    def __init__(self, op, code):
        super().__init__(f"PTP op 0x{op:04X} failed with 0x{code:04X}")
        self.op = op
        self.code = code


def ptp_string(s):
    if not s:
        return b"\x00"
    enc = (s + "\x00").encode("utf-16-le")
    return bytes([len(s) + 1]) + enc


def parse_ptp_string(buf, off):
    n = buf[off]
    off += 1
    if n == 0:
        return "", off
    s = buf[off : off + 2 * n].decode("utf-16-le").rstrip("\x00")
    return s, off + 2 * n


class Camera:
    def __init__(self, timeout_ms=10000):
        dev = usb.core.find(idVendor=FUJI_VID)
        if dev is None:
            raise RuntimeError("no Fujifilm camera on USB")
        self.dev = dev
        if dev.is_kernel_driver_active(0):
            dev.detach_kernel_driver(0)
        dev.set_configuration()
        intf = dev.get_active_configuration()[(0, 0)]
        self.ep_out = usb.util.find_descriptor(
            intf,
            custom_match=lambda e: usb.util.endpoint_direction(e.bEndpointAddress)
            == usb.util.ENDPOINT_OUT
            and usb.util.endpoint_type(e.bmAttributes) == usb.util.ENDPOINT_TYPE_BULK,
        )
        self.ep_in = usb.util.find_descriptor(
            intf,
            custom_match=lambda e: usb.util.endpoint_direction(e.bEndpointAddress)
            == usb.util.ENDPOINT_IN
            and usb.util.endpoint_type(e.bmAttributes) == usb.util.ENDPOINT_TYPE_BULK,
        )
        self.timeout = timeout_ms
        self.tid = 0
        self.max_packet = self.ep_out.wMaxPacketSize

    # --- framing -------------------------------------------------------
    def _write(self, data):
        self.ep_out.write(data, timeout=self.timeout)
        if len(data) % self.max_packet == 0:
            self.ep_out.write(b"", timeout=self.timeout)

    def _send_command(self, op, params):
        self.tid += 1
        payload = b"".join(struct.pack("<I", p & 0xFFFFFFFF) for p in params)
        hdr = struct.pack("<IHHI", 12 + len(payload), CMD, op, self.tid)
        self._write(hdr + payload)

    def _send_data(self, op, data):
        total = 12 + len(data)
        hdr = struct.pack("<IHHI", total, DATA, op, self.tid)
        # Send the header and data as one logical transfer, in chunks.
        chunk = 1 << 20
        first = hdr + data[: chunk - 12]
        self.ep_out.write(first, timeout=self.timeout)
        off = chunk - 12
        while off < len(data):
            self.ep_out.write(data[off : off + chunk], timeout=self.timeout)
            off += chunk
        if total % self.max_packet == 0:
            self.ep_out.write(b"", timeout=self.timeout)

    def _read_container(self):
        buf = bytes(self.ep_in.read(1 << 20, timeout=self.timeout))
        length, ctype, code, tid = struct.unpack_from("<IHHI", buf)
        while len(buf) < length:
            buf += bytes(self.ep_in.read(max(1 << 20, length - len(buf) + 512), timeout=self.timeout))
        return ctype, code, tid, buf[12:length]

    def transaction(self, op, params=(), data_out=None):
        self._send_command(op, params)
        if data_out is not None:
            self._send_data(op, data_out)
        data_in = None
        while True:
            ctype, code, tid, payload = self._read_container()
            if ctype == DATA:
                data_in = payload
                continue
            if ctype == RESP:
                if code != OK:
                    raise PTPError(op, code)
                resp_params = struct.unpack(f"<{len(payload) // 4}I", payload[: len(payload) // 4 * 4])
                return data_in, resp_params
            # Ignore stray events on the bulk pipe.

    # --- operations ----------------------------------------------------
    def open_session(self):
        try:
            self.transaction(OP_OPEN_SESSION, (1,))
        except PTPError as e:
            if e.code != 0x201E:  # session already open
                raise

        self.model = self.device_info()["model"].strip()
        if self.model not in MODEL_SIMS:
            self.close_session()
            raise ValueError(f"Unsupported camera model: {self.model}")

    def close_session(self):
        try:
            self.transaction(OP_CLOSE_SESSION)
        except Exception:
            pass

    def device_info(self):
        data, _ = self.transaction(OP_GET_DEVICE_INFO)
        off = 0
        std_ver, vendor_ext, vendor_ver = struct.unpack_from("<HIH", data, off)
        off += 8
        vendor_desc, off = parse_ptp_string(data, off)
        (func_mode,) = struct.unpack_from("<H", data, off)
        off += 2

        def u16_array(off):
            (n,) = struct.unpack_from("<I", data, off)
            off += 4
            vals = list(struct.unpack_from(f"<{n}H", data, off))
            return vals, off + 2 * n

        ops, off = u16_array(off)
        events, off = u16_array(off)
        props, off = u16_array(off)
        capture_formats, off = u16_array(off)
        image_formats, off = u16_array(off)
        manufacturer, off = parse_ptp_string(data, off)
        model, off = parse_ptp_string(data, off)
        version, off = parse_ptp_string(data, off)
        return {
            "vendor_desc": vendor_desc,
            "ops": ops,
            "props": props,
            "manufacturer": manufacturer,
            "model": model,
            "version": version,
        }

    def get_prop(self, prop):
        data, _ = self.transaction(OP_GET_PROP, (prop,))
        return data

    def set_prop(self, prop, value_bytes):
        self.transaction(OP_SET_PROP, (prop,), data_out=value_bytes)

    def object_handles(self):
        data, _ = self.transaction(OP_GET_OBJECT_HANDLES, (0xFFFFFFFF, 0, 0))
        (n,) = struct.unpack_from("<I", data)
        return list(struct.unpack_from(f"<{n}I", data, 4))

    def object_info(self, handle):
        data, _ = self.transaction(OP_GET_OBJECT_INFO, (handle,))
        storage, fmt, prot, size = struct.unpack_from("<IHHI", data)
        name, _ = parse_ptp_string(data, 52)
        return {"format": fmt, "size": size, "name": name}

    def get_object(self, handle):
        old = self.timeout
        self.timeout = 60000
        try:
            data, _ = self.transaction(OP_GET_OBJECT, (handle,))
        finally:
            self.timeout = old
        return data

    def delete_object(self, handle):
        self.transaction(OP_DELETE_OBJECT, (handle, 0))

    def upload_raf(self, raf_bytes):
        model = raf_bytes[28:60].split(b"\0", 1)[0].decode("ascii")
        if model != self.model or not raf_bytes.startswith(b"FUJIFILMCCD-RAW "):
            raise ValueError("RAF model does not match the connected camera")
        info = struct.pack(
            "<IHHIHIIIIIIIHII",
            0,  # StorageID
            0xF802,  # RAF
            0,
            len(raf_bytes),
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
        )
        info += ptp_string("FUP_FILE.dat") + b"\x00" + b"\x00" + b"\x00"
        self.transaction(OP_FUJI_SEND_OBJECT_INFO, (0, 0, 0), data_out=info)
        old = self.timeout
        self.timeout = 120000
        try:
            self.transaction(OP_FUJI_SEND_OBJECT, (), data_out=raf_bytes)
        finally:
            self.timeout = old

    def read_profile(self):
        profile = Profile(self.get_prop(PROP_CONV_PROFILE))
        layout = PROFILE_LAYOUTS[self.model]
        if (profile.iopcode, len(profile.raw)) != layout:
            raise ValueError(f"Unrecognized {self.model} conversion profile")
        return profile

    def convert(self, profile_bytes, full=True, wait_s=60):
        """Write the profile, trigger, wait, download and delete the result."""
        self.set_prop(PROP_CONV_PROFILE, profile_bytes)
        if self.model == "X100VI" and self.get_prop(PROP_CONV_PROFILE) != profile_bytes:
            raise RuntimeError("Conversion profile readback differs from the requested profile")
        before = set(self.object_handles())
        self.set_prop(PROP_CONV_TRIGGER, struct.pack("<H", 1 if full else 0))
        deadline = time.monotonic() + wait_s
        while time.monotonic() < deadline:
            time.sleep(0.25)
            new = [h for h in self.object_handles() if h not in before]
            if len(new) > 1:
                raise RuntimeError("Multiple conversion outputs appeared")
            if new:
                h = new[0]
                info = self.object_info(h)
                if info["format"] != 0x3801:
                    raise RuntimeError("Unexpected conversion output format")
                data = self.get_object(h)
                if len(data) != info["size"]:
                    raise RuntimeError(f"short download: {len(data)} of {info['size']}")
                if self.model == "X100VI" and (
                    not data.startswith(b"\xff\xd8") or not data.endswith(b"\xff\xd9")
                ):
                    raise RuntimeError("Invalid conversion JPEG")
                try:
                    self.delete_object(h)
                except PTPError:
                    if self.model == "X100VI":
                        raise
                return data, info
        raise TimeoutError("conversion did not finish")


class Profile:
    def __init__(self, raw):
        self.raw = bytearray(raw)

    @property
    def num_params(self):
        return struct.unpack_from("<H", self.raw)[0]

    @property
    def iopcode(self):
        n = self.raw[2]
        return self.raw[3 : 3 + 2 * n].decode("utf-16-le").rstrip("\x00")

    @property
    def cell_count(self):
        return (len(self.raw) - PROFILE_BASE) // 4

    def cell(self, i):
        return struct.unpack_from("<i", self.raw, PROFILE_BASE + 4 * i)[0]

    def set_cell(self, i, v):
        if i >= self.cell_count:
            raise IndexError(f"profile has {self.cell_count} cells, not {i + 1}")
        struct.pack_into("<i", self.raw, PROFILE_BASE + 4 * i, v)

    def cells(self):
        return [self.cell(i) for i in range(self.cell_count)]

    def copy(self):
        return Profile(bytes(self.raw))


def neutral_profile(base, sim, model=None):
    """Patch an as-shot profile to neutral rendering settings with one film sim."""
    if model is None:
        layout = (base.iopcode, len(base.raw))
        model = next((name for name, expected in PROFILE_LAYOUTS.items() if expected == layout), None)
    if model not in MODEL_SIMS or sim not in MODEL_SIMS[model]:
        raise ValueError(f"Unknown {model} simulation: {sim}")
    p = base.copy()
    p.set_cell(5, 0)       # exposure bias
    p.set_cell(6, 100)     # DR100
    p.set_cell(8, sim)
    p.set_cell(9, 1)       # grain off (rawji's write value)
    p.set_cell(10, 1)      # colour chrome off
    p.set_cell(11, 1)      # as-shot white balance
    p.set_cell(13, 0); p.set_cell(14, 0)
    p.set_cell(16, 0); p.set_cell(17, 0); p.set_cell(18, 0)
    p.set_cell(19, -40)    # sharpness -4
    p.set_cell(21, 2)      # lens modulation optimizer off
    p.set_cell(22, 1)      # sRGB
    if model == "X100VI":
        p.set_cell(20, 8192)  # High ISO NR 0
        p.set_cell(25, 1)     # Color Chrome FX Blue off
        p.set_cell(27, 0)     # Clarity 0
    return p
