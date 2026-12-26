pub mod actions;
pub mod cost;
pub mod graphics;
pub mod history;
pub mod link;
pub mod pace;
pub mod screens;
pub mod shell;
pub mod ui;

pub use history::History;

#[derive(Clone, Debug, PartialEq)]
pub enum Flow {
    Continue,
    Quit,
}
