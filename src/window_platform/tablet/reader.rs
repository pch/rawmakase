//! Read the shared Wayland socket. Only the editor thread dispatches its queues.

use eframe::egui;
use std::{
    io::{self, Read, Write},
    net::Shutdown,
    os::{fd::AsRawFd, unix::net::UnixStream},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread::{self, JoinHandle},
};
use wayland_client::{Connection, backend::WaylandError};

pub(super) struct Reader {
    control: UnixStream,
    wake: Arc<Wake>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Default)]
struct Wake {
    pending: AtomicBool,
    failed: AtomicBool,
}

impl Reader {
    pub(super) fn start(connection: Connection, ctx: egui::Context) -> io::Result<Self> {
        let (control, signal) = UnixStream::pair()?;
        let wake = Arc::new(Wake::default());
        let worker_wake = wake.clone();
        let worker = thread::Builder::new()
            .name("Wayland tablet".into())
            .spawn(move || {
                if read_socket(&connection, signal, &worker_wake, &ctx).is_err() {
                    worker_wake.failed.store(true, Ordering::Release);
                    ctx.request_repaint_of(egui::ViewportId::ROOT);
                }
            })?;
        Ok(Self {
            control,
            wake,
            worker: Some(worker),
        })
    }

    pub(super) fn pending(&self) -> bool {
        self.worker.is_some() && self.wake.pending.load(Ordering::Acquire)
    }

    pub(super) fn failed(&self) -> bool {
        self.worker.is_some() && self.wake.failed.load(Ordering::Acquire)
    }

    pub(super) fn dispatched(&mut self) -> io::Result<()> {
        // Only one acknowledgement can be outstanding: the reader waits for
        // this byte before preparing another read or requesting a repaint.
        self.wake.pending.store(false, Ordering::Release);
        self.control.write_all(&[0])
    }

    pub(super) fn stop(&mut self) {
        if let Some(worker) = self.worker.take() {
            // EOF interrupts both poll and the wait for an acknowledgement.
            let _ = self.control.shutdown(Shutdown::Both);
            let _ = worker.join();
        }
    }
}

impl Drop for Reader {
    fn drop(&mut self) {
        // The display is borrowed from winit. Even an exit that bypasses
        // on_exit must end the reader before releasing the display.
        self.stop();
    }
}

fn read_socket(
    connection: &Connection,
    mut signal: UnixStream,
    wake: &Wake,
    ctx: &egui::Context,
) -> Result<(), WaylandError> {
    loop {
        let Some(read) = connection.prepare_read() else {
            // Our libwayland queue has pending events. Leave them for the UI
            // thread and wait without holding any Wayland read guard.
            wake.pending.store(true, Ordering::Release);
            ctx.request_repaint_of(egui::ViewportId::ROOT);
            match signal.read_exact(&mut [0]) {
                Ok(()) => continue,
                Err(error) if error.kind() == io::ErrorKind::UnexpectedEof => return Ok(()),
                Err(error) => return Err(WaylandError::Io(error)),
            }
        };
        let mut descriptors = [
            libc::pollfd {
                fd: signal.as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
            libc::pollfd {
                fd: read.connection_fd().as_raw_fd(),
                events: libc::POLLIN,
                revents: 0,
            },
        ];
        // SAFETY: Both descriptors stay open for the call, and the array
        // holds exactly the number of entries passed to poll.
        if unsafe { libc::poll(descriptors.as_mut_ptr(), descriptors.len() as _, -1) } < 0 {
            let error = io::Error::last_os_error();
            if error.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(WaylandError::Io(error));
        }
        if descriptors[0].revents != 0 {
            return Ok(());
        }
        // Dispatching here could look up proxy data for a winit-owned surface
        // while winit destroys it. Only read the bytes into libwayland's queues.
        match read.read_without_dispatch() {
            Ok(()) => (),
            Err(WaylandError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => (),
            Err(error) => return Err(error),
        }
    }
}
