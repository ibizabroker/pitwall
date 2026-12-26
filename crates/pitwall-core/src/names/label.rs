use std::borrow::Cow;

use super::{ProcessKind, program_name};
use crate::snapshot::Process;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessLabel {
    title: Cow<'static, str>,
    detail: Option<String>,
    about: Option<&'static str>,
    kind: ProcessKind,
}

impl ProcessLabel {
    pub fn title(&self) -> &str {
        &self.title
    }

    pub fn into_title(self) -> Cow<'static, str> {
        self.title
    }

    pub fn detail(&self) -> Option<&str> {
        self.detail.as_deref()
    }

    pub fn about(&self) -> Option<&'static str> {
        self.about
    }

    pub fn kind(&self) -> ProcessKind {
        self.kind
    }
}

pub(super) struct Program(String);

impl Program {
    pub fn of(process: &Process) -> Self {
        Self(program_name(&process.exe))
    }

    pub fn own(&self) -> Own<'_> {
        Own(&self.0)
    }
}

#[derive(Clone, Copy)]
pub(super) struct Own<'n>(&'n str);

impl<'n> Own<'n> {
    pub fn as_str(self) -> &'n str {
        self.0
    }

    pub fn part(self, cut: impl for<'a> Fn(&'a str) -> Option<&'a str>) -> Option<Self> {
        cut(self.0).map(Self)
    }
}

#[derive(Clone, Copy)]
pub(super) enum Text<'n> {
    Fixed([&'static str; 3]),
    Own(Own<'n>),
}

impl From<&'static str> for Text<'_> {
    fn from(word: &'static str) -> Self {
        Self::Fixed([word, "", ""])
    }
}

impl Text<'_> {
    pub fn show(self) -> Cow<'static, str> {
        match self {
            Self::Fixed([word, "", ""]) => Cow::Borrowed(word),
            Self::Fixed(words) => Cow::Owned(words.concat()),
            Self::Own(Own(name)) => Cow::Owned(name.to_string()),
        }
    }
}

#[derive(Clone, Copy)]
pub(super) struct Label<'n> {
    pub title: Text<'n>,
    pub detail: Option<Text<'n>>,
    pub about: Option<&'static str>,
    pub kind: ProcessKind,
}

impl<'n> Label<'n> {
    pub fn new(kind: ProcessKind, title: impl Into<Text<'n>>) -> Self {
        Self {
            title: title.into(),
            detail: None,
            about: None,
            kind,
        }
    }

    pub fn detail(self, detail: impl Into<Text<'n>>) -> Self {
        let detail = Some(detail.into());
        Self { detail, ..self }
    }

    pub fn show(self) -> ProcessLabel {
        ProcessLabel {
            title: self.title.show(),
            detail: self.detail.map(|text| text.show().into_owned()),
            about: self.about,
            kind: self.kind,
        }
    }
}
