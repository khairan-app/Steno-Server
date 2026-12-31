//! Reading a `.khairan` file somebody gave the server: bytes in, the checked content or why not.
//!
//! The reader is the app's own (`khairan-format`, docs/design.md section 12), so both agree on what
//! a valid file is: its limits are `khairan_format::limits` and a few the crate keeps to itself.
//!
//! **It is not the check of an upload.** It says that the file is one the app would read, not that
//! the server may keep it. It does not refuse an entry of the archive that the manifest does not
//! list, audio included (guarantee G1), a confidential project or an excluded title (G3), nor a
//! transcript the file did not tick or the administrator forbids (G4). The store takes none of what
//! is read here.

pub use khairan_format::SharedFile;
use khairan_format::{Error, ErrorKind};

/// Why a file is not read, as far as an answer to who sent it needs to tell apart.
///
/// The reader's own message is dropped: it is in French and may quote the file, which neither an
/// answer nor the log takes from here.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Over the size of a file, the number of its entries or what they decompress to.
    TooLarge,
    /// Written by a newer Khairan than this server reads: a higher version of the format or of the
    /// protection, or a kind of file not known yet.
    Newer,
    /// Protected by a password, which the server never takes (#11).
    Protected,
    /// Anything else: not a Khairan file, damaged, a field missing or over its limit.
    Invalid,
}

/// The content of the `.khairan` file `bytes` (untrusted), every field checked.
///
/// It takes processor time and, for a large file, several times what the file decompresses to in
/// memory: an async caller runs it off the async threads and bounds how many run at once.
///
/// # Errors
///
/// [`Refused`], for a file the app's reader refuses or one protected by a password.
pub fn read(bytes: &[u8]) -> Result<SharedFile, Refused> {
    // Without a password, a protected file is only told apart: no key is derived.
    khairan_format::unlock(bytes, None).and_then(|plain| khairan_format::read(&plain)).map_err(|e| refused(&e))
}

fn refused(error: &Error) -> Refused {
    match error.kind() {
        ErrorKind::TooLarge => Refused::TooLarge,
        ErrorKind::Unsupported => Refused::Newer,
        ErrorKind::PasswordRequired | ErrorKind::WrongPassword => Refused::Protected,
        // `Other` is about a disk, and nothing here reads one: the bytes are at fault.
        _ => Refused::Invalid,
    }
}
