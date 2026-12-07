//! The selected spec, as shown in the main zone while the specs panel has
//! the focus: its Markdown with the headings set apart, wrapped to the view.

use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::Stylize;
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use super::ERROR_COLOR;
use crate::app::{App, MainView};

pub fn render(frame: &mut Frame, area: Rect, app: &App) {
    let list = &app.specs;
    let (block, lines) = match list.selected() {
        Some(spec) => {
            let block = Block::bordered()
                .title(format!(" {} ", spec.title))
                .title_bottom(Line::from(format!(" {} ", spec.path.display())).dim());
            let width = block.inner(area).width;
            (block, markdown(&spec.text, width))
        }
        None => (Block::bordered(), empty(app)),
    };

    // Tell the app how far it can scroll, then clamp in case the terminal grew.
    let height = block.inner(area).height;
    let max_scroll = (lines.len() as u16).saturating_sub(height);
    app.main_view.set(MainView { height, max_scroll });
    let scroll = app.main_scroll.min(max_scroll);
    frame.render_widget(Paragraph::new(lines).block(block).scroll((scroll, 0)), area);
}

/// Why there is no spec to show, and where they are looked for.
fn empty(app: &App) -> Vec<Line<'static>> {
    let list = &app.specs;
    let Some(dir) = list.dir() else {
        return vec![Line::from("Enregistre le projet pour écrire ses specs.").dim()];
    };
    let mut lines = match &list.error {
        Some(error) => vec![
            Line::from("Le dossier des specs n'a pas pu être lu.")
                .fg(ERROR_COLOR)
                .bold(),
            Line::default(),
            Line::from(error.clone()),
        ],
        None if list.loading => vec![Line::from("Lecture du dossier des specs…").dim()],
        None => vec![Line::from("Aucune spec pour ce projet.").dim()],
    };
    lines.push(Line::default());
    lines.push(Line::from(format!("Dossier : {}", dir.display())).dim());
    lines
}

/// Markdown lines wrapped to `width`: headings bold, code blocks dim.
fn markdown(text: &str, width: u16) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let mut in_code = false;
    for line in text.lines() {
        let fence = line.trim_start().starts_with("```");
        let heading = !in_code && line.starts_with('#');
        let code = in_code || fence;
        if fence {
            in_code = !in_code;
        }
        for part in wrap(line, usize::from(width).max(1)) {
            let span = Span::raw(part);
            let span = match () {
                _ if heading && line.starts_with("# ") => span.bold().underlined(),
                _ if heading => span.bold(),
                _ if code => span.dim(),
                _ => span,
            };
            lines.push(Line::from(span));
        }
    }
    lines
}

/// `line` cut between words to fit `width` columns; a word wider than the
/// view is cut where it must.
fn wrap(line: &str, width: usize) -> Vec<String> {
    let columns = |text: &str| Span::raw(text).width();
    let mut parts = Vec::new();
    let mut current = String::new();
    for word in line.split_inclusive(' ') {
        if !current.is_empty() && columns(&current) + columns(word.trim_end()) > width {
            parts.push(std::mem::take(&mut current).trim_end().to_string());
        }
        for c in word.chars() {
            if columns(&current) + columns(&c.to_string()) > width && !current.is_empty() {
                parts.push(std::mem::take(&mut current).trim_end().to_string());
                // A space at the end of a line is not carried to the next.
                if c == ' ' {
                    continue;
                }
            }
            current.push(c);
        }
    }
    parts.push(current.trim_end().to_string());
    parts
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_wrap_between_words() {
        assert_eq!(wrap("un deux trois", 7), ["un deux", "trois"]);
        assert_eq!(wrap("", 7), [""]);
        assert_eq!(wrap("  - retrait", 20), ["  - retrait"]);
    }

    #[test]
    fn a_word_wider_than_the_view_is_cut() {
        assert_eq!(wrap("abcdefgh ij", 3), ["abc", "def", "gh", "ij"]);
    }

    #[test]
    fn code_blocks_are_not_headings() {
        let lines = markdown("# Titre\n```\n# commentaire\n```", 40);
        assert_eq!(lines.len(), 4);
        assert!(
            lines[2].spans[0]
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::DIM)
        );
        assert!(
            !lines[2].spans[0]
                .style
                .add_modifier
                .contains(ratatui::style::Modifier::BOLD)
        );
    }
}
