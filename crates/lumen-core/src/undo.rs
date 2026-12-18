use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crate::Selection;

pub const DEFAULT_MAX_HISTORY: usize = 1000;
pub const COALESCE_WINDOW: Duration = Duration::from_millis(500);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EditOp {
    pub pos_char: usize,
    pub text: String,
    pub is_insert: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Transaction {
    pub ops: Vec<EditOp>,
    pub cursor_before: usize,
    pub cursor_after: usize,
    pub selection_before: Option<usize>,
    pub selection_after: Option<usize>,
    pub selections_before: Vec<Selection>,
    pub primary_before: usize,
    pub selections_after: Vec<Selection>,
    pub primary_after: usize,
    pub rev_before: usize,
    pub rev_after: usize,
}

#[derive(Debug, Clone)]
pub struct UndoHistory {
    undo_stack: VecDeque<Transaction>,
    redo_stack: Vec<Transaction>,
    max_history: usize,
    current_revision: usize,
    next_revision: usize,
    saved_revision: Option<usize>,
    last_edit_time: Option<Instant>,
    coalesce_allowed: bool,
}

impl Default for UndoHistory {
    fn default() -> Self {
        Self::new()
    }
}

impl UndoHistory {
    pub fn new() -> Self {
        Self::with_max_history(DEFAULT_MAX_HISTORY)
    }

    pub fn with_max_history(max_history: usize) -> Self {
        Self {
            undo_stack: VecDeque::new(),
            redo_stack: Vec::new(),
            max_history: max_history.max(1),
            current_revision: 0,
            next_revision: 0,
            saved_revision: Some(0),
            last_edit_time: None,
            coalesce_allowed: false,
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record(
        &mut self,
        ops: Vec<EditOp>,
        cursor_before: usize,
        cursor_after: usize,
        selection_before: Option<usize>,
        selection_after: Option<usize>,
        allow_coalesce: bool,
    ) {
        self.record_at(
            ops,
            cursor_before,
            cursor_after,
            selection_before,
            selection_after,
            allow_coalesce,
            Instant::now(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_at(
        &mut self,
        ops: Vec<EditOp>,
        cursor_before: usize,
        cursor_after: usize,
        selection_before: Option<usize>,
        selection_after: Option<usize>,
        allow_coalesce: bool,
        now: Instant,
    ) {
        let before = vec![Selection::new(
            selection_before.unwrap_or(cursor_before),
            cursor_before,
        )];
        let after = vec![Selection::new(
            selection_after.unwrap_or(cursor_after),
            cursor_after,
        )];
        self.record_at_with_selections(
            ops,
            before,
            0,
            after,
            0,
            allow_coalesce,
            now,
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_with_selections(
        &mut self,
        ops: Vec<EditOp>,
        selections_before: Vec<Selection>,
        primary_before: usize,
        selections_after: Vec<Selection>,
        primary_after: usize,
        allow_coalesce: bool,
    ) {
        self.record_at_with_selections(
            ops,
            selections_before,
            primary_before,
            selections_after,
            primary_after,
            allow_coalesce,
            Instant::now(),
        );
    }

    #[allow(clippy::too_many_arguments)]
    pub fn record_at_with_selections(
        &mut self,
        ops: Vec<EditOp>,
        selections_before: Vec<Selection>,
        primary_before: usize,
        selections_after: Vec<Selection>,
        primary_after: usize,
        allow_coalesce: bool,
        now: Instant,
    ) {
        if ops.is_empty() {
            return;
        }
        let cursor_before = selections_before
            .get(primary_before)
            .map_or(0, |s| s.head);
        let cursor_after = selections_after
            .get(primary_after)
            .map_or(cursor_before, |s| s.head);
        let selection_before = selections_before
            .get(primary_before)
            .filter(|s| !s.is_empty())
            .map(|s| s.anchor);
        let selection_after = selections_after
            .get(primary_after)
            .filter(|s| !s.is_empty())
            .map(|s| s.anchor);
        let single_bare_before = selections_before.len() == 1 && selection_before.is_none();
        let single_bare_after = selections_after.len() == 1 && selection_after.is_none();

        if allow_coalesce
            && single_bare_before
            && single_bare_after
            && self.coalesce_allowed
            && self.redo_stack.is_empty()
            && self
                .last_edit_time
                .is_some_and(|t| now.saturating_duration_since(t) <= COALESCE_WINDOW)
            && ops.len() == 1
            && let Some(last) = self.undo_stack.back_mut()
            && last.ops.len() == 1
            && last.selection_before.is_none()
            && last.selection_after.is_none()
            && last.selections_before.len() <= 1
            && last.selections_after.len() <= 1
            && Self::try_coalesce(&mut last.ops[0], &ops[0])
        {
            last.cursor_after = cursor_after;
            last.selections_after = selections_after;
            last.primary_after = primary_after;
            self.last_edit_time = Some(now);
            return;
        }

        self.redo_stack.clear();
        let rev_before = self.current_revision;
        self.next_revision += 1;
        let rev_after = self.next_revision;
        self.current_revision = rev_after;

        self.undo_stack.push_back(Transaction {
            ops,
            cursor_before,
            cursor_after,
            selection_before,
            selection_after,
            selections_before,
            primary_before,
            selections_after,
            primary_after,
            rev_before,
            rev_after,
        });
        while self.undo_stack.len() > self.max_history {
            self.undo_stack.pop_front();
        }
        self.last_edit_time = Some(now);
        self.coalesce_allowed = allow_coalesce;
    }

    fn try_coalesce(prev: &mut EditOp, next: &EditOp) -> bool {
        if next.text.chars().count() != 1 {
            return false;
        }
        let next_ch = match next.text.chars().next() {
            Some(c) => c,
            None => return false,
        };
        if next_ch.is_whitespace() {
            return false;
        }

        if prev.is_insert && next.is_insert {
            let prev_end = prev.pos_char + prev.text.chars().count();
            let prev_last_is_ws = prev.text.chars().last().is_some_and(|c| c.is_whitespace());
            if next.pos_char == prev_end && !prev_last_is_ws {
                prev.text.push_str(&next.text);
                return true;
            }
            return false;
        }

        if !prev.is_insert && !next.is_insert {
            // Backspace coalescing (deleting backwards contiguously)
            let prev_first_is_ws = prev.text.chars().next().is_some_and(|c| c.is_whitespace());
            if next.pos_char + 1 == prev.pos_char && !prev_first_is_ws {
                prev.text.insert_str(0, &next.text);
                prev.pos_char = next.pos_char;
                return true;
            }
            // Forward delete coalescing (deleting forwards at same pos)
            let prev_last_is_ws = prev.text.chars().last().is_some_and(|c| c.is_whitespace());
            if next.pos_char == prev.pos_char && !prev_last_is_ws {
                prev.text.push_str(&next.text);
                return true;
            }
        }

        false
    }

    pub fn undo(&mut self) -> Option<Transaction> {
        let tx = self.undo_stack.pop_back()?;
        self.current_revision = tx.rev_before;
        self.coalesce_allowed = false;
        self.redo_stack.push(tx.clone());
        Some(tx)
    }

    pub fn redo(&mut self) -> Option<Transaction> {
        let tx = self.redo_stack.pop()?;
        self.current_revision = tx.rev_after;
        self.coalesce_allowed = false;
        self.undo_stack.push_back(tx.clone());
        Some(tx)
    }

    pub fn mark_saved(&mut self) {
        self.saved_revision = Some(self.current_revision);
        self.coalesce_allowed = false;
    }

    pub fn revision(&self) -> usize {
        self.current_revision
    }

    pub fn is_dirty(&self) -> bool {
        self.saved_revision != Some(self.current_revision)
    }

    pub fn break_coalesce(&mut self) {
        self.coalesce_allowed = false;
    }

    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    pub fn undo_len(&self) -> usize {
        self.undo_stack.len()
    }

    pub fn redo_len(&self) -> usize {
        self.redo_stack.len()
    }
}
