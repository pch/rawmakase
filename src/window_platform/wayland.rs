use wayland_client::{Connection, Proxy, protocol::wl_surface::WlSurface};
use winit::raw_window_handle::{
    HasDisplayHandle, HasWindowHandle, RawDisplayHandle, RawWindowHandle,
};

/// A guest on winit's connection. Its consumers must be dropped before winit.
///
/// # Safety
///
/// The display must stay live until the guest and its derived objects are dropped.
pub(super) unsafe fn window_surface(
    window: &(impl HasDisplayHandle + HasWindowHandle),
) -> Option<(Connection, WlSurface)> {
    let RawDisplayHandle::Wayland(display) = window.display_handle().ok()?.as_raw() else {
        return None;
    };
    let RawWindowHandle::Wayland(handle) = window.window_handle().ok()?.as_raw() else {
        return None;
    };
    // SAFETY: The app drops the guest before winit's event loop. The guest
    // never closes the display. The surface belongs to the same connection.
    let backend = unsafe {
        wayland_backend::client::Backend::from_foreign_display(display.display.as_ptr().cast())
    };
    let connection = Connection::from_backend(backend);
    let id = unsafe {
        wayland_backend::client::ObjectId::from_ptr(
            WlSurface::interface(),
            handle.surface.as_ptr().cast(),
        )
    }
    .ok()?;
    let surface = WlSurface::from_id(&connection, id).ok()?;
    Some((connection, surface))
}
