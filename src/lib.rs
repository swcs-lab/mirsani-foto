// Win32 FFI wrappers mark whole helpers `unsafe`; keep their inner calls under
// that caller contract instead of repeating unsafe blocks in every wrapper.
#![allow(unsafe_op_in_unsafe_fn)]

pub mod decode_worker;
pub mod image;
pub mod model;
pub mod monitor;
pub mod pipeline;
pub mod render;
pub mod settings;
pub mod transition;
pub mod ui;
pub mod viewer;
