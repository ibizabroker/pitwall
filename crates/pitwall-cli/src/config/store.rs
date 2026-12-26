use std::fs::{self, File, OpenOptions, Permissions, TryLockError};
use std::io::{self, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pitwall_core::DaemonConfig;
use pitwall_core::units::UnixMillis;

use super::edit::{Change, edit};
use super::{Config, parse};

const LONGEST_WAIT: Duration = Duration::from_secs(3);

pub fn save(path: &Path, change: Change) -> crate::Result<Config> {
    write(path, &change).map_err(|err| format!("Not saved: {err} ({})", path.display()).into())
}

fn write(path: &Path, change: &Change) -> crate::Result<Config> {
    let target = follow_links(path)?;
    let dir = match target.parent() {
        Some(dir) if !dir.as_os_str().is_empty() => dir,
        _ => Path::new("."),
    };
    fs::create_dir_all(dir)?;
    let turn = File::open(dir)?;
    wait_for_turn(&turn)?;
    let (text, permissions) = match fs::metadata(&target) {
        Ok(meta) if !meta.is_file() => return Err("it is not a regular file".into()),
        Ok(meta) if meta.permissions().readonly() => return Err("it is read-only".into()),
        Ok(meta) => (fs::read_to_string(&target)?, Some(meta.permissions())),
        Err(err) if err.kind() == io::ErrorKind::NotFound => (String::new(), None),
        Err(err) => return Err(err.into()),
    };
    parse(&text).map_err(|err| format!("the file has a mistake: {err}"))?;
    let new = edit(&text, change)?;
    let mut config = Config {
        file: Some(path.to_path_buf()),
        path: Some(path.to_path_buf()),
        ..Config::default()
    };
    parse(&new)?.overrides.apply(&mut config);
    if new != text {
        replace(dir, &target, &new, permissions)?;
    }
    config.daemon = DaemonConfig::new(config.daemon.settings, Some(path), UnixMillis::now());
    Ok(config)
}

fn wait_for_turn(dir: &File) -> crate::Result {
    let deadline = Instant::now() + LONGEST_WAIT;
    while let Err(TryLockError::WouldBlock) = dir.try_lock() {
        if Instant::now() >= deadline {
            return Err("another program is busy with that folder; try again".into());
        }
        thread::sleep(Duration::from_millis(20));
    }
    Ok(())
}

fn follow_links(path: &Path) -> io::Result<PathBuf> {
    let mut target = path.to_path_buf();
    for _ in 0..32 {
        match fs::symlink_metadata(&target) {
            Ok(meta) if meta.is_symlink() => {
                let next = fs::read_link(&target)?;
                target = target.parent().unwrap_or(Path::new("")).join(next);
            }
            Err(err) if err.kind() != io::ErrorKind::NotFound => return Err(err),
            _ => return Ok(target),
        }
    }
    Err(io::Error::other("too many levels of symbolic links"))
}

fn replace(
    dir: &Path,
    target: &Path,
    text: &str,
    permissions: Option<Permissions>,
) -> io::Result<()> {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |since| since.as_nanos());
    let temp = dir.join(format!(".pitwall-{}-{nanos}.tmp", std::process::id()));
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(if permissions.is_some() { 0o600 } else { 0o666 })
        .open(&temp)?;
    let written = file
        .write_all(text.as_bytes())
        .and_then(|()| permissions.map_or(Ok(()), |keep| file.set_permissions(keep)))
        .and_then(|()| file.sync_all())
        .and_then(|()| fs::rename(&temp, target));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}
