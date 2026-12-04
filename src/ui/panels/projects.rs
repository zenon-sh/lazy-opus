use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, List, ListState, Paragraph};

use crate::app::{App, Panel};

pub fn render(frame: &mut Frame, area: Rect, block: Block, app: &App) {
    if app.config.projects.is_empty() && app.draft().is_none() {
        frame.render_widget(Paragraph::new("Aucun projet".dim()).block(block), area);
        return;
    }
    let focused = app.focus == Panel::Projects && !app.focus_main;
    let highlight = if focused {
        Style::new().reversed().add_modifier(Modifier::BOLD)
    } else {
        Style::new().add_modifier(Modifier::BOLD)
    };
    let items = app.config.projects.iter().map(|project| {
        let marker = if app.is_active(project) {
            Span::raw("● ").fg(Color::Green)
        } else {
            Span::raw("  ")
        };
        Line::from(vec![marker, Span::raw(project.name.clone())])
    });
    // The new project, until it is saved.
    let draft = app.draft().map(|editor| {
        let name = match editor.name.value().trim() {
            "" => "Nouveau projet".to_string(),
            name => name.to_string(),
        };
        Line::from(vec![
            Span::raw("+ ").fg(Color::Yellow),
            Span::raw(name).italic(),
        ])
    });
    let items = items.chain(draft);
    let list = List::new(items).block(block).highlight_style(highlight);
    let mut state = ListState::default().with_selected(app.project_selection.selected());
    frame.render_stateful_widget(list, area, &mut state);
}
