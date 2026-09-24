//! Incremental text filter for a list.

/// A case-insensitive substring filter.
///
/// Each added character narrows the previous result instead of scanning the
/// whole list again. Each removed character restores the result before it.
#[derive(Debug, Clone, Default)]
pub struct ListFilter {
    query: String,
    /// `steps[i]` holds the matching item indices, in list order, for the
    /// first `i + 1` characters of `query`.
    steps: Vec<Vec<usize>>,
}

impl ListFilter {
    pub fn query(&self) -> &str {
        &self.query
    }

    /// The indices of the matching items, in list order. `None` means no
    /// filter: every item matches.
    pub fn matches(&self) -> Option<&[usize]> {
        self.steps.last().map(Vec::as_slice)
    }

    /// Add one character to the query.
    pub fn push<T: AsRef<str>>(&mut self, c: char, items: &[T]) {
        self.query.push(c);
        let needle = fold(&self.query);
        let found = |&i: &usize| fold(items[i].as_ref()).contains(&needle);
        let next = match self.steps.last() {
            Some(prev) => prev.iter().copied().filter(found).collect(),
            None => (0..items.len()).filter(found).collect(),
        };
        self.steps.push(next);
    }

    /// Remove the last character of the query.
    pub fn pop(&mut self) {
        if self.query.pop().is_some() {
            self.steps.pop();
        }
    }

    pub fn clear(&mut self) {
        self.query.clear();
        self.steps.clear();
    }
}

/// Lower-case each character on its own. Unlike `str::to_lowercase`, this
/// ignores context, so a longer query never matches more items.
fn fold(s: &str) -> String {
    s.chars().flat_map(char::to_lowercase).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const ITEMS: [&str; 5] = ["Apple", "apricot", "Banana", "grape", "pear"];

    #[test]
    fn no_query_matches_everything() {
        assert_eq!(ListFilter::default().matches(), None);
    }

    #[test]
    fn narrows_case_insensitively_and_restores_on_pop() {
        let mut f = ListFilter::default();
        f.push('a', &ITEMS);
        assert_eq!(f.matches(), Some(&[0, 1, 2, 3, 4][..]));
        f.push('p', &ITEMS);
        assert_eq!(f.matches(), Some(&[0, 1, 3][..]));
        f.push('R', &ITEMS);
        assert_eq!(f.matches(), Some(&[1][..]));
        assert_eq!(f.query(), "apR");
        f.pop();
        assert_eq!(f.matches(), Some(&[0, 1, 3][..]));
        f.pop();
        f.pop();
        assert_eq!(f.matches(), None);
        f.pop();
        assert_eq!(f.query(), "");
    }

    #[test]
    fn no_match_is_an_empty_result_not_no_filter() {
        let mut f = ListFilter::default();
        f.push('z', &ITEMS);
        assert_eq!(f.matches(), Some(&[][..]));
    }
}
