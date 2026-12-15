use std::marker::PhantomData;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use crate::search::{
    search_range_with_match_collection, search_range_with_sort, search_with_match_cache,
    search_with_sort, MatchBitmap, SearchOutput, SearchResult, SearchSortMode, RESULT_LIMIT,
};
use crate::store::ItemsSource;
use crossbeam_channel::{bounded, Receiver, Sender};

pub trait SearchSnapshotProvider<S>: Send + Sync + 'static
where
    S: ItemsSource + Send + Sync + 'static,
{
    fn snapshot(&self) -> Option<Arc<S>>;
    fn snapshot_version(&self) -> u64;
    fn is_done(&self) -> bool;
    /// Register a coalescing wake signal. Return true only if every publication
    /// and completion change sends it; otherwise the search retains polling.
    fn subscribe_updates(&self, _wake: Sender<()>) -> bool {
        false
    }
    /// True only when every publication preserves all existing indices and payloads.
    fn is_append_only(&self) -> bool {
        false
    }
    /// Source records left out of the snapshot, such as lines over a length
    /// limit. Pickers show a non-zero count beside the totals.
    fn skipped_items(&self) -> usize {
        0
    }
}

#[derive(Clone, Debug)]
pub struct FuzzySearchUpdate {
    pub session_id: u64,
    pub generation: u64,
    pub query: String,
    pub results: Vec<SearchResult>,
    pub matched: usize,
    pub searched: usize,
    pub total: usize,
    pub source_version: u64,
    pub source_done: bool,
}

pub struct FuzzySearchSession<S, P>
where
    S: ItemsSource + Send + Sync + 'static,
    P: SearchSnapshotProvider<S>,
{
    inner: Arc<FuzzySearcherInner<S, P>>,
}

struct FuzzySearcherInner<S, P>
where
    S: ItemsSource + Send + Sync + 'static,
    P: SearchSnapshotProvider<S>,
{
    session_id: u64,
    provider: Arc<P>,
    sort_mode: SearchSortMode,
    query: Mutex<String>,
    search_version: AtomicU64,
    cancelled: AtomicBool,

    signal_tx: Sender<()>,
    signal_rx: Receiver<()>,
    updates_tx: Sender<FuzzySearchUpdate>,
    observer: Option<Arc<dyn Fn(FuzzySearchUpdate, Arc<S>) + Send + Sync>>,
    append_only: bool,
    source_notifies: bool,
    _snapshot: PhantomData<S>,
}

#[derive(Default)]
struct SearchCache {
    snapshot_version: Option<u64>,
    query: String,
    searched_len: usize,
    results: Vec<SearchResult>,
    matched: usize,
    match_bitmap: Option<MatchBitmap>,
}

impl<S, P> Clone for FuzzySearchSession<S, P>
where
    S: ItemsSource + Send + Sync + 'static,
    P: SearchSnapshotProvider<S>,
{
    fn clone(&self) -> Self {
        Self {
            inner: Arc::clone(&self.inner),
        }
    }
}

impl<S, P> FuzzySearchSession<S, P>
where
    S: ItemsSource + Send + Sync + 'static,
    P: SearchSnapshotProvider<S>,
{
    pub fn new(
        session_id: u64,
        provider: Arc<P>,
        initial_query: String,
        updates_tx: Sender<FuzzySearchUpdate>,
    ) -> Self {
        Self::new_with_sort(
            session_id,
            provider,
            initial_query,
            updates_tx,
            SearchSortMode::Score,
        )
    }

    pub fn new_with_sort(
        session_id: u64,
        provider: Arc<P>,
        initial_query: String,
        updates_tx: Sender<FuzzySearchUpdate>,
        sort_mode: SearchSortMode,
    ) -> Self {
        let (signal_tx, signal_rx) = bounded(1);
        let source_notifies = provider.subscribe_updates(signal_tx.clone());
        Self {
            inner: Arc::new(FuzzySearcherInner {
                session_id,
                provider,
                sort_mode,
                query: Mutex::new(initial_query),
                search_version: AtomicU64::new(0),
                cancelled: AtomicBool::new(false),
                signal_tx,
                signal_rx,
                updates_tx,
                observer: None,
                append_only: true,
                source_notifies,
                _snapshot: PhantomData,
            }),
        }
    }

    /// Snapshot-aware/coalescing consumers can retain the exact searched source.
    /// Existing channel constructors retain their append-only cache behavior.
    pub fn new_with_snapshot_observer(
        session_id: u64,
        provider: Arc<P>,
        initial_query: String,
        sort_mode: SearchSortMode,
        observer: impl Fn(FuzzySearchUpdate, Arc<S>) + Send + Sync + 'static,
    ) -> Self {
        let append_only = provider.is_append_only();
        let (tx, _) = bounded(1);
        let mut session = Self::new_with_sort(session_id, provider, initial_query, tx, sort_mode);
        let inner = Arc::get_mut(&mut session.inner).expect("new search session is uniquely owned");
        inner.observer = Some(Arc::new(observer));
        inner.append_only = append_only;
        session
    }

    pub fn start(&self) {
        let inner = Arc::clone(&self.inner);

        thread::spawn(move || {
            inner.run_loop();
        });

        self.signal();
    }

    pub fn stop(&self) {
        self.inner.cancelled.store(true, Ordering::Release);
        self.signal();
    }

    pub fn set_query(&self, query: String) {
        {
            let mut current = self.inner.query.lock().expect("search query poisoned");
            if *current == query {
                return;
            }

            *current = query;
        }

        self.inner.search_version.fetch_add(1, Ordering::AcqRel);
        self.signal();
    }

    fn signal(&self) {
        let _ = self.inner.signal_tx.try_send(());
    }
}

impl<S, P> FuzzySearcherInner<S, P>
where
    S: ItemsSource + Send + Sync + 'static,
    P: SearchSnapshotProvider<S>,
{
    fn run_loop(self: &Arc<Self>) {
        let mut last_completed_version = None;
        let mut last_snapshot_version = None;
        let mut last_source_done = false;
        let mut cache = SearchCache::default();
        loop {
            if self.cancelled.load(Ordering::Acquire) {
                return;
            }

            let (version, snapshot_version, scanning, source_done) = {
                (
                    self.search_version.load(Ordering::Acquire),
                    self.provider.snapshot_version(),
                    !self.provider.is_done(),
                    self.provider.is_done(),
                )
            };

            if last_completed_version != Some(version)
                || last_snapshot_version != Some(snapshot_version)
                || last_source_done != source_done
            {
                self.run_search_generation(version, snapshot_version, &mut cache);
                last_completed_version = Some(version);
                last_snapshot_version = Some(snapshot_version);
                last_source_done = source_done;
            }

            let timeout = if scanning {
                Duration::from_millis(50)
            } else {
                Duration::from_millis(250)
            };

            if self.source_notifies {
                let _ = self.signal_rx.recv();
            } else {
                let _ = self.signal_rx.recv_timeout(timeout);
            }
        }
    }

    fn run_search_generation(&self, version: u64, _snapshot_version: u64, cache: &mut SearchCache) {
        let query = self.query.lock().expect("search query poisoned").clone();

        let Some(snapshot) = self.provider.snapshot() else {
            return;
        };

        let source_done = self.provider.is_done();
        let total = snapshot.len();

        let should_cancel = || {
            self.cancelled.load(Ordering::Acquire)
                || self.search_version.load(Ordering::Acquire) != version
        };

        let cacheable = is_plain_fuzzy_term(&query);
        let compatible_source =
            self.append_only || cache.snapshot_version == Some(snapshot.version());
        let use_incremental =
            compatible_source && cache.query == query && cache.searched_len <= total;
        let use_extension_cache = compatible_source
            && cacheable
            && is_compatible_query_extension(&cache.query, &query)
            && cache.searched_len <= total
            && cache.match_bitmap.is_some();
        let output = if use_incremental {
            let delta = if cacheable {
                search_range_with_match_collection(
                    Arc::clone(&snapshot),
                    &query,
                    cache.searched_len..total,
                    self.sort_mode,
                    should_cancel,
                )
            } else {
                search_range_with_sort(
                    Arc::clone(&snapshot),
                    &query,
                    cache.searched_len..total,
                    self.sort_mode,
                    should_cancel,
                )
            };
            let Some(delta) = delta else {
                return;
            };
            // What the source says comes first goes on doing so as more is
            // found, as for its groups.
            let plan = crate::store::search_plan(snapshot.as_ref(), &query);
            merge_cached_search(cache, &query, delta, self.sort_mode, snapshot.as_ref(), plan.as_ref())
        } else if use_extension_cache {
            let Some(output) = search_with_match_cache(
                Arc::clone(&snapshot),
                &query,
                self.sort_mode,
                should_cancel,
                cache.match_bitmap.as_ref(),
            ) else {
                return;
            };
            *cache = SearchCache {
                snapshot_version: Some(snapshot.version()),
                query,
                searched_len: output.total,
                results: output.results.clone(),
                matched: output.matched,
                match_bitmap: output.match_bitmap.clone(),
            };
            output
        } else {
            let output = if cacheable {
                search_with_match_cache(
                    Arc::clone(&snapshot),
                    &query,
                    self.sort_mode,
                    should_cancel,
                    None,
                )
            } else {
                search_with_sort(Arc::clone(&snapshot), &query, self.sort_mode, should_cancel)
            };
            let Some(output) = output else {
                return;
            };
            *cache = SearchCache {
                snapshot_version: Some(snapshot.version()),
                query,
                searched_len: output.total,
                results: output.results.clone(),
                matched: output.matched,
                match_bitmap: output.match_bitmap.clone(),
            };
            output
        };
        if should_cancel() {
            return;
        }

        cache.snapshot_version = Some(snapshot.version());
        let update = FuzzySearchUpdate {
            session_id: self.session_id,
            generation: version,
            query: cache.query.clone(),
            results: output.results,
            matched: output.matched,
            searched: output.total,
            total,
            source_version: snapshot.version(),
            source_done,
        };
        if let Some(observer) = &self.observer {
            observer(update, snapshot);
        } else {
            let _ = self.updates_tx.send(update);
        }
    }
}

fn merge_cached_search<S: ItemsSource>(
    cache: &mut SearchCache,
    query: &str,
    delta: SearchOutput,
    sort_mode: SearchSortMode,
    snapshot: &S,
    plan: &(dyn crate::store::SearchPlan + '_),
) -> SearchOutput {
    // What a source shows for a row may change as rows are added, as a
    // table's columns widen: a row found before is shown as it is now.
    for result in &mut cache.results {
        if let Some(shown) = plan.display_text(result.node_index) {
            result.path = shown;
        }
    }
    cache.query = query.to_owned();
    cache.searched_len = delta.total;
    cache.matched += delta.matched;
    if let Some(delta_bitmap) = &delta.match_bitmap {
        if let Some(bitmap) = &mut cache.match_bitmap {
            bitmap.merge(delta_bitmap);
        } else {
            cache.match_bitmap = Some(delta_bitmap.clone());
        }
    }

    if !plan.fuzzy_query().is_empty() {
        // Those a search keeps are the best of them all, or the first in
        // the source's order, and only then put in the order the source
        // sets: so are those found before and those found now together.
        cache.results.extend(delta.results);
        match sort_mode {
            // As a search ranks them: after the score, by how long what is
            // searched is, which is not always what is shown.
            SearchSortMode::Score => {
                let mut stack = [0u8; 4096];
                let mut heap = Vec::new();
                cache.results.sort_by_cached_key(|result| {
                    let length = snapshot.get_string(result.node_index, &mut stack, &mut heap).len();
                    (std::cmp::Reverse(result.score), length, result.node_index)
                });
            }
            SearchSortMode::SourceOrder => cache.results.sort_by_key(|result| result.node_index),
        }
        cache.results.truncate(RESULT_LIMIT);
        crate::search::apply_custom_sort(&mut cache.results, plan);
    } else if plan.has_custom_sort() {
        // Nothing to rank by: the first in the order the source sets, which
        // those found before and those found now each are in but not
        // together.
        cache.results.extend(delta.results);
        crate::search::apply_custom_sort(&mut cache.results, plan);
        cache.results.truncate(RESULT_LIMIT);
    } else if cache.results.len() < RESULT_LIMIT {
        // The first in the source's order, as a search of them all leaves
        // them, whatever of the query left some out.
        let remaining = RESULT_LIMIT - cache.results.len();
        cache.results.extend(delta.results.into_iter().take(remaining));
    }

    SearchOutput {
        results: cache.results.clone(),
        matched: cache.matched,
        total: cache.searched_len,
        match_bitmap: cache.match_bitmap.clone(),
    }
}

fn is_plain_fuzzy_term(query: &str) -> bool {
    !query.is_empty()
        && !query.chars().any(|character| {
            character.is_whitespace() || matches!(character, '!' | '\'' | '^' | '$' | '|')
        })
}

fn is_compatible_query_extension(previous: &str, next: &str) -> bool {
    is_plain_fuzzy_term(previous)
        && is_plain_fuzzy_term(next)
        && next.len() > previous.len()
        && next.starts_with(previous)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot_store::SnapshotStore;
    use crate::store::FlatSnapshot;

    /// Rows in groups.
    struct Grouped {
        rows: FlatSnapshot<u32>,
    }
    impl ItemsSource for Grouped {
        type Item = u32;
        fn version(&self) -> u64 {
            self.rows.len() as u64
        }
        fn len(&self) -> usize {
            self.rows.len()
        }
        fn is_empty(&self) -> bool {
            self.rows.is_empty()
        }
        fn get_string<'a>(&'a self, i: usize, stack: &'a mut [u8], heap: &'a mut Vec<u8>) -> &'a [u8] {
            self.rows.get_string(i, stack, heap)
        }
        fn get_string_lossy(&self, i: usize, out: &mut Vec<u8>) -> String {
            self.rows.get_string_lossy(i, out)
        }
        fn item(&self, i: usize) -> Option<u32> {
            self.rows.item(i)
        }
        fn has_groups(&self) -> bool {
            true
        }
        fn group(&self, i: usize) -> Option<u32> {
            self.rows.item(i)
        }
    }

    #[test]
    fn rows_in_groups_stay_group_by_group_as_more_are_found() {
        // Each row's text, and its group.
        let rows = [("xb1", 1), ("xa1", 0), ("xb2", 1), ("xa2", 0)];
        let found = |query: &str| -> Vec<String> {
            let store = Arc::new(SnapshotStore::new_append_only());
            let (send, receive) = crossbeam_channel::unbounded();
            let session = FuzzySearchSession::new(1, store.clone(), query.to_owned(), send);
            session.start();
            let mut last = Vec::new();
            for shown in [2, 4] {
                let rows = FlatSnapshot::from_items(rows[..shown].iter().copied());
                store.publish(Arc::new(Grouped { rows }));
                let deadline = std::time::Instant::now() + Duration::from_secs(5);
                loop {
                    let left = deadline.saturating_duration_since(std::time::Instant::now());
                    let update = receive.recv_timeout(left).unwrap();
                    if update.searched == shown {
                        last = update.results.into_iter().map(|result| result.path).collect();
                        break;
                    }
                }
            }
            session.stop();
            last
        };
        // The rows found later are put among the first, by their groups.
        assert_eq!(found(""), ["xa1", "xa2", "xb1", "xb2"]);
        assert_eq!(found("x"), ["xa1", "xa2", "xb1", "xb2"]);
    }

    #[test]
    fn only_appended_plain_fuzzy_terms_are_cache_compatible() {
        assert!(is_compatible_query_extension("ru", "rust"));
        assert!(is_compatible_query_extension("日", "日本"));
        assert!(!is_compatible_query_extension("rust", "rus"));
        assert!(!is_compatible_query_extension("foo", "foo bar"));
        assert!(!is_compatible_query_extension("^foo", "^foobar"));
        assert!(!is_compatible_query_extension("", "f"));
    }
}
