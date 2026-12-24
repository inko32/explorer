//! Name search below the current folder. Results stream in from a worker
//! thread and replace the folder listing until the search is closed
//! (Escape, navigation, or clearing the box).

use crate::fs::{Entry, Job, OpId};

use super::explorer::Explorer;

/// Recent queries kept in the settings.
const RECENT: usize = 20;

#[derive(Debug, Clone)]
pub struct Search {
    pub id: OpId,
    pub query: String,
    pub recursive: bool,
    pub done: bool,
}

impl Explorer {
    pub(crate) fn start_search(&mut self, query: String) {
        self.stop_search(false);
        let query = query.trim().to_string();
        if query.is_empty() {
            self.request_listing();
            return;
        }
        let id = self.sched.next_id();
        self.sched.send(Job::Search { id, root: self.cwd.clone(), query: query.clone(), recursive: self.search_recursive });
        self.settings.recent_searches.retain(|q| q != &query);
        self.settings.recent_searches.insert(0, query.clone());
        self.settings.recent_searches.truncate(RECENT);
        self.entries.clear();
        self.selected.clear();
        self.focus_item = None;
        self.renaming = None;
        self.refresh_it_label_lines();
        self.search = Some(Search { id, query, recursive: self.search_recursive, done: false });
        self.status = "Searching…".into();
    }

    /// Cancel the running search; `relist` restores the folder listing.
    pub(crate) fn stop_search(&mut self, relist: bool) {
        if let Some(s) = self.search.take() {
            self.sched.cancel(s.id);
            self.status.clear();
            if relist {
                self.request_listing();
            }
        }
    }

    /// Stop the worker but keep the results; false when no search runs.
    pub(crate) fn halt_search(&mut self) -> bool {
        let Some(s) = self.search.as_mut().filter(|s| !s.done) else { return false };
        self.sched.cancel(s.id);
        s.done = true;
        let n = self.entries.len();
        self.status = format!("{n} item{} found (stopped)", if n == 1 { "" } else { "s" });
        true
    }

    pub(crate) fn search_batch(&mut self, id: OpId, entries: Vec<Entry>, done: bool) {
        // a halted search ignores batches that were already in flight
        let Some(s) = self.search.as_mut().filter(|s| s.id == id && !s.done) else { return };
        s.done = done;
        let show_hidden = self.show_hidden;
        let kind = self.kind_filter;
        self.entries.extend(
            entries
                .into_iter()
                .filter(|e| show_hidden || !e.is_hidden)
                .filter(|e| kind.is_none_or(|k| !e.is_dir() && k.matches(&e.name))),
        );
        self.apply_sort();
        let n = self.entries.len();
        self.status = if done {
            format!("{n} item{} found", if n == 1 { "" } else { "s" })
        } else {
            format!("{n} found · searching…")
        };
    }
}
