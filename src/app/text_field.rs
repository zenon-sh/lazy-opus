//! Single-line text input state: the value and a cursor, counted in characters.

/// An edit of a [`TextField`], produced by the keymap in text mode.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextEdit {
    Insert(char),
    /// Backspace.
    DeleteBefore,
    /// Delete.
    DeleteAfter,
    Left,
    Right,
    Home,
    End,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TextField {
    value: String,
    cursor: usize,
}

impl TextField {
    /// A field holding `value`, with the cursor at its end.
    pub fn new(value: impl Into<String>) -> Self {
        let value = value.into();
        let cursor = value.chars().count();
        Self { value, cursor }
    }

    pub fn value(&self) -> &str {
        &self.value
    }

    /// Position of the cursor, in characters from the start.
    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn apply(&mut self, edit: TextEdit) {
        let len = self.value.chars().count();
        match edit {
            TextEdit::Insert(c) => {
                let at = self.byte_index(self.cursor);
                self.value.insert(at, c);
                self.cursor += 1;
            }
            TextEdit::DeleteBefore if self.cursor > 0 => {
                self.cursor -= 1;
                let at = self.byte_index(self.cursor);
                self.value.remove(at);
            }
            TextEdit::DeleteAfter if self.cursor < len => {
                let at = self.byte_index(self.cursor);
                self.value.remove(at);
            }
            TextEdit::Left => self.cursor = self.cursor.saturating_sub(1),
            TextEdit::Right => self.cursor = (self.cursor + 1).min(len),
            TextEdit::Home => self.cursor = 0,
            TextEdit::End => self.cursor = len,
            TextEdit::DeleteBefore | TextEdit::DeleteAfter => {}
        }
    }

    fn byte_index(&self, chars: usize) -> usize {
        self.value
            .char_indices()
            .nth(chars)
            .map_or(self.value.len(), |(i, _)| i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn typed(text: &str) -> TextField {
        let mut field = TextField::default();
        for c in text.chars() {
            field.apply(TextEdit::Insert(c));
        }
        field
    }

    #[test]
    fn typing_appends_at_the_cursor() {
        let field = typed("Zénon");
        assert_eq!(field.value(), "Zénon");
        assert_eq!(field.cursor(), 5);
    }

    #[test]
    fn editing_in_the_middle_handles_accents() {
        let mut field = typed("Zénon");
        field.apply(TextEdit::Home);
        field.apply(TextEdit::Right);
        field.apply(TextEdit::DeleteAfter);
        field.apply(TextEdit::Insert('e'));
        assert_eq!(field.value(), "Zenon");
        field.apply(TextEdit::DeleteBefore);
        field.apply(TextEdit::DeleteBefore);
        assert_eq!(field.value(), "non");
        assert_eq!(field.cursor(), 0);
    }

    #[test]
    fn deleting_or_moving_past_the_ends_does_nothing() {
        let mut field = TextField::new("ab");
        field.apply(TextEdit::DeleteAfter);
        field.apply(TextEdit::Right);
        assert_eq!((field.value(), field.cursor()), ("ab", 2));
        field.apply(TextEdit::Home);
        field.apply(TextEdit::DeleteBefore);
        field.apply(TextEdit::Left);
        assert_eq!((field.value(), field.cursor()), ("ab", 0));
        field.apply(TextEdit::End);
        assert_eq!(field.cursor(), 2);
    }
}
