//! The project in the main view while it is created or edited: the same flat
//! layout as the project view, with the focused field highlighted.

use std::str::FromStr;

use ratatui::Frame;
use ratatui::layout::{Position, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Paragraph};

use super::{ERROR_COLOR, FOCUSED_BORDER, project_view};
use crate::app::App;
use crate::app::editor::hosting::{HostingField, TestState};
use crate::app::editor::repository::RepoField;
use crate::app::editor::statuses::{GitStep, LoadState, StatusField, Workflow};
use crate::app::editor::tickets::{CountState, JiraState, TicketsField};
use crate::app::editor::worktree::PrepField;
use crate::app::editor::{Editor, Field};
use crate::app::text_field::TextField;
use crate::config::Platform;
use crate::hosting::{RepoCheck, cli};
use crate::statuses;

/// Width of the labels, as in the project view.
const LABEL_WIDTH: usize = 26;
/// Column where values start: two marker columns, then the label.
const VALUE_COLUMN: u16 = 2 + LABEL_WIDTH as u16;
const CHANGED_COLOR: Color = Color::Yellow;
const MAX_CHOICES: usize = 8;

pub fn render(frame: &mut Frame, area: Rect, app: &App, editor: &Editor) {
    let title = match editor.name.value().trim() {
        "" if !editor.editing => " Nouveau projet ".to_string(),
        name if !editor.editing => format!(" {name} (nouveau) "),
        name if editor.has_changes() => format!(" {name} (modifié) "),
        name => format!(" {name} "),
    };
    let mut block = Block::bordered().title(title);
    if app.focus_main {
        block = block.border_style(Style::new().fg(FOCUSED_BORDER).add_modifier(Modifier::BOLD));
    }
    let inner = block.inner(area);
    frame.render_widget(block, area);

    let mut view = View {
        editor,
        default_specs_dir: editor
            .default_specs_dir(&app.config.projects, &app.config_path)
            .display()
            .to_string(),
        focused: app.focus_main,
        width: inner.width,
        lines: Vec::new(),
        focus_line: None,
        cursor: None,
    };
    view.build();
    let View {
        lines,
        focus_line,
        cursor,
        ..
    } = view;

    // Keep the focused field in view, with its section title above it and
    // its notes below, without jumping when it already is.
    let height = inner.height;
    let max_scroll = (lines.len() as u16).saturating_sub(height);
    let mut scroll = app.editor_scroll.get().min(max_scroll);
    if let Some(line) = focus_line.map(|l| l as u16) {
        if line < scroll + 1 {
            scroll = line.saturating_sub(1);
        } else if line + 3 > scroll + height {
            scroll = (line + 3).saturating_sub(height).min(max_scroll);
        }
    }
    app.editor_scroll.set(scroll);
    frame.render_widget(Paragraph::new(lines).scroll((scroll, 0)), inner);

    if let Some((line, column)) = cursor {
        let line = line as u16;
        if line >= scroll && line < scroll + height && column < inner.width {
            frame.set_cursor_position(Position::new(inner.x + column, inner.y + line - scroll));
        }
    }
}

struct View<'a> {
    editor: &'a Editor,
    /// Shown while the specs folder is left empty.
    default_specs_dir: String,
    /// The main view has the focus: the focused field is highlighted.
    focused: bool,
    width: u16,
    lines: Vec<Line<'static>>,
    focus_line: Option<usize>,
    /// Line and column of the terminal cursor, while typing into a field.
    cursor: Option<(usize, u16)>,
}

impl View<'_> {
    fn build(&mut self) {
        let editor = self.editor;
        self.section("Projet");
        self.text(Field::Name, "Nom", &editor.name);

        self.repository();
        self.section("Specs");
        let placeholder = format!("{} (par défaut)", self.default_specs_dir);
        self.text_or(Field::SpecsDir, "Dossier", &editor.specs_dir, &placeholder);
        self.hosting();
        self.tickets();

        self.statuses();
        self.worktree_prep();
    }

    fn repository(&mut self) {
        let editor = self.editor;
        let repo = &editor.repo;
        self.section("Dépôt");
        self.text(Field::Repo(RepoField::Path), "Chemin", &repo.path);
        match (&repo.info, &repo.check_error) {
            (_, Some(error)) => self.note(vec![Span::raw(error.clone()).fg(ERROR_COLOR)]),
            (Some(info), None) => {
                let branch = match &info.current_branch {
                    Some(branch) => format!("branche courante {branch}"),
                    None => "HEAD détachée".into(),
                };
                self.note(vec![
                    Span::raw("✓ ").fg(Color::Green),
                    Span::raw(format!("dépôt Git, {branch}")).dim(),
                ]);
                if info.from_worktree {
                    self.note(vec![
                        Span::raw("c'était un worktree : son dépôt principal est utilisé").dim(),
                    ]);
                }
            }
            (None, None) if !repo.path.value().trim().is_empty() => {
                self.note(vec![Span::raw("vérification du dépôt…").fg(Color::Yellow)]);
            }
            (None, None) => {}
        }
        let url = repo.remote_url().unwrap_or_default().to_string();
        let remote = Field::Repo(RepoField::Remote);
        if editor.fields().contains(&remote) {
            self.choice(remote, "Remote", &repo.remote);
        } else {
            self.info("Remote", vec![Span::raw(repo.remote.clone())]);
        }
        if !url.is_empty() {
            self.note(vec![Span::raw(url).dim()]);
        }

        let key = editor.example_key();
        self.text(
            Field::Repo(RepoField::BaseBranch),
            "Branche de base",
            &repo.base_branch,
        );
        self.text(
            Field::Repo(RepoField::BranchTemplate),
            "Nom des branches",
            &repo.branch_template,
        );
        if let Some(example) = repo.example_branch(&key) {
            self.note(vec![Span::raw(format!("exemple : {example}")).dim()]);
        }
        self.text(
            Field::Repo(RepoField::WorktreeDir),
            "Dossier des worktrees",
            &repo.worktree_dir,
        );
        if let Some(example) = repo.example_worktree(&key) {
            self.note(vec![
                Span::raw(format!("exemple : {}", example.display())).dim(),
            ]);
        }
    }

    fn hosting(&mut self) {
        let form = &self.editor.hosting;
        let cli = cli::name(form.platform);
        self.section("Hébergement Git");
        let platform = match form.platform {
            Platform::GitHub => "GitHub",
            Platform::GitLab => "GitLab",
        };
        self.choice(
            Field::Hosting(HostingField::Platform),
            "Plateforme",
            platform,
        );
        if form.deduced_from.is_some() && form.platform_guessed {
            self.note(vec![
                Span::raw("à vérifier : le remote n'indique pas la plateforme").dim(),
            ]);
        }
        self.text(Field::Hosting(HostingField::Host), "Hôte", &form.host);
        self.text(
            Field::Hosting(HostingField::Repository),
            "Dépôt",
            &form.repository,
        );
        let auth = if form.use_cli {
            format!("jeton de {cli}")
        } else {
            "jeton saisi".to_string()
        };
        self.choice(
            Field::Hosting(HostingField::Auth),
            "Authentification",
            &auth,
        );
        let host = form.host();
        match form.cli_available() {
            Some(true) => self.note(vec![
                Span::raw("✓ ").fg(Color::Green),
                Span::raw(format!("{cli} est connecté à {host}")).dim(),
            ]),
            Some(false) => {
                self.note(vec![
                    Span::raw(format!("{cli} n'a pas de jeton pour {host}")).dim(),
                ]);
            }
            None => {}
        }
        if !form.use_cli {
            let keep = form.can_keep_saved_token();
            let empty = if keep {
                "jeton enregistré"
            } else {
                "à saisir"
            };
            self.secret(
                Field::Hosting(HostingField::Token),
                "Jeton",
                &form.token.0,
                empty,
            );
        }
        let test = match &form.test {
            TestState::NotRun if form.unchanged() => None,
            TestState::NotRun => Some(vec![Span::raw("connexion testée à l'enregistrement").dim()]),
            TestState::Running => Some(vec![Span::raw("test de connexion…").fg(Color::Yellow)]),
            TestState::Passed(check) => Some(vec![
                Span::raw("✓ ").fg(Color::Green),
                Span::raw(passed(check, form.platform)).dim(),
            ]),
            TestState::Unchanged => None,
        };
        if let Some(spans) = test {
            self.note(spans);
        }
    }

    fn tickets(&mut self) {
        let form = &self.editor.tickets;
        self.section("Tickets");
        self.text(
            Field::Tickets(TicketsField::Prefix),
            "Préfixe des tickets",
            &form.prefix,
        );
        let prefix = form.prefix();
        if !prefix.is_empty() {
            self.note(vec![
                Span::raw(format!("tickets basiques {prefix}-1, {prefix}-2…")).dim(),
            ]);
        }
        let mode = if form.jira { "avec Jira" } else { "basiques" };
        self.choice(Field::Tickets(TicketsField::Mode), "Tickets", mode);
        if !form.jira {
            return;
        }
        self.text(Field::Tickets(TicketsField::Site), "Site Jira", &form.site);
        self.text(Field::Tickets(TicketsField::Email), "E-mail", &form.email);
        let empty = match form.shared_with() {
            Some(project) => format!("jeton de « {project} »"),
            None if form.can_keep_token() => "jeton enregistré".into(),
            None => "à saisir".into(),
        };
        self.secret(
            Field::Tickets(TicketsField::Token),
            "Jeton d'API",
            &form.token.0,
            &empty,
        );
        match &form.connection {
            JiraState::NotConnected => {}
            JiraState::Connecting => {
                self.note(vec![Span::raw("connexion à Jira…").fg(Color::Yellow)]);
            }
            JiraState::Connected(connection) => self.note(vec![
                Span::raw("✓ ").fg(Color::Green),
                Span::raw(format!(
                    "connecté en tant que {}, {} projets accessibles",
                    connection.account,
                    connection.projects.len()
                ))
                .dim(),
            ]),
            JiraState::Unchanged => {}
        }
        self.text(
            Field::Tickets(TicketsField::Project),
            "Projet Jira",
            &form.project,
        );
        self.text(
            Field::Tickets(TicketsField::Jql),
            "Filtre des tickets",
            &form.jql,
        );
        match form.count {
            CountState::Running => self.note(vec![Span::raw("comptage…").fg(Color::Yellow)]),
            CountState::Counted(count) => self.note(vec![
                Span::raw("✓ ").fg(Color::Green),
                Span::raw(found(count)).dim(),
            ]),
            CountState::NotRun | CountState::Unchanged => {}
        }
    }

    fn statuses(&mut self) {
        let form = &self.editor.statuses;
        self.section("Statuts");
        let steps = [
            (GitStep::BranchCreated, "Branche ou worktree créé"),
            (GitStep::ReviewReady, "Prête pour la revue"),
            (GitStep::Merged, "Mergée"),
        ];
        for (step, label) in steps {
            let value = match form.step(step) {
                None => vec![Span::raw("désactivé").dim().italic()],
                Some(id) => match form.status(id) {
                    Some(status) => project_view::status_spans(&status),
                    None => vec![Span::raw(format!("statut {id} (inconnu)"))],
                },
            };
            self.choice_spans(Field::Statuses(StatusField::Step(step)), label, value);
        }

        let workflow = match &form.workflow {
            Workflow::Basic => vec![Span::raw("tickets basiques (fixe)")],
            Workflow::Jira(key) => vec![
                Span::raw(format!("Jira, projet {key}")),
                Span::raw("  r pour le relire").dim(),
            ],
            Workflow::Unread => {
                vec![
                    Span::raw("lu dans Jira une fois le projet choisi")
                        .dim()
                        .italic(),
                ]
            }
        };
        self.info("Workflow", workflow);
        match &form.load {
            LoadState::Idle => {}
            LoadState::Loading(key) => self.note(vec![
                Span::raw(format!("lecture du workflow de {key}…")).fg(Color::Yellow),
            ]),
            LoadState::Failed { message, .. } => {
                self.note(vec![Span::raw(message.clone()).fg(ERROR_COLOR)]);
            }
        }

        let mut apart = false;
        for (index, row) in form.rows.iter().enumerate() {
            if row.status.off_path && !apart {
                apart = true;
                self.lines
                    .push(Line::from(Span::raw("  hors chemin").dim().italic()));
            }
            let field = Field::Statuses(StatusField::Status(index));
            let mut spans = self.label(field, &row.status.name);
            let color = Color::from_str(&row.status.color).unwrap_or(Color::Reset);
            spans.push(self.value(field, &row.icon, Style::new().fg(color)));
            spans.push(Span::raw(format!("  {}", statuses::color_name(&row.status.color))).dim());
            self.push_field(field, spans);
        }
    }

    fn worktree_prep(&mut self) {
        let form = &self.editor.prep;
        self.section("Préparation des worktrees");
        self.text_or(
            Field::Prep(PrepField::Shell),
            "Shell",
            &form.shell,
            "par défaut du système",
        );

        let label = "Fichiers à copier";
        if form.files.is_empty() {
            self.empty_list(Field::Prep(PrepField::NoFile), label, "aucun");
        }
        for (line, file) in form.files.iter().enumerate() {
            let shown = if line == 0 { label } else { "" };
            self.text(Field::Prep(PrepField::File(line)), shown, file);
            if form.is_missing(line) {
                self.note(vec![
                    Span::raw("absent du dépôt principal : rien ne sera copié").fg(Color::Yellow),
                ]);
            }
        }

        if form.commands.is_empty() {
            self.empty_list(Field::Prep(PrepField::NoCommand), "Commandes", "aucune");
        }
        for (line, command) in form.commands.iter().enumerate() {
            let label = format!("Commande {}", line + 1);
            self.text(Field::Prep(PrepField::Command(line)), &label, &command.run);
            let when = if command.on_change {
                "si un fichier a changé"
            } else {
                "toujours"
            };
            self.choice(Field::Prep(PrepField::When(line)), "  exécutée", when);
            if command.on_change {
                self.text(
                    Field::Prep(PrepField::Watched(line)),
                    "  fichier comparé",
                    &command.watched,
                );
            }
        }
    }

    /// A list without lines: its line says how to add one.
    fn empty_list(&mut self, field: Field, label: &str, empty: &str) {
        let mut spans = self.label(field, label);
        spans.push(
            Span::raw(format!("{empty} · o pour ajouter"))
                .dim()
                .italic(),
        );
        self.push_field(field, spans);
    }

    /// A typed field showing `placeholder` while empty.
    fn text_or(&mut self, field: Field, label: &str, value: &TextField, placeholder: &str) {
        let typing = self.focused && self.is_focus(field) && self.editor.inserting;
        if value.value().is_empty() && !typing {
            let mut spans = self.label(field, label);
            spans.push(Span::raw(placeholder.to_string()).dim().italic());
            self.push_field(field, spans);
        } else {
            self.text(field, label, value);
        }
    }

    fn section(&mut self, title: &'static str) {
        project_view::section(&mut self.lines, title);
    }

    fn is_focus(&self, field: Field) -> bool {
        self.editor.focus == field
    }

    /// The marker and label of a field: highlighted when focused, marked
    /// when changed since the last save.
    fn label(&self, field: Field, label: &str) -> Vec<Span<'static>> {
        if self.is_focus(field) && self.focused {
            return vec![
                Span::raw(format!("› {label:<width$}", width = LABEL_WIDTH - 1))
                    .fg(Color::Black)
                    .bg(FOCUSED_BORDER)
                    .bold(),
                Span::raw(" "),
            ];
        }
        let marker = if self.editor.is_changed(field) {
            Span::raw("● ").fg(CHANGED_COLOR)
        } else {
            Span::raw("  ")
        };
        vec![marker, Span::raw(format!("{label:<LABEL_WIDTH$}")).dim()]
    }

    /// A typed field. While typed into, it scrolls to keep the cursor visible.
    fn text(&mut self, field: Field, label: &str, value: &TextField) {
        let mut spans = self.label(field, label);
        spans.push(self.value(field, value, Style::new()));
        self.push_field(field, spans);
    }

    /// The value of a typed field, in `style`. While typed into, it is
    /// underlined, places the cursor and scrolls to keep it visible.
    fn value(&mut self, field: Field, value: &TextField, style: Style) -> Span<'static> {
        let typing = self.focused && self.is_focus(field) && self.editor.inserting;
        if !typing {
            return Span::styled(value.value().to_string(), style);
        }
        let room = usize::from(self.width.saturating_sub(VALUE_COLUMN));
        let chars: Vec<char> = value.value().chars().collect();
        let cursor = value.cursor();
        let width = |from: usize| Span::raw(chars[from..cursor].iter().collect::<String>()).width();
        let mut start = 0;
        while start < cursor && width(start) >= room {
            start += 1;
        }
        let shown: String = chars[start..].iter().collect();
        self.cursor = Some((self.lines.len(), VALUE_COLUMN + width(start) as u16));
        Span::raw(shown).underlined()
    }

    /// A token: one `•` per typed character, never the token itself.
    fn secret(&mut self, field: Field, label: &str, value: &TextField, empty: &str) {
        let count = value.value().chars().count();
        let typing = self.focused && self.is_focus(field) && self.editor.inserting;
        if count == 0 && !typing {
            let mut spans = self.label(field, label);
            spans.push(Span::raw(empty.to_string()).dim().italic());
            self.push_field(field, spans);
            return;
        }
        let mut masked = TextField::new("•".repeat(count));
        for _ in value.cursor()..count {
            masked.apply(crate::app::text_field::TextEdit::Left);
        }
        self.text(field, label, &masked);
    }

    /// A choice, changed with `h`/`l`.
    fn choice(&mut self, field: Field, label: &str, value: &str) {
        self.choice_spans(field, label, vec![Span::raw(value.to_string())]);
    }

    /// A choice shown with its own styles (a status' colored icon).
    fn choice_spans(&mut self, field: Field, label: &str, value: Vec<Span<'static>>) {
        let mut spans = self.label(field, label);
        if self.focused && self.is_focus(field) {
            spans.push(Span::raw("‹ ").bold());
            spans.extend(value.into_iter().map(|span| span.bold()));
            spans.push(Span::raw(" ›").bold());
        } else {
            spans.extend(value);
        }
        self.push_field(field, spans);
    }

    /// A value that is not edited here.
    fn info(&mut self, label: &str, value: Vec<Span<'static>>) {
        let mut spans = vec![Span::raw(format!("  {label:<LABEL_WIDTH$}")).dim()];
        spans.extend(value);
        self.lines.push(Line::from(spans));
    }

    /// The field's line, then its error and completion choices when focused.
    fn push_field(&mut self, field: Field, spans: Vec<Span<'static>>) {
        let focus = self.is_focus(field);
        if focus {
            self.focus_line = Some(self.lines.len());
        }
        self.lines.push(Line::from(spans));
        if !focus {
            return;
        }
        if let Some(error) = &self.editor.error {
            self.note(vec![Span::raw(error.clone()).fg(ERROR_COLOR)]);
        }
        let choices = match field {
            Field::Repo(_) => &self.editor.repo.choices,
            Field::SpecsDir => &self.editor.specs_choices,
            Field::Tickets(_) => &self.editor.tickets.choices,
            Field::Prep(_) => &self.editor.prep.choices,
            _ => return,
        };
        for choice in choices.iter().take(MAX_CHOICES) {
            self.note(vec![Span::raw(format!("· {choice}"))]);
        }
        if choices.len() > MAX_CHOICES {
            let more = choices.len() - MAX_CHOICES;
            self.note(vec![Span::raw(format!("… et {more} autres")).dim()]);
        }
    }

    /// A line under the previous field, aligned on the values.
    /// Long notes (an error, a path) wrap on the following lines, at the
    /// same column, instead of running off the view.
    fn note(&mut self, spans: Vec<Span<'static>>) {
        let indent = || Span::raw(" ".repeat(usize::from(VALUE_COLUMN)));
        let room = usize::from(self.width.saturating_sub(VALUE_COLUMN)).max(1);
        let mut line = vec![indent()];
        let mut used = 0;
        for (text, style) in words(&spans) {
            let width = Span::raw(text.as_str()).width();
            if used > 0 && used + width.min(room) > room {
                self.lines
                    .push(Line::from(std::mem::replace(&mut line, vec![indent()])));
                used = 0;
            }
            // A word wider than the view (a long path) is cut where it must.
            let mut rest = text.as_str();
            while used + Span::raw(rest).width() > room {
                let fits = rest
                    .char_indices()
                    .map(|(i, c)| i + c.len_utf8())
                    .take_while(|&end| used + Span::raw(&rest[..end]).width() <= room)
                    .last()
                    .unwrap_or(rest.chars().next().map_or(0, char::len_utf8));
                line.push(Span::styled(rest[..fits].to_string(), style));
                self.lines
                    .push(Line::from(std::mem::replace(&mut line, vec![indent()])));
                used = 0;
                rest = &rest[fits..];
            }
            if !rest.is_empty() {
                used += Span::raw(rest).width();
                line.push(Span::styled(rest.to_string(), style));
            }
        }
        self.lines.push(Line::from(line));
    }
}

/// The words of `spans` with their style, each keeping its trailing spaces.
fn words(spans: &[Span<'static>]) -> Vec<(String, Style)> {
    let mut words = Vec::new();
    for span in spans {
        let mut word = String::new();
        for c in span.content.chars() {
            if c != ' ' && word.ends_with(' ') {
                words.push((std::mem::take(&mut word), span.style));
            }
            word.push(c);
        }
        if !word.is_empty() {
            words.push((word, span.style));
        }
    }
    words
}

/// `acme/zenon lu, 3 pull requests ouvertes`.
fn passed(check: &RepoCheck, platform: Platform) -> String {
    let count = if check.more {
        format!("{}+", check.open_requests)
    } else {
        check.open_requests.to_string()
    };
    let plural = if check.open_requests > 1 { "s" } else { "" };
    let kind = match platform {
        Platform::GitHub => "pull request",
        Platform::GitLab => "merge request",
    };
    format!("{} lu, {count} {kind}{plural} ouverte{plural}", check.name)
}

/// `12 tickets trouvés`.
fn found(count: u64) -> String {
    let plural = if count > 1 { "s" } else { "" };
    format!("{count} ticket{plural} trouvé{plural}")
}
