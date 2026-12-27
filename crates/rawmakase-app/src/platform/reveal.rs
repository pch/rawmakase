//! Showing a file in the system file manager.
use anyhow::Result;
use std::path::Path;
use std::process::Command;

/// The platform's own name for the action, e.g. "Reveal in Finder".
pub const LABEL: &str = if cfg!(target_os = "macos") {
    "Reveal in Finder"
} else if cfg!(windows) {
    "Show in Explorer"
} else {
    "Show in File Manager"
};

/// The platform's file manager, by name: "Finder".
pub const MANAGER: &str = if cfg!(target_os = "macos") {
    "Finder"
} else if cfg!(windows) {
    "Explorer"
} else {
    "your file manager"
};

/// Opens the file manager with `path` selected. On Linux this asks the
/// desktop's FileManager1 service to select the file and falls back to
/// opening the containing folder.
pub fn reveal(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        Command::new("open").arg("-R").arg(path).spawn()?;
    }
    #[cfg(windows)]
    {
        windows_command(path)?.spawn()?;
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        use anyhow::Context as _;
        let uri = file_uri(path);
        // Waits for the reply, so a session without a file manager on the bus
        // fails here and falls back; a second at most, as this runs on the UI
        // thread.
        let selected = Command::new("dbus-send")
            .args([
                "--session",
                "--print-reply",
                "--reply-timeout=1000",
                "--dest=org.freedesktop.FileManager1",
                "--type=method_call",
                "/org/freedesktop/FileManager1",
                "org.freedesktop.FileManager1.ShowItems",
            ])
            .arg(format!("array:string:{uri}"))
            .arg("string:")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !selected {
            let folder = path.parent().context("File has no containing folder")?;
            Command::new("xdg-open").arg(folder).spawn()?;
        }
    }
    Ok(())
}

/// Builds the `explorer.exe` command that opens `path`'s folder with `path`
/// selected.
///
/// Catalog paths are stored canonicalized, which on Windows carries a `\\?\`
/// (or `\\?\UNC\`) verbatim prefix that Explorer rejects by falling back to
/// Documents. Passing `/select,` and the path via [`Command::arg`] also breaks
/// on spaces (quoting the whole argument hides the `/select,` switch) or commas
/// (Explorer splits unquoted commas), so the command uses `raw_arg` with only
/// the plain path quoted.
#[cfg(windows)]
fn windows_command(path: &Path) -> Result<Command> {
    use std::os::windows::process::CommandExt as _;
    let mut command = Command::new("explorer.exe");
    command.raw_arg(windows_select_arg(path)?);
    Ok(command)
}

/// Formats `path` into the raw `/select,…` argument for `explorer.exe`.
#[cfg(windows)]
fn windows_select_arg(path: &Path) -> Result<std::ffi::OsString> {
    use std::os::windows::ffi::{OsStrExt as _, OsStringExt as _};

    // `std::path::absolute` leaves `\\?\` verbatim paths untouched while
    // resolving relative paths and `.`/`..` segments on non-verbatim paths
    // (which Explorer's `/select,` does not reliably normalize).
    let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
    let plain = super::volume::plain(&absolute);
    let wide: Vec<u16> = plain.as_os_str().encode_wide().collect();
    let arg = windows_select_arg_from_wide(&wide)?;
    Ok(std::ffi::OsString::from_wide(&arg))
}

/// Formats a plain Windows UTF-16 path into an `explorer.exe` `/select,…` raw
/// argument, normalizing `/` to `\` and rejecting characters that could break
/// out of quotes or corrupt the command line.
#[cfg(any(windows, test))]
fn windows_select_arg_from_wide(units: &[u16]) -> Result<Vec<u16>> {
    anyhow::ensure!(
        !units.iter().any(|&u| {
            u == 0 || u == u16::from(b'"') || u == u16::from(b'\r') || u == u16::from(b'\n')
        }),
        "Path contains characters Explorer cannot parse"
    );

    let slash = u16::from(b'/');
    let backslash = u16::from(b'\\');
    let mut norm: Vec<u16> = units
        .iter()
        .map(|&u| if u == slash { backslash } else { u })
        .collect();

    // A drive root (`C:\`) must keep its trailing backslash (without it `C:`
    // means the drive's current directory) and stay unquoted so it never ends
    // in `\"`. Drive roots contain only ASCII `<letter>:\`.
    let is_drive_root = norm.len() >= 3
        && u8::try_from(norm[0]).is_ok_and(|b| b.is_ascii_alphabetic())
        && norm[1] == u16::from(b':')
        && norm[2..].iter().all(|&u| u == backslash);
    if is_drive_root {
        norm.truncate(3);
        let mut arg: Vec<u16> = "/select,".encode_utf16().collect();
        arg.extend_from_slice(&norm);
        return Ok(arg);
    }

    while norm.last() == Some(&backslash) {
        norm.pop();
    }
    anyhow::ensure!(!norm.is_empty(), "Path is empty");

    let mut arg: Vec<u16> = "/select,\"".encode_utf16().collect();
    arg.extend_from_slice(&norm);
    arg.push(u16::from(b'"'));
    Ok(arg)
}

/// `path` as a file URI with every byte but unreserved ones and `/`
/// percent-encoded, so a comma (dbus-send's array separator) or a space can't
/// split or end it.
#[cfg(any(not(any(target_os = "macos", windows)), test))]
fn file_uri(path: &Path) -> String {
    use std::fmt::Write;
    let mut uri = String::from("file://");
    for &b in path.as_os_str().as_encoded_bytes() {
        if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
            uri.push(b as char);
        } else {
            let _ = write!(uri, "%{b:02X}");
        }
    }
    uri
}

#[cfg(test)]
mod tests {
    fn select_arg(path: &str) -> anyhow::Result<String> {
        let wide: Vec<u16> = path.encode_utf16().collect();
        let out = super::windows_select_arg_from_wide(&wide)?;
        Ok(String::from_utf16(&out).unwrap())
    }

    #[test]
    fn file_uris_escape_what_dbus_send_would_split() {
        assert_eq!(
            super::file_uri(std::path::Path::new("/photos/a,b c.jpg")),
            "file:///photos/a%2Cb%20c.jpg"
        );
    }

    #[test]
    fn windows_select_arg_quotes_only_the_path_for_spaces_and_commas() {
        assert_eq!(
            select_arg(r"C:\Users\Alice\My Photos\a,b.dng").unwrap(),
            r#"/select,"C:\Users\Alice\My Photos\a,b.dng""#
        );
        assert_eq!(
            select_arg(r"\\nas\my photos\2026,trip\img.dng").unwrap(),
            r#"/select,"\\nas\my photos\2026,trip\img.dng""#
        );
        assert_eq!(
            select_arg(r"D:\A & B\50%=ok; café\img.dng").unwrap(),
            r#"/select,"D:\A & B\50%=ok; café\img.dng""#
        );
    }

    #[test]
    fn windows_select_arg_normalizes_separators_and_trailing_backslashes() {
        assert_eq!(
            select_arg("C:/Users/Alice/Pictures/IMG_0001.DNG").unwrap(),
            r#"/select,"C:\Users\Alice\Pictures\IMG_0001.DNG""#
        );
        assert_eq!(
            select_arg(r"C:\Users\Alice\Pictures\").unwrap(),
            r#"/select,"C:\Users\Alice\Pictures""#
        );
        assert_eq!(
            select_arg(r"\\nas\my photos\").unwrap(),
            r#"/select,"\\nas\my photos""#
        );
        // A drive root keeps its backslash and stays unquoted so it never ends with `\"`.
        assert_eq!(select_arg(r"D:\").unwrap(), r"/select,D:\");
        assert_eq!(select_arg(r"d:\\\").unwrap(), r"/select,d:\");
    }

    #[test]
    fn windows_select_arg_preserves_lone_utf16_surrogates() {
        let mut input: Vec<u16> = r"C:\Photos\".encode_utf16().collect();
        input.push(0xD800);
        let out = super::windows_select_arg_from_wide(&input).unwrap();
        let mut expected: Vec<u16> = r#"/select,"C:\Photos\"#.encode_utf16().collect();
        expected.push(0xD800);
        expected.push(u16::from(b'"'));
        assert_eq!(out, expected);
    }

    #[test]
    fn windows_select_arg_rejects_empty_and_unsafe_paths() {
        assert!(select_arg("").is_err());
        assert!(select_arg(r"\").is_err());
        assert!(select_arg(r#"C:\bad"path\a.dng"#).is_err());
        assert!(select_arg("C:\\bad\0path\\a.dng").is_err());
        assert!(select_arg("C:\\bad\npath\\a.dng").is_err());
        assert!(select_arg("C:\\bad\rpath\\a.dng").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn windows_command_strips_verbatim_prefixes_from_canonical_paths() {
        use std::ffi::OsStr;
        use std::path::Path;

        assert_eq!(
            super::windows_select_arg(Path::new(r"\\?\C:\Users\Alice\My Photos\a,b.dng")).unwrap(),
            OsStr::new(r#"/select,"C:\Users\Alice\My Photos\a,b.dng""#)
        );
        assert_eq!(
            super::windows_select_arg(Path::new(r"\\?\UNC\nas\my photos\a,b.dng")).unwrap(),
            OsStr::new(r#"/select,"\\nas\my photos\a,b.dng""#)
        );
        assert_eq!(
            super::windows_select_arg(Path::new(r"\\?\D:\")).unwrap(),
            OsStr::new(r"/select,D:\")
        );
        assert_eq!(
            super::windows_select_arg(Path::new(r"\\?\UNC\nas\my photos\")).unwrap(),
            OsStr::new(r#"/select,"\\nas\my photos""#)
        );
        assert_eq!(
            super::windows_select_arg(Path::new(r"C:\Users\Alice\foo\..\bar.dng")).unwrap(),
            OsStr::new(r#"/select,"C:\Users\Alice\bar.dng""#)
        );
        assert_eq!(
            super::windows_select_arg(Path::new(r"C:\Users\..")).unwrap(),
            OsStr::new(r"/select,C:\")
        );

        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("IMG_0001.DNG");
        std::fs::write(&file, b"dng").unwrap();
        let canonical = file.canonicalize().unwrap();
        assert!(canonical.to_string_lossy().starts_with(r"\\?\"));

        let command = super::windows_command(&canonical).unwrap();
        assert_eq!(command.get_program(), OsStr::new("explorer.exe"));
        let args: Vec<&OsStr> = command.get_args().collect();
        let plain = super::super::volume::plain(&canonical);
        let expected = format!(r#"/select,"{}""#, plain.display());
        assert_eq!(args, [OsStr::new(&expected)]);
    }
}
