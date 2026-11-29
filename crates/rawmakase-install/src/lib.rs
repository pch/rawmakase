//! What RAWmakase fetches when the user asks, checked and put in place in a
//! folder its caller names: model packs ([`models`]), checked against the
//! digests a release pins, and Lensfun's lens database ([`lensfun`]), over
//! HTTPS alone. Nothing here is fetched unasked, and nothing is read from the
//! environment.
#![forbid(unsafe_code)]

pub mod lensfun;
pub mod models;
