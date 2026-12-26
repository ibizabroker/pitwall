mod cards;
mod page;
#[cfg(test)]
mod tests;

pub use self::page::{Msg, State, demand, draw, update};
