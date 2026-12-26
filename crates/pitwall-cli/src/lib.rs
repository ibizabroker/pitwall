pub mod clock;
pub mod config;

pub type Result<T = ()> = std::result::Result<T, Box<dyn std::error::Error>>;
