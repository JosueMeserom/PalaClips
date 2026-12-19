use std::time::{Duration, Instant};

use crate::clips::LibraryChange;

const REFRESH_DELAY: Duration = Duration::from_millis(200);

#[derive(Debug, Default)]
pub struct PendingRefresh {
    removed: Vec<String>,
    due_at: Option<Instant>,
}

impl PendingRefresh {
    pub fn due_at(&self) -> Option<Instant> {
        self.due_at
    }

    pub fn push(&mut self, change: LibraryChange, now: Instant) {
        self.removed.extend(change.removed);
        self.due_at = Some(now + REFRESH_DELAY);
    }

    pub fn take(&mut self, now: Instant) -> Option<LibraryChange> {
        self.due_at.take_if(|due_at| now >= *due_at)?;
        Some(LibraryChange {
            removed: std::mem::take(&mut self.removed),
        })
    }

    pub fn cancel(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn removed(paths: &[&str]) -> LibraryChange {
        LibraryChange {
            removed: paths.iter().map(|path| (*path).to_owned()).collect(),
        }
    }

    fn taken(pending: &mut PendingRefresh, now: Instant) -> Option<Vec<String>> {
        pending.take(now).map(|change| change.removed)
    }

    #[test]
    fn a_deleted_clip_refreshes_the_list_without_reopening_the_page() {
        let start = Instant::now();
        let mut pending = PendingRefresh::default();
        pending.push(removed(&[r"C:\Clips\a.mp4"]), start);
        assert_eq!(
            taken(&mut pending, start + REFRESH_DELAY),
            Some(vec![r"C:\Clips\a.mp4".into()])
        );
    }

    #[test]
    fn changes_close_together_refresh_once_with_every_removed_clip() {
        let start = Instant::now();
        let last = start + Duration::from_millis(150);
        let mut pending = PendingRefresh::default();
        pending.push(removed(&["a.mp4"]), start);
        pending.push(removed(&[]), last);
        pending.push(removed(&["b.mp4"]), last);
        let due = last + REFRESH_DELAY;
        assert_eq!(pending.due_at(), Some(due));
        assert_eq!(taken(&mut pending, due - Duration::from_millis(1)), None);
        assert_eq!(
            taken(&mut pending, due),
            Some(vec!["a.mp4".into(), "b.mp4".into()])
        );
        assert_eq!(taken(&mut pending, due), None);
        pending.push(removed(&[]), due);
        assert_eq!(taken(&mut pending, due + REFRESH_DELAY), Some(Vec::new()));
    }

    #[test]
    fn leaving_the_page_drops_the_pending_refresh() {
        let start = Instant::now();
        let mut pending = PendingRefresh::default();
        pending.push(removed(&["a.mp4"]), start);
        pending.cancel();
        assert_eq!(pending.due_at(), None);
        assert_eq!(taken(&mut pending, start + REFRESH_DELAY), None);
    }
}
