//! Acceptance of epic 1: whole sessions driven by key presses, as a user
//! would, through the real keymap and the real effects (configuration file,
//! git, a fake Jira server). Only the `gh` CLI and the hosting API are faked.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use serde_json::json;
use wiremock::matchers::{header, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

use crate::app::editor::Field;
use crate::app::editor::repository::RepoField;
use crate::app::editor::statuses::StatusField;
use crate::app::editor::tickets::TicketsField;
use crate::app::editor::worktree::PrepField;
use crate::app::keymap::{self, KeyMode};
use crate::app::{App, Done, Effect, Modal, perform, perform_slow};
use crate::config::fixtures::jira_project;
use crate::config::{self, Condition, Config, HostingAuth, PrepCommand, Project, SecretRef};
use crate::git::{self, testing};
use crate::hosting::RepoCheck;
use crate::secrets::{MemoryStore, SecretStore};

/// The app as `cargo run` starts it, on `config_path`, with an in-memory
/// credential store.
struct Session {
    app: App,
    store: MemoryStore,
}

impl Session {
    fn launch(config_path: &Path) -> Self {
        Self::relaunch(config_path, MemoryStore::default())
    }

    /// A new start of the app, keeping the credential store.
    fn relaunch(config_path: &Path, store: MemoryStore) -> Self {
        let mut app = match config::load(config_path) {
            Ok(config) => App::new(config, config_path.to_path_buf()),
            Err(e) => App::with_load_error(config_path.to_path_buf(), e.to_string()),
        };
        app.open_creation_on_first_launch();
        let first = app.start();
        let mut session = Self { app, store };
        session.carry_out(first);
        session
    }

    fn restart(self) -> Self {
        Self::relaunch(&self.app.config_path.clone(), self.store)
    }

    /// One key press, then the effects it leads to, as the event loop does.
    fn press(&mut self, key: KeyEvent) {
        let action = match self.app.key_mode() {
            KeyMode::Navigation => keymap::action_for(key),
            KeyMode::Text => keymap::text_action_for(key),
        };
        let effect = action.and_then(|a| self.app.update(a));
        self.carry_out(effect);
    }

    /// An effect, then the ones it leads to, as the event loop does.
    fn carry_out(&mut self, mut next: Option<Effect>) {
        while let Some(effect) = next {
            let result = match &effect {
                // `gh` has a token, and the hosting answers.
                Effect::DetectCliToken { .. } => Ok(Done::CliToken(true)),
                Effect::TestHosting { .. } => Ok(Done::Hosting(RepoCheck {
                    name: "acme/repo".into(),
                    open_requests: 0,
                    more: false,
                })),
                effect if effect.is_slow() => perform_slow(effect, &self.store),
                effect => perform(effect, &self.app, &self.store),
            };
            next = self.app.effect_done(effect, result);
        }
    }

    fn key(&mut self, code: KeyCode) {
        self.press(KeyEvent::new(code, KeyModifiers::NONE));
    }

    fn ctrl(&mut self, c: char) {
        self.press(KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL));
    }

    /// Each character as a key press.
    fn keys(&mut self, text: &str) {
        for c in text.chars() {
            self.key(KeyCode::Char(c));
        }
    }

    /// A vim command: `:`, its text, `Entrée`.
    fn command(&mut self, text: &str) {
        self.keys(":");
        self.keys(text);
        self.key(KeyCode::Enter);
    }

    fn focus(&self) -> Field {
        self.app.editor.as_ref().expect("an editor").focus
    }

    /// `j` until `field` has the focus.
    fn go_to(&mut self, field: Field) {
        for _ in 0..60 {
            if self.focus() == field {
                return;
            }
            self.keys("j");
        }
        panic!("{field:?} not reached");
    }

    /// `i`, the field emptied, `text` typed, `Échap`.
    fn fill(&mut self, field: Field, text: &str) {
        self.go_to(field);
        self.keys("i");
        self.key(KeyCode::End);
        for _ in 0..80 {
            self.key(KeyCode::Backspace);
        }
        self.keys(text);
        self.key(KeyCode::Esc);
    }

    fn error(&self) -> Option<&str> {
        self.app.editor.as_ref()?.error.as_deref()
    }
}

/// Every file of a repository but its `.git`, with its content, and what
/// `git status` says: what lazy-opus must never change.
fn repository_state(root: &Path) -> (BTreeMap<PathBuf, Vec<u8>>, String) {
    fn walk(root: &Path, dir: &Path, files: &mut BTreeMap<PathBuf, Vec<u8>>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.file_name() == Some(".git".as_ref()) {
                continue;
            }
            if path.is_dir() {
                walk(root, &path, files);
            } else {
                let content = std::fs::read(&path).unwrap();
                files.insert(path.strip_prefix(root).unwrap().to_path_buf(), content);
            }
        }
    }
    let mut files = BTreeMap::new();
    walk(root, root, &mut files);
    let status = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["status", "--porcelain", "--ignored"])
        .output()
        .unwrap();
    (files, String::from_utf8(status.stdout).unwrap())
}

/// The repository root as git reports it, as the app saves it.
fn root_of(path: &Path) -> PathBuf {
    git::inspect(path).unwrap().root
}

fn repository_with_env(dir: &Path) -> PathBuf {
    let root = testing::repository(dir);
    std::fs::write(root.join(".env"), "PORT=3000\n").unwrap();
    root
}

const NAME: Field = Field::Name;
const PATH: Field = Field::Repo(RepoField::Path);

#[test]
fn a_first_project_is_created_saved_and_found_again_after_a_restart() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository_with_env(dir.path());
    let before = repository_state(&repo);
    let config_path = dir.path().join("lazy-opus").join("config.toml");

    // First launch: no configuration, a new project with its name typed.
    let mut session = Session::launch(&config_path);
    assert_eq!(session.app.key_mode(), KeyMode::Text);
    assert_eq!(session.focus(), NAME);
    session.keys("Acme Store");
    session.key(KeyCode::Esc);
    session.fill(PATH, &repo.display().to_string());
    assert_eq!(session.error(), None);

    // A status color, a file to copy and a command.
    session.go_to(Field::Statuses(StatusField::Status(0)));
    session.keys("l");
    session.go_to(Field::Prep(PrepField::NoFile));
    session.keys("o.env");
    session.key(KeyCode::Esc);
    session.go_to(Field::Prep(PrepField::NoCommand));
    session.keys("onpm ci");
    session.key(KeyCode::Esc);
    session.command("wq");
    assert!(!session.app.focus_main, "{:?}", session.error());
    assert_eq!(session.app.editor, None);

    let saved = config::load(&config_path).unwrap();
    let [project] = &saved.projects[..] else {
        panic!("one project expected: {saved:?}");
    };
    assert_eq!(project.name, "Acme Store");
    assert_eq!(project.repository.path, root_of(&repo));
    assert_eq!(project.repository.base_branch, "develop");
    assert_eq!(project.hosting.auth, HostingAuth::Cli);
    assert_eq!(project.statuses.list[0].color, "yellow");
    assert_eq!(project.worktree_prep.files, [PathBuf::from(".env")]);
    assert_eq!(
        project.worktree_prep.commands,
        [PrepCommand {
            run: "npm ci".into(),
            when: Condition::Always,
        }]
    );
    assert!(session.store.entries.borrow().is_empty());

    // After a restart, the same project, unchanged when opened.
    let mut session = session.restart();
    assert_eq!(session.app.config.projects, saved.projects);
    assert_eq!(session.app.editor, None);
    session.ctrl('l');
    let editor = session.app.editor.as_ref().unwrap();
    assert!(!editor.has_changes());
    assert_eq!(editor.statuses.rows[0].status.color, "yellow");
    assert_eq!(editor.prep.prep(), project.worktree_prep);

    assert_eq!(repository_state(&repo), before);
}

#[test]
fn folders_that_are_not_usable_repositories_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let repo = testing::repository(dir.path());
    let config_path = dir.path().join("config.toml");
    let mut existing = crate::config::fixtures::basic_project("zenon", "Zenon");
    existing.repository.path = root_of(&repo);
    let config = Config {
        projects: vec![existing],
        ..Config::default()
    };
    config::save(&config_path, &config).unwrap();
    let on_disk = std::fs::read(&config_path).unwrap();

    let mut session = Session::launch(&config_path);
    session.keys("a");
    session.keys("Acme Store");
    session.key(KeyCode::Esc);

    // A plain folder.
    let plain = dir.path().join("plain");
    std::fs::create_dir(&plain).unwrap();
    session.fill(PATH, &plain.display().to_string());
    session.command("w");
    assert_eq!(session.focus(), PATH);
    assert!(session.error().is_some());
    assert_eq!(std::fs::read(&config_path).unwrap(), on_disk);

    // The repository of another project, even through a subfolder.
    let sub = repo.join("src");
    std::fs::create_dir(&sub).unwrap();
    session.fill(PATH, &sub.display().to_string());
    session.command("w");
    assert_eq!(session.focus(), PATH);
    let error = session.error().unwrap();
    assert!(error.contains("déjà relié au projet « Zenon »"), "{error}");
    assert_eq!(std::fs::read(&config_path).unwrap(), on_disk);
    assert!(!plain.join(".git").exists());
}

/// A Jira site answering `good-token` only.
fn jira(runtime: &tokio::runtime::Runtime) -> MockServer {
    runtime.block_on(async {
        let server = MockServer::start().await;
        // `dev@example.com:good-token` in base64.
        let good = "Basic ZGV2QGV4YW1wbGUuY29tOmdvb2QtdG9rZW4=";
        let answers = [
            ("GET", "/rest/api/3/myself", json!({"displayName": "Dev"})),
            (
                "GET",
                "/rest/api/3/project/search",
                json!({"values": [{"key": "WIDGET", "name": "Acme Store"}], "isLast": true}),
            ),
            (
                "POST",
                "/rest/api/3/search/approximate-count",
                json!({"count": 3}),
            ),
            (
                "GET",
                "/rest/api/3/project/WIDGET/statuses",
                json!([{"name": "Story", "statuses": [
                    {"id": "1", "name": "To Do", "statusCategory": {"key": "new"}},
                    {"id": "3", "name": "In Progress", "statusCategory": {"key": "indeterminate"}},
                    {"id": "5", "name": "Done", "statusCategory": {"key": "done"}},
                ]}]),
            ),
        ];
        for (verb, route, body) in answers {
            Mock::given(method(verb))
                .and(path(route))
                .and(header("Authorization", good))
                .respond_with(ResponseTemplate::new(200).set_body_json(body))
                .mount(&server)
                .await;
        }
        Mock::given(method("GET"))
            .respond_with(ResponseTemplate::new(401).set_body_string("Unauthorized"))
            .with_priority(10)
            .mount(&server)
            .await;
        server
    })
}

#[test]
fn invalid_jira_credentials_are_reported_and_nothing_is_saved_unless_asked() {
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let server = jira(&runtime);
    let dir = tempfile::tempdir().unwrap();
    let repo = testing::repository(dir.path());
    let config_path = dir.path().join("config.toml");

    let mut session = Session::launch(&config_path);
    session.keys("Acme Store");
    session.key(KeyCode::Esc);
    session.fill(PATH, &repo.display().to_string());
    session.go_to(Field::Tickets(TicketsField::Mode));
    session.keys("l");
    session.fill(Field::Tickets(TicketsField::Site), &server.uri());
    session.fill(Field::Tickets(TicketsField::Email), "dev@example.com");
    session.fill(Field::Tickets(TicketsField::Token), "wrong-token");

    // Reported in clear, the input kept.
    let error = session.error().unwrap();
    assert!(error.starts_with("La connexion à Jira a échoué"), "{error}");
    assert!(error.contains("401"), "{error}");
    let editor = session.app.editor.as_ref().unwrap();
    assert_eq!(editor.tickets.token.0.value(), "wrong-token");
    assert!(!editor.tickets.connected());

    // Saving asks first; declining writes nothing.
    session.fill(Field::Tickets(TicketsField::Project), "WIDGET");
    session.ctrl('s');
    assert!(
        matches!(session.app.modal, Some(Modal::SaveDespiteFailure { .. })),
        "{:?} {:?}",
        session.app.modal,
        session.error()
    );
    session.key(KeyCode::Esc);
    assert!(!config_path.exists());
    assert!(session.store.entries.borrow().is_empty());

    // The right token: connected, the workflow read, then saved.
    session.fill(Field::Tickets(TicketsField::Token), "good-token");
    assert_eq!(session.error(), None);
    let editor = session.app.editor.as_ref().unwrap();
    assert!(editor.tickets.connected());
    let names: Vec<&str> = editor
        .statuses
        .rows
        .iter()
        .map(|r| r.status.name.as_str())
        .collect();
    assert_eq!(names, ["To Do", "In Progress", "Done"]);
    session.ctrl('s');
    assert_eq!(session.app.modal, None, "{:?}", session.error());

    let saved = config::load(&config_path).unwrap();
    let jira = saved.projects[0].tickets.jira.as_ref().unwrap();
    assert_eq!(jira.project_key, "WIDGET");
    // The token is in the credential store only.
    assert_eq!(
        session.store.get(&jira.token).unwrap().as_deref(),
        Some("good-token")
    );
    let text = std::fs::read_to_string(&config_path).unwrap();
    assert!(!text.contains("good-token") && !text.contains("wrong-token"));
}

#[test]
fn deleting_a_project_touches_nothing_outside_the_app() {
    let dir = tempfile::tempdir().unwrap();
    let repo = repository_with_env(dir.path());
    let config_path = dir.path().join("config.toml");
    // Two Jira projects sharing their Jira token; the first one also has
    // its own GitLab token.
    let mut first = jira_project("widget", "Acme Store");
    first.repository.path = root_of(&repo);
    let mut second: Project = jira_project("shop", "Acme Shop");
    second.hosting.auth = HostingAuth::Cli;
    let config = Config {
        projects: vec![first.clone(), second],
        ..Config::default()
    };
    config::save(&config_path, &config).unwrap();
    let store = MemoryStore::default();
    let gitlab = SecretRef("lazy-opus:widget:gitlab".into());
    let jira = first.tickets.jira.as_ref().unwrap().token.clone();
    store.set(&gitlab, "gitlab-token").unwrap();
    store.set(&jira, "jira-token").unwrap();
    let before = repository_state(&repo);

    let mut session = Session::relaunch(&config_path, store);
    session.keys("d");
    assert!(matches!(
        session.app.modal,
        Some(Modal::DeleteProject { .. })
    ));
    session.key(KeyCode::Enter);
    let Some(Modal::DeleteSecrets {
        secrets, shared, ..
    }) = session.app.modal.clone()
    else {
        panic!("the tokens should be offered: {:?}", session.app.modal);
    };
    assert_eq!(secrets, std::slice::from_ref(&gitlab));
    assert_eq!(shared, std::slice::from_ref(&jira));
    session.key(KeyCode::Enter);

    assert_eq!(session.store.get(&gitlab).unwrap(), None);
    assert_eq!(
        session.store.get(&jira).unwrap().as_deref(),
        Some("jira-token")
    );
    let session = session.restart();
    let ids: Vec<&str> = session
        .app
        .config
        .projects
        .iter()
        .map(|p| p.id.as_str())
        .collect();
    assert_eq!(ids, ["shop"]);
    assert_eq!(repository_state(&repo), before);
    assert!(repo.exists());
}
