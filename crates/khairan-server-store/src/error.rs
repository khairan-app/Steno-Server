/// Why the store refused. No message holds a name, a title, a token or a path: these go to logs.
#[derive(Debug)]
pub enum Error {
    /// Not there, or not for this person to know: the two are not told apart.
    NotFound,
    /// The person reads the project, and their role does not allow this.
    Forbidden,
    /// The meeting was shared by someone else.
    NotYours,
    /// Unknown, expired or revoked token or device, or a closed account.
    Unauthorized,
    /// A sign-in to an account that was closed.
    AccountClosed,
    Conflict,
    /// The file is not later than the one the server holds.
    Outdated,
    LimitReached,
    /// The project would be left without an owner whose account is open.
    LastOwner,
    /// The role asked to be removed comes from a group, and goes with it.
    ThroughGroup,
    /// The project is archived: it takes nothing new.
    Archived,
    /// Only a closed account is erased, or has what it shared withdrawn.
    AccountOpen,
    /// The person's name was erased: their account is not opened again.
    Erased,
    /// Only a replacement was asked, and the person has no such entry any more.
    NotShared,
    /// An owner whose account is open is left: deleting the project is theirs.
    HasOwner,
    InvalidInput(&'static str),
    /// Another process holds the data directory.
    InUse,
    /// Others than its owner can reach the data directory.
    UnsafeDirectory,
    /// The database was written by a newer version of the server.
    NewerDatabase,
    /// The data directory holds no database: the server was never started on it.
    NoDatabase,
    /// The database is of an earlier version: the server brings it up to date when it starts.
    OlderDatabase,
    /// Too little free space to take another file. Reading goes on.
    NoRoom,
    /// The meeting's title holds a word that the company keeps out.
    ExcludedTitle,
    /// The file would take a project, a person or the server past the operator's limit.
    StorageFull(crate::Limit),
    /// There is something at the place a backup or an export was to be written.
    Exists,
    /// A backup or an export inside the directory it copies would be swept away, or copy itself.
    InsideDataDirectory,
    /// Not a folder a backup was finished in.
    NotABackup,
    /// A restore only fills a directory that holds nothing.
    NotEmpty,
    /// A restore was cut before its end.
    HalfRestored,
    /// What a data directory or a backup holds is not what it should be.
    Damaged(Vec<crate::Damage>),
    /// The token key beside the database is missing or damaged.
    MissingKey,
    /// What is stored does not hold together.
    Corrupt(&'static str),
    Database(rusqlite::Error),
    Io(std::io::Error),
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::NotFound => "not found",
            Self::Forbidden => "forbidden",
            Self::NotYours => "shared by someone else",
            Self::Unauthorized => "unauthorized",
            Self::AccountClosed => "the account is closed",
            Self::Conflict => "conflict",
            Self::Outdated => "not later than the stored version",
            Self::LimitReached => "limit reached",
            Self::LastOwner => "the project would have no owner left",
            Self::ThroughGroup => "the role comes from a group",
            Self::Archived => "the project is archived",
            Self::AccountOpen => "the account is open",
            Self::Erased => "the person's name was erased",
            Self::NotShared => "no entry to replace",
            Self::HasOwner => "the project has an owner",
            Self::InvalidInput(what) => return write!(f, "invalid input: {what}"),
            Self::InUse => "the data directory is in use by another process",
            Self::UnsafeDirectory => "the data directory can be reached by others than its owner (expected mode 700)",
            Self::NewerDatabase => "the database was written by a newer version of this server",
            Self::NoDatabase => "there is no database: start the server once first",
            Self::OlderDatabase => "the database is of an earlier version: start this server once first",
            Self::MissingKey => "the token key is missing or damaged",
            Self::ExcludedTitle => "the company keeps this title out",
            Self::NoRoom => "not enough free space to take another file",
            Self::StorageFull(crate::Limit::Project) => "the project's storage limit is reached",
            Self::StorageFull(crate::Limit::Person) => "the person's storage limit is reached",
            Self::StorageFull(crate::Limit::Server) => "the server's storage limit is reached",
            Self::Exists => "there is already something there",
            Self::InsideDataDirectory => "a copy cannot be written inside the data directory",
            Self::NotABackup => "not a finished backup: there is no usable `complete` file",
            Self::NotEmpty => "the data directory is not empty",
            Self::HalfRestored => "a restore did not finish here: empty the data directory and restore again",
            Self::Damaged(damage) => {
                let first = damage.first().map_or_else(String::new, ToString::to_string);
                return write!(f, "damage found ({}), the first: {first}", damage.len());
            }
            Self::Corrupt(what) => return write!(f, "stored data is damaged: {what}"),
            Self::Database(e) => return write!(f, "database: {e}"),
            Self::Io(e) => return write!(f, "storage: {e}"),
        };
        f.write_str(text)
    }
}

impl std::error::Error for Error {}

impl Error {
    /// Whether there was no room left to write, in a file or in a database.
    pub fn is_disk_full(&self) -> bool {
        match self {
            Self::Io(e) => matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded),
            Self::Database(e) => e.sqlite_error_code() == Some(rusqlite::ErrorCode::DiskFull),
            _ => false,
        }
    }
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        Self::Database(e)
    }
}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_disk_is_told_apart_from_another_failure() {
        for kind in [std::io::ErrorKind::StorageFull, std::io::ErrorKind::QuotaExceeded] {
            assert!(Error::from(std::io::Error::from(kind)).is_disk_full());
        }
        let db = rusqlite::Connection::open_in_memory().unwrap();
        db.execute_batch("PRAGMA max_page_count = 2; CREATE TABLE t (b BLOB)").unwrap();
        let full = db.execute("INSERT INTO t VALUES (zeroblob(100000))", []).unwrap_err();
        assert!(Error::from(full).is_disk_full());
        assert!(!Error::NotFound.is_disk_full());
        assert!(!Error::from(std::io::Error::from(std::io::ErrorKind::NotFound)).is_disk_full());
    }
}
