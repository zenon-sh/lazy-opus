/// Cursor over a list of `len` items. `None` only when the list is empty.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Selection {
    len: usize,
    selected: Option<usize>,
}

impl Selection {
    pub fn new(len: usize) -> Self {
        Self {
            len,
            selected: (len > 0).then_some(0),
        }
    }

    pub fn selected(&self) -> Option<usize> {
        self.selected
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Selects `index`, or the last item if it is out of range.
    pub fn select(&mut self, index: usize) {
        if !self.is_empty() {
            self.selected = Some(index.min(self.len - 1));
        }
    }

    /// Moves down one item, stopping on the last one (no wrap-around, as in lazygit).
    pub fn next(&mut self) {
        if let Some(i) = self.selected {
            self.selected = Some((i + 1).min(self.len - 1));
        }
    }

    pub fn previous(&mut self) {
        if let Some(i) = self.selected {
            self.selected = Some(i.saturating_sub(1));
        }
    }

    pub fn first(&mut self) {
        if !self.is_empty() {
            self.selected = Some(0);
        }
    }

    pub fn last(&mut self) {
        if !self.is_empty() {
            self.selected = Some(self.len - 1);
        }
    }

    /// Updates the length after the list changed, keeping the cursor in range.
    pub fn set_len(&mut self, len: usize) {
        self.len = len;
        self.selected = match (len, self.selected) {
            (0, _) => None,
            (_, None) => Some(0),
            (_, Some(i)) => Some(i.min(len - 1)),
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_list_has_no_selection_and_ignores_moves() {
        let mut selection = Selection::new(0);
        selection.next();
        selection.previous();
        selection.first();
        selection.last();
        assert_eq!(selection.selected(), None);
    }

    #[test]
    fn moves_stop_at_both_ends() {
        let mut selection = Selection::new(3);
        assert_eq!(selection.selected(), Some(0));
        selection.previous();
        assert_eq!(selection.selected(), Some(0));
        selection.next();
        selection.next();
        selection.next();
        assert_eq!(selection.selected(), Some(2));
    }

    #[test]
    fn first_and_last_jump_to_the_ends() {
        let mut selection = Selection::new(5);
        selection.last();
        assert_eq!(selection.selected(), Some(4));
        selection.first();
        assert_eq!(selection.selected(), Some(0));
    }

    #[test]
    fn select_clamps_to_the_last_item() {
        let mut selection = Selection::new(3);
        selection.select(1);
        assert_eq!(selection.selected(), Some(1));
        selection.select(9);
        assert_eq!(selection.selected(), Some(2));
        let mut empty = Selection::new(0);
        empty.select(0);
        assert_eq!(empty.selected(), None);
    }

    #[test]
    fn set_len_keeps_the_cursor_in_range() {
        let mut selection = Selection::new(5);
        selection.last();
        selection.set_len(2);
        assert_eq!(selection.selected(), Some(1));
        selection.set_len(0);
        assert_eq!(selection.selected(), None);
        selection.set_len(3);
        assert_eq!(selection.selected(), Some(0));
    }
}
