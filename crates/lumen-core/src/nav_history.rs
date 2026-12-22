use std::path::PathBuf;

pub const NAV_HISTORY_CAP: usize = 200;

#[derive(Debug, Clone, PartialEq)]
pub struct NavLocation {
    pub path: PathBuf,
    pub line: usize,
    pub col: usize,
    pub scroll_y: f32,
    pub pane_id: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct NavigationHistory {
    back: Vec<NavLocation>,
    forward: Vec<NavLocation>,
}

impl NavigationHistory {
    pub fn new() -> Self {
        Self::default()
    }

    fn same_place(a: &NavLocation, b: &NavLocation) -> bool {
        a.path == b.path && a.line.abs_diff(b.line) <= 2
    }

    fn push_bounded(stack: &mut Vec<NavLocation>, loc: NavLocation) {
        if stack.len() >= NAV_HISTORY_CAP {
            let overflow = stack.len() + 1 - NAV_HISTORY_CAP;
            stack.drain(0..overflow);
        }
        stack.push(loc);
    }

    pub fn push(&mut self, loc: NavLocation) {
        self.forward.clear();
        if self
            .back
            .last()
            .is_some_and(|top| Self::same_place(top, &loc))
        {
            return;
        }
        Self::push_bounded(&mut self.back, loc);
    }

    pub fn go_back(&mut self, current: NavLocation) -> Option<NavLocation> {
        let previous = self.back.pop()?;
        if !self
            .forward
            .last()
            .is_some_and(|top| Self::same_place(top, &current))
        {
            Self::push_bounded(&mut self.forward, current);
        }
        Some(previous)
    }

    pub fn go_forward(&mut self, current: NavLocation) -> Option<NavLocation> {
        let next = self.forward.pop()?;
        if !self
            .back
            .last()
            .is_some_and(|top| Self::same_place(top, &current))
        {
            Self::push_bounded(&mut self.back, current);
        }
        Some(next)
    }

    /// Pops back entries until `is_valid` accepts one, discarding invalid entries
    /// without placing them on the opposite stack. Returns the accepted location
    /// and the number of skipped invalid entries.
    pub fn go_back_skipping<F: FnMut(&NavLocation) -> bool>(
        &mut self,
        current: NavLocation,
        mut is_valid: F,
    ) -> (Option<NavLocation>, usize) {
        let mut skipped = 0usize;
        while let Some(candidate) = self.back.pop() {
            if is_valid(&candidate) {
                if !self
                    .forward
                    .last()
                    .is_some_and(|top| Self::same_place(top, &current))
                {
                    Self::push_bounded(&mut self.forward, current);
                }
                return (Some(candidate), skipped);
            }
            skipped += 1;
        }
        (None, skipped)
    }

    pub fn go_forward_skipping<F: FnMut(&NavLocation) -> bool>(
        &mut self,
        current: NavLocation,
        mut is_valid: F,
    ) -> (Option<NavLocation>, usize) {
        let mut skipped = 0usize;
        while let Some(candidate) = self.forward.pop() {
            if is_valid(&candidate) {
                if !self
                    .back
                    .last()
                    .is_some_and(|top| Self::same_place(top, &current))
                {
                    Self::push_bounded(&mut self.back, current);
                }
                return (Some(candidate), skipped);
            }
            skipped += 1;
        }
        (None, skipped)
    }

    pub fn peek_back(&self) -> Option<&NavLocation> {
        self.back.last()
    }

    pub fn peek_forward(&self) -> Option<&NavLocation> {
        self.forward.last()
    }

    pub fn back_len(&self) -> usize {
        self.back.len()
    }

    pub fn forward_len(&self) -> usize {
        self.forward.len()
    }

    pub fn clear(&mut self) {
        self.back.clear();
        self.forward.clear();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn loc(name: &str, line: usize) -> NavLocation {
        NavLocation {
            path: PathBuf::from(name),
            line,
            col: 0,
            scroll_y: 0.0,
            pane_id: None,
        }
    }

    #[test]
    fn back_forward_clears_forward_and_dedups_nearby_lines() {
        let mut h = NavigationHistory::new();
        assert_eq!(h.go_back(loc("x.rs", 0)), None);
        assert_eq!(h.go_forward(loc("x.rs", 0)), None);

        h.push(loc("a.rs", 10));
        h.push(loc("a.rs", 12)); // within <= 2 lines -> deduped
        assert_eq!(h.back_len(), 1);
        h.push(loc("b.rs", 1));
        assert_eq!(h.back_len(), 2);
        assert_eq!(h.peek_back().unwrap().path, PathBuf::from("b.rs"));

        let prev = h.go_back(loc("c.rs", 5)).unwrap();
        assert_eq!(prev.path, PathBuf::from("b.rs"));
        assert_eq!(h.peek_forward().unwrap().path, PathBuf::from("c.rs"));

        // Going back again preserves current on forward without duplicating.
        let prev2 = h.go_back(loc("b.rs", 1)).unwrap();
        assert_eq!(prev2.path, PathBuf::from("a.rs"));
        assert_eq!(h.forward_len(), 2);
        assert_eq!(h.peek_forward().unwrap().path, PathBuf::from("b.rs"));

        let next = h.go_forward(loc("a.rs", 10)).unwrap();
        assert_eq!(next.path, PathBuf::from("b.rs"));
        assert_eq!(h.peek_forward().unwrap().path, PathBuf::from("c.rs"));

        // New push clears forward.
        h.push(loc("d.rs", 0));
        assert_eq!(h.forward_len(), 0);
        assert!(h.peek_forward().is_none());

        h.clear();
        assert_eq!(h.back_len(), 0);
        assert!(h.peek_back().is_none());
    }

    #[test]
    fn caps_both_stacks_at_200_dropping_oldest() {
        let mut h = NavigationHistory::new();
        for i in 0..NAV_HISTORY_CAP + 25 {
            h.push(loc(&format!("f{i}.rs"), 100));
        }
        assert_eq!(h.back_len(), NAV_HISTORY_CAP);
        // Oldest entries dropped: top is latest, stepping back never sees f0.
        assert_eq!(
            h.peek_back().unwrap().path,
            PathBuf::from(format!("f{}.rs", NAV_HISTORY_CAP + 24))
        );
        for i in 0..NAV_HISTORY_CAP {
            let cur = loc("cursor.rs", i * 10);
            let item = h.go_back(cur).unwrap();
            assert_ne!(
                item.path,
                PathBuf::from("f0.rs"),
                "oldest should have been dropped at {i}"
            );
        }
        assert_eq!(h.forward_len(), NAV_HISTORY_CAP);
    }
}
