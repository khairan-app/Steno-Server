//! The shared files, each under its SHA-256. No name here comes from outside.
//!
//! The order of writes makes an unused file the only thing a crash can leave: a file is on disk
//! before the database names it, and is removed only after the database stopped naming it.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::PathBuf;

use crate::Error;
use crate::value::{FileHash, hex, random};

#[derive(Debug)]
pub(crate) struct Files(pub(crate) PathBuf);

/// How the name of a file that is being written starts.
pub(crate) const UNFINISHED: &str = "tmp-";

/// Files written beside and flushed, which have no name yet: nobody can ask for them, and no transaction
/// waited for the disk. Those that were given none when this is dropped are removed.
#[derive(Debug)]
pub(crate) struct Staged<'a> {
    files: &'a Files,
    paths: RefCell<HashMap<FileHash, PathBuf>>,
}

impl Staged<'_> {
    /// Gives a file its name, and says whether it was there. The names must then be flushed ([`Files::flush`]).
    pub(crate) fn name(&self, hash: FileHash) -> Result<bool, Error> {
        let Some(path) = self.paths.borrow().get(&hash).cloned() else { return Ok(false) };
        fs::rename(&path, self.files.path(hash))?;
        self.paths.borrow_mut().remove(&hash);
        Ok(true)
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        for path in self.paths.borrow().values() {
            // One that stays is removed at the next start.
            let _ = fs::remove_file(path);
        }
    }
}

impl Files {
    pub(crate) fn open(dir: PathBuf) -> Result<Self, Error> {
        match DirBuilder::new().mode(0o700).create(&dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(e.into()),
            _ => Ok(Self(dir)),
        }
    }

    pub(crate) fn is_empty(&self) -> Result<bool, Error> {
        Ok(fs::read_dir(&self.0)?.next().is_none())
    }

    /// Writes beside, flushes, then renames: a name that exists holds all its bytes. Writing bytes
    /// that are there already replaces them with themselves.
    pub(crate) fn write(&self, bytes: &[u8]) -> Result<FileHash, Error> {
        let hash = FileHash::of(bytes);
        let staged = self.stage([Ok((hash, bytes))])?;
        staged.name(hash)?;
        self.flush()?;
        Ok(hash)
    }

    /// Writes each of `files` beside, and flushes it.
    pub(crate) fn stage<'b>(&self, files: impl IntoIterator<Item = Result<(FileHash, &'b [u8]), Error>>) -> Result<Staged<'_>, Error> {
        let staged = Staged { files: self, paths: RefCell::default() };
        for file in files {
            let (hash, bytes) = file?;
            if staged.paths.borrow().contains_key(&hash) {
                continue;
            }
            let path = self.0.join(format!("{UNFINISHED}{}", hex(&random::<16>()?)));
            let mut file = OpenOptions::new().write(true).create_new(true).mode(0o600).open(&path)?;
            // Before its first byte: what is cut half way goes too.
            staged.paths.borrow_mut().insert(hash, path);
            file.write_all(bytes)?;
            file.sync_all()?;
        }
        Ok(staged)
    }

    /// New names must survive a power cut as well: asked before the database says them.
    pub(crate) fn flush(&self) -> Result<(), Error> {
        Ok(File::open(&self.0)?.sync_all()?)
    }

    /// The open file: it is sent a piece at a time, and stays readable if the entry is withdrawn
    /// meanwhile.
    pub(crate) fn open_read(&self, hash: FileHash) -> Result<File, Error> {
        Ok(File::open(self.path(hash))?)
    }

    /// A file that cannot be removed now is unused, and goes at the next start.
    pub(crate) fn remove(&self, hash: FileHash) {
        let _ = fs::remove_file(self.path(hash));
    }

    /// Removes what a crash left: everything whose name the database does not hold.
    pub(crate) fn sweep(&self, used: &HashSet<String>) -> Result<(), Error> {
        for entry in fs::read_dir(&self.0)? {
            let entry = entry?;
            if !entry.file_name().to_str().is_some_and(|name| used.contains(name)) {
                fs::remove_file(entry.path())?;
            }
        }
        Ok(())
    }

    fn path(&self, hash: FileHash) -> PathBuf {
        self.0.join(hash.to_string())
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    /// A folder of files, removed with all it holds when the test ends.
    struct Temp(Files);

    impl Temp {
        fn new() -> Self {
            let dir = std::env::temp_dir().join(format!("khairan-files-test-{}", hex(&random::<16>().unwrap())));
            Self(Files::open(dir).unwrap())
        }

        fn names(&self) -> Vec<String> {
            let mut names: Vec<_> = fs::read_dir(&self.0.0).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).collect();
            names.sort();
            names
        }

        fn allow(&self, mode: u32) {
            fs::set_permissions(&self.0.0, fs::Permissions::from_mode(mode)).unwrap();
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0.0);
        }
    }

    #[test]
    fn the_same_bytes_are_one_private_file_named_by_their_hash() {
        let files = Temp::new();
        let hash = files.0.write(b"made-up minutes").unwrap();
        assert_eq!(files.0.write(b"made-up minutes").unwrap(), hash);
        assert_eq!(files.names(), [hash.to_string()]);
        assert_eq!(io::read_to_string(files.0.open_read(hash).unwrap()).unwrap(), "made-up minutes");
        assert_eq!(fs::metadata(files.0.path(hash)).unwrap().permissions().mode() & 0o777, 0o600);
    }

    #[test]
    fn a_directory_that_cannot_be_written_leaves_nothing() {
        let files = Temp::new();
        files.allow(0o500);
        assert!(matches!(files.0.write(b"made-up minutes"), Err(Error::Io(_))));
        files.allow(0o700);
        assert!(files.names().is_empty());
    }

    #[test]
    fn what_is_staged_has_no_name_and_goes_unless_it_is_given_one() {
        let files = Temp::new();
        let [named, left] = [b"named".as_slice(), b"left".as_slice()].map(|bytes| (FileHash::of(bytes), bytes));
        let staged = files.0.stage([Ok(named), Ok(left)]).unwrap();
        assert!(files.names().len() == 2 && files.names().iter().all(|name| name.starts_with(UNFINISHED)));
        assert!(staged.name(named.0).unwrap());
        assert!(!staged.name(named.0).unwrap(), "it has its name already");
        drop(staged);
        assert_eq!(files.names(), [named.0.to_string()]);
        // One that cannot be written takes the others with it.
        assert!(files.0.stage([Ok(left), Err(Error::NoRoom)]).is_err());
        assert_eq!(files.names(), [named.0.to_string()]);
    }

    #[test]
    fn what_a_crash_left_is_swept() {
        let files = Temp::new();
        let used = files.0.write(b"named by the database").unwrap();
        files.0.write(b"written, never committed").unwrap();
        fs::write(files.0.0.join(format!("{UNFINISHED}0123")), b"cut before the rename").unwrap();
        files.0.sweep(&HashSet::from([used.to_string()])).unwrap();
        assert_eq!(files.names(), [used.to_string()]);
    }
}
