#[cfg(test)]
pub mod testing;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Machine,
    Agents,
    Processes,
    Limits,
    Activity,
}

impl View {
    pub const ALL: [(View, &'static str); 5] = [
        (View::Machine, "Machine"),
        (View::Agents, "Agents"),
        (View::Processes, "Processes"),
        (View::Limits, "Limits"),
        (View::Activity, "Activity"),
    ];
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Overlay {
    Settings,
}
