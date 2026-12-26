use std::borrow::Cow;
use std::collections::HashMap;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use super::{Followed, TranscriptParse, rules};
use crate::harness::{self, FileStamp, JsonlTail, Place};
use crate::history;

const SAVE_EVERY: Duration = Duration::from_secs(5 * 60);
const SAVE_EVERY_WHILE_BEHIND: Duration = Duration::from_secs(30);
const FILE_CAP: u64 = 64 << 20;

#[derive(Serialize, Deserialize)]
struct Entry<'a> {
    path: Cow<'a, Path>,
    stamp: FileStamp,
    place: Place,
    caught_up: bool,
    parse: Cow<'a, TranscriptParse>,
}

#[derive(Default)]
pub struct SavedReads {
    dir: Option<PathBuf>,
    loaded: HashMap<PathBuf, Box<Entry<'static>>>,
    unsaved: bool,
    saved_at: Option<Instant>,
}

impl SavedReads {
    pub fn read_only(dir: &Path) -> Self {
        Self {
            loaded: load(dir).unwrap_or_default(),
            ..Self::default()
        }
    }

    pub fn open(dir: &Path) -> Self {
        Self {
            dir: Some(dir.to_path_buf()),
            saved_at: Some(Instant::now()),
            ..Self::read_only(dir)
        }
    }

    pub(super) fn follow(&mut self, path: &Arc<Path>) -> Followed {
        let Some(entry) = self.loaded.remove(&**path) else {
            return Followed::from_top(Arc::clone(path));
        };
        Followed {
            stamp: Some(entry.stamp),
            caught_up: entry.caught_up,
            tail: JsonlTail::resume_at(Arc::clone(path), entry.place),
            parse: entry.parse.into_owned(),
        }
    }

    pub(super) fn is_due(&mut self, changed: bool, ready: bool) -> bool {
        self.unsaved |= changed;
        let every = if ready {
            SAVE_EVERY
        } else {
            SAVE_EVERY_WHILE_BEHIND
        };
        self.unsaved && self.saved_at.is_some_and(|at| at.elapsed() >= every)
    }

    pub(super) fn save<'a>(&mut self, files: impl Iterator<Item = (&'a Path, &'a Followed)>) {
        let Some(dir) = self.dir.as_ref().filter(|_| self.unsaved) else {
            return;
        };
        self.saved_at = Some(Instant::now());
        self.loaded = HashMap::new();
        match save(dir, files) {
            Ok(()) => self.unsaved = false,
            Err(err) => eprintln!("pitwall: saving how far transcripts were read: {err}"),
        }
    }
}

fn saved_file(dir: &Path) -> PathBuf {
    dir.join("transcripts.jsonl")
}

fn load(dir: &Path) -> io::Result<HashMap<PathBuf, Box<Entry<'static>>>> {
    let file = saved_file(dir);
    harness::stamp(&file)?;
    history::private_dir(dir)?;
    let (file, meta) = harness::open_regular(&file)?;
    if meta.len() > FILE_CAP {
        return Err(harness::too_large(FILE_CAP));
    }
    let mut lines = BufReader::new(file.take(FILE_CAP)).split(b'\n');
    let mut loaded = HashMap::new();
    if lines.next().transpose()?.as_deref() != Some(rules::name().as_bytes()) {
        return Ok(loaded);
    }
    for line in lines {
        if let Ok(entry) = serde_json::from_slice::<Entry>(&line?) {
            loaded.insert(entry.path.clone().into_owned(), Box::new(entry));
        }
    }
    Ok(loaded)
}

fn save<'a>(dir: &Path, files: impl Iterator<Item = (&'a Path, &'a Followed)>) -> io::Result<()> {
    history::replace_with(&saved_file(dir), |out| {
        writeln!(out, "{}", rules::name())?;
        for (path, followed) in files {
            if let Some(line) = entry(path, followed).and_then(|e| serde_json::to_vec(&e).ok()) {
                out.write_all(&line)?;
                out.write_all(b"\n")?;
            }
        }
        Ok(())
    })
}

fn entry<'a>(path: &'a Path, followed: &'a Followed) -> Option<Entry<'a>> {
    Some(Entry {
        path: Cow::Borrowed(path),
        stamp: followed.stamp?,
        place: followed.tail.place()?,
        caught_up: followed.caught_up,
        parse: Cow::Borrowed(&followed.parse),
    })
}
