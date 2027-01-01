//! Reading a `.khairan` file somebody gave the server: bytes in, the checked content or why not.
//!
//! The reader is the app's own (`khairan-format`, docs/design.md section 12), so both agree on what
//! a valid file is: its limits are `khairan_format::limits` and a few the crate keeps to itself.
//!
//! The reader passes over what it does not look for, audio included, so [`read`] first checks that
//! the file holds nothing else (guarantee G1, docs/design.md section 7): the manifest, the project of
//! a project file and the meetings the manifest lists, with no byte outside them. Nothing else may
//! read a file here: `clippy.toml` refuses the app's reader, and what opens an archive, anywhere else.
//!
//! **It is not the whole check of an upload.** Still to come, before the store takes a file: a
//! confidential project or an excluded title (G3), and a transcript the file did not tick or the
//! administrator forbids (G4). Nor does it see what hides inside an entry, such as a field the reader
//! does not know: docs/design.md, section 7, says what.

use std::collections::HashSet;
use std::io::Cursor;

pub use khairan_format::SharedFile;
use khairan_format::limits::{MAX_FILE_BYTES, MAX_PROJECT_MEETINGS};
use khairan_format::{Error, ErrorKind};
use zip::ZipArchive;

/// Entries of the largest file: the manifest, `project.json` and its meetings.
const MAX_ENTRIES: usize = MAX_PROJECT_MEETINGS + 2;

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
    /// It holds something a Khairan file does not: an entry its manifest does not list, or bytes that
    /// belong to no entry. It may be audio, which the server never takes (guarantee G1).
    Unexpected,
    /// Anything else: not a Khairan file, damaged, a field missing or over its limit.
    Invalid,
}

/// The content of the `.khairan` file `bytes` (untrusted), once the file is known to hold nothing
/// else and every field the reader knows is checked.
///
/// It takes processor time and, for a large file, several times what the file decompresses to in
/// memory: an async caller runs it off the async threads and bounds how many run at once.
///
/// # Errors
///
/// [`Refused`], for a file that holds anything but its text, one the app's reader refuses, or one
/// protected by a password.
#[expect(clippy::disallowed_methods, reason = "the one place that reads a file, with the check around it")]
pub fn read(bytes: &[u8]) -> Result<SharedFile, Refused> {
    // Without a password, a protected file is only told apart: no key is derived.
    let plain = khairan_format::unlock(bytes, None).map_err(|e| refused(&e))?;
    let held = entries(&plain)?;
    let file = khairan_format::read(&plain).map_err(|e| refused(&e))?;
    // Only the manifest, now read, says which entries are expected.
    let listed: HashSet<_> = file.manifest.meetings.iter().cloned().collect();
    if held.project != file.project.is_some() || held.meetings != listed {
        return Err(Refused::Unexpected);
    }
    Ok(file)
}

/// The entries of a file beside its manifest.
struct Entries {
    project: bool,
    /// The `<share_id>` of each `meetings/<share_id>.json`, whatever is written there.
    meetings: HashSet<String>,
}

/// What the archive `bytes` holds, refused if any of it cannot be part of a Khairan file. Nothing is
/// decompressed. The archive is opened as the reader opens it, by the same code: what one finds under
/// a name, the other does too.
#[expect(clippy::disallowed_methods, reason = "the check itself")]
fn entries(bytes: &[u8]) -> Result<Entries, Refused> {
    if bytes.len() > MAX_FILE_BYTES {
        return Err(Refused::TooLarge);
    }
    let zip = ZipArchive::new(Cursor::new(bytes)).map_err(|_not_an_archive| Refused::Invalid)?;
    if zip.len() > MAX_ENTRIES {
        return Err(Refused::TooLarge);
    }
    nothing_outside_entries(bytes, &zip).ok_or(Refused::Unexpected)?;
    let mut held = Entries { project: false, meetings: HashSet::new() };
    for name in zip.file_names_raw() {
        match name {
            b"manifest.json" => {}
            b"project.json" => held.project = true,
            _ => {
                let id = name.strip_prefix(b"meetings/").and_then(|rest| rest.strip_suffix(b".json"));
                let id = id.and_then(|id| std::str::from_utf8(id).ok()).ok_or(Refused::Unexpected)?;
                held.meetings.insert(id.to_owned());
            }
        }
    }
    Ok(held)
}

/// `Some` when every byte of the file is where the app's writer puts one: the entries one after the
/// other from the first byte, then the directory, then the end record, which ends the file. No
/// comment, no extra field, and before each entry the same header as in the directory.
///
/// So nothing is before, between or after the entries, and a name given twice shows: the reader keeps
/// its last entry only, and the others leave a gap.
fn nothing_outside_entries(bytes: &[u8], zip: &ZipArchive<Cursor<&[u8]>>) -> Option<()> {
    let at = |start: u64, len: usize| {
        let start = usize::try_from(start).ok()?;
        bytes.get(start..start.checked_add(len)?)
    };
    let directory = zip.central_directory_start();
    let (mut next, mut next_listed) = (0, directory);
    for index in 0..zip.len() {
        let entry = zip.by_index_data(index).ok()?;
        let name = entry.name_raw();
        let (header, listed) = (at(next, 30)?, at(next_listed, 46)?);
        let in_place = entry.header_start() == next && entry.central_header_start() == next_listed;
        // From the version to the length of the name, both are written the same way.
        let same = header.starts_with(b"PK\x03\x04") && header[4..28] == listed[6..30] && at(next + 30, name.len())? == name;
        // Extra field of the one, then of the other, comment, disk number, internal attributes.
        let bare = header[28..30] == [0; 2] && listed[30..38] == [0; 8];
        (in_place && same && bare).then_some(())?;
        let name = u64::try_from(name.len()).ok()?;
        next = (next + 30 + name).checked_add(entry.compressed_size())?;
        next_listed += 46 + name;
    }
    let count = u16::try_from(zip.len()).ok()?.to_le_bytes();
    let size = u32::try_from(next_listed - directory).ok()?.to_le_bytes();
    let start = u32::try_from(directory).ok()?.to_le_bytes();
    let end = [&b"PK\x05\x06\0\0\0\0"[..], &count, &count, &size, &start, &[0; 2]].concat();
    (next == directory && bytes.get(usize::try_from(next_listed).ok()?..)? == end).then_some(())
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
