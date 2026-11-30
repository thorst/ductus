//! Paging a list the engine builds in memory (interfaces, people, reports): one shape for every
//! long list in the API (decisions.md "0.8.7"). The list is sorted by a key unique to each item
//! whose string order is the list's order; `next_before` is the last key a page held (base64url, so
//! a key with a `\0` or a space in it travels in a URL), and the next page starts after it. The
//! cursor is opaque to callers (they pass back what they were given), so a list can change how it
//! sorts without breaking a client.
//!
//! An item whose key changes between two pages (an interface whose health changed, when the list
//! is worst first) can be listed twice or missed once: callers drop repeats (the web UI does, by
//! name), and the nuance "A list sorted worst first can move while you page it" says so.

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use serde::Deserialize;

/// Where the last page ended: a `next_before` this engine gave, decoded. One it didn't give (not
/// base64url of text) is refused with a 400 when the query is read.
#[derive(Clone, Debug, PartialEq)]
pub struct Before(String);

impl<'de> Deserialize<'de> for Before {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        URL_SAFE_NO_PAD
            .decode(text.trim_end_matches('='))
            .ok()
            .and_then(|bytes| String::from_utf8(bytes).ok())
            .map(Before)
            .ok_or_else(|| serde::de::Error::custom("`before` is a `next_before` this list gave"))
    }
}

impl Before {
    /// The sort key it stands for.
    pub fn key(&self) -> &str {
        &self.0
    }
}

/// The cursor for a page that ended at `key`.
fn cursor(key: &str) -> String {
    URL_SAFE_NO_PAD.encode(key)
}

/// Page size when the caller doesn't say.
pub const DEFAULT: usize = 100;
/// The most a page holds.
pub const MAX: usize = 1000;

/// What a searchable list takes: the words, where the last page ended, how many. A handler that
/// takes more (an interface, a state) reads them from a second `Query` of its own, since a
/// flattened struct can't hold numbers in a query string.
#[derive(Deserialize, utoipa::IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct Search {
    /// Only those with every word of this in them (ignoring case).
    pub q: Option<String>,
    /// The previous page's `next_before`.
    #[param(value_type = Option<String>)]
    pub before: Option<Before>,
    /// Page size, at most 1,000 (default 100); 0 for only the counts.
    pub limit: Option<usize>,
}

impl Search {
    pub fn words(&self) -> &str {
        self.q.as_deref().unwrap_or_default()
    }

    /// One page of `items` (sorted by `key`) that match the words in `fields`, with the counts.
    pub fn page<T>(
        &self,
        items: Vec<T>,
        key: impl Fn(&T) -> String,
        fields: impl Fn(&T) -> Vec<&str>,
    ) -> (Vec<T>, Option<String>, usize) {
        let matched: Vec<T> = items.into_iter().filter(|i| matches(self.words(), &fields(i))).collect();
        let count = matched.len();
        let (page, next) = of(matched, key, self.before.as_ref(), limit(self.limit));
        (page, next, count)
    }
}

/// What a list with nothing to search takes (newest first, by an id or a time).
#[derive(Deserialize, utoipa::IntoParams, Default)]
#[into_params(parameter_in = Query)]
pub struct Cursor {
    /// The previous page's `next_before`.
    #[param(value_type = Option<String>)]
    pub before: Option<Before>,
    /// Page size, at most 1,000 (default 100); 0 for only the count.
    pub limit: Option<usize>,
}

impl Cursor {
    pub fn page<T>(&self, items: Vec<T>, key: impl Fn(&T) -> String) -> (Vec<T>, Option<String>) {
        of(items, key, self.before.as_ref(), limit(self.limit))
    }
}

/// A key part for a number listed largest first: its distance from the top, zero-padded so the
/// string order is the number order.
pub fn descending(n: u64) -> String {
    format!("{:020}", u64::MAX - n)
}

/// A key part for a number listed smallest first.
pub fn ascending(n: u64) -> String {
    format!("{n:020}")
}

/// The page size asked for: `limit` (0 is allowed: only the counts), at most [`MAX`].
pub fn limit(asked: Option<usize>) -> usize {
    asked.unwrap_or(DEFAULT).min(MAX)
}

/// One page of `items`, already sorted by `key` (unique, ascending): those after `before`, at most
/// `limit`; and the cursor for the next page, absent on the last.
pub fn of<T>(
    items: Vec<T>,
    key: impl Fn(&T) -> String,
    before: Option<&Before>,
    limit: usize,
) -> (Vec<T>, Option<String>) {
    let before = before.map(Before::key).filter(|b| !b.is_empty());
    let mut rest = items.into_iter().filter(|i| before.is_none_or(|b| key(i).as_str() > b)).peekable();
    let page: Vec<T> = rest.by_ref().take(limit).collect();
    let more = rest.peek().is_some();
    let next = if more && limit > 0 { page.last().map(|i| cursor(&key(i))) } else { None };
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

    /// A cursor as a caller sends it back: read from the query string.
    fn sent(cursor: &str) -> Before {
        serde_json::from_value(serde_json::json!(cursor)).unwrap()
    }

    fn at(key: &str) -> Before {
        Before(key.into())
    }

    #[test]
    fn pages_follow_on_and_the_last_has_no_cursor() {
        let all: Vec<u32> = (1..=5).collect();
        let (first, next) = of(all.clone(), key, None, 2);
        assert_eq!((first, next.clone()), (vec![1, 2], Some(cursor("002"))));
        let (second, next) = of(all.clone(), key, next.map(|c| sent(&c)).as_ref(), 2);
        assert_eq!((second, next.clone()), (vec![3, 4], Some(cursor("004"))));
        let (last, next) = of(all.clone(), key, next.map(|c| sent(&c)).as_ref(), 2);
        assert_eq!((last, next), (vec![5], None));
        // A page that ends exactly at the end says so (no empty page to fetch).
        assert_eq!(of(all.clone(), key, Some(&at("003")), 2), (vec![4, 5], None));
        // Nothing asked for: no items, no cursor (the caller reads only the counts).
        assert_eq!(of(all, key, None, 0), (vec![], None));
    }

    #[test]
    fn a_cursor_past_an_item_that_left_still_lands() {
        // Item 3 is gone when the second page is read: the page starts after where 3 would be.
        assert_eq!(of(vec![1, 2, 4, 5], key, Some(&at("003")), 10), (vec![4, 5], None));
        assert_eq!(of(vec![1u32], key, Some(&at("")), 10), (vec![1], None), "an empty cursor is the first page");
    }

    #[test]
    fn a_cursor_carries_any_key_and_refuses_what_it_didnt_give() {
        // `name\0owner`: a NUL (and spaces, slashes) can't travel raw in a URL; base64url can.
        let key = "lists-t2\0ann smith/x";
        let c = cursor(key);
        assert!(c.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_'), "{c}");
        assert_eq!(sent(&c).key(), key);
        assert_eq!(sent(&format!("{c}==")).key(), key, "padding is forgiven");
        let refused = serde_json::from_value::<Before>(serde_json::json!("not a cursor!")).unwrap_err();
        assert!(refused.to_string().contains("`before` is a `next_before` this list gave"), "{refused}");
    }

    #[test]
    fn limits_and_search() {
        assert_eq!((limit(None), limit(Some(0)), limit(Some(5_000))), (DEFAULT, 0, MAX));
        assert!(matches("ADT lab", &["adt-lab", "Lab results"]));
        assert!(matches("", &["anything"]));
        assert!(!matches("adt pharmacy", &["adt-lab", "mllp 0.0.0.0:6661"]));
    }

    #[test]
    fn number_keys_sort_as_numbers() {
        assert!(ascending(9) < ascending(10));
        assert!(descending(10) < descending(9), "largest first");
        assert!(descending(u64::MAX) < descending(0));
    }

    #[test]
    fn a_search_counts_what_matches_before_paging() {
        let s = Search { q: Some("b".into()), before: None, limit: Some(1) };
        let names = vec!["ab", "ba", "bb", "cc"];
        let (page, next, matched) = s.page(names, |n| n.to_string(), |n| vec![*n]);
        assert_eq!((page, next, matched), (vec!["ab"], Some(cursor("ab")), 3));
    }
}
