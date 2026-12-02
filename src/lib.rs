//! Namelia — fully local AI auto-naming & natural-language search for images and videos
//! (macOS & Windows). The d1 decision models run through llama.cpp.
pub mod cli;
pub mod config;
pub mod convert;
pub mod core;
pub mod daemon;
pub mod db;
pub mod document;
pub mod fsutil;
pub mod imaging;
pub mod media;
pub mod model;
pub mod namer;
pub mod ocr;
pub mod platform;
pub mod search;
pub mod sft;
pub mod update;
pub mod video;
#[cfg(feature = "gui")]
pub mod gui;
#[cfg(all(feature = "tray", target_os = "macos"))]
pub mod tray;
