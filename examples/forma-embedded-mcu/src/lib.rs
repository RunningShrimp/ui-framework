//! `no_std` library root exporting the baked `HMI_CJK_16` font and SPI panel protocol sinks.
#![no_std]
#![forbid(unsafe_code)]

extern crate alloc;

// `generated_font.rs` is emitted by `forma bake-font` with crate-root `#![no_std]` and pre-1.99 `% 2 == 0` style.
#[allow(unused_attributes, clippy::manual_is_multiple_of)]
mod generated_font;

pub use generated_font::*;
pub mod spi_panel;
