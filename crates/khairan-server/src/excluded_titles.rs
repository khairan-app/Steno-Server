//! The words that make a meeting confidential by its title, `privacy.excluded_titles` of the team
//! settings (guarantee G3).
//!
//! The rule is the app's: a title it finds excluded is never taken here. The original is
//! `PrivacySettings::title_excluded` (`crates/khairan-core/src/settings/mod.rs`) and `normalize`
//! (`crates/khairan-core/src/text.rs`) in the app's repository, of which [`crate::from_app`] is a copy.
//! `tests/excluded-titles.json` holds what the app's own code answered, and a test fails when the app's
//! rule is no longer the one copied.
//!
//! The app keeps the first 500 words of 100 characters at most, and drops the others. Here all count.

use crate::from_app::normalize;

/// The words as titles are compared with them, sorted, without those that start with another: for
/// any text, the only one that can start it is the last that does not come after it.
#[derive(Debug)]
pub(crate) struct ExcludedTitles {
    words: Vec<String>,
    /// How many were written that can exclude a title: not the empty ones, nor those without a letter or
    /// a digit, which the app ignores too.
    pub(crate) count: usize,
}

impl ExcludedTitles {
    pub(crate) fn new<'a>(words: impl IntoIterator<Item = &'a str>) -> Self {
        let mut words: Vec<_> = words.into_iter().map(normalize).filter(|word| !word.is_empty()).collect();
        let count = words.len();
        words.sort_unstable();
        words.dedup_by(|word, kept| word.starts_with(kept.as_str()));
        Self { words, count }
    }

    /// The title holds one of the words. What it costs depends on the length of the title, and hardly on
    /// how many words there are.
    pub(crate) fn hold(&self, title: &str) -> bool {
        let title = normalize(title);
        title.char_indices().any(|(at, _)| {
            let rest = &title[at..];
            let after = self.words.partition_point(|word| word.as_str() <= rest);
            after.checked_sub(1).and_then(|last| self.words.get(last)).is_some_and(|word| rest.starts_with(word.as_str()))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The app's rule as it writes it, each word after the other.
    fn one_by_one(words: &[String], title: &str) -> bool {
        let title = normalize(title);
        words.iter().map(|word| normalize(word)).any(|word| !word.is_empty() && title.contains(&word))
    }

    #[test]
    fn the_sorted_words_find_what_each_word_would() {
        // Few letters, so that words start, hold and follow each other. A fixed sequence of numbers.
        let mut state = 42_u32;
        let mut text = |longest: u32| {
            let mut next = |below: u32| {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (state >> 16) % below
            };
            let length = next(longest + 1);
            (0..length).map(|_| ['a', 'B', 'é', 'œ', ' ', '-', '회'][next(7) as usize]).collect::<String>()
        };
        let mut found = 0;
        for _ in 0..2_000 {
            let words: Vec<_> = (0..6).map(|_| text(5)).collect();
            let excluded = ExcludedTitles::new(words.iter().map(String::as_str));
            for _ in 0..10 {
                let title = text(12);
                assert_eq!(excluded.hold(&title), one_by_one(&words, &title), "{title:?} with {words:?}");
                found += u32::from(excluded.hold(&title));
            }
        }
        assert!((2_000..18_000).contains(&found), "nearly always the same answer: {found}");
    }
}
