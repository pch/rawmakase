//! The bundled S3 extension (`rawmakase.s3`): an export destination that puts
//! each exported file into a bucket of S3-compatible storage.
//!
//! [`target`] turns the extension's settings and an export's options into
//! where its files go, [`upload`] puts one file there, and [`delivery`] runs
//! an export's uploads in the background and says how each went. Talking S3
//! is [`rawmakase_s3`]'s.
#![forbid(unsafe_code)]
mod delivery;
mod target;
#[cfg(test)]
mod tests;
mod upload;

/// The program's extension.
pub fn extension() -> rawmakase_extension::Extension {
    target::SLOTS
        .into_iter()
        .fold(rawmakase_extension::Extension::new(), |extension, slot| {
            let id = format!("bucket{slot}");
            extension.export_destination(&id, delivery::Destination::new(slot))
        })
}
