//! The bundled S3 extension's program, which the app starts with its channel
//! attached.
#![forbid(unsafe_code)]
fn main() -> std::process::ExitCode {
    match rawmakase_s3_upload::extension().run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("rawmakase-s3-upload: {e}");
            std::process::ExitCode::FAILURE
        }
    }
}
