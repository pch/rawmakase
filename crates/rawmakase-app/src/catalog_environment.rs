//! Catalog-layer environment handles shared by the desktop app and desktop
//! catalog CLI subcommands: opening catalogs on this computer ([`catalogs`])
//! and opening the shared Library preview cache ([`previews`]).
//!
//! Kept separate from [`crate::environment`] so catalog-free headless commands
//! (`render`, `render-batch`, `thumbnail`, `denoise`) never link
//! `rawmakase-catalog`.

/// The Library's preview cache, `previews.sqlite3` in the data folder, made
/// once: every connection the app opens comes from it, so the thumbnail
/// budget Preferences set holds for them all.
pub fn previews() -> &'static crate::catalog::preview_cache::Previews {
    static PREVIEWS: std::sync::OnceLock<crate::catalog::preview_cache::Previews> =
        std::sync::OnceLock::new();
    PREVIEWS.get_or_init(|| {
        crate::catalog::preview_cache::Previews::new(
            crate::environment::data_dir().join("previews.sqlite3"),
        )
    })
}

/// What the app and the command line open catalogs with, made once: this
/// computer, by the id kept in its own data folder and the name its system
/// shows; the folders file operations never touch (the data folders and the
/// freedesktop Trash); the data folder, where older releases kept the edits
/// they couldn't save beside a photo; and the RAW decoders' readers of a
/// photo's camera EXIF and a RAW's own XMP, which every photo added gets. A
/// test build opens every catalog on a computer named for tests, as the
/// catalog's tests do, with the same readers.
pub fn catalogs() -> &'static crate::catalog::Opener {
    static OPENER: std::sync::OnceLock<crate::catalog::Opener> = std::sync::OnceLock::new();
    OPENER.get_or_init(opener)
}

#[cfg(any(test, feature = "test-support"))]
fn opener() -> crate::catalog::Opener {
    crate::catalog::Opener {
        readers: Some(readers()),
        ..crate::catalog::Opener::for_tests()
    }
}

/// The RAW decoders' readers of what a catalog can't read from every photo.
fn readers() -> crate::catalog::FileReaders {
    crate::catalog::FileReaders {
        camera_exif: crate::photo::camera_exif,
        raw_xmp: crate::photo::raw_xmp,
    }
}

#[cfg(not(any(test, feature = "test-support")))]
fn opener() -> crate::catalog::Opener {
    use crate::catalog::Opener;
    use crate::catalog::locations::Computer;
    use std::path::PathBuf;
    let name = computer_name();
    let local = crate::environment::local_data_dir();
    let computer = Computer::load_from(&local, name.clone()).unwrap_or_else(|_| {
        // Without a writable data folder, the name is the most stable id left.
        Computer {
            id: format!("host:{name}"),
            name,
        }
    });
    let data = crate::environment::data_dir();
    let trash = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))
        .map(|d| d.join("Trash"));
    Opener {
        computer,
        own: vec![data.clone(), local],
        trash: trash.into_iter().collect(),
        legacy_edits: Some(data),
        readers: Some(readers()),
    }
}

/// The computer's name as its system shows it, for labels only.
#[cfg(not(any(test, feature = "test-support")))]
fn computer_name() -> String {
    let run = |program: &str, args: &[&str]| {
        std::process::Command::new(program)
            .args(args)
            .output()
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
    };
    std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| {
            cfg!(target_os = "macos")
                .then(|| run("scutil", &["--get", "ComputerName"]))
                .flatten()
        })
        .or_else(|| {
            std::fs::read_to_string("/etc/hostname")
                .ok()
                .map(|s| s.trim().to_string())
        })
        .or_else(|| run("hostname", &[]))
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "This computer".into())
}
