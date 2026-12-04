//! Frame shared by the popups (help, confirmations): a double border and inner
//! padding, so a popup never blends with the panels behind it.

use ratatui::Frame;
use ratatui::layout::{Constraint, Rect};
use ratatui::style::{Color, Style};
use ratatui::widgets::{Block, BorderType, Clear, Padding};

/// Width for `content_width` columns of text, widened to 60 % of the screen
/// so the popup stands out from the panel borders behind it.
pub fn width(area: Rect, content_width: u16) -> u16 {
    let wide = area.width * 3 / 5;
    (content_width + 6)
        .max(wide)
        .min(area.width.saturating_sub(2))
}

/// Draws a centered popup frame of `width` × (`content_height` + borders and
/// padding) and returns the area left for its content.
pub fn frame(
    frame: &mut Frame,
    title: &str,
    color: Color,
    width: u16,
    content_height: u16,
) -> Rect {
    // Above the bottom bar.
    let screen = Rect {
        height: frame.area().height.saturating_sub(1),
        ..frame.area()
    };
    let height = (content_height + 4).min(screen.height);
    let area = screen.centered(Constraint::Length(width), Constraint::Length(height));

    let block = Block::bordered()
        .border_type(BorderType::Double)
        .border_style(Style::new().fg(color))
        .title(format!(" {title} "))
        .padding(Padding::new(2, 2, 1, 1));
    let inner = block.inner(area);
    frame.render_widget(Clear, area);
    frame.render_widget(block, area);
    inner
}
