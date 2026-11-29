//! Loads a real ONNX Runtime library after one that doesn't load. Ignored by
//! default: set `RAWMAKASE_ORT_LIB` to an ONNX Runtime library. Its own test
//! binary, so no other test has loaded a runtime in the process first.
use rawmakase_inference::runtime::{load_runtime, loaded_runtime};
use std::path::PathBuf;

/// An old or foreign copy found first, here a file that isn't a library at
/// all, gives way to the next one, which is loaded and recorded; then a
/// load with none to try says so rather than naming the loaded one.
#[test]
#[ignore = "needs RAWMAKASE_ORT_LIB"]
fn a_runtime_that_does_not_load_gives_way_to_a_real_one() {
    let real = PathBuf::from(std::env::var_os("RAWMAKASE_ORT_LIB").expect("RAWMAKASE_ORT_LIB"));
    let dir = tempfile::tempdir().unwrap();
    let broken = dir
        .path()
        .join(rawmakase_inference::runtime::runtime_file_names()[0]);
    std::fs::write(&broken, b"not a library").unwrap();
    load_runtime(&[broken, real.clone()]).unwrap();
    assert_eq!(loaded_runtime(), Some(real));
    // Once one has loaded, a load with none to try still says none was given.
    let Err(why) = load_runtime(&[]) else {
        panic!("an empty list was given the loaded runtime")
    };
    assert!(
        why.to_string()
            .contains("no ONNX Runtime library was given or found"),
        "{why}"
    );
}
