//! Paging a list the engine builds in memory (interfaces, people, reports): one shape for every
//! long list in the API (decisions.md "0.8.7"). The list is sorted by a key unique to each item
//! whose string order is the list's order; `next_before` is the last key a page held, and the next
//! page starts after it. The key is opaque to callers (they pass back what they were given), so a
//! list can change how it sorts without breaking a client.
//!
//! An item whose key changes between two pages (an interface whose health changed, when the list
//! is worst first) can be listed twice or missed once: callers drop repeats (the web UI does, by
//! name), and the nuance "A list sorted worst first can move while you page it" says so.

/// Page size when the caller doesn't say.
pub const DEFAULT: usize = 100;
/// The most a page holds.
pub const MAX: usize = 1000;

/// The page size asked for: `limit` (0 is allowed: only the counts), at most [`MAX`].
pub fn limit(asked: Option<usize>) -> usize {
    asked.unwrap_or(DEFAULT).min(MAX)
}

/// One page of `items`, already sorted by `key` (unique, ascending): those after `before`, at most
/// `limit`; and the cursor for the next page, absent on the last.
pub fn of<T>(
    items: Vec<T>,
    key: impl Fn(&T) -> String,
    before: Option<&str>,
    limit: usize,
) -> (Vec<T>, Option<String>) {
    let before = before.filter(|b| !b.is_empty());
    let mut rest = items.into_iter().filter(|i| before.is_none_or(|b| key(i).as_str() > b)).peekable();
    let page: Vec<T> = rest.by_ref().take(limit).collect();
    let more = rest.peek().is_some();
    let next = if more && limit > 0 { page.last().map(&key) } else { None };
    (page, next)
}

/// Every word of `q` (ignoring case) is in one of `fields`: the search boxes' rule.
pub fn matches(q: &str, fields: &[&str]) -> bool {
    let haystack = fields.join(" ").to_lowercase();
    q.to_lowercase().split_whitespace().all(|w| haystack.contains(w))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(n: &u32) -> String {
        format!("{n:03}")
    }

    #[test]
    fn pages_follow_on_and_the_last_has_no_cursor() {
        let all: Vec<u32> = (1..=5).collect();
        let (first, next) = of(all.clone(), key, None, 2);
        assert_eq!((first, next.as_deref()), (vec![1, 2], Some("002")));
        let (second, next) = of(all.clone(), key, next.as_deref(), 2);
        assert_eq!((second, next.as_deref()), (vec![3, 4], Some("004")));
        let (last, next) = of(all.clone(), key, next.as_deref(), 2);
        assert_eq!((last, next), (vec![5], None));
        // A page that ends exactly at the end says so (no empty page to fetch).
        assert_eq!(of(all.clone(), key, Some("003"), 2), (vec![4, 5], None));
        // Nothing asked for: no items, no cursor (the caller reads only the counts).
        assert_eq!(of(all, key, None, 0), (vec![], None));
    }

    #[test]
    fn a_cursor_past_an_item_that_left_still_lands() {
        // Item 3 is gone when the second page is read: the page starts after where 3 would be.
        assert_eq!(of(vec![1, 2, 4, 5], key, Some("003"), 10), (vec![4, 5], None));
        assert_eq!(of(vec![1u32], key, Some(""), 10), (vec![1], None), "an empty cursor is the first page");
    }

    #[test]
    fn limits_and_search() {
        assert_eq!((limit(None), limit(Some(0)), limit(Some(5_000))), (DEFAULT, 0, MAX));
        assert!(matches("ADT lab", &["adt-lab", "Lab results"]));
        assert!(matches("", &["anything"]));
        assert!(!matches("adt pharmacy", &["adt-lab", "mllp 0.0.0.0:6661"]));
    }
}
