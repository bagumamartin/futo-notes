use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use futo_notes_search::{
    SearchConfig, SearchEngine, SearchHit, SearchStatus, StatusObserver, DEFAULT_TOPK,
};

use crate::contract::FileChange;

const RETRY_COOLDOWN: Duration = Duration::from_secs(15);

#[derive(Default)]
struct SearchState {
    engine: Option<SearchEngine>,
    pending: Option<(PathBuf, StatusObserver)>,
    last_start_failure: Option<Instant>,
}

pub(crate) struct SearchLifecycle {
    state: Mutex<SearchState>,
    retry_cooldown: Duration,
}

impl SearchLifecycle {
    pub(crate) fn new() -> Self {
        Self {
            state: Mutex::new(SearchState::default()),
            retry_cooldown: RETRY_COOLDOWN,
        }
    }

    pub(crate) fn start(
        &self,
        root: &Path,
        index_dir: PathBuf,
        on_status: StatusObserver,
    ) -> Result<(), String> {
        let mut state = self.lock()?;
        if state.engine.is_some() {
            return Ok(());
        }
        state.pending = Some((index_dir, on_status));
        try_start(root, &mut state)
    }

    pub(crate) fn search(
        &self,
        root: &Path,
        query: &str,
        limit: Option<usize>,
    ) -> Result<Vec<SearchHit>, String> {
        let mut state = self.lock()?;
        ensure_engine(root, &mut state, self.retry_cooldown);
        match state.engine.as_ref() {
            Some(engine) => engine.query(query, limit.unwrap_or(DEFAULT_TOPK)),
            None => Ok(Vec::new()),
        }
    }

    pub(crate) fn status(&self, root: &Path) -> SearchStatus {
        let Ok(mut state) = self.state.lock() else {
            return SearchStatus::default();
        };
        ensure_engine(root, &mut state, self.retry_cooldown);
        state
            .engine
            .as_ref()
            .map(SearchEngine::status)
            .unwrap_or_default()
    }

    pub(crate) fn rebuild(&self, root: &Path) {
        let Ok(mut state) = self.state.lock() else {
            return;
        };
        ensure_engine(root, &mut state, self.retry_cooldown);
        if let Some(engine) = state.engine.as_ref() {
            engine.rescan();
        }
    }

    pub(crate) fn publish(&self, changes: &[FileChange]) {
        let Ok(state) = self.state.lock() else {
            return;
        };
        let Some(engine) = state.engine.as_ref() else {
            return;
        };
        for change in changes {
            match change {
                FileChange::Changed(path) => engine.notify_changed(path.clone()),
                FileChange::Removed(path) => engine.notify_removed(path.clone()),
                FileChange::Renamed { from, to } => engine.notify_renamed(from.clone(), to.clone()),
            }
        }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, SearchState>, String> {
        self.state
            .lock()
            .map_err(|_| "search lock poisoned".to_owned())
    }
}

fn try_start(root: &Path, state: &mut SearchState) -> Result<(), String> {
    let Some((index_dir, on_status)) = state.pending.clone() else {
        return Ok(());
    };
    match SearchEngine::start(
        SearchConfig {
            notes_root: root.to_owned(),
            index_dir,
        },
        on_status,
    ) {
        Ok(engine) => {
            state.engine = Some(engine);
            state.last_start_failure = None;
            Ok(())
        }
        Err(error) => {
            state.last_start_failure = Some(Instant::now());
            Err(error)
        }
    }
}

fn ensure_engine(root: &Path, state: &mut SearchState, retry_cooldown: Duration) {
    if state.engine.is_some() || state.pending.is_none() {
        return;
    }
    if state
        .last_start_failure
        .is_some_and(|at| at.elapsed() < retry_cooldown)
    {
        return;
    }
    let _ = try_start(root, state);
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::Arc;

    use crate::test_support::TestRoot;

    use super::*;

    #[test]
    fn failed_start_retries_only_after_the_cooldown() {
        let vault = TestRoot::new("search-vault");
        let index_parent = TestRoot::new("search-index");
        let index = index_parent.path().join("blocked");
        fs::write(&index, "not a directory").unwrap();
        let lifecycle = SearchLifecycle::new();

        assert!(lifecycle
            .start(vault.path(), index.clone(), Arc::new(|_| {}))
            .is_err());
        assert!(lifecycle.state.lock().unwrap().engine.is_none());
        fs::remove_file(&index).unwrap();
        assert!(lifecycle
            .search(vault.path(), "anything", None)
            .unwrap()
            .is_empty());
        assert!(lifecycle.state.lock().unwrap().engine.is_none());

        lifecycle.state.lock().unwrap().last_start_failure = None;
        let _ = lifecycle.search(vault.path(), "anything", None);

        assert!(lifecycle.state.lock().unwrap().engine.is_some());
    }
}
