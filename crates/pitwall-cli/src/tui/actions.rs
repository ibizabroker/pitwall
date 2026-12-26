use super::screens::{Overlay, View};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Go(View),
    Open(Overlay),
    Back,
    Quit,
}
