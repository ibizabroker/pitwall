use super::screens::{Overlay, View, machine};

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Nothing,
    Go(View),
    Open(Overlay),
    Back,
    Quit,
    Machine(machine::Msg),
}
