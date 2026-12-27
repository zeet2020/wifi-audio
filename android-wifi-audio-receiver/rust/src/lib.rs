//! Receives RTP L16 (48 kHz stereo) and plays it. `jitter` and `effects` are plain
//! Rust, tested on the host with `cargo test`; `android` is the AAudio + JNI glue.
#![cfg_attr(not(target_os = "android"), allow(dead_code))]

#[cfg(target_os = "android")]
mod android;
mod effects;
mod jitter;
