use std::fmt;
use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::path::Path;

use crate::protocol;

#[derive(Debug)]
pub enum DaemonError {
    UnsafeSocketDir,
    Io(io::Error),
}

impl fmt::Display for DaemonError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnsafeSocketDir => {
                f.write_str("the socket directory must be a directory of this user with mode 0700")
            }
            Self::Io(err) => write!(f, "{err}"),
        }
    }
}

impl std::error::Error for DaemonError {}

impl From<io::Error> for DaemonError {
    fn from(err: io::Error) -> Self {
        Self::Io(err)
    }
}

pub(crate) fn ensure_private_dir(dir: &Path) -> Result<(), DaemonError> {
    match fs::symlink_metadata(dir) {
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        Err(err) => return Err(err.into()),
        Ok(_) => {}
    }
    if !protocol::is_private_dir(&fs::symlink_metadata(dir)?, protocol::own_uid()) {
        return Err(DaemonError::UnsafeSocketDir);
    }
    Ok(())
}
