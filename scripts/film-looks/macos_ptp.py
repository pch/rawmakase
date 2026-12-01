"""PTP transport for a USB camera already claimed by macOS Image Capture."""
import struct
import time

import ImageCaptureCore as IC
from Foundation import NSDate, NSObject, NSRunLoop
from objc import protocolNamed, selector

from fujiptp import Camera, MODEL_SIMS, OK, PTPError


def wait_until(finished, seconds):
    deadline = time.monotonic() + seconds
    loop = NSRunLoop.currentRunLoop()
    while not finished():
        if time.monotonic() >= deadline:
            raise TimeoutError("Timed out waiting for macOS Image Capture")
        loop.runUntilDate_(NSDate.dateWithTimeIntervalSinceNow_(0.02))


class CameraDelegate(
    NSObject, protocols=[protocolNamed("ICDeviceBrowserDelegate"), protocolNamed("ICDeviceDelegate")]
):
    def device_didOpenSessionWithError_(self, device, error):
        self.open_result.append(error)

    def device_didCloseSessionWithError_(self, device, error):
        self.close_result.append(error)

    def deviceBrowser_didAddDevice_moreComing_(self, browser, device, more):
        if device.usbVendorID() == 0x04CB and self.device is None:
            self.device = device

    def deviceBrowser_didRemoveDevice_moreGoing_(self, browser, device, more):
        if self.device == device:
            self.device = None

    deviceBrowser_didAddDevice_moreComing_ = selector(
        deviceBrowser_didAddDevice_moreComing_, signature=b"v@:@@B"
    )
    deviceBrowser_didRemoveDevice_moreGoing_ = selector(
        deviceBrowser_didRemoveDevice_moreGoing_, signature=b"v@:@@B"
    )

    def didRemoveDevice_(self, device):
        self.device = None


class MacCamera(Camera):
    def __init__(self, timeout_ms=10000):
        self.timeout = timeout_ms
        self.tid = 0
        self.delegate = CameraDelegate.alloc().init()
        self.delegate.device = None
        self.delegate.open_result = []
        self.delegate.close_result = []
        self.browser = IC.ICDeviceBrowser.alloc().init()
        self.browser.setDelegate_(self.delegate)

    def open_session(self):
        self.browser.start()
        try:
            wait_until(lambda: self.delegate.device is not None, 30)
            self.dev = self.delegate.device
            self.dev.setDelegate_(self.delegate)
            self.delegate.open_result.clear()
            self.dev.requestOpenSession()
            wait_until(lambda: self.delegate.open_result, 30)
            error = self.delegate.open_result[0]
            if error is not None:
                raise RuntimeError(str(error))
            self.model = self.device_info()["model"].strip()
            if self.model not in MODEL_SIMS:
                raise ValueError(f"Unsupported camera model: {self.model}")
            if int.from_bytes(self.get_prop(0xD16E), "little") != 6:
                raise ValueError("Select USB RAW CONV./BACKUP RESTORE")
        except BaseException:
            self.close_session()
            raise

    def close_session(self):
        try:
            if self.delegate.device is not None and self.delegate.device.hasOpenSession():
                self.delegate.close_result.clear()
                self.delegate.device.requestCloseSession()
                wait_until(lambda: self.delegate.close_result, 10)
        finally:
            self.browser.stop()

    def transaction(self, op, params=(), data_out=None):
        self.tid += 1
        packet = struct.pack("<IHHI", 12 + 4 * len(params), 1, op, self.tid)
        packet += struct.pack(f"<{len(params)}I", *params)
        result = []

        def complete(data, reply, error):
            result.append((bytes(data or b""), bytes(reply or b""), error))

        self.dev.requestSendPTPCommand_outData_completion_(packet, data_out, complete)
        wait_until(lambda: result, self.timeout / 1000)
        data, reply, error = result[0]
        if len(reply) < 12:
            raise RuntimeError(f"Missing PTP response: {error}")
        length, kind, code, _ = struct.unpack_from("<IHHI", reply)
        if kind != 3 or length != len(reply):
            raise ValueError("Invalid PTP response")
        if code != OK:
            raise PTPError(op, code)
        if error is not None:
            raise RuntimeError(str(error))
        return data, struct.unpack_from(f"<{(length - 12) // 4}I", reply, 12)
