pub(crate) mod split;

use std::fs::{self, File, Metadata, OpenOptions};
use std::hash::{DefaultHasher, Hasher};
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{FileExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::UNIX_EPOCH;

use memchr::memchr;

use crate::collector::AllowedEnv;
use crate::snapshot::Harness;
use crate::units::UnixMillis;

pub fn identify(name: &str, argv: &[String]) -> Option<Harness> {
    let program = argv.first().map_or(name, String::as_str);
    let (harness, args) = match harness_of(program) {
        Some(harness) => (harness, argv.get(1..).unwrap_or_default()),
        None if is_script_host(program) => {
            let script = argv.iter().skip(1).position(|arg| !arg.starts_with('-'))? + 1;
            (script_harness(&argv[script])?, &argv[script + 1..])
        }
        None => return None,
    };
    (!is_helper(harness, args)).then_some(harness)
}

fn base_name(path: &str) -> &str {
    let base = path.rsplit('/').next().unwrap_or(path);
    base.strip_suffix(".exe").unwrap_or(base)
}

fn harness_of(program: &str) -> Option<Harness> {
    match base_name(program) {
        "claude" => Some(Harness::ClaudeCode),
        "codex" => Some(Harness::Codex),
        "opencode" => Some(Harness::OpenCode),
        _ if program.contains("/claude/versions/") => Some(Harness::ClaudeCode),
        _ => None,
    }
}

fn is_script_host(program: &str) -> bool {
    matches!(base_name(program), "node" | "nodejs" | "bun")
}

fn script_harness(script: &str) -> Option<Harness> {
    let claude = base_name(script) == "claude" || script.contains("/@anthropic-ai/claude-code/");
    claude.then_some(Harness::ClaudeCode)
}

const CLAUDE_HELPERS: &str = "\
    accept-program agents attach auth auto-mode config doctor gateway import install kill logs \
    mcp migrate-installer plugin plugins purge respawn rm setup-token stop ultrareview update \
    upgrade";

const CODEX_HELPERS: &str = "\
    a app app-server apply archive cloud completion debug delete doctor exec-server features \
    help login logout mcp mcp-server migrate-nfs-db migrate-rollouts plugin queue \
    remote-control sandbox unarchive update";

const CODEX_VALUE_FLAGS: &str = "\
    -c --config --enable --disable --remote --remote-auth-token-env -i --image -m --model \
    --local-provider -p --profile -s --sandbox -C --cd --add-dir -a --ask-for-approval";

const OPENCODE_HELPERS: &str = "\
    agent api auth debug export github help import mcp models plugin pr serve service session \
    stats uninstall update upgrade web";

const OPENCODE_VALUE_FLAGS: &str = "--server -s --session -p --prompt --log-level --completions";
pub(crate) const LIVE_CHECK_FLAG: &str = "--no-session-persistence";

fn is_helper(harness: Harness, args: &[String]) -> bool {
    let has = |flag: &str| args.iter().any(|arg| arg == flag);
    match harness {
        Harness::ClaudeCode => {
            has(LIVE_CHECK_FLAG) || args.first().is_some_and(|arg| listed(CLAUDE_HELPERS, arg))
        }
        Harness::Codex => {
            has("app-server")
                || has("exec-server")
                || has("mcp-server")
                || first_positional(args, CODEX_VALUE_FLAGS)
                    .is_some_and(|arg| listed(CODEX_HELPERS, arg))
        }
        Harness::OpenCode => first_positional(args, OPENCODE_VALUE_FLAGS)
            .is_some_and(|arg| listed(OPENCODE_HELPERS, arg)),
        Harness::Unknown => true,
    }
}

fn listed(list: &str, word: &str) -> bool {
    list.split_whitespace().any(|item| item == word)
}

fn first_positional<'a>(args: &'a [String], value_flags: &str) -> Option<&'a str> {
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if !arg.starts_with('-') {
            return Some(arg);
        }
        if listed(value_flags, arg) {
            args.next();
        }
    }
    None
}

pub fn config_dir(harness: Harness, env: &AllowedEnv) -> Option<PathBuf> {
    let dir = match harness {
        Harness::ClaudeCode => env.claude_config_dir.as_ref(),
        Harness::Codex => env.codex_home.as_ref(),
        Harness::OpenCode | Harness::Unknown => None,
    };
    dir.map(PathBuf::from)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileStamp {
    pub dev: u64,
    pub inode: u64,
    pub mtime: UnixMillis,
    pub len: u64,
}

impl FileStamp {
    fn of(meta: &Metadata) -> Self {
        let mtime = meta
            .modified()
            .ok()
            .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |since| since.as_millis() as u64);
        Self {
            dev: meta.dev(),
            inode: meta.ino(),
            mtime: UnixMillis(mtime),
            len: meta.len(),
        }
    }
}

pub fn stamp(path: &Path) -> io::Result<FileStamp> {
    let meta = fs::symlink_metadata(path)?;
    if !meta.is_file() {
        return Err(not_regular());
    }
    Ok(FileStamp::of(&meta))
}

pub fn read_capped(path: &Path, cap: u64) -> io::Result<Vec<u8>> {
    let (file, meta) = open_regular(path)?;
    read_all(file, &meta, cap)
}

pub fn read_changed(
    path: &Path,
    cap: u64,
    last: Option<FileStamp>,
) -> io::Result<Option<(FileStamp, Vec<u8>)>> {
    let (file, meta) = open_regular(path)?;
    let stamp = FileStamp::of(&meta);
    if last == Some(stamp) {
        return Ok(None);
    }
    Ok(Some((stamp, read_all(file, &meta, cap)?)))
}

fn open_regular(path: &Path) -> io::Result<(File, Metadata)> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(not_regular());
    }
    Ok((file, meta))
}

fn read_all(file: File, meta: &Metadata, cap: u64) -> io::Result<Vec<u8>> {
    if meta.len() > cap {
        return Err(too_large(cap));
    }
    let mut bytes = Vec::with_capacity(meta.len() as usize);
    file.take(cap.saturating_add(1)).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > cap {
        return Err(too_large(cap));
    }
    Ok(bytes)
}

fn not_regular() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "not a regular file")
}

fn too_large(cap: u64) -> io::Error {
    io::Error::new(
        io::ErrorKind::FileTooLarge,
        format!("larger than {cap} bytes"),
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Place {
    offset: u64,
    hash: u64,
}

impl Place {
    const HASHED: u64 = 4 << 10;

    fn at(file: &File, offset: u64) -> io::Result<Self> {
        let start = offset.saturating_sub(Self::HASHED);
        let mut bytes = vec![0; (offset - start) as usize];
        file.read_exact_at(&mut bytes, start)?;
        let mut hasher = DefaultHasher::new();
        hasher.write(&bytes);
        Ok(Self {
            offset,
            hash: hasher.finish(),
        })
    }

    pub fn is_in(&self, path: &Path) -> bool {
        open_regular(path)
            .and_then(|(file, _)| Self::at(&file, self.offset))
            .is_ok_and(|place| place == *self)
    }
}

pub struct JsonlTail {
    path: Arc<Path>,
    offset: u64,
    place: Option<Place>,
    file: Option<(u64, u64)>,
    len: u64,
    skipping: bool,
    capped: bool,
}

impl JsonlTail {
    pub const MAX_READ: u64 = 16 << 20;
    const CHUNK: u64 = 256 << 10;

    pub fn new(path: impl Into<Arc<Path>>) -> Self {
        Self {
            path: path.into(),
            offset: 0,
            place: None,
            file: None,
            len: 0,
            skipping: false,
            capped: false,
        }
    }

    pub fn offset(&self) -> u64 {
        self.offset
    }

    pub fn still_fits(&self) -> bool {
        self.place.is_none_or(|place| place.is_in(&self.path))
    }

    pub fn behind(&self) -> bool {
        self.len > self.offset
    }

    pub fn capped(&self) -> bool {
        self.capped
    }

    pub fn read_lines(
        &mut self,
        buf: &mut Vec<u8>,
        mut on_line: impl FnMut(&str),
    ) -> io::Result<usize> {
        let (mut file, meta) = open_regular(&self.path)?;
        let id = (meta.dev(), meta.ino());
        if self.file.is_some_and(|known| known != id) || meta.len() < self.offset {
            self.offset = 0;
            self.place = None;
            self.skipping = false;
        }
        self.file = Some(id);
        self.len = meta.len();
        self.capped = self.len - self.offset > Self::MAX_READ;

        file.seek(SeekFrom::Start(self.offset))?;
        let mut left = (self.len - self.offset).min(Self::MAX_READ);
        let mut lines = 0;
        let mut scanned = 0;
        buf.clear();
        while left > 0 {
            let want = left.min(Self::CHUNK);
            if buf.capacity() - buf.len() < want as usize {
                let needed = if buf.is_empty() { want } else { Self::MAX_READ };
                buf.reserve_exact(needed as usize - buf.len());
            }
            let got = (&mut file).take(want).read_to_end(buf)? as u64;
            if got == 0 {
                break;
            }
            left -= got;
            let mut start = 0;
            if self.skipping {
                let Some(end) = memchr(b'\n', buf) else {
                    self.offset += buf.len() as u64;
                    buf.clear();
                    continue;
                };
                start = end + 1;
                scanned = start;
                self.skipping = false;
            }
            while let Some(len) = memchr(b'\n', &buf[scanned..]) {
                let end = scanned + len;
                let line = &buf[start..end];
                let line = line.strip_suffix(b"\r").unwrap_or(line);
                if !line.is_empty() {
                    match std::str::from_utf8(line) {
                        Ok(line) => on_line(line),
                        Err(_) => on_line(&String::from_utf8_lossy(line)),
                    }
                    lines += 1;
                }
                start = end + 1;
                scanned = start;
            }
            self.offset += start as u64;
            buf.drain(..start);
            scanned = buf.len();
        }
        if buf.len() as u64 == Self::MAX_READ {
            self.skipping = true;
            self.offset += Self::MAX_READ;
        }
        buf.clear();
        if !self.capped {
            buf.shrink_to(Self::CHUNK as usize);
        }
        if self.place.is_none_or(|place| place.offset != self.offset) {
            self.place = Some(Place::at(&file, self.offset)?);
        }
        Ok(lines)
    }
}
