//! Code copied from the Khairan application, [`khairan-app/khairan`](https://github.com/khairan-app/khairan),
//! at the commit `Cargo.toml` pins `khairan-format` to. It is under the MIT licence of that repository,
//! below, not under the server's.
//!
//! `normalize` and `normalize_keep` are those of `crates/khairan-core/src/text.rs`, with their comments in
//! English. Do not change them here: `tests/khairan_file.rs` compares them with the original.
//!
//! > MIT License
//! >
//! > Copyright (c) 2026 Nakile Solutions and the Khairan contributors
//! >
//! > Permission is hereby granted, free of charge, to any person obtaining a copy
//! > of this software and associated documentation files (the "Software"), to deal
//! > in the Software without restriction, including without limitation the rights
//! > to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
//! > copies of the Software, and to permit persons to whom the Software is
//! > furnished to do so, subject to the following conditions:
//! >
//! > The above copyright notice and this permission notice shall be included in all
//! > copies or substantial portions of the Software.
//! >
//! > THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
//! > IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
//! > FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
//! > AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
//! > LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
//! > OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
//! > SOFTWARE.

use unicode_normalization::UnicodeNormalization;

/// Lower case, without accents, punctuation replaced by spaces, runs of spaces made one.
pub(crate) fn normalize(s: &str) -> String {
    normalize_keep(s, "")
}

/// As [`normalize`], keeping some punctuation characters (`":"` for instance).
pub(crate) fn normalize_keep(s: &str, keep: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut last_space = true;
    for c in s.nfd() {
        if unicode_normalization::char::is_combining_mark(c) {
            continue;
        }
        let c = match c {
            'œ' | 'Œ' => {
                out.push_str("oe");
                last_space = false;
                continue;
            }
            'æ' | 'Æ' => {
                out.push_str("ae");
                last_space = false;
                continue;
            }
            '’' | '\'' => ' ',
            _ => c,
        };
        if c.is_alphanumeric() || keep.contains(c) {
            for l in c.to_lowercase() {
                out.push(l);
            }
            last_space = false;
        } else if c == '-' || c == '_' {
            // Identifiers such as ms-booking or APP-1234 stay whole.
            out.push(c);
            last_space = false;
        } else if !last_space {
            out.push(' ');
            last_space = true;
        }
    }
    let t = out.trim().to_string();
    // Dashes on their own go.
    t.split(' ').map(|w| w.trim_matches(|c| c == '-' || c == '_')).filter(|w| !w.is_empty()).collect::<Vec<_>>().join(" ")
}
