//! A HEIC's pixels decoded by the system's libheif, as on Linux, opened when
//! first needed: RAWmakase links and bundles no HEVC decoder, so each
//! distribution makes its own patent decision, and a system without libheif,
//! or with one that has no HEVC decoder, is told what to install.
//!
//! libheif reads the bytes RAWmakase read the header from, through the same
//! open file, so the picture decoded is the one the header checks passed. It
//! is asked to leave the picture uncropped and unturned (RAWmakase applies the
//! `clap`, `irot` and `imir`), and to convert it to RGB of the header's depth
//! itself, by the image's own matrix and range; the pixels are in the color
//! space the header's profile describes. Alpha is dropped. The library is
//! opened once and kept for the life of the process.
//!
//! A gain map ([`super::Map`]) is decoded from the same context, by its item, as
//! the system decoder macOS's ImageIO decodes it with the image: its stored samples,
//! 8-bit grey or RGB, in the image's stored frame, turned as the image is. On the
//! fixtures, every sample is ImageIO's own.
//!
//! For a thumbnail ([`thumbnail`]), the image's own `thmb` is decoded by its
//! item the same way, at its own size, by libheif 1.17 or later, the first to
//! open an item that isn't a top-level image. libheif makes no thumbnail from
//! the image, so a file without such a thumbnail, or an older libheif, decodes
//! it whole.
//!
//! The process exiting runs libheif's static destructors, which crash its
//! threads still decoding (a worker's, quitting mid-decode). So, once libheif
//! is opened, exiting first waits for the decodes running, and its
//! initialization if it is running, up to [`EXIT_WAIT`] (a photo decodes in
//! well under that), and no decode starts after. The wait is registered
//! before the initialization and again after it, which loads the decoder
//! plugins: the process runs exit functions and destructors in the reverse
//! order of their registration, so once the initialization is done the wait
//! runs before the plugins' destructors too. An exit that begins during the
//! initialization still waits for it, but may run destructors the plugins
//! registered before the second registration first. A decode still running then ends the process at once, with status
//! 1 and without the rest of its teardown, rather than run libheif's
//! destructors under it: exiting is never held up for longer.
use super::super::{Unsupported, gain_map, heif};
use super::{HeicFile, Map, Pixels};
use anyhow::{Result, anyhow, bail, ensure};
use std::ffi::{CStr, c_char, c_int, c_void};
use std::sync::{Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

/// The longest the process waits, exiting, for decodes running.
const EXIT_WAIT: Duration = Duration::from_secs(2);

/// The decodes running in libheif, and libheif's initialization while it runs.
static RUNNING: Decodes = Decodes::new();

/// How many decodes are running in libheif, whether the process is exiting,
/// and the decodes' ending.
struct Decodes {
    state: Mutex<(usize, bool)>,
    ended: Condvar,
}

impl Decodes {
    const fn new() -> Self {
        Self {
            state: Mutex::new((0, false)),
            ended: Condvar::new(),
        }
    }
    /// A decode starting; none once the process is exiting.
    fn start(&self) -> Option<Running<'_>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.1 {
            return None;
        }
        state.0 += 1;
        Some(Running(self))
    }
    /// Lets no decode start, and waits for those running until `until`;
    /// whether they all ended.
    fn exit(&self, until: Instant) -> bool {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        state.1 = true;
        while state.0 > 0 {
            let Some(left) = until.checked_duration_since(Instant::now()) else {
                return false;
            };
            state = self
                .ended
                .wait_timeout(state, left)
                .unwrap_or_else(|e| e.into_inner())
                .0;
        }
        true
    }
}

/// A decode running in libheif, from its start to its end.
struct Running<'a>(&'a Decodes);

impl Drop for Running<'_> {
    fn drop(&mut self) {
        self.0.state.lock().unwrap_or_else(|e| e.into_inner()).0 -= 1;
        self.0.ended.notify_all();
    }
}

/// Run as the process exits, before libheif's destructors: lets no decode
/// start, and waits for those running, up to [`EXIT_WAIT`]; past that, ends
/// the process at once, as its exit status can't be known here.
extern "C" fn wait_for_decodes() {
    if !RUNNING.exit(Instant::now() + EXIT_WAIT) {
        // SAFETY: ends the process without running anything more.
        unsafe { libc::_exit(1) };
    }
}

/// Registers [`wait_for_decodes`] to run as the process exits. The process
/// runs these in the reverse order of their registration, its destructors
/// among them.
fn register_exit_wait() {
    // SAFETY: a function that only waits, a bounded while, on a lock.
    unsafe { libc::atexit(wait_for_decodes) };
}

/// Runs libheif's initialization, `init` (which loads its decoder plugins and
/// asks for HEVC), counted as a decode, with the exit wait registered by
/// `register` before it and again after it. Exiting while it runs waits for
/// it, as for a decode; and the wait registered after it runs before the
/// destructors of the plugins it loaded, registered during it. None, and
/// nothing run, once the process is exiting.
fn initialize<R>(decodes: &Decodes, register: impl Fn(), init: impl FnOnce() -> R) -> Option<R> {
    register();
    let _running = decodes.start()?;
    let initialized = init();
    register();
    Some(initialized)
}

/// The library's file names, the versioned one first: the unversioned one is
/// often only in a `-dev` package.
const LIBRARY: [&CStr; 2] = [c"libheif.so.1", c"libheif.so"];

/// What to install, said when libheif can't be opened.
const INSTALL: &str = "Showing HEIF images needs the system's libheif with its HEVC decoder \
     (libde265). Install it from your distribution: on Arch, `libheif`; on Debian or Ubuntu, \
     `libheif1` and `libheif-plugin-libde265`; on Fedora, `libheif-freeworld` from RPM Fusion";

/// What to install, said when libheif opens but has no HEVC decoder.
const NO_HEVC: &str = "The system's libheif has no HEVC decoder, which HEIC photos need. \
     Install its libde265 plugin: on Debian or Ubuntu, `libheif-plugin-libde265`; on Fedora, \
     `libheif-freeworld` from RPM Fusion";

/// `heif_compression_HEVC`.
const HEVC: c_int = 1;
/// `heif_colorspace_RGB`.
const RGB: c_int = 1;
/// `heif_chroma_interleaved_RGB` and `heif_chroma_interleaved_RRGGBB_LE`.
const INTERLEAVED_RGB: c_int = 10;
const INTERLEAVED_RRGGBB_LE: c_int = 14;
/// `heif_channel_interleaved`.
const INTERLEAVED: c_int = 10;
/// `heif_colorspace_monochrome`, `heif_chroma_monochrome` and `heif_channel_Y`: a
/// grey picture's one channel, as coded.
const MONOCHROME: c_int = 2;
const CHROMA_MONOCHROME: c_int = 0;
const Y: c_int = 0;
/// The offset of `heif_decoding_options.ignore_transformations`, after its
/// one-byte `version`: the first of its version 1 fields, which later
/// versions only add to.
const IGNORE_TRANSFORMATIONS: usize = 1;

/// `heif_error`, returned by value.
#[repr(C)]
struct HeifError {
    code: c_int,
    subcode: c_int,
    /// Owned by libheif, valid until the next call on the object it is about.
    message: *const c_char,
}

type Context = c_void;
type Handle = c_void;
type Image = c_void;
type Options = c_void;

/// The functions RAWmakase calls, from the library opened.
struct Library {
    context_alloc: unsafe extern "C" fn() -> *mut Context,
    context_free: unsafe extern "C" fn(*mut Context),
    read_from_memory:
        unsafe extern "C" fn(*mut Context, *const c_void, usize, *const c_void) -> HeifError,
    primary_handle: unsafe extern "C" fn(*mut Context, *mut *mut Handle) -> HeifError,
    /// An image item's handle by its ID: `heif_item_id` is a `uint32_t`.
    image_handle: unsafe extern "C" fn(*mut Context, u32, *mut *mut Handle) -> HeifError,
    /// Declared as taking a mutable pointer, as `Owned` releases one; libheif
    /// takes a constant one, the same in the C ABI.
    handle_release: unsafe extern "C" fn(*mut Handle),
    options_alloc: unsafe extern "C" fn() -> *mut Options,
    options_free: unsafe extern "C" fn(*mut Options),
    decode: unsafe extern "C" fn(
        *const Handle,
        *mut *mut Image,
        c_int,
        c_int,
        *const Options,
    ) -> HeifError,
    image_release: unsafe extern "C" fn(*mut Image),
    width: unsafe extern "C" fn(*const Image, c_int) -> c_int,
    height: unsafe extern "C" fn(*const Image, c_int) -> c_int,
    bits: unsafe extern "C" fn(*const Image, c_int) -> c_int,
    plane: unsafe extern "C" fn(*const Image, c_int, *mut c_int) -> *const u8,
    /// Whether `image_handle` opens any image item, a thumbnail among them:
    /// libheif 1.17 and later. Earlier ones (1.15, Debian 12's) open only the
    /// top-level images.
    reads_items: bool,
}

// SAFETY: plain function pointers into a library never closed; libheif's
// functions may be called from any thread, each context used by one.
unsafe impl Send for Library {}
// SAFETY: as for Send: shared, the pointers are only read and called.
unsafe impl Sync for Library {}

/// The library, opened and initialized once, or why it can't be used.
fn library() -> Result<&'static Library, &'static str> {
    static LIBRARY_OPENED: OnceLock<Result<Library, &'static str>> = OnceLock::new();
    LIBRARY_OPENED.get_or_init(open).as_ref().map_err(|e| *e)
}

/// Whether libheif and its HEVC decoder are there, or what to install.
pub(super) fn available() -> std::result::Result<(), String> {
    library().map(|_| ()).map_err(String::from)
}

/// Whether libheif is there and decodes a file's own thumbnail by its item
/// ([`thumbnail`]).
pub(super) fn reads_thumbnails() -> bool {
    library().is_ok_and(|lib| lib.reads_items)
}

/// A symbol's address as the function pointer `F`.
///
/// # Safety
/// `F` must be the function pointer type of the symbol's C signature.
unsafe fn cast<F: Copy>(address: *mut c_void) -> F {
    assert_eq!(size_of::<F>(), size_of::<*mut c_void>());
    // SAFETY: a function pointer the size of a data pointer, as on every
    // platform libheif runs on; its type is the caller's to get right.
    unsafe { std::mem::transmute_copy(&address) }
}

fn open() -> Result<Library, &'static str> {
    // SAFETY: each name is a NUL-terminated string; the library is a system
    // one, loaded locally and never closed, so the pointers taken from it
    // stay valid.
    let lib = LIBRARY
        .iter()
        .map(|name| unsafe { libc::dlopen(name.as_ptr(), libc::RTLD_NOW | libc::RTLD_LOCAL) })
        .find(|lib| !lib.is_null())
        .ok_or(INSTALL)?;
    let symbol = |name: &CStr| {
        // SAFETY: `lib` is an open library and `name` NUL-terminated.
        let address = unsafe { libc::dlsym(lib, name.as_ptr()) };
        (!address.is_null()).then_some(address)
    };
    macro_rules! function {
        ($name:literal) => {
            // SAFETY: the symbol is libheif's function of that name, whose C
            // signature the field's type declares.
            unsafe { cast(symbol($name).ok_or(INSTALL)?) }
        };
    }
    let initialized = initialize(&RUNNING, register_exit_wait, || {
        // libheif 1.13 and later load their decoder plugins here; earlier ones
        // have no such function and need none.
        if let Some(init) = symbol(c"heif_init") {
            // SAFETY: heif_init takes optional parameters, none here; it is
            // never undone, as the library stays open.
            let init: unsafe extern "C" fn(*const c_void) -> HeifError = unsafe { cast(init) };
            // Its error is a plugin that would not load, as one whose optional
            // library (ffmpeg, dav1d) isn't installed: the rest load, and whether
            // HEVC is among them is asked next.
            // SAFETY: as above: no parameters, and called once, here.
            unsafe { init(std::ptr::null()) };
        }
        let have_decoder: unsafe extern "C" fn(c_int) -> c_int =
            function!(c"heif_have_decoder_for_format");
        // SAFETY: a query of the library's own decoders.
        if unsafe { have_decoder(HEVC) } == 0 {
            return Err(NO_HEVC);
        }
        Ok(())
    });
    initialized.ok_or("RAWmakase is quitting")??;
    let version = |name: &CStr| {
        symbol(name).map(|address| {
            // SAFETY: libheif's version functions take nothing and return an int.
            let version: unsafe extern "C" fn() -> c_int = unsafe { cast(address) };
            // SAFETY: a query of the library's own version.
            unsafe { version() }
        })
    };
    let reads_items = match (
        version(c"heif_get_version_number_major"),
        version(c"heif_get_version_number_minor"),
    ) {
        (Some(major), Some(minor)) => (major, minor) >= (1, 17),
        _ => false,
    };
    Ok(Library {
        reads_items,
        context_alloc: function!(c"heif_context_alloc"),
        context_free: function!(c"heif_context_free"),
        read_from_memory: function!(c"heif_context_read_from_memory_without_copy"),
        primary_handle: function!(c"heif_context_get_primary_image_handle"),
        image_handle: function!(c"heif_context_get_image_handle"),
        handle_release: function!(c"heif_image_handle_release"),
        options_alloc: function!(c"heif_decoding_options_alloc"),
        options_free: function!(c"heif_decoding_options_free"),
        decode: function!(c"heif_decode_image"),
        image_release: function!(c"heif_image_release"),
        width: function!(c"heif_image_get_width"),
        height: function!(c"heif_image_get_height"),
        bits: function!(c"heif_image_get_bits_per_pixel_range"),
        plane: function!(c"heif_image_get_plane_readonly"),
    })
}

/// A libheif object, released by `release` when dropped.
struct Owned<T> {
    pointer: *mut T,
    release: unsafe extern "C" fn(*mut T),
}

impl<T> Drop for Owned<T> {
    fn drop(&mut self) {
        if !self.pointer.is_null() {
            // SAFETY: the pointer is the object libheif allocated, released
            // once, by the function that releases that kind.
            unsafe { (self.release)(self.pointer) }
        }
    }
}

/// `error` as a message: none for success, else libheif's words.
fn check(error: HeifError) -> Result<()> {
    if error.code == 0 {
        return Ok(());
    }
    let why = if error.message.is_null() {
        "unknown error".into()
    } else {
        // SAFETY: libheif's message is a NUL-terminated string, read before
        // any other call on the object it is about.
        unsafe { CStr::from_ptr(error.message) }.to_string_lossy()
    };
    bail!("libheif could not decode the HEIF image: {why}")
}

pub(super) fn pixels(mut file: HeicFile) -> Result<Pixels> {
    let lib = library().map_err(|e| anyhow!(e))?;
    // Declared first, so it ends after every libheif object below is
    // released.
    let _running = RUNNING
        .start()
        .ok_or_else(|| anyhow!("RAWmakase is quitting"))?;
    // The file the header was read from, whole.
    let bytes = file.bytes()?;
    // Declared after `bytes`, so released before them: libheif reads them
    // without a copy.
    let context = context(lib, &bytes)?;
    let mut handle = std::ptr::null_mut();
    // SAFETY: a live context; `handle` is written on success.
    check(unsafe { (lib.primary_handle)(context.pointer, &mut handle) })?;
    let handle = Owned {
        pointer: handle,
        release: lib.handle_release,
    };
    let options = options(lib)?;
    let pixels = decoded(lib, &handle, &options, file.deep, |w, h| file.expects(w, h))?;
    // The map, from the same context and options, once the image has decoded.
    if let Ok(Some(map)) = &file.map {
        let _ = map.decoded.set(gain_map(
            lib,
            context.pointer,
            options.pointer,
            map,
            file.orientation,
        ));
    }
    Ok(pixels)
}

/// The image's own thumbnail ([`HeicFile::reaching`]), decoded by its item at
/// its own size, unturned and uncropped as a whole decode is: an 8-bit picture
/// in the image's colors, which [`HeicFile::thumbnail_size`] checked it is.
/// libheif makes no thumbnail of its own from the image, so without one this
/// fails and the image is decoded whole.
pub(super) fn thumbnail(file: &mut HeicFile, _: (u32, u32)) -> Result<Pixels> {
    let (id, _) = file
        .own_thumbnail
        .clone()
        .ok_or_else(|| anyhow!("The HEIF image has no thumbnail of its own"))?;
    let (_, size) = super::picture(&file.heif, id, false)?;
    let lib = library().map_err(|e| anyhow!(e))?;
    // As in `pixels`: first, so it ends after every libheif object below.
    let _running = RUNNING
        .start()
        .ok_or_else(|| anyhow!("RAWmakase is quitting"))?;
    let bytes = file.bytes()?;
    let context = context(lib, &bytes)?;
    let mut handle = std::ptr::null_mut();
    // SAFETY: a live context; `handle` is written on success.
    check(unsafe { (lib.image_handle)(context.pointer, id, &mut handle) })?;
    let handle = Owned {
        pointer: handle,
        release: lib.handle_release,
    };
    let pixels = decoded(lib, &handle, &options(lib)?, false, |w, h| (w, h) == size)?;
    #[cfg(test)]
    super::OWN_THUMBNAILS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    Ok(pixels)
}

/// A context reading `bytes`, which must outlive it: libheif reads them
/// without a copy.
fn context(lib: &Library, bytes: &[u8]) -> Result<Owned<Context>> {
    let context = Owned {
        // SAFETY: an allocation libheif makes, released once by `Owned`.
        pointer: unsafe { (lib.context_alloc)() },
        release: lib.context_free,
    };
    ensure!(!context.pointer.is_null(), "libheif could not start");
    // SAFETY: the caller keeps `bytes` alive past the context, which only
    // reads them.
    check(unsafe {
        (lib.read_from_memory)(
            context.pointer,
            bytes.as_ptr().cast(),
            bytes.len(),
            std::ptr::null(),
        )
    })?;
    Ok(context)
}

/// Decoding options that leave the picture uncropped and unturned.
fn options(lib: &Library) -> Result<Owned<Options>> {
    let options = Owned {
        // SAFETY: an allocation libheif makes, of its current version.
        pointer: unsafe { (lib.options_alloc)() },
        release: lib.options_free,
    };
    ensure!(!options.pointer.is_null(), "libheif could not start");
    // SAFETY: the options are at least version 1, whose second byte is
    // `ignore_transformations`.
    unsafe { *options.pointer.cast::<u8>().add(IGNORE_TRANSFORMATIONS) = 1 };
    Ok(options)
}

/// The picture of `handle` decoded with `options` to interleaved RGB: 8 bits a
/// sample, or 16 (`deep`) from libheif's own depth. Its size is checked by
/// `expected` before its pixels are read.
fn decoded(
    lib: &Library,
    handle: &Owned<Handle>,
    options: &Owned<Options>,
    deep: bool,
    expected: impl FnOnce(u32, u32) -> bool,
) -> Result<Pixels> {
    let chroma = if deep {
        INTERLEAVED_RRGGBB_LE
    } else {
        INTERLEAVED_RGB
    };
    let mut image = std::ptr::null_mut();
    // SAFETY: a live handle and options; `image` is written on success.
    check(unsafe { (lib.decode)(handle.pointer, &mut image, RGB, chroma, options.pointer) })?;
    let image = Owned {
        pointer: image,
        release: lib.image_release,
    };
    // SAFETY: a decoded image of an interleaved channel.
    let (width, height) = unsafe {
        (
            (lib.width)(image.pointer, INTERLEAVED),
            (lib.height)(image.pointer, INTERLEAVED),
        )
    };
    let (width, height) = (u32::try_from(width)?, u32::try_from(height)?);
    ensure!(
        width > 0 && height > 0 && expected(width, height),
        "The HEIF image is not the size it says"
    );
    let mut stride = 0;
    // SAFETY: as above; `stride` is written with the plane.
    let plane = unsafe { (lib.plane)(image.pointer, INTERLEAVED, &mut stride) };
    let pixel = if deep { 6 } else { 3 };
    let row = width as usize * pixel;
    let stride = usize::try_from(stride)?;
    ensure!(
        !plane.is_null() && stride >= row,
        "libheif could not decode the HEIF image"
    );
    // SAFETY: libheif's plane holds `height` rows of `stride` bytes, alive
    // as long as `image`.
    let plane = unsafe { std::slice::from_raw_parts(plane, stride * (height as usize - 1) + row) };
    let rows = (0..height as usize).map(|y| &plane[y * stride..y * stride + row]);
    let rgb = if deep {
        // SAFETY: as above.
        let bits = unsafe { (lib.bits)(image.pointer, INTERLEAVED) };
        let bits = u8::try_from(bits)
            .ok()
            .filter(|b| (8..=16).contains(b))
            .ok_or_else(|| anyhow!("libheif decoded the HEIF image at {bits} bits"))?;
        let samples: Vec<u16> = rows
            .flat_map(|r| r.as_chunks::<2>().0.iter().map(|s| u16::from_le_bytes(*s)))
            .collect();
        heif::widen(&samples, bits)
    } else {
        rows.flatten().copied().collect()
    };
    Ok(Pixels { width, height, rgb })
}

/// The gain map `map`, decoded by its item from `context` with `options`: its one
/// grey channel, or RGB of its own matrix and range, 8 bits a sample and the size
/// its header says, then turned by the image's `orientation`. Anything else is
/// [`gain_map::damaged`].
fn gain_map(
    lib: &Library,
    context: *mut Context,
    options: *const Options,
    map: &Map,
    orientation: image::metadata::Orientation,
) -> std::result::Result<gain_map::Samples, Unsupported> {
    let damaged = gain_map::damaged;
    let mut handle = std::ptr::null_mut();
    // SAFETY: a live context; `handle` is written on success.
    check(unsafe { (lib.image_handle)(context, map.id, &mut handle) }).map_err(|_| damaged())?;
    let handle = Owned {
        pointer: handle,
        release: lib.handle_release,
    };
    let (space, chroma, channel, samples) = if map.grey {
        (MONOCHROME, CHROMA_MONOCHROME, Y, 1)
    } else {
        (RGB, INTERLEAVED_RGB, INTERLEAVED, 3)
    };
    let mut image = std::ptr::null_mut();
    // SAFETY: a live handle and options; `image` is written on success.
    check(unsafe { (lib.decode)(handle.pointer, &mut image, space, chroma, options) })
        .map_err(|_| damaged())?;
    let image = Owned {
        pointer: image,
        release: lib.image_release,
    };
    // SAFETY: a decoded image of that channel.
    let (width, height, bits) = unsafe {
        (
            (lib.width)(image.pointer, channel),
            (lib.height)(image.pointer, channel),
            (lib.bits)(image.pointer, channel),
        )
    };
    if (u32::try_from(width).ok(), u32::try_from(height).ok())
        != (Some(map.size.0), Some(map.size.1))
        || bits != 8
    {
        return Err(damaged());
    }
    let mut stride = 0;
    // SAFETY: as above; `stride` is written with the plane.
    let plane = unsafe { (lib.plane)(image.pointer, channel, &mut stride) };
    let (w, h) = map.size;
    let row = w as usize * samples;
    let stride = usize::try_from(stride).map_err(|_| damaged())?;
    if plane.is_null() || stride < row || h == 0 {
        return Err(damaged());
    }
    // SAFETY: libheif's plane holds `h` rows of `stride` bytes, alive as long as
    // `image`.
    let plane = unsafe { std::slice::from_raw_parts(plane, stride * (h as usize - 1) + row) };
    let data: Vec<u8> = (0..h as usize)
        .flat_map(|y| &plane[y * stride..y * stride + row])
        .copied()
        .collect();
    let mut image = match map.grey {
        true => image::DynamicImage::ImageLuma8(
            image::GrayImage::from_raw(w, h, data).ok_or_else(damaged)?,
        ),
        false => image::DynamicImage::ImageRgb8(
            image::RgbImage::from_raw(w, h, data).ok_or_else(damaged)?,
        ),
    };
    image.apply_orientation(orientation);
    Ok(gain_map::Samples::from_image(image))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Exiting while libheif initializes waits for it, as for a decode; the
    /// exit wait is registered before it and again after, so it runs before
    /// the destructors of the plugins the initialization loads.
    #[test]
    fn exiting_during_initialization_waits_for_it() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::mpsc;
        static DECODES: Decodes = Decodes::new();
        static REGISTERED: AtomicUsize = AtomicUsize::new(0);
        let (started, started_rx) = mpsc::channel();
        let (finish, finish_rx) = mpsc::channel::<()>();
        let initializing = std::thread::spawn(move || {
            initialize(
                &DECODES,
                || {
                    REGISTERED.fetch_add(1, Ordering::SeqCst);
                },
                move || {
                    // Registered once, before the initialization.
                    let before = REGISTERED.load(Ordering::SeqCst);
                    started.send(()).unwrap();
                    finish_rx.recv().unwrap();
                    before
                },
            )
        });
        started_rx.recv().unwrap();
        let (exited, exited_rx) = mpsc::channel();
        let exiting = std::thread::spawn(move || {
            exited
                .send(DECODES.exit(Instant::now() + Duration::from_secs(20)))
                .unwrap();
        });
        // The exit has begun, with the initialization still counted.
        let deadline = Instant::now() + Duration::from_secs(20);
        while !DECODES.state.lock().unwrap().1 {
            assert!(Instant::now() < deadline, "the exit never began");
            std::thread::sleep(Duration::from_millis(1));
        }
        assert_eq!(DECODES.state.lock().unwrap().0, 1);
        assert!(
            exited_rx.recv_timeout(Duration::from_millis(50)).is_err(),
            "the exit did not wait for the initialization"
        );
        finish.send(()).unwrap();
        assert_eq!(initializing.join().unwrap(), Some(1));
        assert_eq!(REGISTERED.load(Ordering::SeqCst), 2);
        assert!(exited_rx.recv_timeout(Duration::from_secs(20)).unwrap());
        exiting.join().unwrap();
    }

    /// Once the process is exiting, libheif is not initialized, and no decode
    /// starts.
    #[test]
    fn nothing_initializes_or_decodes_once_exiting() {
        static DECODES: Decodes = Decodes::new();
        assert!(DECODES.exit(Instant::now()));
        let mut ran = false;
        assert!(initialize(&DECODES, || {}, || ran = true).is_none());
        assert!(!ran);
        assert!(DECODES.start().is_none());
    }

    /// A plugin that won't load, as one whose optional library isn't
    /// installed (CI's Arch has no ffmpeg or dav1d), makes heif_init say so,
    /// but libheif is still there: it is not reported missing. With only a
    /// broken plugin where libheif looks, a HEVC decoder that is itself a
    /// plugin (as Debian's) is hidden, so having none is said instead; one
    /// built in (as Arch's) is found. Run in a child process, as libheif is
    /// opened once.
    #[test]
    fn a_plugin_that_wont_load_is_not_libheif_missing() {
        const CHILD: &str = "RAWMAKASE_LIBHEIF_PLUGIN_CHILD";
        if std::env::var_os(CHILD).is_some() {
            let found = available();
            assert!(found.is_ok() || found == Err(NO_HEVC.into()), "{found:?}");
            return;
        }
        if available().is_err() {
            assert!(
                std::env::var_os("RAWMAKASE_REQUIRE_HEIF").is_none(),
                "no libheif"
            );
            return;
        }
        let plugins = tempfile::tempdir().unwrap();
        std::fs::write(plugins.path().join("libheif-broken.so"), b"").unwrap();
        // libtest names a test by its path without the crate name.
        let (_crate, module) = module_path!().split_once("::").unwrap();
        let name = format!("{module}::a_plugin_that_wont_load_is_not_libheif_missing");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", &name])
            .env(CHILD, "1")
            .env("LIBHEIF_PLUGIN_PATH", plugins.path())
            .output()
            .unwrap();
        // libtest exits 0 when `--exact` matches nothing, so a stale name would
        // pass without checking anything. Require that the child ran the test.
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains(" 1 passed;"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// Exiting while a decode runs past [`EXIT_WAIT`] ends the process then,
    /// with status 1, rather than running libheif's destructors under it or
    /// waiting longer. Run in a child process, which exits.
    #[test]
    fn exiting_mid_decode_ends_once_the_wait_is_over() {
        const CHILD: &str = "RAWMAKASE_LIBHEIF_EXIT_CHILD";
        if std::env::var_os(CHILD).is_some() {
            if library().is_ok() {
                std::mem::forget(RUNNING.start());
                std::process::exit(0);
            }
            std::process::exit(2);
        }
        let started = Instant::now();
        let status = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "raster::heic::libheif::tests::exiting_mid_decode_ends_once_the_wait_is_over",
            ])
            .env(CHILD, "1")
            .status()
            .unwrap();
        match status.code() {
            Some(2) => {
                assert!(
                    std::env::var_os("RAWMAKASE_REQUIRE_HEIF").is_none(),
                    "no libheif"
                );
                eprintln!("libheif's exit not tested: {:?}", available());
            }
            code => {
                assert_eq!(code, Some(1));
                let took = started.elapsed();
                assert!(took >= EXIT_WAIT && took < EXIT_WAIT * 3, "{took:?}");
            }
        }
    }
}
