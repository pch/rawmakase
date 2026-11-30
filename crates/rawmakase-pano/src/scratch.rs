//! Where the stitch keeps its decoded frames while it renders: one file of
//! half-precision camera RGB, a frame after another, row by row, so the
//! stitch holds only the part of a frame a band needs. On Unix the file is
//! unlinked as soon as it is created, so it never outlives the process,
//! even when quitting leaves a stitch's thread running past the exit
//! deadline; elsewhere it is removed when the store is dropped, whether the
//! stitch succeeded, failed, was cancelled or panicked.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// Bytes a pixel takes: three half-precision samples.
const PIXEL: u64 = 6;

pub(crate) struct Scratch {
    path: PathBuf,
    file: Mutex<File>,
    /// Each frame's offset in the file and its size as decoded.
    frames: Vec<(u64, [u32; 2])>,
    end: u64,
}

impl Scratch {
    /// A new, empty store in `dir`.
    pub(crate) fn create(dir: &Path) -> std::io::Result<Self> {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.subsec_nanos());
        let path = dir.join(format!(
            "rawmakase-panorama-{}-{nanos}.partial",
            std::process::id()
        ));
        let mut options = File::options();
        options.read(true).write(true).create_new(true);
        // The decoded photos are the user's: readable by them alone.
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
        let file = options.open(&path)?;
        // The open handle keeps the data until it is closed. Should removing
        // the name fail, `Drop` tries again.
        #[cfg(unix)]
        let _ = std::fs::remove_file(&path);
        Ok(Self {
            path,
            file: Mutex::new(file),
            frames: Vec::new(),
            end: 0,
        })
    }

    /// Adds a `width` × `height` frame; its index.
    pub(crate) fn add(
        &mut self,
        width: u32,
        height: u32,
        pixels: &[[f32; 3]],
    ) -> std::io::Result<usize> {
        let mut file = self
            .file
            .lock()
            .map_err(|_| std::io::Error::other("scratch poisoned"))?;
        file.seek(SeekFrom::Start(self.end))?;
        let mut writer = std::io::BufWriter::with_capacity(1 << 20, &mut *file);
        for row in pixels.chunks(width.max(1) as usize) {
            let bytes: Vec<u8> = row
                .iter()
                .flat_map(|p| p.iter().flat_map(|v| half::f16::from_f32(*v).to_le_bytes()))
                .collect();
            writer.write_all(&bytes)?;
        }
        writer.flush()?;
        drop(writer);
        drop(file);
        self.frames.push((self.end, [width, height]));
        self.end += u64::from(width) * u64::from(height) * PIXEL;
        Ok(self.frames.len() - 1)
    }

    pub(crate) fn size(&self, frame: usize) -> [u32; 2] {
        self.frames[frame].1
    }

    /// The `w` × `h` pixels of `frame` from `(x, y)`.
    pub(crate) fn read(
        &self,
        frame: usize,
        x: u32,
        y: u32,
        w: u32,
        h: u32,
    ) -> std::io::Result<Vec<[f32; 3]>> {
        let (offset, [width, _]) = self.frames[frame];
        let mut out = Vec::with_capacity((w * h) as usize);
        let mut row = vec![0u8; w as usize * PIXEL as usize];
        let mut file = self
            .file
            .lock()
            .map_err(|_| std::io::Error::other("scratch poisoned"))?;
        for r in y..y + h {
            let at = offset + (u64::from(r) * u64::from(width) + u64::from(x)) * PIXEL;
            file.seek(SeekFrom::Start(at))?;
            file.read_exact(&mut row)?;
            out.extend(row.as_chunks::<6>().0.iter().map(|p| {
                std::array::from_fn(|c| half::f16::from_le_bytes([p[2 * c], p[2 * c + 1]]).to_f32())
            }));
        }
        Ok(out)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// One frame of a [`Scratch`], as the renderer reads it.
pub(crate) struct Frame<'a> {
    pub(crate) scratch: &'a Scratch,
    pub(crate) index: usize,
}

impl crate::render::Source for Frame<'_> {
    fn size(&self) -> [u32; 2] {
        self.scratch.size(self.index)
    }

    fn read(&self, x: u32, y: u32, w: u32, h: u32) -> std::io::Result<Vec<[f32; 3]>> {
        self.scratch.read(self.index, x, y, w, h)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_read_back_and_the_file_goes() {
        let dir = std::env::temp_dir();
        let mut scratch = Scratch::create(&dir).unwrap();
        let path = scratch.path.clone();
        let a: Vec<[f32; 3]> = (0..12).map(|i| [i as f32, 0.5, 1.]).collect();
        let b: Vec<[f32; 3]> = (0..6).map(|i| [0.25, i as f32, 2.]).collect();
        assert_eq!(scratch.add(4, 3, &a).unwrap(), 0);
        assert_eq!(scratch.add(3, 2, &b).unwrap(), 1);
        assert_eq!(
            scratch.read(0, 1, 1, 2, 2).unwrap(),
            vec![a[5], a[6], a[9], a[10]]
        );
        assert_eq!(scratch.read(1, 0, 1, 3, 1).unwrap(), b[3..6].to_vec());
        // Unlinked at once on Unix, so a process that exits without dropping
        // it leaves nothing behind.
        assert_eq!(path.exists(), cfg!(not(unix)));
        drop(scratch);
        assert!(!path.exists());
    }
}
