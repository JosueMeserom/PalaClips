#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PendingChange {
    pub page: &'static str,
    pub restarts: bool,
    pub recording: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LeaveChoice {
    Apply,
    Discard,
    Stay,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LeaveStep<A> {
    Wait,
    Apply(Vec<&'static str>),
    Discard { pages: Vec<&'static str>, then: A },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    id: &'static str,
    revision: u64,
    change: PendingChange,
}

#[derive(Debug)]
struct LeaveRequest<A> {
    entries: Vec<Entry>,
    action: A,
    applying: bool,
}

#[derive(Debug)]
pub struct LeaveGuard<A> {
    entries: Vec<Entry>,
    request: Option<LeaveRequest<A>>,
    revision: u64,
}

impl<A> Default for LeaveGuard<A> {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            request: None,
            revision: 0,
        }
    }
}

impl<A> LeaveGuard<A> {
    pub fn set(&mut self, id: &'static str, change: PendingChange) {
        self.revision += 1;
        let entry = Entry {
            id,
            revision: self.revision,
            change,
        };
        match self.entries.iter_mut().find(|known| known.id == id) {
            Some(known) => *known = entry,
            None => self.entries.push(entry),
        }
    }

    pub fn clear(&mut self, id: &str) {
        self.entries.retain(|entry| entry.id != id);
    }

    pub fn pending(&self) -> bool {
        !self.entries.is_empty()
    }

    pub fn asking(&self) -> Option<Vec<PendingChange>> {
        let request = self.request.as_ref()?;
        Some(request.entries.iter().map(|entry| entry.change).collect())
    }

    pub fn leave(&mut self, action: A) -> Option<A> {
        if self.entries.is_empty() {
            return Some(action);
        }
        if self.request.is_none() {
            self.request = Some(LeaveRequest {
                entries: self.entries.clone(),
                action,
                applying: false,
            });
        }
        None
    }

    pub fn choose(&mut self, choice: LeaveChoice) -> LeaveStep<A> {
        let Some(request) = self.request.as_mut().filter(|request| !request.applying) else {
            return LeaveStep::Wait;
        };
        let pages = request.entries.iter().map(|entry| entry.id).collect();
        match choice {
            LeaveChoice::Stay => {
                self.request = None;
                LeaveStep::Wait
            }
            LeaveChoice::Apply => {
                request.applying = true;
                LeaveStep::Apply(pages)
            }
            LeaveChoice::Discard => self
                .close_request()
                .map_or(LeaveStep::Wait, |then| LeaveStep::Discard { pages, then }),
        }
    }

    pub fn applied(&mut self, succeeded: bool) -> Option<A> {
        if !self.request.as_ref()?.applying {
            return None;
        }
        if succeeded {
            self.close_request()
        } else {
            self.request = None;
            None
        }
    }

    fn close_request(&mut self) -> Option<A> {
        let request = self.request.take()?;
        self.entries
            .retain(|entry| !request.entries.contains(entry));
        Some(request.action)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CHANGE: PendingChange = PendingChange {
        page: "nav.capture",
        restarts: true,
        recording: false,
    };

    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    enum Action {
        Gallery,
        Close,
    }

    fn asking() -> LeaveGuard<Action> {
        let mut guard = LeaveGuard::default();
        guard.set("capture", CHANGE);
        assert_eq!(guard.leave(Action::Gallery), None);
        guard
    }

    fn discarded(then: Action) -> LeaveStep<Action> {
        LeaveStep::Discard {
            pages: vec!["capture"],
            then,
        }
    }

    #[test]
    fn leaving_without_changes_runs_the_action_without_asking() {
        let mut guard = LeaveGuard::default();
        assert_eq!(guard.leave(Action::Gallery), Some(Action::Gallery));
        assert_eq!(guard.asking(), None);
    }

    #[test]
    fn navigating_away_from_a_pending_change_asks_first() {
        assert_eq!(asking().asking(), Some(vec![CHANGE]));
    }

    #[test]
    fn apply_saves_then_navigates() {
        let mut guard = asking();
        let step = guard.choose(LeaveChoice::Apply);
        assert_eq!(step, LeaveStep::Apply(vec!["capture"]));
        assert_eq!(guard.applied(true), Some(Action::Gallery));
        assert_eq!(guard.asking(), None);
        assert!(!guard.pending());
    }

    #[test]
    fn a_second_choice_during_the_apply_is_ignored() {
        let mut guard = asking();
        guard.choose(LeaveChoice::Apply);
        assert_eq!(guard.choose(LeaveChoice::Apply), LeaveStep::Wait);
        assert_eq!(guard.choose(LeaveChoice::Discard), LeaveStep::Wait);
        assert_eq!(guard.applied(true), Some(Action::Gallery));
    }

    #[test]
    fn a_failed_apply_stays_on_the_page() {
        let mut guard = asking();
        guard.choose(LeaveChoice::Apply);
        assert_eq!(guard.applied(false), None);
        assert_eq!(guard.asking(), None);
        assert!(guard.pending());
    }

    #[test]
    fn discard_drops_the_draft_then_navigates() {
        let mut guard = asking();
        let step = guard.choose(LeaveChoice::Discard);
        assert_eq!(step, discarded(Action::Gallery));
        assert!(!guard.pending());
    }

    #[test]
    fn stay_keeps_the_draft_and_does_nothing() {
        let mut guard = asking();
        assert_eq!(guard.choose(LeaveChoice::Stay), LeaveStep::Wait);
        assert_eq!(guard.asking(), None);
        assert!(guard.pending());
    }

    #[test]
    fn closing_the_window_with_a_pending_change_asks_and_closes_after_the_choice() {
        let mut guard = LeaveGuard::default();
        guard.set("capture", CHANGE);
        assert!(guard.pending());
        assert_eq!(guard.leave(Action::Close), None);
        let step = guard.choose(LeaveChoice::Discard);
        assert_eq!(step, discarded(Action::Close));
    }

    #[test]
    fn a_cleared_change_no_longer_blocks() {
        let mut guard = LeaveGuard::default();
        guard.set("capture", CHANGE);
        guard.clear("capture");
        assert_eq!(guard.leave(Action::Gallery), Some(Action::Gallery));
    }

    #[test]
    fn a_second_leave_while_asking_keeps_the_first_request() {
        let mut guard = asking();
        assert_eq!(guard.leave(Action::Close), None);
        let step = guard.choose(LeaveChoice::Discard);
        assert_eq!(step, discarded(Action::Gallery));
    }

    #[test]
    fn the_dialog_opens_on_leave_and_closes_on_the_choice() {
        let mut guard = LeaveGuard::default();
        guard.set("capture", CHANGE);
        assert_eq!(guard.asking(), None);
        guard.leave(Action::Gallery);
        assert!(guard.asking().is_some());
        guard.choose(LeaveChoice::Stay);
        assert_eq!(guard.asking(), None);
    }

    #[test]
    fn a_failed_apply_does_not_lock_the_guard() {
        let mut guard = asking();
        guard.choose(LeaveChoice::Apply);
        guard.applied(false);
        assert_eq!(guard.leave(Action::Close), None);
        let step = guard.choose(LeaveChoice::Discard);
        assert_eq!(step, discarded(Action::Close));
    }

    #[test]
    fn a_draft_changed_during_the_apply_stays_pending() {
        let mut guard = asking();
        guard.choose(LeaveChoice::Apply);
        guard.set("capture", CHANGE);
        assert_eq!(guard.applied(true), Some(Action::Gallery));
        assert!(guard.pending());
    }

    #[test]
    fn an_apply_result_nobody_waits_for_is_ignored() {
        let mut guard = asking();
        assert_eq!(guard.applied(true), None);
        assert!(guard.asking().is_some());
    }
}
