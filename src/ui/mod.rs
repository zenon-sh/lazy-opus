//! Rendering. Functions here only read the [`App`] state and draw it.

mod confirm;
mod editor;
mod help;
mod panels;
mod popup;
mod project_view;
mod spec_view;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph, Wrap};

use crate::app::keymap::{
    BAR_GENERAL, BAR_NAVIGATION, Binding, CONFIRM_BAR_BINDINGS, HELP_BAR_BINDINGS,
    editor_bar_bindings, panel_bindings,
};
use crate::app::{App, MainView, Panel, StatusKind};

pub const APP_TITLE: &str = "Lazy Opus";

const FOCUSED_BORDER: Color = Color::Green;
const KEY_COLOR: Color = Color::Cyan;
const ERROR_COLOR: Color = Color::Red;
const INFO_COLOR: Color = Color::Green;

/// Draws the lazygit-like layout: numbered panels on the left, the main zone
/// on the right, and the shortcut bar at the bottom.
pub fn render(frame: &mut Frame, app: &App) {
    let [body, bar] =
        Layout::vertical([Constraint::Fill(1), Constraint::Length(1)]).areas(frame.area());
    let [side, main] =
        Layout::horizontal([Constraint::Percentage(33), Constraint::Fill(1)]).areas(body);

    let panel_areas = Layout::vertical(Panel::ALL.iter().map(|_| Constraint::Fill(1))).split(side);
    for (&panel, &area) in Panel::ALL.iter().zip(panel_areas.iter()) {
        let block = panel_block(panel, app.focus == panel && !app.focus_main);
        match panel {
            Panel::Projects => panels::projects::render(frame, area, block, app),
            Panel::Specs => panels::specs::render(frame, area, block, app),
        }
    }

    // The main zone shows what the focused panel selects.
    let specs = app.focus == Panel::Specs && !app.focus_main && app.load_error.is_none();
    match app.selected_editor() {
        _ if specs => spec_view::render(frame, main, app),
        Some(e) => editor::render(frame, main, app, e),
        None => render_main(frame, main, app),
    }
    render_bar(frame, bar, app);

    if let Some(modal) = &app.modal {
        confirm::render(frame, modal);
    }
    if app.show_help {
        help::render(frame, app);
    }
}

fn panel_block(panel: Panel, focused: bool) -> Block<'static> {
    let block = Block::bordered().title(format!(" [{}] {} ", panel.number(), panel.title()));
    if focused {
        block.border_style(Style::new().fg(FOCUSED_BORDER).add_modifier(Modifier::BOLD))
    } else {
        block
    }
}

fn render_main(frame: &mut Frame, area: Rect, app: &App) {
    if let Some(error) = &app.load_error {
        let text = vec![
            Line::from("La configuration n'a pas pu être lue.")
                .fg(ERROR_COLOR)
                .bold(),
            Line::default(),
            Line::from(error.as_str()),
            Line::default(),
            Line::from(
                "Corrige le fichier puis relance lazy-opus : rien ne sera enregistré d'ici là.",
            )
            .dim(),
        ];
        let paragraph = Paragraph::new(text)
            .wrap(Wrap { trim: false })
            .block(Block::bordered());
        frame.render_widget(paragraph, area);
        return;
    }

    let Some(project) = app.selected_project() else {
        let text = vec![
            Line::from("Aucun projet configuré.").dim(),
            Line::default(),
            Line::from(format!("Configuration : {}", app.config_path.display())).dim(),
        ];
        frame.render_widget(Paragraph::new(text).block(Block::bordered()), area);
        return;
    };

    let title = if app.is_active(project) {
        format!(" {} (actif) ", project.name)
    } else {
        format!(" {} ", project.name)
    };
    let block = Block::bordered().title(title);
    let lines = project_view::lines(project, &app.config_path);

    // Tell the app how far it can scroll, then clamp in case the terminal grew.
    let height = block.inner(area).height;
    let max_scroll = (lines.len() as u16).saturating_sub(height);
    app.main_view.set(MainView { height, max_scroll });
    let scroll = app.main_scroll.min(max_scroll);

    frame.render_widget(Paragraph::new(lines).block(block).scroll((scroll, 0)), area);
}

fn render_bar(frame: &mut Frame, area: Rect, app: &App) {
    let [left, right] = Layout::horizontal([
        Constraint::Fill(1),
        Constraint::Length(APP_TITLE.chars().count() as u16 + 1),
    ])
    .areas(area);
    // The vim command line takes the bar, as in vim.
    if let Some(command) = app
        .editor
        .as_ref()
        .filter(|_| app.focus_main)
        .and_then(|e| e.command.as_ref())
    {
        let before: String = command.value().chars().take(command.cursor()).collect();
        let x = left.x + 1 + Span::raw(before).width() as u16;
        frame.render_widget(Paragraph::new(format!(":{}", command.value())), left);
        frame.render_widget(Paragraph::new(APP_TITLE.magenta()).right_aligned(), right);
        if x < left.right() {
            frame.set_cursor_position((x, left.y));
        }
        return;
    }
    let line = if let Some(status) = &app.status {
        match status.kind {
            StatusKind::Error => Line::from(format!("Erreur : {}", status.text)).fg(ERROR_COLOR),
            StatusKind::Info => Line::from(status.text.as_str()).fg(INFO_COLOR),
        }
    } else if app.show_help {
        bar_line(HELP_BAR_BINDINGS.iter())
    } else if app.modal.is_some() {
        bar_line(CONFIRM_BAR_BINDINGS.iter())
    } else if let Some(e) = app.editor.as_ref().filter(|_| app.focus_main) {
        bar_line(editor_bar_bindings(e).iter())
    } else {
        // The panel's own shortcuts first, and `? aide · q quitter` whatever
        // the width: whatever does not fit is in the help.
        let budget = usize::from(left.width).saturating_sub(bar_width(BAR_GENERAL) + 3);
        let mut used = 0;
        let fitting: Vec<&Binding> = panel_bindings(app.focus)
            .iter()
            .chain(BAR_NAVIGATION)
            .take_while(|binding| {
                used += bar_width(&[**binding]) + 3;
                used <= budget + 3
            })
            .collect();
        bar_line(fitting.into_iter().chain(BAR_GENERAL))
    };
    frame.render_widget(Paragraph::new(line), left);
    frame.render_widget(Paragraph::new(APP_TITLE.magenta()).right_aligned(), right);
}

/// Width of `bindings` in the bar, separators included.
fn bar_width(bindings: &[Binding]) -> usize {
    bar_line(bindings.iter()).width()
}

fn bar_line<'a>(bindings: impl Iterator<Item = &'a Binding>) -> Line<'static> {
    let mut spans = Vec::new();
    for (i, binding) in bindings.enumerate() {
        if i > 0 {
            spans.push(Span::raw(" · ").dim());
        }
        spans.push(Span::raw(binding.keys).fg(KEY_COLOR));
        spans.push(Span::raw(format!(" {}", binding.description)));
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::*;
    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use crate::app::keymap::Action;
    use crate::app::text_field::TextEdit;
    use crate::config::Config;
    use crate::config::fixtures::{basic_project, jira_project};

    fn app_with_projects() -> App {
        let config = Config {
            active_project: Some("b".into()),
            projects: vec![basic_project("a", "Zenon"), jira_project("b", "Acme Store")],
            ..Config::default()
        };
        App::new(
            config,
            PathBuf::from("C:/Users/me/AppData/Roaming/lazy-opus/config.toml"),
        )
    }

    fn empty_app() -> App {
        App::new(
            Config::default(),
            PathBuf::from("C:/Users/me/AppData/Roaming/lazy-opus/config.toml"),
        )
    }

    fn draw_sized(app: &App, width: u16, height: u16) -> Terminal<TestBackend> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|frame| render(frame, app)).unwrap();
        terminal
    }

    fn draw(app: &App) -> Terminal<TestBackend> {
        draw_sized(app, 100, 45)
    }

    #[test]
    fn empty_screen() {
        insta::assert_snapshot!(draw_sized(&empty_app(), 80, 12).backend());
    }

    #[test]
    fn jira_project_configuration() {
        insta::assert_snapshot!(draw(&app_with_projects()).backend());
    }

    #[test]
    fn basic_project_configuration() {
        let mut app = app_with_projects();
        app.update(Action::First);
        insta::assert_snapshot!(draw(&app).backend());
    }

    #[test]
    fn unreadable_configuration() {
        let app = App::with_load_error(
            PathBuf::from("config.toml"),
            "config.toml n'est pas une configuration valide : ligne 3".into(),
        );
        insta::assert_snapshot!(draw_sized(&app, 80, 12).backend());
    }

    #[test]
    fn help_popup() {
        let mut app = empty_app();
        app.update(Action::ToggleHelp);
        insta::assert_snapshot!(draw_sized(&app, 80, 20).backend());
    }

    #[test]
    fn status_error_replaces_the_shortcuts() {
        let mut app = empty_app();
        app.error("écriture de config.toml impossible".into());
        let terminal = draw_sized(&app, 80, 12);
        let buffer = terminal.backend().buffer();
        let bar: String = (0..40).map(|x| buffer[(x, 11)].symbol()).collect();
        assert!(bar.starts_with("Erreur : écriture de config.toml"));
        assert_eq!(buffer[(0, 11)].fg, ERROR_COLOR);
    }

    #[test]
    fn project_deletion_confirmation() {
        let mut app = app_with_projects();
        app.update(Action::Delete);
        insta::assert_snapshot!(draw_sized(&app, 80, 16).backend());
    }

    #[test]
    fn token_deletion_confirmation() {
        let mut app = app_with_projects();
        app.config.projects.push(jira_project("c", "Autre"));
        app.modal = Some(crate::app::Modal::DeleteSecrets {
            project_name: "Acme Store".into(),
            secrets: vec![crate::config::SecretRef("lazy-opus:b:gitlab".into())],
            shared: vec![crate::config::SecretRef("lazy-opus:jira:example".into())],
        });
        insta::assert_snapshot!(draw_sized(&app, 80, 18).backend());
    }

    #[test]
    fn focused_panel_has_a_green_border() {
        let terminal = draw(&empty_app());
        let corner = &terminal.backend().buffer()[(0, 0)];
        assert_eq!(corner.fg, FOCUSED_BORDER);
    }

    #[test]
    fn selected_project_is_highlighted() {
        let terminal = draw(&app_with_projects());
        let buffer = terminal.backend().buffer();
        assert!(buffer[(1, 2)].modifier.contains(Modifier::REVERSED));
        assert!(!buffer[(1, 1)].modifier.contains(Modifier::REVERSED));
    }

    #[test]
    fn long_configuration_scrolls_by_half_pages() {
        let mut app = app_with_projects();
        draw_sized(&app, 100, 12);
        let view = app.main_view.get();
        assert_eq!(view.height, 9);
        assert!(view.max_scroll > 0);
        app.update(Action::HalfPageDown);
        assert_eq!(app.main_scroll, 4);
        insta::assert_snapshot!(draw_sized(&app, 100, 12).backend());
    }

    fn typed(app: &mut App, text: &str) {
        for c in text.chars() {
            app.update(Action::Text(TextEdit::Insert(c)));
        }
    }

    /// The buffer as text, one line per row.
    fn screen_text(terminal: &Terminal<TestBackend>) -> String {
        let buffer = terminal.backend().buffer();
        let area = buffer.area;
        (0..area.height)
            .map(|y| row_text(terminal, y))
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn row_text(terminal: &Terminal<TestBackend>, y: u16) -> String {
        let buffer = terminal.backend().buffer();
        (0..buffer.area.width)
            .map(|x| buffer[(x, y)].symbol())
            .collect()
    }

    #[test]
    fn a_new_project_is_typed_in_the_main_view() {
        let mut app = empty_app();
        app.open_creation_on_first_launch();
        typed(&mut app, "Zénon");
        let mut terminal = draw_sized(&app, 100, 30);
        insta::assert_snapshot!(terminal.backend());
        // The terminal cursor is after "Zénon", in the name field.
        terminal
            .backend_mut()
            .assert_cursor_position((34 + 28 + 5, 2));
    }

    #[test]
    fn a_refused_save_shows_the_error_under_its_field() {
        let mut app = app_with_projects();
        app.update(Action::Add);
        typed(&mut app, "zenon");
        app.update(Action::Save);
        let text = screen_text(&draw_sized(&app, 100, 20));
        assert!(
            text.contains("Un projet s'appelle déjà « Zenon »."),
            "{text}"
        );
    }

    /// Editing "Acme Store" in the main view, its repository checked, with
    /// two remotes (fixed, so that snapshots do not depend on temporary folders).
    fn editing_checked_project() -> App {
        use crate::git::{Remote, RepoInfo};
        let remote = |name: &str, url: &str| Remote {
            name: name.into(),
            url: url.into(),
            default_branch: Some("develop".into()),
            branches: vec!["develop".into(), "main".into()],
        };
        let mut app = app_with_projects();
        app.update(Action::FocusRight);
        let editor = app.editor.as_mut().unwrap();
        editor.repo.checked(RepoInfo {
            root: PathBuf::from(r"C:\dev\b"),
            from_worktree: false,
            current_branch: Some("main".into()),
            local_branches: vec!["main".into()],
            remotes: vec![
                remote("origin", "git@gitlab.example.com:team/sub/app.git"),
                remote("upstream", "https://gitlab.example.com/up/app.git"),
            ],
        });
        app
    }

    #[test]
    fn editing_shows_every_field_on_one_page() {
        let app = editing_checked_project();
        insta::assert_snapshot!(draw_sized(&app, 110, 48).backend());
    }

    #[test]
    fn changed_fields_are_marked_and_the_title_says_so() {
        let mut app = editing_checked_project();
        app.update(Action::Insert);
        typed(&mut app, " 2");
        app.update(Action::Back);
        app.update(Action::Next);
        let terminal = draw_sized(&app, 110, 48);
        assert!(screen_text(&terminal).contains(" Acme Store 2 (modifié) "));
        let row = (1..48)
            .find(|&y| row_text(&terminal, y).contains("Nom"))
            .unwrap();
        let buffer = terminal.backend().buffer();
        let marker = (34..110)
            .find(|&x| buffer[(x, row)].symbol() == "●")
            .unwrap();
        assert_eq!(buffer[(marker, row)].fg, Color::Yellow);
    }

    #[test]
    fn the_focused_field_is_highlighted_and_the_cursor_shows_only_when_typing() {
        let mut app = editing_checked_project();
        let mut terminal = draw_sized(&app, 110, 48);
        let buffer = terminal.backend().buffer().clone();
        let start = (34..110).find(|&x| buffer[(x, 2)].symbol() == "›").unwrap();
        assert_eq!(buffer[(start, 2)].bg, FOCUSED_BORDER);
        assert_eq!(buffer[(start + 4, 2)].bg, FOCUSED_BORDER);
        terminal.backend_mut().assert_cursor_position((0, 0));
        app.update(Action::Insert);
        let mut terminal = draw_sized(&app, 110, 48);
        let buffer = terminal.backend().buffer().clone();
        let x = start + 28 + "Acme Store".len() as u16;
        assert!(buffer[(x - 1, 2)].modifier.contains(Modifier::UNDERLINED));
        terminal.backend_mut().assert_cursor_position((x, 2));
    }

    #[test]
    fn the_view_follows_the_focused_field() {
        let mut app = editing_checked_project();
        app.update(Action::Last);
        let text = screen_text(&draw_sized(&app, 110, 16));
        assert!(text.contains("‹ toujours ›"), "{text}");
        assert!(app.editor_scroll.get() > 0);
        // Each kind of line has its own keys in the bar.
        for _ in 0..4 {
            app.update(Action::Previous);
        }
        let text = screen_text(&draw_sized(&app, 110, 16));
        assert!(text.contains("› Commande 1"), "{text}");
        assert!(
            text.contains("o ajouter · d supprimer · Ctrl+j/k déplacer"),
            "{text}"
        );
        for _ in 0..3 {
            app.update(Action::Previous);
        }
        let text = screen_text(&draw_sized(&app, 110, 16));
        assert!(text.contains("› Blocked"), "{text}");
        assert!(
            text.contains("h/l couleur · i icône · o hors chemin"),
            "{text}"
        );
        app.update(Action::First);
        let text = screen_text(&draw_sized(&app, 110, 16));
        assert!(text.contains("› Nom"), "{text}");
        assert_eq!(app.editor_scroll.get(), 0);
    }

    #[test]
    fn editing_the_worktree_preparation() {
        let mut app = editing_checked_project();
        app.update(Action::Last);
        insta::assert_snapshot!(draw_sized(&app, 110, 20).backend());
    }

    #[test]
    fn typed_tokens_are_never_shown() {
        use crate::app::editor::Field;
        use crate::app::editor::hosting::HostingField;
        let mut app = editing_checked_project();
        while app.editor.as_ref().unwrap().focus != Field::Hosting(HostingField::Token) {
            app.update(Action::Next);
        }
        app.update(Action::Insert);
        typed(&mut app, "secret-token");
        let text = screen_text(&draw_sized(&app, 110, 48));
        assert!(!text.contains("secret-token"));
        assert!(text.contains("••••••••••••"), "{text}");
    }

    #[test]
    fn leaving_a_changed_project_asks_first() {
        let mut app = editing_checked_project();
        app.update(Action::Insert);
        typed(&mut app, " 2");
        app.update(Action::Back);
        app.update(Action::FocusLeft);
        app.update(Action::Previous);
        insta::assert_snapshot!(draw_sized(&app, 80, 16).backend());
    }

    #[test]
    fn long_notes_wrap_under_their_field_instead_of_running_off() {
        let mut app = editing_checked_project();
        let error = r"Le dossier C:\Users\someone\git\workspace\acme-tool\un-depot-au-nom-tres-long\sous-dossier n'est pas un dépôt Git.";
        app.editor.as_mut().unwrap().repo.check_error = Some(error.into());
        let terminal = draw_sized(&app, 100, 30);
        let lines: Vec<String> = (0..30).map(|y| row_text(&terminal, y)).collect();
        // Every part is on screen, aligned on the values, inside the view.
        let start = lines.iter().position(|l| l.contains("Le dossier")).unwrap();
        let shown: String = lines[start..start + 4]
            .iter()
            .map(|l| l.trim_end_matches('│').trim())
            .collect();
        assert!(shown.contains("n'est pas un dépôt Git."), "{shown}");
        assert!(shown.contains("un-depot-au-nom-tres-long"), "{shown}");
        let column = lines[start].find("Le dossier").unwrap();
        assert!(
            lines[start + 1][column..].starts_with(|c: char| c != ' '),
            "{lines:#?}"
        );
    }

    #[test]
    fn the_vim_command_line_takes_the_bottom_bar() {
        let mut app = editing_checked_project();
        app.update(Action::Command);
        typed(&mut app, "wq");
        let mut terminal = draw_sized(&app, 80, 12);
        let buffer = terminal.backend().buffer().clone();
        let bar: String = (0..10).map(|x| buffer[(x, 11)].symbol()).collect();
        assert_eq!(bar, ":wq       ");
        terminal.backend_mut().assert_cursor_position((3, 11));
    }

    #[test]
    fn the_help_lists_the_main_view_keys_there() {
        let mut app = editing_checked_project();
        app.update(Action::ToggleHelp);
        let text = screen_text(&draw_sized(&app, 100, 40));
        assert!(text.contains("Vue du projet"), "{text}");
        assert!(text.contains(":w ou Ctrl+s"), "{text}");
    }

    /// The specs panel focused on "Acme Store", its folder read.
    fn app_on_specs(specs: Vec<crate::specs::Spec>) -> App {
        let mut app = app_with_projects();
        app.update(Action::FocusPanel(1));
        app.specs.loading = false;
        app.specs.selection = crate::app::selection::Selection::new(specs.len());
        app.specs.specs = specs;
        app
    }

    #[test]
    fn the_selected_spec_fills_the_main_view() {
        let dir = PathBuf::from("C:/Users/me/AppData/Roaming/lazy-opus/specs/b");
        let spec = |file: &str, title: &str, text: &str| crate::specs::Spec {
            path: dir.join(file),
            title: title.into(),
            text: text.into(),
        };
        let mut app = app_on_specs(vec![
            spec("connexion-sso.md", "Connexion SSO", "# Connexion SSO"),
            spec(
                "export-csv.md",
                "Export CSV des commandes",
                "# Export CSV des commandes\n\n\
                 Les gestionnaires exportent les commandes filtrées au format CSV, \
                 pour les reprendre dans un tableur sans copier écran par écran.\n\n\
                 ## Critères d'acceptation\n\n\
                 - le fichier reprend les colonnes affichées\n\
                 ```\nid;date;montant\n```",
            ),
        ]);
        app.update(Action::Next);
        insta::assert_snapshot!(draw_sized(&app, 100, 20).backend());
    }

    #[test]
    fn without_specs_the_folder_is_shown() {
        let app = app_on_specs(Vec::new());
        let text = screen_text(&draw_sized(&app, 100, 16));
        assert!(text.contains("Aucune spec pour ce projet."), "{text}");
        assert!(
            text.contains("Dossier : C:/Users/me/AppData/Roaming/lazy-opus"),
            "{text}"
        );
        assert!(text.contains("r relire le dossier"), "{text}");
    }

    #[test]
    fn an_unreadable_specs_folder_is_shown_in_clear() {
        let mut app = app_on_specs(Vec::new());
        app.specs.error = Some("lecture de C:/specs impossible : accès refusé".into());
        let text = screen_text(&draw_sized(&app, 100, 16));
        assert!(text.contains("Dossier illisible"), "{text}");
        assert!(text.contains("lecture de C:/specs impossible"), "{text}");
    }

    #[test]
    fn tiny_terminal_does_not_panic() {
        let mut app = app_with_projects();
        app.update(Action::ToggleHelp);
        draw_sized(&app, 10, 3);
    }
}
