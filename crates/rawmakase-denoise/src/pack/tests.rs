use super::*;
use rawmakase_model::storage::pinned::{RECEIPT, receipt};

/// AI Denoise's model is installed only with its licence and credit beside it: a
/// folder without `LICENSE` or `NOTICE`, receipt or not, is not an install.
#[test]
fn the_denoiser_needs_its_licence_and_notice() {
    let dir = tempfile::tempdir().unwrap();
    for file in files() {
        std::fs::File::create(dir.path().join(file.name))
            .unwrap()
            .set_len(file.size_bytes)
            .unwrap();
    }
    std::fs::write(dir.path().join(RECEIPT), receipt(&files())).unwrap();
    assert!(is_installed_in(dir.path()));
    for name in ["LICENSE", "NOTICE"] {
        let path = dir.path().join(name);
        let kept = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        assert!(!is_installed_in(dir.path()), "{name}");
        std::fs::write(&path, kept).unwrap();
    }
    assert!(receipt(&files()).contains(" LICENSE\n"));
    assert!(receipt(&files()).contains(" NOTICE\n"));
}

/// Its own folder in the local data folder's `models`, named for the model and
/// its version, where earlier releases installed it, beside the selection
/// models.
#[test]
fn the_pack_is_kept_where_earlier_releases_installed_it() {
    assert_eq!(
        dir(Path::new("/local")),
        Path::new("/local/models").join(format!(
            "{}-v{}",
            rawmakase_inference::RAWNIND.id,
            rawmakase_inference::RAWNIND.version
        ))
    );
}
