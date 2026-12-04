//! Tickets. Basic tickets are always available; Jira is optional.
//! With Jira: site, account and token, a connection test, then the project
//! and the filter of the followed tickets.

use crate::app::editor::hosting::TokenField;
use crate::app::text_field::{TextEdit, TextField};
use crate::config::{Jira, SecretRef, Tickets};
use crate::jira::{self, Connection};
use crate::secrets::Secret;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TicketsField {
    /// Key prefix of basic tickets (`ZEN` → `ZEN-1`).
    Prefix,
    /// Basic tickets only, or with Jira.
    Mode,
    Site,
    Email,
    Token,
    Project,
    Jql,
}

/// How a Jira request gets its token.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JiraAuth {
    Typed(Secret),
    /// Already in the credential store (this project, or another one on the
    /// same site with the same account).
    Saved(SecretRef),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JiraState {
    NotConnected,
    Connecting,
    Connected(Connection),
    /// Editing with the same credentials: no new test, no project list.
    Unchanged,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CountState {
    NotRun,
    Running,
    Counted(u64),
    /// Editing with the same project and filter: not counted again.
    Unchanged,
}

/// A Jira token already in the credential store, used by another project.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownToken {
    pub site: String,
    pub email: String,
    pub secret: SecretRef,
    pub project: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TicketsForm {
    pub focus: TicketsField,
    pub prefix: TextField,
    prefix_edited: bool,
    pub jira: bool,
    pub site: TextField,
    pub email: TextField,
    pub token: TokenField,
    /// The edited project's Jira settings.
    saved: Option<Jira>,
    /// Tokens of other projects, reused for the same site and account.
    pub known: Vec<KnownToken>,
    pub connection: JiraState,
    pub project: TextField,
    /// Projects matching the typed key, shown under the fields.
    pub choices: Vec<String>,
    pub jql: TextField,
    jql_edited: bool,
    pub count: CountState,
}

impl TicketsForm {
    pub fn new(tickets: &Tickets, editing: bool) -> Self {
        let saved = tickets.jira.clone().filter(|_| editing);
        let jira = saved.as_ref();
        Self {
            focus: TicketsField::Prefix,
            prefix: TextField::new(if editing {
                tickets.basic_prefix.as_str()
            } else {
                ""
            }),
            prefix_edited: editing,
            jira: jira.is_some(),
            site: TextField::new(jira.map_or("", |j| j.site.as_str())),
            email: TextField::new(jira.map_or("", |j| j.email.as_str())),
            token: TokenField::default(),
            project: TextField::new(jira.map_or("", |j| j.project_key.as_str())),
            jql: TextField::new(jira.map_or("", |j| j.jql.as_str())),
            jql_edited: editing,
            connection: if jira.is_some() {
                JiraState::Unchanged
            } else {
                JiraState::NotConnected
            },
            count: if jira.is_some() {
                CountState::Unchanged
            } else {
                CountState::NotRun
            },
            saved,
            known: Vec::new(),
            choices: Vec::new(),
        }
    }

    /// Proposes a prefix from the project's name until the user types one.
    pub fn propose_prefix(&mut self, prefix: String) {
        if !self.prefix_edited {
            self.prefix = TextField::new(prefix);
        }
    }

    pub fn prefix(&self) -> String {
        self.prefix.value().trim().to_uppercase()
    }

    pub fn site(&self) -> Option<String> {
        jira::normalize_site(self.site.value())
    }

    pub fn email(&self) -> &str {
        self.email.value().trim()
    }

    pub fn project_key(&self) -> String {
        self.project.value().trim().to_uppercase()
    }

    pub fn connected(&self) -> bool {
        matches!(
            self.connection,
            JiraState::Connected(_) | JiraState::Unchanged
        )
    }

    pub fn fields(&self) -> Vec<TicketsField> {
        let mut fields = vec![TicketsField::Prefix, TicketsField::Mode];
        if self.jira {
            fields.extend([
                TicketsField::Site,
                TicketsField::Email,
                TicketsField::Token,
                TicketsField::Project,
                TicketsField::Jql,
            ]);
        }
        fields
    }

    pub fn edit(&mut self, edit: TextEdit) {
        let toggle = matches!(edit, TextEdit::Left | TextEdit::Right);
        match self.focus {
            TicketsField::Prefix => {
                self.prefix.apply(edit);
                self.prefix_edited = true;
            }
            TicketsField::Mode if toggle => self.jira = !self.jira,
            TicketsField::Mode => {}
            TicketsField::Site | TicketsField::Email | TicketsField::Token => {
                match self.focus {
                    TicketsField::Site => self.site.apply(edit),
                    TicketsField::Email => self.email.apply(edit),
                    _ => self.token.0.apply(edit),
                }
                self.connection = JiraState::NotConnected;
                self.count = CountState::NotRun;
            }
            TicketsField::Project => {
                self.project.apply(edit);
                self.count = CountState::NotRun;
                self.update_choices();
                self.propose_jql();
            }
            TicketsField::Jql => {
                self.jql.apply(edit);
                self.jql_edited = true;
                self.count = CountState::NotRun;
            }
        }
    }

    fn projects(&self) -> &[jira::JiraProject] {
        match &self.connection {
            JiraState::Connected(connection) => &connection.projects,
            _ => &[],
        }
    }

    /// Projects whose key starts with, or whose name contains, the typed text.
    fn matching_projects(&self) -> Vec<&jira::JiraProject> {
        let typed = self.project.value().trim().to_lowercase();
        self.projects()
            .iter()
            .filter(|p| {
                p.key.to_lowercase().starts_with(&typed) || p.name.to_lowercase().contains(&typed)
            })
            .collect()
    }

    fn update_choices(&mut self) {
        self.choices = self
            .matching_projects()
            .iter()
            .map(|p| format!("{}  {}", p.key, p.name))
            .collect();
    }

    /// Tab on the project: takes the only matching project, or lists them.
    pub fn complete_project(&mut self) {
        let matching = self.matching_projects();
        if let [only] = matching.as_slice() {
            self.project = TextField::new(only.key.clone());
            self.choices.clear();
            self.propose_jql();
        } else {
            self.update_choices();
        }
    }

    fn propose_jql(&mut self) {
        if !self.jql_edited {
            let key = self.project_key();
            self.jql = TextField::new(if key.is_empty() {
                String::new()
            } else {
                jira::default_jql(&key)
            });
        }
    }

    /// The token already stored for this site and account, if any.
    fn existing_token(&self) -> Option<SecretRef> {
        let site = self.site()?;
        let email = self.email();
        if let Some(saved) = &self.saved
            && saved.site == site
            && saved.email == email
        {
            return Some(saved.token.clone());
        }
        self.known
            .iter()
            .find(|k| k.site == site && k.email == email)
            .map(|k| k.secret.clone())
    }

    /// The other project whose token would be reused.
    pub fn shared_with(&self) -> Option<&str> {
        let site = self.site()?;
        if self
            .saved
            .as_ref()
            .is_some_and(|s| s.site == site && s.email == self.email())
        {
            return None;
        }
        self.known
            .iter()
            .find(|k| k.site == site && k.email == self.email())
            .map(|k| k.project.as_str())
    }

    pub fn can_keep_token(&self) -> bool {
        self.existing_token().is_some()
    }

    pub fn auth(&self) -> JiraAuth {
        let typed = self.token.0.value().trim();
        match self.existing_token() {
            Some(secret) if typed.is_empty() => JiraAuth::Saved(secret),
            _ => JiraAuth::Typed(Secret(typed.to_string())),
        }
    }

    pub fn field_error(&self, field: TicketsField) -> Option<String> {
        match field {
            TicketsField::Prefix => {
                let prefix = self.prefix();
                let mut chars = prefix.chars();
                let valid = (2..=10).contains(&prefix.len())
                    && chars.next().is_some_and(|c| c.is_ascii_uppercase())
                    && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit());
                (!valid).then(|| {
                    "Le préfixe : 2 à 10 lettres ou chiffres, en commençant par une lettre (ex. ZEN)."
                        .into()
                })
            }
            TicketsField::Mode => None,
            TicketsField::Site => self
                .site()
                .is_none()
                .then(|| "Le site Jira est obligatoire (ex. example.atlassian.net).".into()),
            TicketsField::Email => (!self.email().contains('@'))
                .then(|| "L'e-mail du compte Atlassian est obligatoire.".into()),
            TicketsField::Token => {
                (self.token.0.value().trim().is_empty() && !self.can_keep_token()).then(|| {
                    "Le jeton d'API est obligatoire (id.atlassian.com → Sécurité → Jetons d'API)."
                        .into()
                })
            }
            TicketsField::Project => {
                let key = self.project_key();
                if key.is_empty() {
                    Some("Choisis le projet Jira (Tab pour compléter).".into())
                } else if key == self.prefix() {
                    Some(format!(
                        "Les tickets basiques doivent avoir un autre préfixe que le projet Jira {key}."
                    ))
                } else if let JiraState::Connected(c) = &self.connection
                    && !c.projects.iter().any(|p| p.key == key)
                {
                    Some(format!(
                        "Le projet « {key} » n'est pas parmi les {} projets accessibles (Tab pour la liste).",
                        c.projects.len()
                    ))
                } else {
                    None
                }
            }
            TicketsField::Jql => self
                .jql
                .value()
                .trim()
                .is_empty()
                .then(|| "Le filtre des tickets est obligatoire.".into()),
        }
    }

    /// The first invalid field among those before `until` (included).
    pub fn first_error_until(&self, until: TicketsField) -> Option<(TicketsField, String)> {
        let fields = self.fields();
        let end = fields
            .iter()
            .position(|&f| f == until)
            .map_or(fields.len(), |i| i + 1);
        fields[..end]
            .iter()
            .find_map(|&f| self.field_error(f).map(|e| (f, e)))
    }

    /// The filter was not changed since it was saved: no need to count again.
    pub fn filter_unchanged(&self) -> bool {
        self.saved.as_ref().is_some_and(|saved| {
            self.connection == JiraState::Unchanged
                && saved.project_key == self.project_key()
                && saved.jql == self.jql.value().trim()
        })
    }

    pub fn connected_to(&mut self, connection: Connection) {
        self.connection = JiraState::Connected(connection);
        self.focus = TicketsField::Project;
        self.update_choices();
        self.propose_jql();
    }

    fn secret_ref(&self) -> SecretRef {
        let site = self.site().unwrap_or_default();
        SecretRef(format!(
            "lazy-opus:jira:{}:{}",
            jira::site_host(&site),
            self.email()
        ))
    }

    pub fn tickets(&self, default_prefix: &str) -> Tickets {
        let prefix = self.prefix();
        let jira = self.jira.then(|| Jira {
            site: self.site().unwrap_or_default(),
            email: self.email().to_string(),
            token: match self.auth() {
                JiraAuth::Saved(secret) => secret,
                JiraAuth::Typed(_) => self.secret_ref(),
            },
            project_key: self.project_key(),
            jql: self.jql.value().trim().to_string(),
        });
        Tickets {
            basic_prefix: if prefix.is_empty() {
                default_prefix.to_string()
            } else {
                prefix
            },
            jira,
        }
    }

    pub fn token_to_store(&self) -> Option<(SecretRef, Secret)> {
        match self.auth() {
            JiraAuth::Typed(token) if self.jira => Some((self.secret_ref(), token)),
            _ => None,
        }
    }
}
