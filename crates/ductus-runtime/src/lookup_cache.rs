//! What `db(...).query/one` and `api(...).get` keep when the code asks (`{ cache: "1h" }`): one
//! cache for every interface of the engine, in memory only, bounded (`lookups.cache_mb`).
//!
//! An answer is read again when someone asks for it past its time, never on a timer: an idle engine
//! asks nothing. Many askers of one missing answer wait for one call. Nothing found isn't kept (the
//! caller says what counts), so a row added after a quarantine is found at the resend.

use anyhow::{Result, anyhow};
use futures_util::FutureExt;
use futures_util::future::{BoxFuture, Shared};
use std::collections::{BTreeMap, HashMap};
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

/// The largest answer kept: one query without a `WHERE` shouldn't push everything else out.
const LARGEST: usize = 1024 * 1024;
/// What an entry takes besides its texts, about.
const ENTRY: usize = 200;

/// How long an answer may be used.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Keep {
    /// Without asking again.
    pub fresh: Duration,
    /// Past that, and only when the source can't be reached.
    pub stale: Duration,
}

/// Where an answer came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum From {
    /// Kept, and within its time.
    Cache,
    /// The source, asked now (or by someone who asked first).
    Source,
    /// Kept and past its time: the source couldn't be reached.
    Stale,
}

/// What an answer says of the one kept before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Says {
    /// This is the answer now: keep it.
    This,
    /// There's nothing: don't keep that, nor what was there.
    Nothing,
    /// The source is in trouble (a 503): it says nothing of what was there.
    Trouble,
}

/// An answer's text, and what to do with it.
#[derive(Clone)]
pub struct Answer {
    pub text: Arc<str>,
    pub says: Says,
}

/// An error is shared by everyone who waited, so as its text (`TRANSIENT` marker included).
type Asked = Shared<BoxFuture<'static, Result<Answer, Arc<str>>>>;

struct Entry {
    text: Arc<str>,
    at: Instant,
    /// Its place in `order`.
    used: u64,
}

#[derive(Default)]
struct Inner {
    entries: HashMap<Arc<str>, Entry>,
    /// The least recently used first.
    order: BTreeMap<u64, Arc<str>>,
    next: u64,
    bytes: usize,
    asking: HashMap<Arc<str>, Asked>,
    /// Counts `clear`s: an answer asked for before one isn't kept after it.
    cleared: u64,
}

pub struct LookupCache {
    limit: usize,
    inner: Mutex<Inner>,
}

/// What the cache holds now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Held {
    pub answers: usize,
    pub bytes: usize,
}

fn size(key: &str, text: &str) -> usize {
    key.len() + text.len() + ENTRY
}

impl Inner {
    fn touch(&mut self, key: &str) {
        let next = self.next;
        if let Some(e) = self.entries.get_mut(key)
            && let Some(key) = self.order.remove(&e.used)
        {
            e.used = next;
            self.order.insert(next, key);
            self.next += 1;
        }
    }

    fn remove(&mut self, key: &str) {
        if let Some(e) = self.entries.remove(key) {
            self.order.remove(&e.used);
            self.bytes -= size(key, &e.text);
        }
    }

    fn keep(&mut self, key: &Arc<str>, text: &Arc<str>, limit: usize) {
        self.remove(key);
        let size = size(key, text);
        if text.len() > LARGEST || size > limit {
            return;
        }
        self.bytes += size;
        self.entries.insert(key.clone(), Entry { text: text.clone(), at: Instant::now(), used: self.next });
        self.order.insert(self.next, key.clone());
        self.next += 1;
        while self.bytes > limit
            && let Some((_, oldest)) = self.order.first_key_value()
        {
            let oldest = oldest.clone();
            self.remove(&oldest);
        }
    }
}

impl LookupCache {
    pub fn new(limit: usize) -> Self {
        Self { limit, inner: Mutex::default() }
    }

    fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The answer kept under `key` if it's within its time.
    pub fn fresh(&self, key: &str, keep: Keep) -> Option<Arc<str>> {
        let mut inner = self.lock();
        let text = inner.entries.get(key).filter(|e| e.at.elapsed() < keep.fresh)?.text.clone();
        inner.touch(key);
        Some(text)
    }

    /// The answer under `key`: kept, or `ask`ed for (once, however many want it). `unreachable`
    /// says whether an error is the source being down, when an older answer may do (as for `Says::Trouble`).
    pub async fn get<F>(
        self: &Arc<Self>,
        key: Arc<str>,
        keep: Keep,
        unreachable: fn(&str) -> bool,
        ask: impl FnOnce() -> F,
    ) -> Result<(Arc<str>, From)>
    where
        F: Future<Output = Result<Answer>> + Send + 'static,
    {
        if let Some(text) = self.fresh(&key, keep) {
            return Ok((text, From::Cache));
        }
        let asked = {
            let mut inner = self.lock();
            match inner.asking.get(&key) {
                Some(asked) => asked.clone(),
                None => {
                    let (cache, name, cleared, call) = (self.clone(), key.clone(), inner.cleared, ask());
                    let asked = async move {
                        let answer = call.await;
                        let mut inner = cache.lock();
                        if inner.cleared == cleared {
                            inner.asking.remove(&name);
                        }
                        let answer = answer.map_err(|e| Arc::from(format!("{e:#}")))?;
                        if inner.cleared == cleared {
                            match answer.says {
                                Says::This => inner.keep(&name, &answer.text, cache.limit),
                                Says::Nothing => inner.remove(&name),
                                Says::Trouble => {}
                            }
                        }
                        Ok(answer)
                    }
                    .boxed()
                    .shared();
                    inner.asking.insert(key.clone(), asked.clone());
                    asked
                }
            }
        };
        let asked = asked.await;
        let down = match &asked {
            Ok(answer) => answer.says == Says::Trouble,
            Err(error) => unreachable(error),
        };
        if down && !keep.stale.is_zero() {
            let within = keep.fresh.saturating_add(keep.stale);
            if let Some(old) = self.lock().entries.get(&key).filter(|e| e.at.elapsed() < within) {
                return Ok((old.text.clone(), From::Stale));
            }
        }
        asked.map(|a| (a.text, From::Source)).map_err(|error| anyhow!("{error}"))
    }

    /// Forget everything; answers being asked for now aren't kept either.
    pub fn clear(&self) -> Held {
        let mut inner = self.lock();
        let held = Held { answers: inner.entries.len(), bytes: inner.bytes };
        *inner = Inner { cleared: inner.cleared + 1, ..Inner::default() };
        held
    }

    pub fn limit(&self) -> usize {
        self.limit
    }

    pub fn held(&self) -> Held {
        let inner = self.lock();
        Held { answers: inner.entries.len(), bytes: inner.bytes }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const HOUR: Keep = Keep { fresh: Duration::from_secs(3600), stale: Duration::ZERO };
    const PAST: Keep = Keep { fresh: Duration::ZERO, stale: Duration::ZERO };

    fn down(e: &str) -> bool {
        e.contains("down")
    }

    fn text(s: &str, keep: bool) -> Result<Answer> {
        Ok(Answer { text: s.into(), says: if keep { Says::This } else { Says::Nothing } })
    }

    async fn ask(c: &Arc<LookupCache>, key: &str, keep: Keep, answer: Result<Answer>) -> Result<(String, From)> {
        c.get(key.into(), keep, down, || async { answer }).await.map(|(t, from)| (t.to_string(), from))
    }

    #[tokio::test]
    async fn an_answer_is_kept_for_its_time_and_nothing_found_is_not() {
        let c = Arc::new(LookupCache::new(1 << 20));
        assert_eq!(ask(&c, "a", HOUR, text("1", true)).await.unwrap(), ("1".into(), From::Source));
        assert_eq!(ask(&c, "a", HOUR, text("2", true)).await.unwrap(), ("1".into(), From::Cache));
        assert_eq!(ask(&c, "a", PAST, text("3", true)).await.unwrap(), ("3".into(), From::Source), "its own time");
        assert_eq!(ask(&c, "a", HOUR, text("4", true)).await.unwrap(), ("3".into(), From::Cache), "the newer one");
        // Gone at the source: the old answer goes too.
        assert_eq!(ask(&c, "a", PAST, text("[]", false)).await.unwrap(), ("[]".into(), From::Source));
        assert_eq!(ask(&c, "a", HOUR, text("5", true)).await.unwrap(), ("5".into(), From::Source));
        assert_eq!(c.clear().answers, 1);
        assert_eq!((c.held(), c.fresh("a", HOUR)), (Held::default(), None));
    }

    #[tokio::test]
    async fn many_askers_wait_for_one_call() {
        let c = Arc::new(LookupCache::new(1 << 20));
        let calls = Arc::new(AtomicUsize::new(0));
        for (key, answer) in [("found", true), ("nothing", false)] {
            calls.store(0, Ordering::SeqCst);
            let wait = (0..50).map(|_| {
                let calls = calls.clone();
                c.get(key.into(), HOUR, down, move || async move {
                    calls.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    text("x", answer)
                })
            });
            let all = futures_util::future::join_all(wait).await;
            assert!(all.iter().all(|a| &*a.as_ref().unwrap().0 == "x"), "{key}");
            assert_eq!(calls.load(Ordering::SeqCst), 1, "{key}");
        }
    }

    #[tokio::test]
    async fn an_old_answer_is_used_only_when_allowed_and_the_source_is_down() {
        let c = Arc::new(LookupCache::new(1 << 20));
        let stale = Keep { stale: Duration::from_secs(60), ..PAST };
        ask(&c, "a", HOUR, text("1", true)).await.unwrap();
        assert!(ask(&c, "a", PAST, Err(anyhow!("it's down"))).await.is_err(), "not unless the code says so");
        assert_eq!(ask(&c, "a", stale, Err(anyhow!("it's down"))).await.unwrap(), ("1".into(), From::Stale));
        let wrong = ask(&c, "a", stale, Err(anyhow!("no such column"))).await.unwrap_err();
        assert_eq!(wrong.to_string(), "no such column", "a mistake isn't hidden by an old answer");
        assert!(ask(&c, "b", stale, Err(anyhow!("it's down"))).await.is_err(), "nothing kept");
        let trouble = || Ok(Answer { text: "503".into(), says: Says::Trouble });
        assert_eq!(ask(&c, "a", PAST, trouble()).await.unwrap(), ("503".into(), From::Source), "the code decides");
        assert_eq!(ask(&c, "a", stale, trouble()).await.unwrap(), ("1".into(), From::Stale), "and it was left alone");
        assert_eq!(ask(&c, "a", stale, text("2", true)).await.unwrap(), ("2".into(), From::Source), "back up");
    }

    #[tokio::test]
    async fn it_stays_within_its_size_least_recently_used_out_first() {
        let c = Arc::new(LookupCache::new(3 * (ENTRY + 101)));
        let big = "x".repeat(100);
        for key in ["a", "b", "c"] {
            ask(&c, key, HOUR, text(&big, true)).await.unwrap();
        }
        assert_eq!(ask(&c, "a", HOUR, text("", true)).await.unwrap().1, From::Cache);
        ask(&c, "d", HOUR, text(&big, true)).await.unwrap();
        assert_eq!(c.held().answers, 3);
        assert!(c.fresh("b", HOUR).is_none() && c.fresh("a", HOUR).is_some() && c.fresh("d", HOUR).is_some());
        ask(&c, "huge", HOUR, text(&"x".repeat(5000), true)).await.unwrap();
        assert!(c.fresh("huge", HOUR).is_none() && c.held().answers == 3, "too large to keep, and nothing left for it");
    }

    #[tokio::test]
    async fn an_answer_asked_for_before_a_clear_is_not_kept_after_it() {
        let c = Arc::new(LookupCache::new(1 << 20));
        let asking = c.get("a".into(), HOUR, down, || async {
            tokio::time::sleep(Duration::from_millis(50)).await;
            text("old", true)
        });
        let clearing = async {
            tokio::time::sleep(Duration::from_millis(10)).await;
            c.clear();
            ask(&c, "a", HOUR, text("new", true)).await.unwrap()
        };
        let (old, new) = tokio::join!(asking, clearing);
        assert_eq!((&*old.unwrap().0, new), ("old", ("new".into(), From::Source)));
        assert_eq!(&*c.fresh("a", HOUR).unwrap(), "new");
    }
}
