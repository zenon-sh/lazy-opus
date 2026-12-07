use ratatui::Frame;
use ratatui::layout::Rect;
use ratatui::style::{Modifier, Style, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Block, List, ListState, Paragraph};

use super::super::ERROR_COLOR;
use crate::app::{App, Panel};

pub fn render(frame: &mut Frame, area: Rect, block: Block, app: &App) {
    let list = &app.specs;
    let empty = match () {
        _ if list.source.is_none() && app.config.projects.is_empty() => {
            Some(Line::from("Aucun projet").dim())
        }
        // The draft of a new project is selected.
        _ if list.source.is_none() => Some(Line::from("Projet pas encore enregistré").dim()),
        _ if list.error.is_some() => Some(Line::from("Dossier illisible").fg(ERROR_COLOR)),
        _ if list.specs.is_empty() && list.loading => Some(Line::from("lecture…").dim()),
        _ if list.specs.is_empty() => Some(Line::from("Aucune spec").dim()),
        _ => None,
    };
    if let Some(line) = empty {
        frame.render_widget(Paragraph::new(line).block(block), area);
        return;
    }
    let focused = app.focus == Panel::Specs && !app.focus_main;
    let highlight = if focused {
        Style::new().reversed().add_modifier(Modifier::BOLD)
    } else {
        Style::new().add_modifier(Modifier::BOLD)
    };
    let items = list
        .specs
        .iter()
        .map(|spec| Line::from(format!("  {}", spec.title)));
    let widget = List::new(items).block(block).highlight_style(highlight);
    let mut state = ListState::default().with_selected(list.selection.selected());
    frame.render_stateful_widget(widget, area, &mut state);
}
