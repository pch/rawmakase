use super::*;
use rawmakase_pack::{RECEIPT, receipt};

/// The pack is installed only with both models and both licences beside them, and
/// the receipt naming exactly those.
#[test]
fn the_pack_needs_both_models_and_their_licences() {
    let dir = tempfile::tempdir().unwrap();
    assert!(!is_installed_in(dir.path()));
    for file in files() {
        std::fs::File::create(dir.path().join(file.name))
            .unwrap()
            .set_len(file.size_bytes)
            .unwrap();
    }
    assert!(!is_installed_in(dir.path()), "without a receipt");
    std::fs::write(dir.path().join(RECEIPT), receipt(&files())).unwrap();
    assert!(is_installed_in(dir.path()));
    for file in files() {
        let path = dir.path().join(file.name);
        std::fs::remove_file(&path).unwrap();
        assert!(!is_installed_in(dir.path()), "{}", file.name);
        std::fs::File::create(&path)
            .unwrap()
            .set_len(file.size_bytes)
            .unwrap();
    }
    assert_eq!(bytes(), 232_589 + 1_085 + 38_696_353 + 11_358);
}

/// Its own folder in the local data folder's `models`, named for the pair and its
/// version.
#[test]
fn the_pack_is_kept_in_the_models_folder() {
    assert_eq!(
        dir(Path::new("/local")),
        Path::new("/local/models/yunet-2023mar-sface-2021dec-v1")
    );
}
