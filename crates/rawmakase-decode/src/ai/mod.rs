//! What AI Denoise and AI Upscale need from decoding, with no model knowledge:
//! - AI Denoise: the visible mosaic packed as the model reads it and the result
//!   assembled back ([`denoise`]), and its disk cache ([`cache`]).
//! - AI Upscale: domain-accurate companding/pseudo-scene transforms, 2× `CameraImage`
//!   assembly and [`upscale::UpscaleBase`] ([`upscale`]), and its banded disk cache
//!   ([`upscale_cache`]).
pub mod cache;
pub mod denoise;
pub mod upscale;
pub mod upscale_cache;

/// AI Denoise's failure as an export or a render reports it: "AI Denoise: "
/// and the whole chain, in one message ([`Failed`]), with the run's error kept
/// for a caller that asks what kind of failure it was. A run that was
/// cancelled stays the [`rawmakase_cancel::Cancelled`] it returned, so its
/// caller still sees a cancellation and not a failure.
pub fn failed(error: anyhow::Error) -> anyhow::Error {
    if error.chain().any(|c| c.is::<rawmakase_cancel::Cancelled>()) {
        error
    } else {
        anyhow::Error::new(Failed(error))
    }
}

/// AI Denoise's failure ([`failed`]): it prints as one message, "AI Denoise: "
/// and the run's whole chain, and has no cause after it, so a chain printed
/// with `{:#}` reads the same. The run's error, whose causes say what kind of
/// failure it was (a file changed, no model), is [`Failed::run`].
pub struct Failed(anyhow::Error);

impl Failed {
    /// The run's error, with its typed causes.
    pub fn run(&self) -> &anyhow::Error {
        &self.0
    }
}

impl std::fmt::Display for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AI Denoise: {:#}", self.0)
    }
}

impl std::fmt::Debug for Failed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Failed({:?})", self.to_string())
    }
}

impl std::error::Error for Failed {}

#[cfg(test)]
mod tests {
    #[test]
    fn a_failure_is_one_message_and_a_cancellation_stays_one() {
        let e = super::failed(anyhow::anyhow!("no model").context("Loading"));
        assert_eq!(e.to_string(), "AI Denoise: Loading: no model");
        assert_eq!(format!("{e:#}"), "AI Denoise: Loading: no model");
        let run = e.downcast_ref::<super::Failed>().unwrap().run();
        assert_eq!(run.root_cause().to_string(), "no model");
        let cancelled = anyhow::Error::new(rawmakase_cancel::Cancelled::new("Export cancelled"));
        let e = super::failed(cancelled);
        assert!(e.is::<rawmakase_cancel::Cancelled>());
        assert_eq!(e.to_string(), "Export cancelled");
    }
}
