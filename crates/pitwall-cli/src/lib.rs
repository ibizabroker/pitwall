extern crate self as pitwall_cli;

pub mod clock;
pub mod config;
pub mod tui;

pub type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
