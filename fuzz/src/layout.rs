//! An archive, byte by byte: to write one that no zip writer would, and to say what one holds without the `zip` crate,
//! which is what the server's own check rests on.

use std::io::{Cursor, Write as _};

use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// An entry, as it is written before its data and in the directory.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) local: [u8; 30],
    pub(crate) local_name: Vec<u8>,
    pub(crate) local_extra: Vec<u8>,
    pub(crate) data: Vec<u8>,
    /// Bytes after the data, which no entry owns.
    pub(crate) after: Vec<u8>,
    pub(crate) central: [u8; 46],
    pub(crate) name: Vec<u8>,
    pub(crate) extra: Vec<u8>,
    pub(crate) comment: Vec<u8>,
}

impl Entry {
    /// As the app writes it.
    pub(crate) fn of(name: &[u8], content: &[u8]) -> Self {
        Self::written(name, std::iter::once(content), None)
    }

    /// An entry that decompresses to this many megabytes, made a megabyte at a time and as fast as can be.
    pub(crate) fn spaces(megabytes: usize) -> Self {
        Self::written(b"", std::iter::repeat_n(&[b' '; 1024 * 1024][..], megabytes), Some(1))
    }

    fn written<'a>(name: &[u8], contents: impl Iterator<Item = &'a [u8]>, level: Option<i64>) -> Self {
        let mut zip = ZipWriter::new(Cursor::new(vec![]));
        let options = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated).compression_level(level);
        zip.start_file("x", options).expect("an entry");
        for content in contents {
            zip.write_all(content).expect("its content");
        }
        let bytes = zip.finish().expect("an archive").into_inner();
        // One entry of one letter: its directory is 47 bytes long, and the end record 22.
        let directory = bytes.len() - 22 - 47;
        Self {
            local: bytes[..30].try_into().expect("30 bytes"),
            local_name: name.to_vec(),
            local_extra: vec![],
            data: bytes[31..directory].to_vec(),
            after: vec![],
            central: bytes[directory..directory + 46].try_into().expect("46 bytes"),
            name: name.to_vec(),
            extra: vec![],
            comment: vec![],
        }
    }

    /// Not compressed.
    pub(crate) fn store(&mut self, content: &[u8]) {
        self.data = content.to_vec();
        self.local[8..10].fill(0);
        self.central[10..12].fill(0);
    }
}

#[derive(Clone, Debug, Default)]
pub(crate) struct Archive {
    pub(crate) before: Vec<u8>,
    pub(crate) entries: Vec<Entry>,
    pub(crate) before_end: Vec<u8>,
    pub(crate) comment: Vec<u8>,
    pub(crate) after: Vec<u8>,
}

fn le16(n: usize) -> [u8; 2] {
    // What does not fit is cut: a target may ask for it, and the file is then one more that is wrong.
    u16::try_from(n & 0xffff).expect("16 bits").to_le_bytes()
}

fn le32(n: usize) -> [u8; 4] {
    u32::try_from(n & 0xffff_ffff).expect("32 bits").to_le_bytes()
}

impl Archive {
    /// The bytes, with the lengths and the positions of what is there.
    pub(crate) fn bytes(&self) -> Vec<u8> {
        let (mut out, mut directory) = (self.before.clone(), vec![]);
        for entry in &self.entries {
            let (mut local, mut central) = (entry.local, entry.central);
            central[20..24].copy_from_slice(&le32(entry.data.len()));
            central[28..30].copy_from_slice(&le16(entry.name.len()));
            central[30..32].copy_from_slice(&le16(entry.extra.len()));
            central[32..34].copy_from_slice(&le16(entry.comment.len()));
            central[42..46].copy_from_slice(&le32(out.len()));
            local[18..22].copy_from_slice(&le32(entry.data.len()));
            local[26..28].copy_from_slice(&le16(entry.local_name.len()));
            local[28..30].copy_from_slice(&le16(entry.local_extra.len()));
            directory.extend([&central[..], &entry.name, &entry.extra, &entry.comment].concat());
            out.extend([&local[..], &entry.local_name, &entry.local_extra, &entry.data, &entry.after].concat());
        }
        let (start, count) = (out.len(), le16(self.entries.len()));
        out.extend([&directory[..], &self.before_end, b"PK\x05\x06\0\0\0\0", &count, &count].concat());
        out.extend([&le32(directory.len())[..], &le32(start), &le16(self.comment.len()), &self.comment, &self.after].concat());
        out
    }
}

/// The names of the entries of `bytes`, in order, when it is an archive of entries and nothing else; why not otherwise.
///
/// Each length is added up: what the archive does not account for shows as bytes that are left.
pub(crate) fn names(bytes: &[u8]) -> Result<Vec<Vec<u8>>, &'static str> {
    let number = |at: usize, len: usize| {
        let bytes = bytes.get(at..at + len).ok_or("cut short")?;
        Ok::<_, &str>(bytes.iter().rev().fold(0_usize, |n, byte| n << 8 | usize::from(*byte)))
    };
    let end = bytes.len().checked_sub(22).ok_or("no end record")?;
    if number(end, 4)? != 0x0605_4b50 || number(end + 20, 2)? != 0 {
        return Err("something after the end record, or a comment");
    }
    let (count, start) = (number(end + 10, 2)?, number(end + 16, 4)?);
    let (mut names, mut at, mut owned) = (vec![], start, 0);
    for _ in 0..count {
        let (size, name) = (number(at + 20, 4)?, number(at + 28, 2)?);
        let local = number(at + 42, 4)?;
        if number(at, 4)? != 0x0201_4b50 || number(local, 4)? != 0x0403_4b50 {
            return Err("an entry that is not one");
        }
        if local != owned {
            return Err("an entry that does not follow the one before");
        }
        if number(at + 30, 2)? + number(at + 32, 2)? + number(local + 28, 2)? != 0 {
            return Err("an extra field, or the comment of an entry");
        }
        let (listed, written) = (bytes.get(at + 46..at + 46 + name), bytes.get(local + 30..local + 30 + name));
        if number(local + 26, 2)? != name || listed.is_none() || listed != written || number(local + 18, 4)? != size {
            return Err("two headers of one entry that differ");
        }
        names.push(listed.unwrap_or_default().to_vec());
        at += 46 + name;
        owned += 30 + name + size;
    }
    if owned != start || at != end { Err("bytes that no entry owns") } else { Ok(names) }
}
