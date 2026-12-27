//! How the store is doing: whether it can work, and how much it holds. Neither takes content, so
//! neither is written to the audit log.

use std::fs;
use std::io;
use std::path::Path;

use rustix::fs::{Access, StatVfsMountFlags, access, statvfs};

use crate::{Error, Store, Time, backup};

/// Sizes, in bytes, and when the last backup was made.
#[derive(Debug, Clone, Copy)]
pub struct Usage {
    pub database_bytes: u64,
    pub files_bytes: u64,
    pub free_bytes: u64,
    /// `None` until a backup of this data directory ended.
    pub last_backup: Option<Time>,
}

impl Store {
    /// Whether the database answers, the shared files can be written and there is room for one.
    /// Nothing is written to find out.
    pub fn ready(&self) -> bool {
        // An open connection goes on answering after its file is gone: both are asked.
        self.database.is_file()
            && self.read(|db| Ok(db.query_row("SELECT 1 FROM server", [], |_| Ok(()))?)).is_ok()
            && access(&self.files.0, Access::WRITE_OK | Access::EXEC_OK).is_ok()
            && self.room_for(0).is_ok()
    }

    /// Looks at the disk only: the connection is not taken.
    pub fn usage(&self) -> Result<Usage, Error> {
        let data = self.database.parent().unwrap_or(Path::new("."));
        let database_bytes = size(&self.database)? + size(&self.database.with_extension("db-wal"))?;
        let mut files_bytes = 0;
        for entry in fs::read_dir(&self.files.0)? {
            // One withdrawn since it was listed counts for nothing.
            files_bytes += size(&entry?.path())?;
        }
        Ok(Usage { database_bytes, files_bytes, free_bytes: self.free_bytes()?, last_backup: backup::last(data) })
    }

    pub(crate) fn free_bytes(&self) -> Result<u64, Error> {
        let disk = statvfs(&self.files.0).map_err(io::Error::from)?;
        Ok(disk.f_bavail.saturating_mul(disk.f_frsize))
    }
}

/// Whether `path` is on a read-only mount, where nobody writes whatever its mode says. Here because
/// this crate already asks the system about a file system.
pub fn is_read_only(path: &Path) -> io::Result<bool> {
    Ok(statvfs(path)?.f_flag.contains(StatVfsMountFlags::RDONLY))
}

/// Zero for a file that is not there.
fn size(path: &Path) -> io::Result<u64> {
    match fs::metadata(path) {
        Ok(file) => Ok(file.len()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(0),
        Err(e) => Err(e),
    }
}
