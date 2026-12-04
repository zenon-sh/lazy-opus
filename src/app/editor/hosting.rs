//! The Git hosting (GitHub or GitLab), how to authenticate, and the
//! connection test run before saving a change.

use crate::app::text_field::{TextEdit, TextField};
use crate::config::{Hosting, HostingAuth, Platform, SecretRef};
use crate::hosting::{RepoCheck, cli, remote};
use crate::secrets::Secret;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostingField {
    Platform,
    Host,
    Repository,
    /// The CLI's token, or one typed here.
    Auth,
    /// Only when a token is typed.
    Token,
}

/// How the connection test gets its token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestAuth {
    /// Asked to `gh` or `glab` when the test runs.
    Cli,
    Typed(Secret),
    /// The edited project's token, from the credential store.
    Saved(SecretRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TestState {
    NotRun,
    Running,
    Passed(RepoCheck),
    /// Editing without changing the hosting: the test is not run again.
    Unchanged,
}

/// The token field. Its `Debug` hides what was typed.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TokenField(pub TextField);

impl std::fmt::Debug for TokenField {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "TokenField({} chars)", self.0.value().chars().count())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostingForm {
    pub focus: HostingField,
    pub platform: Platform,
    pub host: TextField,
    pub repository: TextField,
    pub use_cli: bool,
    pub token: TokenField,
    /// The edited project's hosting, whose saved token can be kept.
    saved: Option<Hosting>,
    /// The remote the fields were deduced from, until the user edits them.
    pub deduced_from: Option<String>,
    /// The remote did not tell the platform: the proposal needs checking.
    pub platform_guessed: bool,
    edited: bool,
    /// Set once the user picked the authentication: no longer proposed.
    auth_chosen: bool,
    /// Whether the CLI has a token, for this platform and host.
    pub cli: Option<(Platform, String, bool)>,
    pub test: TestState,
}

impl HostingForm {
    pub fn new(hosting: &Hosting, editing: bool) -> Self {
        Self {
            focus: HostingField::Platform,
            platform: hosting.platform,
            host: TextField::new(hosting.host.clone()),
            repository: TextField::new(hosting.repository.clone()),
            use_cli: hosting.auth == HostingAuth::Cli,
            token: TokenField::default(),
            saved: editing.then(|| hosting.clone()),
            deduced_from: None,
            platform_guessed: false,
            edited: editing,
            auth_chosen: editing,
            cli: None,
            test: TestState::NotRun,
        }
    }

    /// Fills the fields from the remote URL, unless the user changed them.
    pub fn deduce(&mut self, url: &str) {
        if self.edited || self.deduced_from.as_deref() == Some(url) {
            return;
        }
        self.deduced_from = Some(url.to_string());
        let Some(detected) = remote::detect(url) else {
            return;
        };
        self.platform_guessed = detected.platform.is_none();
        self.platform = detected.platform.unwrap_or(Platform::GitLab);
        self.host = TextField::new(detected.host);
        self.repository = TextField::new(detected.repository);
        self.test = TestState::NotRun;
    }

    pub fn host(&self) -> &str {
        self.host.value().trim()
    }

    fn repository_path(&self) -> &str {
        self.repository.value().trim().trim_matches('/')
    }

    pub fn fields(&self) -> Vec<HostingField> {
        let mut fields = vec![
            HostingField::Platform,
            HostingField::Host,
            HostingField::Repository,
            HostingField::Auth,
        ];
        if !self.use_cli {
            fields.push(HostingField::Token);
        }
        fields
    }

    pub fn edit(&mut self, edit: TextEdit) {
        let toggle = matches!(edit, TextEdit::Left | TextEdit::Right);
        match self.focus {
            HostingField::Platform if toggle => {
                self.platform = match self.platform {
                    Platform::GitHub => Platform::GitLab,
                    Platform::GitLab => Platform::GitHub,
                };
                self.platform_guessed = false;
            }
            HostingField::Auth if toggle => {
                self.use_cli = !self.use_cli;
                self.auth_chosen = true;
            }
            HostingField::Platform | HostingField::Auth => return,
            HostingField::Host => self.host.apply(edit),
            HostingField::Repository => self.repository.apply(edit),
            HostingField::Token => self.token.0.apply(edit),
        }
        if self.focus != HostingField::Auth && self.focus != HostingField::Token {
            self.edited = true;
        }
        self.test = TestState::NotRun;
    }

    /// The platform and host whose CLI token is not known yet.
    pub fn cli_to_detect(&self) -> Option<(Platform, String)> {
        let known = self
            .cli
            .as_ref()
            .is_some_and(|(p, h, _)| *p == self.platform && h == self.host());
        (!known && !self.host().is_empty()).then(|| (self.platform, self.host().to_string()))
    }

    /// Records whether the CLI has a token, and proposes it if so.
    pub fn cli_detected(&mut self, platform: Platform, host: String, available: bool) {
        if !self.auth_chosen && platform == self.platform && host == self.host() {
            self.use_cli = available;
        }
        self.cli = Some((platform, host, available));
    }

    /// Whether the CLI is known to have a token for the current host.
    pub fn cli_available(&self) -> Option<bool> {
        let (p, h, available) = self.cli.as_ref()?;
        (*p == self.platform && h == self.host()).then_some(*available)
    }

    /// The edited project's own token, if it had one and it can be kept.
    fn saved_token(&self) -> Option<&SecretRef> {
        let saved = self.saved.as_ref()?;
        match &saved.auth {
            HostingAuth::Token { secret }
                if saved.platform == self.platform && saved.host == self.host() =>
            {
                Some(secret)
            }
            _ => None,
        }
    }

    pub fn can_keep_saved_token(&self) -> bool {
        self.saved_token().is_some()
    }

    pub fn field_error(&self, field: HostingField) -> Option<String> {
        let cli = cli::name(self.platform);
        match field {
            HostingField::Platform => None,
            HostingField::Host if self.host().is_empty() => {
                Some("L'hôte est obligatoire (ex. github.com, gitlab.example.com).".into())
            }
            HostingField::Host => None,
            HostingField::Repository => {
                let path = self.repository_path();
                let parts: Vec<&str> = path.split('/').collect();
                let empty_part = parts.iter().any(|p| p.is_empty());
                match self.platform {
                    Platform::GitHub if parts.len() != 2 || empty_part => {
                        Some("Sur GitHub, le dépôt s'écrit propriétaire/nom (ex. acme/zenon).".into())
                    }
                    Platform::GitLab if parts.len() < 2 || empty_part => Some(
                        "Sur GitLab, le dépôt est le chemin du projet (ex. groupe/sous-groupe/projet)."
                            .into(),
                    ),
                    _ => None,
                }
            }
            HostingField::Auth if self.use_cli && self.cli_available() == Some(false) => {
                Some(format!(
                    "{cli} n'a pas de jeton pour {host} : connecte-le avec « {cli} auth login --hostname {host} », ou choisis un jeton saisi.",
                    host = self.host()
                ))
            }
            HostingField::Auth => None,
            HostingField::Token
                if !self.use_cli
                    && self.token.0.value().trim().is_empty()
                    && !self.can_keep_saved_token() =>
            {
                Some("Le jeton est obligatoire.".into())
            }
            HostingField::Token => None,
        }
    }

    pub fn first_error(&self) -> Option<(HostingField, String)> {
        self.fields()
            .into_iter()
            .find_map(|f| self.field_error(f).map(|e| (f, e)))
    }

    /// Editing without any change to the hosting: no new test needed.
    pub fn unchanged(&self) -> bool {
        let Some(saved) = &self.saved else {
            return false;
        };
        let same_auth = match &saved.auth {
            HostingAuth::Cli => self.use_cli,
            HostingAuth::Token { .. } => !self.use_cli && self.token.0.value().trim().is_empty(),
        };
        saved.platform == self.platform
            && saved.host == self.host()
            && saved.repository == self.repository_path()
            && same_auth
    }

    pub fn test_auth(&self) -> TestAuth {
        let typed = self.token.0.value().trim();
        match self.saved_token() {
            _ if self.use_cli => TestAuth::Cli,
            Some(secret) if typed.is_empty() => TestAuth::Saved(secret.clone()),
            _ => TestAuth::Typed(Secret(typed.to_string())),
        }
    }

    /// Reference of the project's token in the credential store.
    fn secret_ref(&self, project_id: &str) -> SecretRef {
        let platform = match self.platform {
            Platform::GitHub => "github",
            Platform::GitLab => "gitlab",
        };
        SecretRef(format!("lazy-opus:{project_id}:{platform}"))
    }

    pub fn hosting(&self, project_id: &str) -> Hosting {
        let auth = match self.test_auth() {
            TestAuth::Cli => HostingAuth::Cli,
            TestAuth::Saved(secret) => HostingAuth::Token { secret },
            TestAuth::Typed(_) => HostingAuth::Token {
                secret: self.secret_ref(project_id),
            },
        };
        Hosting {
            platform: self.platform,
            host: self.host().to_string(),
            repository: self.repository_path().to_string(),
            auth,
        }
    }

    /// The typed token to store when the project is saved.
    pub fn token_to_store(&self, project_id: &str) -> Option<(SecretRef, Secret)> {
        match self.test_auth() {
            TestAuth::Typed(token) => Some((self.secret_ref(project_id), token)),
            _ => None,
        }
    }
}
