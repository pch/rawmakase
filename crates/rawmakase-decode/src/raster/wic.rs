//! Windows Imaging Component, for the decoders that use it: a HEIC's
//! (`heic::wic`), and a JPEG decoded small for a thumbnail ([`super::jpeg`]).
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize};

/// COM on this thread for as long as it lives: initialized here unless the
/// thread already was, in another mode, which serves as well.
pub(super) struct Com(bool);

impl Com {
    pub(super) fn init() -> Self {
        // SAFETY: no reserved pointer; balanced by `drop` when it succeeds.
        Self(unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok())
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.0 {
            // SAFETY: balances the successful CoInitializeEx in `init`.
            unsafe { CoUninitialize() }
        }
    }
}
