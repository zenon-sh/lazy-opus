use ratatui::Frame;
use ratatui::layout::Constraint;
use ratatui::style::{Color, Stylize};
use ratatui::widgets::{Row, Table};

use super::{KEY_COLOR, popup};
use crate::app::App;
use crate::app::keymap::{Binding, EDITOR_BINDINGS, GLOBAL_BINDINGS, panel_bindings};

const KEYS_WIDTH: u16 = 16;
const TEXT_WIDTH: u16 = 56;

/// Centered popup listing the global shortcuts, then those of the focused
/// panel or of the main view.
pub fn render(frame: &mut Frame, app: &App) {
    let (title, own) = if app.focus_main {
        ("Vue du projet", EDITOR_BINDINGS)
    } else {
        (app.focus.title(), panel_bindings(app.focus))
    };
    let mut rows: Vec<Row> = GLOBAL_BINDINGS.iter().map(row).collect();
    if !own.is_empty() {
        rows.push(Row::new([""]));
        rows.push(Row::new([title.bold()]));
        rows.extend(own.iter().map(row));
    }
    let width = popup::width(frame.area(), TEXT_WIDTH);
    let inner = popup::frame(frame, "Aide", Color::Cyan, width, rows.len() as u16);
    let table = Table::new(rows, [Constraint::Length(KEYS_WIDTH), Constraint::Fill(1)]);
    frame.render_widget(table, inner);
}

fn row(binding: &Binding) -> Row<'static> {
    Row::new([binding.keys.fg(KEY_COLOR), binding.description.into()])
}
