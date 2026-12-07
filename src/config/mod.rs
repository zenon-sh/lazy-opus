//! Loading and saving `config.toml` in the user's configuration folder.

mod model;

pub use model::*;

use std::collections::HashSet;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

/// Overrides the configuration file location, e.g. to try the app without
/// touching the real configuration.
pub const PATH_ENV_VAR: &str = "LAZY_OPUS_CONFIG";

const HEADER: &str = "# Configuration de Lazy Opus.\n\
                      # Les jetons ne sont jamais ici : seulement leur référence dans le gestionnaire d'identification.\n\n";

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("aucun dossier de configuration utilisateur n'a été trouvé")]
    NoConfigDir,
    #[error("lecture de {path} impossible : {source}")]
    Read { path: PathBuf, source: io::Error },
    #[error("{path} n'est pas une configuration valide : {source}")]
    Parse {
        path: PathBuf,
        source: Box<toml::de::Error>,
    },
    #[error(
        "{path} est en version {found}, cette version de lazy-opus ne connaît que la version {CURRENT_VERSION}"
    )]
    UnsupportedVersion { path: PathBuf, found: u32 },
    #[error("{path} contient plusieurs projets avec l'identifiant « {id} »")]
    DuplicateId { path: PathBuf, id: String },
    #[error("écriture de {path} impossible : {source}")]
    Write { path: PathBuf, source: io::Error },
}

impl Project {
    /// References to the tokens this project stores in the credential store.
    pub fn secrets(&self) -> Vec<&SecretRef> {
        let hosting = match &self.hosting.auth {
            HostingAuth::Token { secret } => Some(secret),
            HostingAuth::Cli => None,
        };
        let jira = self.tickets.jira.as_ref().map(|jira| &jira.token);
        hosting.into_iter().chain(jira).collect()
    }
}

impl Config {
    /// The tokens of project `id`, split into those only it uses and those
    /// other projects use too (e.g. a Jira token shared by projects of the same site).
    pub fn secrets_of(&self, id: &str) -> (Vec<SecretRef>, Vec<SecretRef>) {
        let Some(project) = self.projects.iter().find(|p| p.id == id) else {
            return (Vec::new(), Vec::new());
        };
        let used_elsewhere: HashSet<&SecretRef> = self
            .projects
            .iter()
            .filter(|p| p.id != id)
            .flat_map(Project::secrets)
            .collect();
        let mut own = Vec::new();
        let mut shared = Vec::new();
        for secret in project.secrets() {
            let list = if used_elsewhere.contains(secret) {
                &mut shared
            } else {
                &mut own
            };
            if !list.contains(secret) {
                list.push(secret.clone());
            }
        }
        (own, shared)
    }
}

/// `$LAZY_OPUS_CONFIG` if set, else `<config dir>/lazy-opus/config.toml`
/// (`%APPDATA%\lazy-opus\config.toml` on Windows).
pub fn default_path() -> Result<PathBuf, ConfigError> {
    if let Some(path) = std::env::var_os(PATH_ENV_VAR) {
        return Ok(PathBuf::from(path));
    }
    let dir = dirs::config_dir().ok_or(ConfigError::NoConfigDir)?;
    Ok(dir.join("lazy-opus").join("config.toml"))
}

/// Reads the configuration. A missing file is a first launch: empty configuration.
pub fn load(path: &Path) -> Result<Config, ConfigError> {
    let text = match fs::read_to_string(path) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Config::default()),
        Err(source) => {
            return Err(ConfigError::Read {
                path: path.to_owned(),
                source,
            });
        }
    };
    parse(path, &text)
}

fn parse(path: &Path, text: &str) -> Result<Config, ConfigError> {
    // Check the version first, so a newer file is reported as such rather
    // than as a parse error on fields this build does not know.
    #[derive(serde::Deserialize)]
    struct VersionOnly {
        version: u32,
    }
    let parse_error = |e| ConfigError::Parse {
        path: path.to_owned(),
        source: Box::new(e),
    };
    let VersionOnly { version } = toml::from_str(text).map_err(parse_error)?;
    if version != CURRENT_VERSION {
        return Err(ConfigError::UnsupportedVersion {
            path: path.to_owned(),
            found: version,
        });
    }
    let config: Config = toml::from_str(text).map_err(parse_error)?;

    let mut ids = HashSet::new();
    if let Some(project) = config.projects.iter().find(|p| !ids.insert(&p.id)) {
        return Err(ConfigError::DuplicateId {
            path: path.to_owned(),
            id: project.id.clone(),
        });
    }
    Ok(config)
}

/// Writes the configuration atomically: a crash or a full disk leaves the
/// previous file intact.
pub fn save(path: &Path, config: &Config) -> Result<(), ConfigError> {
    let write_error = |source| ConfigError::Write {
        path: path.to_owned(),
        source,
    };
    let body = toml::to_string_pretty(config)
        .map_err(|e| write_error(io::Error::new(io::ErrorKind::InvalidData, e)))?;
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).map_err(write_error)?;
    }
    let tmp = path.with_extension("toml.tmp");
    fs::write(&tmp, format!("{HEADER}{body}")).map_err(write_error)?;
    // Replaces the existing file, on Windows too.
    fs::rename(&tmp, path).map_err(|e| {
        let _ = fs::remove_file(&tmp);
        write_error(e)
    })
}

/// Projects used by tests across the crate.
#[cfg(test)]
pub mod fixtures {
    use super::*;

    pub fn basic_project(id: &str, name: &str) -> Project {
        Project {
            id: id.into(),
            name: name.into(),
            repository: Repository {
                path: PathBuf::from(format!("C:/dev/{id}")),
                remote: "origin".into(),
                base_branch: "main".into(),
                branch_template: "{key}-{slug}".into(),
                worktree_dir: "../{branch}".into(),
            },
            hosting: Hosting {
                platform: Platform::GitHub,
                host: "github.com".into(),
                repository: format!("acme/{id}"),
                auth: HostingAuth::Cli,
            },
            tickets: Tickets {
                basic_prefix: "ZEN".into(),
                jira: None,
            },
            statuses: Statuses::default(),
            worktree_prep: WorktreePrep::default(),
            specs_dir: None,
        }
    }

    pub fn jira_project(id: &str, name: &str) -> Project {
        let in_progress = Status {
            id: "3".into(),
            name: "In Progress".into(),
            category: StatusCategory::InProgress,
            icon: "◐".into(),
            color: "yellow".into(),
            off_path: false,
        };
        Project {
            hosting: Hosting {
                platform: Platform::GitLab,
                host: "gitlab.example.com".into(),
                repository: "team/sub/app".into(),
                auth: HostingAuth::Token {
                    secret: SecretRef(format!("lazy-opus:{id}:gitlab")),
                },
            },
            tickets: Tickets {
                basic_prefix: "LOC".into(),
                jira: Some(Jira {
                    site: "https://example.atlassian.net".into(),
                    email: "dev@example.com".into(),
                    token: SecretRef("lazy-opus:jira:example.atlassian.net:dev@example.com".into()),
                    project_key: "WIDGET".into(),
                    jql: "project = WIDGET AND assignee = currentUser() AND statusCategory != Done"
                        .into(),
                }),
            },
            statuses: Statuses {
                transitions: GitTransitions {
                    branch_created: Some("3".into()),
                    review_ready: None,
                    merged: Some("10001".into()),
                },
                list: vec![
                    in_progress,
                    Status {
                        id: "10001".into(),
                        name: "Done".into(),
                        category: StatusCategory::Done,
                        icon: "✓".into(),
                        color: "green".into(),
                        off_path: false,
                    },
                    Status {
                        id: "10002".into(),
                        name: "Blocked".into(),
                        category: StatusCategory::InProgress,
                        icon: "⏸".into(),
                        color: "red".into(),
                        off_path: true,
                    },
                ],
            },
            worktree_prep: WorktreePrep {
                shell: Some("pwsh".into()),
                files: vec![PathBuf::from("licence.key")],
                commands: vec![
                    PrepCommand {
                        run: "npm ci".into(),
                        when: Condition::FileChanged {
                            path: PathBuf::from("package-lock.json"),
                        },
                    },
                    PrepCommand {
                        run: "npm run build".into(),
                        when: Condition::Always,
                    },
                ],
            },
            ..basic_project(id, name)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::fixtures::*;
    use super::*;

    fn sample() -> Config {
        Config {
            version: CURRENT_VERSION,
            active_project: Some("b".into()),
            projects: vec![basic_project("a", "Zenon"), jira_project("b", "Acme Store")],
        }
    }

    #[test]
    fn missing_file_is_an_empty_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let config = load(&dir.path().join("config.toml")).unwrap();
        assert_eq!(config, Config::default());
    }

    #[test]
    fn save_then_load_gives_back_the_same_configuration() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("lazy-opus").join("config.toml");
        save(&path, &sample()).unwrap();
        assert_eq!(load(&path).unwrap(), sample());
        assert!(!path.with_extension("toml.tmp").exists());
    }

    #[test]
    fn save_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        save(&path, &sample()).unwrap();
        save(&path, &Config::default()).unwrap();
        assert_eq!(load(&path).unwrap(), Config::default());
    }

    #[test]
    fn saved_file_layout() {
        insta::assert_snapshot!(toml::to_string_pretty(&sample()).unwrap());
    }

    #[test]
    fn hand_written_file_with_defaults_is_accepted() {
        let text = r#"
            version = 1

            [[projects]]
            id = "zenon"
            name = "Zénon"

            [projects.repository]
            path = 'C:\dev\zenon'
            remote = "origin"
            base_branch = "main"
            branch_template = "{key}-{slug}"
            worktree_dir = "../{branch}"

            [projects.hosting]
            platform = "github"
            host = "github.com"
            repository = "acme-dev/zenon"
            auth = { kind = "cli" }

            [projects.tickets]
            basic_prefix = "ZEN"
        "#;
        let config = parse(Path::new("config.toml"), text).unwrap();
        assert_eq!(config.projects[0].tickets.jira, None);
        assert_eq!(config.projects[0].worktree_prep, WorktreePrep::default());
    }

    #[test]
    fn newer_version_is_refused_with_a_clear_message() {
        let err = parse(Path::new("config.toml"), "version = 2\nfuture = true").unwrap_err();
        assert_eq!(
            err.to_string(),
            "config.toml est en version 2, cette version de lazy-opus ne connaît que la version 1"
        );
    }

    #[test]
    fn invalid_toml_reports_the_file() {
        let err = parse(Path::new("config.toml"), "version = ").unwrap_err();
        assert!(matches!(err, ConfigError::Parse { .. }));
        assert!(
            err.to_string()
                .starts_with("config.toml n'est pas une configuration valide")
        );
    }

    #[test]
    fn cli_authentication_and_basic_tickets_store_no_token() {
        assert!(basic_project("a", "Zenon").secrets().is_empty());
    }

    #[test]
    fn tokens_used_by_another_project_are_shared() {
        let mut config = sample();
        config.projects.push(jira_project("c", "Autre"));
        let (own, shared) = config.secrets_of("b");
        assert_eq!(own, [SecretRef("lazy-opus:b:gitlab".into())]);
        assert_eq!(
            shared,
            [SecretRef(
                "lazy-opus:jira:example.atlassian.net:dev@example.com".into()
            )]
        );
        let (own, shared) = sample().secrets_of("b");
        assert_eq!(own.len(), 2);
        assert!(shared.is_empty());
        assert_eq!(sample().secrets_of("unknown"), (vec![], vec![]));
    }

    #[test]
    fn duplicate_ids_are_refused() {
        let mut config = sample();
        config.projects[1].id = "a".into();
        let text = toml::to_string(&config).unwrap();
        let err = parse(Path::new("config.toml"), &text).unwrap_err();
        assert!(matches!(err, ConfigError::DuplicateId { id, .. } if id == "a"));
    }
}
