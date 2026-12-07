//! Application state and its transitions. Nothing here draws or does I/O:
//! [`App::update`] returns [`Effect`]s, which the event loop in [`run`] carries
//! out before reporting the outcome with [`App::effect_done`].

pub mod editor;
pub mod keymap;
pub mod selection;
pub mod text_field;

use std::cell::Cell;
use std::collections::VecDeque;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use ratatui::DefaultTerminal;
use ratatui::crossterm::event::{self, Event};

use crate::completion;
use crate::config::{self, Config, Platform, Project, SecretRef};
use crate::git::{self, RepoInfo};
use crate::hosting::{self, RepoCheck, cli};
use crate::jira::{self, Connection};
use crate::secrets::{KeyringStore, Secret, SecretStore};
use crate::specs::{self, Spec};
use crate::statuses::WorkflowStatus;
use crate::ui;
use editor::hosting::TestAuth;
use editor::tickets::JiraAuth;
use editor::{Editor, FailedTest, SavedEditor};
use keymap::{Action, KeyMode};
use selection::Selection;

/// The numbered panels of the left column, in display order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Panel {
    Projects,
    /// The specs of the selected project.
    Specs,
}

impl Panel {
    pub const ALL: &[Panel] = &[Panel::Projects, Panel::Specs];

    fn index(self) -> usize {
        Self::ALL.iter().position(|&p| p == self).unwrap_or(0)
    }

    /// The number shown in the title and used as a shortcut (`1` for the first panel).
    pub fn number(self) -> usize {
        self.index() + 1
    }

    pub fn title(self) -> &'static str {
        match self {
            Panel::Projects => "Projets",
            Panel::Specs => "Specs",
        }
    }
}

/// The specs of the selected project, as last listed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SpecList {
    /// Project id and folder listed, or being listed.
    pub source: Option<(String, PathBuf)>,
    pub loading: bool,
    pub specs: Vec<Spec>,
    /// Why the folder could not be read.
    pub error: Option<String>,
    pub selection: Selection,
}

impl SpecList {
    pub fn dir(&self) -> Option<&Path> {
        self.source.as_ref().map(|(_, dir)| dir.as_path())
    }

    pub fn selected(&self) -> Option<&Spec> {
        self.selection.selected().and_then(|i| self.specs.get(i))
    }
}

/// Lines scrolled by `J` / `K`, as lazygit's default `scrollHeight`.
const SCROLL_LINES: u16 = 2;

/// I/O requested by [`App::update`], carried out by the event loop.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Effect {
    SaveConfig,
    DeleteSecrets(Vec<SecretRef>),
    /// Checks a repository for the editor, refusing one already used by
    /// another project (name, repository path).
    InspectRepository {
        path: PathBuf,
        linked: Vec<(String, PathBuf)>,
    },
    /// Folders completing a typed path.
    ListDirectories(String),
    /// Files and folders of the main repository completing a typed path.
    ListFiles {
        root: PathBuf,
        typed: String,
    },
    /// Which files to copy into worktrees the main repository lacks.
    CheckFiles {
        root: PathBuf,
        files: Vec<String>,
    },
    /// Saves the configuration once the new tokens are stored, then deletes
    /// the tokens nothing uses any more.
    SaveProject {
        store: Vec<(SecretRef, Secret)>,
        delete: Vec<SecretRef>,
    },
    /// Whether `gh` or `glab` has a token for the host (the token itself
    /// never leaves [`perform`]).
    DetectCliToken {
        platform: Platform,
        host: String,
    },
    /// The hosting connection test.
    TestHosting {
        platform: Platform,
        host: String,
        repository: String,
        auth: TestAuth,
    },
    /// Checks the Jira credentials and lists the projects.
    ConnectJira {
        site: String,
        email: String,
        auth: JiraAuth,
    },
    /// Counts the tickets matched by a filter.
    CountJira {
        site: String,
        email: String,
        auth: JiraAuth,
        jql: String,
    },
    /// Reads the statuses of a Jira project's workflows.
    LoadStatuses {
        site: String,
        email: String,
        auth: JiraAuth,
        project_key: String,
    },
    /// Reads the specs of a project.
    ListSpecs {
        project_id: String,
        dir: PathBuf,
    },
}

impl Effect {
    /// Effects run on a background thread, so the screen stays responsive.
    pub fn is_slow(&self) -> bool {
        matches!(
            self,
            Effect::DetectCliToken { .. }
                | Effect::TestHosting { .. }
                | Effect::ConnectJira { .. }
                | Effect::CountJira { .. }
                | Effect::LoadStatuses { .. }
        )
    }
}

/// What a successful [`Effect`] brings back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Done {
    Nothing,
    Repository(Box<RepoInfo>),
    /// Completion candidates.
    Candidates(Vec<String>),
    /// Files missing from the main repository.
    Missing(Vec<String>),
    CliToken(bool),
    Hosting(RepoCheck),
    Jira(Connection),
    Count(u64),
    Statuses(Vec<WorkflowStatus>),
    Specs(Vec<Spec>),
}

/// A confirmation popup. While one is open, only `Entrée` (confirm),
/// `Échap` (cancel) and `q` do something.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Modal {
    DeleteProject {
        id: String,
        name: String,
    },
    DeleteSecrets {
        project_name: String,
        secrets: Vec<SecretRef>,
        /// Tokens still used by other projects, which are kept.
        shared: Vec<SecretRef>,
    },
    /// A connection test failed while saving: save anyway?
    SaveDespiteFailure {
        test: FailedTest,
        message: String,
    },
    /// Leaving a project with unsaved changes: drop them?
    DiscardChanges {
        name: String,
        then: AfterDiscard,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StatusKind {
    Info,
    Error,
}

/// Message shown in the bottom bar until the next key press.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StatusMessage {
    pub kind: StatusKind,
    pub text: String,
}

/// What to do once a [`Effect::SaveConfig`] succeeded.
#[derive(Debug, Clone, PartialEq, Eq)]
struct AfterSave {
    message: Option<String>,
    modal: Option<Modal>,
    editor: Option<SavedEditor>,
}

/// What was asked when [`Modal::DiscardChanges`] stopped it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AfterDiscard {
    /// Select this entry of the projects list.
    Select(usize),
    /// Start a new project.
    Create,
}

/// Size of the main zone at the last draw, written by the renderer so that
/// scrolling knows how far it can go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MainView {
    pub height: u16,
    pub max_scroll: u16,
}

#[derive(Debug)]
pub struct App {
    pub config: Config,
    /// The configuration as last read or written, restored if a save fails.
    saved_config: Config,
    after_save: Option<AfterSave>,
    pub config_path: PathBuf,
    /// Set when the configuration could not be read. Nothing is ever saved
    /// then, so the user's file is not overwritten.
    pub load_error: Option<String>,
    pub focus: Panel,
    /// The main view has the focus (`Ctrl+l`): the selected project is edited.
    pub focus_main: bool,
    /// Projects, then the draft of a new project if there is one.
    pub project_selection: Selection,
    pub specs: SpecList,
    pub main_scroll: u16,
    pub main_view: Cell<MainView>,
    pub modal: Option<Modal>,
    /// The project being created or edited in the main view.
    pub editor: Option<Editor>,
    /// First line shown by the editor, kept by the renderer so that the
    /// focused field stays visible without jumping.
    pub editor_scroll: Cell<u16>,
    pub status: Option<StatusMessage>,
    pub show_help: bool,
    pub should_quit: bool,
}

impl App {
    pub fn new(config: Config, config_path: PathBuf) -> Self {
        let mut project_selection = Selection::new(config.projects.len());
        if let Some(active) = config.active_project.as_deref()
            && let Some(index) = config.projects.iter().position(|p| p.id == active)
        {
            project_selection.select(index);
        }
        let mut app = Self {
            saved_config: config.clone(),
            config,
            after_save: None,
            config_path,
            load_error: None,
            focus: Panel::Projects,
            focus_main: false,
            project_selection,
            specs: SpecList::default(),
            main_scroll: 0,
            main_view: Cell::default(),
            modal: None,
            editor: None,
            editor_scroll: Cell::default(),
            status: None,
            show_help: false,
            should_quit: false,
        };
        // The first list is asked for by `start`, not by the first key.
        app.specs.source = app.specs_source();
        app
    }

    /// Effect to carry out once the app is created: listing the specs of
    /// the selected project.
    pub fn start(&mut self) -> Option<Effect> {
        self.list_specs(true)
    }

    /// The project and folder whose specs the panel shows.
    fn specs_source(&self) -> Option<(String, PathBuf)> {
        let project = self.selected_project()?;
        Some((
            project.id.clone(),
            specs::dir_of(&self.config_path, project),
        ))
    }

    /// Lists the specs again when the selected project or its folder
    /// changed, or always when `force`d (entering the panel, `r`).
    fn list_specs(&mut self, force: bool) -> Option<Effect> {
        let Some(source) = self.specs_source() else {
            self.specs = SpecList::default();
            return None;
        };
        if self.specs.source.as_ref() == Some(&source) && !force {
            return None;
        }
        if self.specs.source.as_ref() != Some(&source) {
            self.specs = SpecList::default();
        }
        let (project_id, dir) = source.clone();
        self.specs.source = Some(source);
        self.specs.loading = true;
        Some(Effect::ListSpecs { project_id, dir })
    }

    /// Takes a listing, unless another project was selected meanwhile. The
    /// selected spec stays selected.
    fn specs_listed(&mut self, source: (String, PathBuf), result: Result<Done, String>) {
        if self.specs.source.as_ref() != Some(&source) {
            return;
        }
        self.specs.loading = false;
        match result {
            Ok(Done::Specs(specs)) => {
                let selected = self.specs.selected().map(|s| s.path.clone());
                self.specs.selection.set_len(specs.len());
                if let Some(index) = specs
                    .iter()
                    .position(|s| Some(&s.path) == selected.as_ref())
                {
                    self.specs.selection.select(index);
                }
                self.specs.specs = specs;
                self.specs.error = None;
            }
            Ok(_) => {}
            Err(error) => {
                self.specs.specs.clear();
                self.specs.selection.set_len(0);
                self.specs.error = Some(error);
            }
        }
    }

    pub fn with_load_error(config_path: PathBuf, error: String) -> Self {
        Self {
            load_error: Some(error),
            ..Self::new(Config::default(), config_path)
        }
    }

    /// The selected saved project; `None` on the draft of a new one.
    pub fn selected_project(&self) -> Option<&Project> {
        self.project_selection
            .selected()
            .and_then(|i| self.config.projects.get(i))
    }

    /// The new project being created, shown at the end of the list.
    pub fn draft(&self) -> Option<&Editor> {
        self.editor.as_ref().filter(|e| !e.editing)
    }

    /// The editor of the selected entry, if it is being edited.
    pub fn selected_editor(&self) -> Option<&Editor> {
        let editor = self.editor.as_ref()?;
        let selected = self.project_selection.selected()?;
        let matches = match self.config.projects.get(selected) {
            Some(project) => editor.editing && editor.id() == project.id,
            None => !editor.editing,
        };
        matches.then_some(editor)
    }

    /// Keeps the list length in step with the projects and the draft.
    fn sync_selection(&mut self) {
        let draft = usize::from(self.draft().is_some());
        self.project_selection
            .set_len(self.config.projects.len() + draft);
    }

    pub fn is_active(&self, project: &Project) -> bool {
        self.config.active_project.as_deref() == Some(project.id.as_str())
    }

    /// Text while a field or the command line is typed into in the main view.
    pub fn key_mode(&self) -> KeyMode {
        if self.focus_main
            && self.editor.as_ref().is_some_and(Editor::reads_text)
            && self.modal.is_none()
            && !self.show_help
        {
            KeyMode::Text
        } else {
            KeyMode::Navigation
        }
    }

    /// Handles a key's action. The specs panel follows the selected project,
    /// and is read again each time it is entered.
    pub fn update(&mut self, action: Action) -> Option<Effect> {
        let before = self.focus;
        let effect = self.handle(action);
        let entered = self.focus == Panel::Specs && before != Panel::Specs;
        effect.or_else(|| self.list_specs(entered))
    }

    fn handle(&mut self, action: Action) -> Option<Effect> {
        self.status = None;
        if self.show_help {
            match action {
                Action::ToggleHelp | Action::Back => self.show_help = false,
                Action::Quit => self.should_quit = true,
                _ => {}
            }
            return None;
        }
        if let Some(modal) = self.modal.take() {
            return match action {
                Action::Open => self.confirm(modal),
                Action::Back => self.cancel(modal),
                Action::Quit => {
                    self.should_quit = true;
                    None
                }
                _ => {
                    self.modal = Some(modal);
                    None
                }
            };
        }
        if self.focus_main {
            return self.update_editor(action);
        }
        match action {
            Action::Quit => self.should_quit = true,
            Action::ToggleHelp => self.show_help = true,
            Action::Next => self.move_selection(Selection::next),
            Action::Previous => self.move_selection(Selection::previous),
            Action::First => self.move_selection(Selection::first),
            Action::Last => self.move_selection(Selection::last),
            Action::NextPanel | Action::FocusDown => self.move_focus(1),
            Action::PreviousPanel | Action::FocusUp => self.move_focus(Panel::ALL.len() - 1),
            Action::FocusPanel(i) => self.focus_panel(i),
            Action::ScrollDown => self.scroll_down(SCROLL_LINES),
            Action::ScrollUp => self.scroll_up(SCROLL_LINES),
            Action::HalfPageDown => self.scroll_down(self.half_page()),
            Action::HalfPageUp => self.scroll_up(self.half_page()),
            Action::Reload if self.focus == Panel::Specs => return self.list_specs(true),
            // The specs panel only lists for now.
            _ if self.focus == Panel::Specs => {}
            Action::Open | Action::Select => return self.activate_selected_project(),
            Action::Add
                if self
                    .editor
                    .as_ref()
                    .is_some_and(|e| e.editing && e.has_changes()) =>
            {
                self.ask_discard(AfterDiscard::Create);
            }
            Action::Add => self.start_creation(),
            Action::Edit | Action::FocusRight => return self.focus_editor(),
            Action::Delete => self.ask_delete(),
            Action::Back
            | Action::FocusLeft
            | Action::Text(_)
            | Action::Complete
            | Action::Insert
            | Action::StopInsert
            | Action::Save
            | Action::Command
            | Action::OpenLine
            | Action::Reload => {}
        }
        None
    }

    /// `1`…: focuses a numbered panel of the left column.
    fn focus_panel(&mut self, index: usize) {
        if let Some(&panel) = Panel::ALL.get(index)
            && panel != self.focus
        {
            self.focus = panel;
            // The main zone shows another thing.
            self.main_scroll = 0;
        }
    }

    /// Asks before dropping the editor's changes, then does `then`.
    fn ask_discard(&mut self, then: AfterDiscard) {
        let Some(editor) = &self.editor else {
            return;
        };
        let name = match editor.name.value().trim() {
            "" => "Nouveau projet".to_string(),
            name => name.to_string(),
        };
        self.modal = Some(Modal::DiscardChanges { name, then });
    }

    /// Reports the outcome of an [`Effect`] carried out by the event loop.
    /// May return the next effect to carry out (e.g. the next connection test
    /// before saving).
    pub fn effect_done(&mut self, effect: Effect, result: Result<Done, String>) -> Option<Effect> {
        // A save may have changed the selected project or its specs folder.
        self.effect_finished(effect, result)
            .or_else(|| self.list_specs(false))
    }

    fn effect_finished(&mut self, effect: Effect, result: Result<Done, String>) -> Option<Effect> {
        match (effect, result) {
            (Effect::ListSpecs { project_id, dir }, result) => {
                self.specs_listed((project_id, dir), result);
            }
            (
                effect @ (Effect::InspectRepository { .. }
                | Effect::ListDirectories(_)
                | Effect::ListFiles { .. }
                | Effect::CheckFiles { .. }
                | Effect::DetectCliToken { .. }
                | Effect::TestHosting { .. }
                | Effect::ConnectJira { .. }
                | Effect::CountJira { .. }
                | Effect::LoadStatuses { .. }),
                result,
            ) => return self.editor_effect_done(effect, result),
            (Effect::SaveConfig | Effect::SaveProject { .. }, Ok(_)) => {
                self.saved_config = self.config.clone();
                if let Some(after) = self.after_save.take() {
                    if let Some(saved) = after.editor {
                        self.editor_saved(saved);
                    }
                    if let Some(message) = after.message {
                        self.info(message);
                    }
                    self.modal = after.modal;
                }
            }
            (Effect::SaveConfig | Effect::SaveProject { .. }, Err(e)) => {
                // Back to what is on disk, so the screen never shows unsaved
                // changes; the editor keeps the input.
                self.config = self.saved_config.clone();
                self.sync_selection();
                self.after_save = None;
                self.error(e);
            }
            (Effect::DeleteSecrets(_), Ok(_)) => {
                self.info("Jetons supprimés du gestionnaire d'identification.".into());
            }
            (Effect::DeleteSecrets(_), Err(e)) => self.error(e),
        }
        None
    }

    pub fn error(&mut self, text: String) {
        self.status = Some(StatusMessage {
            kind: StatusKind::Error,
            text,
        });
    }

    fn info(&mut self, text: String) {
        self.status = Some(StatusMessage {
            kind: StatusKind::Info,
            text,
        });
    }

    fn half_page(&self) -> u16 {
        (self.main_view.get().height / 2).max(1)
    }

    pub(super) fn scroll_down(&mut self, lines: u16) {
        self.main_scroll = (self.main_scroll + lines).min(self.main_view.get().max_scroll);
    }

    pub(super) fn scroll_up(&mut self, lines: u16) {
        self.main_scroll = self.main_scroll.saturating_sub(lines);
    }

    /// Refuses changes when the configuration could not be read.
    fn can_save(&mut self) -> bool {
        if self.load_error.is_some() {
            self.error("la configuration n'a pas pu être lue : rien n'est enregistré".into());
            return false;
        }
        true
    }

    fn activate_selected_project(&mut self) -> Option<Effect> {
        let id = self.selected_project()?.id.clone();
        if !self.can_save() || self.config.active_project.as_ref() == Some(&id) {
            return None;
        }
        self.config.active_project = Some(id);
        Some(Effect::SaveConfig)
    }

    fn ask_delete(&mut self) {
        let Some(project) = self.selected_project() else {
            // The draft of a new project: dropped, after asking if typed in.
            if self.has_unsaved_changes() {
                let previous = self.config.projects.len().saturating_sub(1);
                self.ask_discard(AfterDiscard::Select(previous));
            } else {
                self.close_editor();
            }
            return;
        };
        let modal = Modal::DeleteProject {
            id: project.id.clone(),
            name: project.name.clone(),
        };
        if self.can_save() {
            self.modal = Some(modal);
        }
    }

    fn confirm(&mut self, modal: Modal) -> Option<Effect> {
        match modal {
            Modal::DeleteProject { id, name } => self.delete_project(&id, name),
            Modal::DeleteSecrets { secrets, .. } => Some(Effect::DeleteSecrets(secrets)),
            Modal::SaveDespiteFailure { test, .. } => self.save_despite_failure(test, true),
            Modal::DiscardChanges { then, .. } => {
                self.close_editor();
                match then {
                    AfterDiscard::Select(index) => {
                        self.project_selection.select(index);
                        self.main_scroll = 0;
                    }
                    AfterDiscard::Create => self.start_creation(),
                }
                None
            }
        }
    }

    fn cancel(&mut self, modal: Modal) -> Option<Effect> {
        match modal {
            Modal::DeleteSecrets { .. } => {
                self.info("Jetons conservés dans le gestionnaire d'identification.".into());
            }
            Modal::SaveDespiteFailure { test, .. } => {
                return self.save_despite_failure(test, false);
            }
            Modal::DeleteProject { .. } | Modal::DiscardChanges { .. } => {}
        }
        None
    }

    /// Removes the project from the configuration only. Its tokens are offered
    /// for deletion once the configuration is saved.
    fn delete_project(&mut self, id: &str, name: String) -> Option<Effect> {
        let (secrets, shared) = self.config.secrets_of(id);
        self.config.projects.retain(|p| p.id != id);
        if self.config.active_project.as_deref() == Some(id) {
            self.config.active_project = None;
        }
        if self
            .editor
            .as_ref()
            .is_some_and(|e| e.editing && e.id() == id)
        {
            self.editor = None;
        }
        self.sync_selection();
        self.main_scroll = 0;
        let modal = (!secrets.is_empty()).then(|| Modal::DeleteSecrets {
            project_name: name.clone(),
            secrets,
            shared,
        });
        self.after_save = Some(AfterSave {
            message: Some(format!("Projet « {name} » retiré de la configuration.")),
            modal,
            editor: None,
        });
        Some(Effect::SaveConfig)
    }

    fn move_selection(&mut self, step: fn(&mut Selection)) {
        if self.focus == Panel::Specs {
            let before = self.specs.selection.selected();
            step(&mut self.specs.selection);
            if self.specs.selection.selected() != before {
                self.main_scroll = 0;
            }
            return;
        }
        let before = self.project_selection.selected();
        let mut moved = self.project_selection.clone();
        step(&mut moved);
        if moved.selected() == before {
            return;
        }
        // Leaving the edited entry: its changes are kept only if confirmed lost.
        if self.has_unsaved_changes() {
            if let Some(index) = moved.selected() {
                self.ask_discard(AfterDiscard::Select(index));
            }
            return;
        }
        self.close_editor();
        // Closing a draft shortens the list.
        let index = moved.selected().unwrap_or(0);
        self.project_selection.select(index);
        self.main_scroll = 0;
    }

    fn move_focus(&mut self, offset: usize) {
        let index = (self.focus.index() + offset) % Panel::ALL.len();
        self.focus_panel(index);
    }
}

/// Carries out an effect. Every token is attempted even if one fails.
pub fn perform(effect: &Effect, app: &App, store: &dyn SecretStore) -> Result<Done, String> {
    match effect {
        Effect::SaveConfig => config::save(&app.config_path, &app.config)
            .map(|()| Done::Nothing)
            .map_err(|e| e.to_string()),
        Effect::InspectRepository { path, linked } => {
            let info = git::inspect(path).map_err(|e| e.to_string())?;
            // Compare real paths: case, `..` or short names may differ.
            let canonical = |p: &std::path::Path| p.canonicalize().unwrap_or_else(|_| p.to_owned());
            let root = canonical(&info.root);
            if let Some((name, _)) = linked.iter().find(|(_, p)| canonical(p) == root) {
                return Err(format!(
                    "{} est déjà relié au projet « {name} »",
                    info.root.display()
                ));
            }
            Ok(Done::Repository(Box::new(info)))
        }
        Effect::ListDirectories(typed) => Ok(Done::Candidates(completion::directories(typed))),
        Effect::ListFiles { root, typed } => Ok(Done::Candidates(completion::files(root, typed))),
        Effect::CheckFiles { root, files } => Ok(Done::Missing(
            files
                .iter()
                .filter(|f| !root.join(f).exists())
                .cloned()
                .collect(),
        )),
        Effect::ListSpecs { dir, .. } => specs::list(dir).map(Done::Specs),
        Effect::DeleteSecrets(secrets) => delete_secrets(secrets, store),
        Effect::SaveProject {
            store: tokens,
            delete,
        } => {
            for (secret, token) in tokens {
                store.set(secret, &token.0).map_err(|e| e.to_string())?;
            }
            config::save(&app.config_path, &app.config).map_err(|e| e.to_string())?;
            delete_secrets(delete, store)
        }
        Effect::DetectCliToken { .. }
        | Effect::TestHosting { .. }
        | Effect::ConnectJira { .. }
        | Effect::CountJira { .. }
        | Effect::LoadStatuses { .. } => perform_slow(effect, store),
    }
}

/// Carries out a slow effect; it needs no access to the app, so the event
/// loop can run it on a background thread.
pub fn perform_slow(effect: &Effect, store: &dyn SecretStore) -> Result<Done, String> {
    match effect {
        Effect::DetectCliToken { platform, host } => {
            Ok(Done::CliToken(cli::token(*platform, host).is_some()))
        }
        Effect::TestHosting {
            platform,
            host,
            repository,
            auth,
        } => {
            let token = match auth {
                TestAuth::Cli => cli::token(*platform, host).ok_or_else(|| {
                    format!("{} n'a pas de jeton pour {host}", cli::name(*platform))
                })?,
                TestAuth::Typed(token) => token.0.clone(),
                TestAuth::Saved(secret) => saved_token(secret, store)?,
            };
            let api = hosting::api_base(*platform, host);
            hosting::check_repository(*platform, &api, repository, &token)
                .map(Done::Hosting)
                .map_err(|e| e.to_string())
        }
        Effect::ConnectJira { site, email, auth } => jira_client(site, email, auth, store)?
            .connect()
            .map(Done::Jira)
            .map_err(|e| e.to_string()),
        Effect::CountJira {
            site,
            email,
            auth,
            jql,
        } => jira_client(site, email, auth, store)?
            .count(jql)
            .map(Done::Count)
            .map_err(|e| e.to_string()),
        Effect::LoadStatuses {
            site,
            email,
            auth,
            project_key,
        } => jira_client(site, email, auth, store)?
            .statuses(project_key)
            .map(Done::Statuses)
            .map_err(|e| e.to_string()),
        _ => Err("effet non pris en charge en arrière-plan".into()),
    }
}

fn jira_client(
    site: &str,
    email: &str,
    auth: &JiraAuth,
    store: &dyn SecretStore,
) -> Result<jira::Client, String> {
    let token = match auth {
        JiraAuth::Typed(token) => token.0.clone(),
        JiraAuth::Saved(secret) => saved_token(secret, store)?,
    };
    Ok(jira::Client::new(site, email, &token))
}

/// A token from the credential store, which must still be there.
fn saved_token(secret: &SecretRef, store: &dyn SecretStore) -> Result<String, String> {
    store.get(secret).map_err(|e| e.to_string())?.ok_or_else(|| {
        format!(
            "le jeton « {} » n'est plus dans le gestionnaire d'identification : saisis-le à nouveau",
            secret.0
        )
    })
}

/// Every token is attempted even if one fails.
fn delete_secrets(secrets: &[SecretRef], store: &dyn SecretStore) -> Result<Done, String> {
    let errors: Vec<String> = secrets
        .iter()
        .filter_map(|s| store.delete(s).err())
        .map(|e| e.to_string())
        .collect();
    if errors.is_empty() {
        Ok(Done::Nothing)
    } else {
        Err(errors.join(" ; "))
    }
}

pub fn run(terminal: &mut DefaultTerminal) -> io::Result<()> {
    let mut app = match config::default_path() {
        Err(e) => App::with_load_error(PathBuf::new(), e.to_string()),
        Ok(path) => match config::load(&path) {
            Ok(config) => App::new(config, path),
            Err(e) => App::with_load_error(path, e.to_string()),
        },
    };
    app.open_creation_on_first_launch();
    let store = KeyringStore;
    // Slow effects come back here from their thread.
    let (done_tx, done_rx) = mpsc::channel();
    let mut effects: VecDeque<Effect> = app.start().into_iter().collect();
    while !app.should_quit {
        // An effect may lead to another one (a test, then the save).
        while let Some(effect) = effects.pop_front() {
            if effect.is_slow() {
                let done_tx = done_tx.clone();
                thread::spawn(move || {
                    let result = perform_slow(&effect, &KeyringStore);
                    // The app may have quit meanwhile.
                    let _ = done_tx.send((effect, result));
                });
            } else {
                let result = perform(&effect, &app, &store);
                effects.extend(app.effect_done(effect, result));
            }
        }
        terminal.draw(|frame| ui::render(frame, &app))?;
        if event::poll(Duration::from_millis(100))?
            && let Event::Key(key) = event::read()?
        {
            let action = match app.key_mode() {
                KeyMode::Navigation => keymap::action_for(key),
                KeyMode::Text => keymap::text_action_for(key),
            };
            effects.extend(action.and_then(|action| app.update(action)));
        }
        for (effect, result) in done_rx.try_iter() {
            effects.extend(app.effect_done(effect, result));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::fixtures::{basic_project, jira_project};
    use crate::secrets::MemoryStore;

    fn app_with(ids: &[&str]) -> App {
        let config = Config {
            projects: ids.iter().map(|id| basic_project(id, id)).collect(),
            ..Config::default()
        };
        App::new(config, PathBuf::from("config.toml"))
    }

    fn selected_id(app: &App) -> Option<&str> {
        app.selected_project().map(|p| p.id.as_str())
    }

    /// Runs `action` and its effect against a temporary file and store, as the event loop does.
    fn step(app: &mut App, store: &MemoryStore, action: Action) -> Option<Effect> {
        let effect = app.update(action)?;
        let result = perform(&effect, app, store);
        app.effect_done(effect.clone(), result);
        Some(effect)
    }

    #[test]
    fn starts_on_the_projects_panel_without_help() {
        let app = app_with(&[]);
        assert_eq!(app.focus, Panel::Projects);
        assert!(!app.show_help);
        assert!(!app.should_quit);
        assert_eq!(app.selected_project(), None);
    }

    #[test]
    fn starts_on_the_active_project() {
        let mut app = app_with(&["a", "b", "c"]);
        app.config.active_project = Some("b".into());
        let app = App::new(app.config, app.config_path);
        assert_eq!(selected_id(&app), Some("b"));
    }

    #[test]
    fn unknown_active_project_selects_the_first() {
        let mut app = app_with(&["a", "b"]);
        app.config.active_project = Some("gone".into());
        let app = App::new(app.config, app.config_path);
        assert_eq!(selected_id(&app), Some("a"));
    }

    #[test]
    fn q_quits() {
        let mut app = app_with(&[]);
        app.update(Action::Quit);
        assert!(app.should_quit);
    }

    #[test]
    fn help_opens_with_question_mark_and_closes_with_escape_or_question_mark() {
        let mut app = app_with(&[]);
        app.update(Action::ToggleHelp);
        assert!(app.show_help);
        app.update(Action::Back);
        assert!(!app.show_help);
        app.update(Action::ToggleHelp);
        app.update(Action::ToggleHelp);
        assert!(!app.show_help);
    }

    #[test]
    fn navigation_is_ignored_while_help_is_open_but_quit_works() {
        let mut app = app_with(&["a", "b"]);
        app.update(Action::ToggleHelp);
        app.update(Action::Next);
        assert_eq!(selected_id(&app), Some("a"));
        app.update(Action::Quit);
        assert!(app.should_quit);
    }

    #[test]
    fn j_k_g_and_capital_g_move_in_the_projects_list() {
        let mut app = app_with(&["a", "b", "c"]);
        app.update(Action::Next);
        assert_eq!(selected_id(&app), Some("b"));
        app.update(Action::Last);
        assert_eq!(selected_id(&app), Some("c"));
        app.update(Action::Previous);
        assert_eq!(selected_id(&app), Some("b"));
        app.update(Action::First);
        assert_eq!(selected_id(&app), Some("a"));
    }

    #[test]
    fn panel_moves_wrap_and_unknown_numbers_are_ignored() {
        let mut app = app_with(&[]);
        app.update(Action::NextPanel);
        assert_eq!(app.focus, Panel::Specs);
        app.update(Action::NextPanel);
        assert_eq!(app.focus, Panel::Projects);
        app.update(Action::PreviousPanel);
        assert_eq!(app.focus, Panel::Specs);
        app.update(Action::FocusPanel(7));
        assert_eq!(app.focus, Panel::Specs);
        app.update(Action::FocusPanel(0));
        assert_eq!(app.focus, Panel::Projects);
    }

    /// Projects "a" and "b" on disk; "b" keeps its specs in `specs_b`.
    fn app_with_specs(dir: &tempfile::TempDir) -> (App, PathBuf) {
        let specs_b = dir.path().join("specs_b");
        let mut b = basic_project("b", "B");
        b.specs_dir = Some(specs_b.clone());
        let config = Config {
            projects: vec![basic_project("a", "A"), b],
            ..Config::default()
        };
        let path = dir.path().join("config.toml");
        config::save(&path, &config).unwrap();
        (App::new(config, path), specs_b)
    }

    /// Runs `effect` and the ones it leads to.
    fn carry_out(app: &mut App, store: &MemoryStore, mut next: Option<Effect>) {
        while let Some(effect) = next {
            let result = perform(&effect, app, store);
            next = app.effect_done(effect, result);
        }
    }

    fn spec_titles(app: &App) -> Vec<&str> {
        app.specs.specs.iter().map(|s| s.title.as_str()).collect()
    }

    #[test]
    fn the_specs_panel_follows_the_selected_project() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, specs_b) = app_with_specs(&dir);
        let store = MemoryStore::default();
        let specs_a = dir.path().join("specs").join("a");
        std::fs::create_dir_all(&specs_a).unwrap();
        std::fs::write(specs_a.join("export.md"), "# Export CSV").unwrap();
        std::fs::create_dir_all(&specs_b).unwrap();
        std::fs::write(specs_b.join("login.md"), "# Connexion SSO").unwrap();

        let start = app.start();
        assert_eq!(
            start,
            Some(Effect::ListSpecs {
                project_id: "a".into(),
                dir: specs_a.clone()
            })
        );
        carry_out(&mut app, &store, start);
        assert_eq!(spec_titles(&app), ["Export CSV"]);

        let effect = app.update(Action::Next);
        assert!(matches!(&effect, Some(Effect::ListSpecs { dir, .. }) if *dir == specs_b));
        // Until the folder is read, the other project's specs are gone.
        assert!(app.specs.specs.is_empty() && app.specs.loading);
        carry_out(&mut app, &store, effect);
        assert_eq!(spec_titles(&app), ["Connexion SSO"]);
        // Nothing to read again while the project stays the same.
        assert_eq!(app.update(Action::Next), None);
    }

    #[test]
    fn entering_the_panel_or_r_reads_the_folder_again() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = app_with_specs(&dir);
        let store = MemoryStore::default();
        let start = app.start();
        carry_out(&mut app, &store, start);
        assert!(app.specs.specs.is_empty());

        let specs_a = dir.path().join("specs").join("a");
        std::fs::create_dir_all(&specs_a).unwrap();
        std::fs::write(specs_a.join("b.md"), "# Bêta").unwrap();
        let effect = app.update(Action::FocusPanel(1));
        carry_out(&mut app, &store, effect);
        assert_eq!(spec_titles(&app), ["Bêta"]);

        // j/k move among the specs; `r` keeps the selected one.
        std::fs::write(specs_a.join("c.md"), "# Gamma").unwrap();
        let effect = app.update(Action::Reload);
        carry_out(&mut app, &store, effect);
        app.update(Action::Last);
        assert_eq!(app.specs.selected().unwrap().title, "Gamma");
        std::fs::write(specs_a.join("a.md"), "# Alpha").unwrap();
        let effect = app.update(Action::Reload);
        carry_out(&mut app, &store, effect);
        assert_eq!(spec_titles(&app), ["Alpha", "Bêta", "Gamma"]);
        assert_eq!(app.specs.selected().unwrap().title, "Gamma");
        // Projects keys do nothing here: no project is deleted or activated.
        assert_eq!(app.update(Action::Delete), None);
        assert_eq!(app.update(Action::Open), None);
        assert_eq!(app.modal, None);
    }

    #[test]
    fn an_unreadable_folder_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = app_with_specs(&dir);
        // A file where the folder should be.
        std::fs::create_dir_all(dir.path().join("specs")).unwrap();
        std::fs::write(dir.path().join("specs").join("a"), "").unwrap();
        let start = app.start();
        carry_out(&mut app, &MemoryStore::default(), start);
        let error = app.specs.error.clone().unwrap();
        assert!(error.starts_with("lecture de "), "{error}");
    }

    #[test]
    fn a_stale_listing_is_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, _) = app_with_specs(&dir);
        let start = app.start().unwrap();
        app.update(Action::Next);
        app.effect_done(start, Ok(Done::Specs(Vec::new())));
        assert!(app.specs.loading);
    }

    #[test]
    fn enter_activates_the_selected_project_and_asks_to_save() {
        let mut app = app_with(&["a", "b"]);
        app.update(Action::Next);
        assert_eq!(app.update(Action::Open), Some(Effect::SaveConfig));
        assert_eq!(app.config.active_project.as_deref(), Some("b"));
        // Already active: nothing to save.
        assert_eq!(app.update(Action::Open), None);
    }

    #[test]
    fn space_also_activates_the_selected_project() {
        let mut app = app_with(&["a", "b"]);
        app.update(Action::Last);
        assert_eq!(app.update(Action::Select), Some(Effect::SaveConfig));
        assert_eq!(app.config.active_project.as_deref(), Some("b"));
    }

    #[test]
    fn enter_on_an_empty_list_does_nothing() {
        let mut app = app_with(&[]);
        assert_eq!(app.update(Action::Open), None);
        assert_eq!(app.config.active_project, None);
    }

    #[test]
    fn nothing_is_saved_when_the_configuration_could_not_be_read() {
        let mut app = app_with(&["a"]);
        app.load_error = Some("invalide".into());
        assert_eq!(app.update(Action::Open), None);
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));
        app.update(Action::Delete);
        assert_eq!(app.modal, None);
        assert_eq!(app.config.active_project, None);
    }

    #[test]
    fn messages_are_cleared_by_the_next_key() {
        let mut app = app_with(&["a"]);
        app.error("écriture impossible".into());
        app.update(Action::Next);
        assert_eq!(app.status, None);
    }

    #[test]
    fn half_pages_scroll_within_bounds_and_reset_on_selection_change() {
        let mut app = app_with(&["a", "b"]);
        app.main_view.set(MainView {
            height: 10,
            max_scroll: 12,
        });
        app.update(Action::HalfPageDown);
        assert_eq!(app.main_scroll, 5);
        app.update(Action::HalfPageDown);
        app.update(Action::HalfPageDown);
        assert_eq!(app.main_scroll, 12);
        app.update(Action::HalfPageUp);
        assert_eq!(app.main_scroll, 7);
        app.update(Action::Next);
        assert_eq!(app.main_scroll, 0);
    }

    #[test]
    fn capital_j_and_k_scroll_a_few_lines_within_bounds() {
        let mut app = app_with(&["a"]);
        app.main_view.set(MainView {
            height: 10,
            max_scroll: 3,
        });
        app.update(Action::ScrollDown);
        assert_eq!(app.main_scroll, 2);
        app.update(Action::ScrollDown);
        assert_eq!(app.main_scroll, 3);
        app.update(Action::ScrollUp);
        app.update(Action::ScrollUp);
        assert_eq!(app.main_scroll, 0);
    }

    /// Two Jira projects sharing the Jira token; "b" also has its own GitLab token.
    fn app_on_disk(dir: &tempfile::TempDir) -> (App, MemoryStore) {
        let config = Config {
            active_project: Some("b".into()),
            projects: vec![
                basic_project("a", "Zenon"),
                jira_project("b", "Acme Store"),
                jira_project("c", "Autre"),
            ],
            ..Config::default()
        };
        let path = dir.path().join("config.toml");
        config::save(&path, &config).unwrap();
        let store = MemoryStore::default();
        for project in &config.projects {
            let (secrets, shared) = config.secrets_of(&project.id);
            for secret in secrets.iter().chain(&shared) {
                store.set(secret, "token").unwrap();
            }
        }
        (App::new(config, path), store)
    }

    #[test]
    fn d_asks_for_confirmation_and_escape_changes_nothing() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, store) = app_on_disk(&dir);
        assert_eq!(step(&mut app, &store, Action::Delete), None);
        assert!(matches!(app.modal, Some(Modal::DeleteProject { ref id, .. }) if id == "b"));
        // Navigation and Space do not confirm.
        app.update(Action::Next);
        app.update(Action::Select);
        assert!(app.modal.is_some());
        assert_eq!(step(&mut app, &store, Action::Back), None);
        assert_eq!(app.modal, None);
        assert_eq!(app.config.projects.len(), 3);
        assert_eq!(config::load(&app.config_path).unwrap().projects.len(), 3);
    }

    #[test]
    fn deleting_removes_the_project_then_offers_its_own_tokens_only() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, store) = app_on_disk(&dir);
        step(&mut app, &store, Action::Delete);
        assert_eq!(
            step(&mut app, &store, Action::Open),
            Some(Effect::SaveConfig)
        );

        let on_disk = config::load(&app.config_path).unwrap();
        assert_eq!(
            on_disk
                .projects
                .iter()
                .map(|p| p.id.as_str())
                .collect::<Vec<_>>(),
            ["a", "c"]
        );
        assert_eq!(on_disk.active_project, None);
        assert_eq!(
            app.status.as_ref().unwrap().text,
            "Projet « Acme Store » retiré de la configuration."
        );

        let Some(Modal::DeleteSecrets {
            secrets, shared, ..
        }) = app.modal.clone()
        else {
            panic!("the token confirmation should follow");
        };
        assert_eq!(secrets, [SecretRef("lazy-opus:b:gitlab".into())]);
        assert_eq!(
            shared,
            [SecretRef(
                "lazy-opus:jira:example.atlassian.net:dev@example.com".into()
            )]
        );
        // Tokens are untouched until the second confirmation.
        assert_eq!(store.entries.borrow().len(), 3);

        step(&mut app, &store, Action::Open);
        assert_eq!(app.modal, None);
        let remaining: Vec<String> = store.entries.borrow().keys().cloned().collect();
        assert_eq!(
            remaining,
            [
                "lazy-opus:c:gitlab",
                "lazy-opus:jira:example.atlassian.net:dev@example.com"
            ]
        );
    }

    #[test]
    fn tokens_can_be_kept_after_deleting_the_project() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, store) = app_on_disk(&dir);
        step(&mut app, &store, Action::Delete);
        step(&mut app, &store, Action::Open);
        step(&mut app, &store, Action::Back);
        assert_eq!(app.modal, None);
        assert_eq!(store.entries.borrow().len(), 3);
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Info));
    }

    #[test]
    fn a_project_without_tokens_needs_a_single_confirmation() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, store) = app_on_disk(&dir);
        app.update(Action::First);
        step(&mut app, &store, Action::Delete);
        step(&mut app, &store, Action::Open);
        assert_eq!(app.modal, None);
        assert_eq!(selected_id(&app), Some("b"));
    }

    #[test]
    fn a_failed_save_restores_the_project_and_skips_the_tokens() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, store) = app_on_disk(&dir);
        // A file where the folder should be makes the write fail.
        std::fs::write(dir.path().join("not-a-folder"), "").unwrap();
        app.config_path = dir.path().join("not-a-folder").join("config.toml");
        step(&mut app, &store, Action::Delete);
        step(&mut app, &store, Action::Open);
        assert_eq!(app.config.projects.len(), 3);
        assert_eq!(app.config.active_project.as_deref(), Some("b"));
        assert_eq!(app.modal, None);
        assert_eq!(app.status.as_ref().map(|s| s.kind), Some(StatusKind::Error));
        assert_eq!(store.entries.borrow().len(), 3);
    }

    #[test]
    fn a_token_that_cannot_be_deleted_is_reported() {
        let dir = tempfile::tempdir().unwrap();
        let (mut app, store) = app_on_disk(&dir);
        store
            .failing
            .borrow_mut()
            .insert("lazy-opus:b:gitlab".into());
        step(&mut app, &store, Action::Delete);
        step(&mut app, &store, Action::Open);
        step(&mut app, &store, Action::Open);
        let status = app.status.clone().unwrap();
        assert_eq!(status.kind, StatusKind::Error);
        assert!(
            status.text.contains("lazy-opus:b:gitlab"),
            "{}",
            status.text
        );
    }
}
