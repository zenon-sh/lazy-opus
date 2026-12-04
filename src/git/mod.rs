//! Read-only inspection of local repositories through the `git` CLI. Nothing
//! here writes to a repository or reaches the network.

use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Debug, thiserror::Error)]
pub enum GitError {
    #[error("git est introuvable : installe Git et vérifie qu'il est dans le PATH ({0})")]
    NotInstalled(io::Error),
    #[error("le dossier {0} n'existe pas")]
    NoSuchFolder(PathBuf),
    #[error("{0} n'est pas un dépôt Git")]
    NotARepository(PathBuf),
    #[error("{0} est un dépôt nu (sans copie de travail), qui n'est pas pris en charge")]
    Bare(PathBuf),
    #[error("le dépôt {0} n'a pas de remote : l'hébergement Git ne peut pas en être déduit")]
    NoRemote(PathBuf),
    #[error("`git {args}` a échoué : {message}")]
    Command { args: String, message: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Remote {
    pub name: String,
    pub url: String,
    /// The branch `<remote>/HEAD` points to, as recorded by the last clone or
    /// `git remote set-head`.
    pub default_branch: Option<String>,
    /// Remote-tracking branches, without the `<remote>/` prefix.
    pub branches: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RepoInfo {
    /// Root of the main working tree, even when a linked worktree or a
    /// subfolder was given.
    pub root: PathBuf,
    /// True when the given path was in a linked worktree of `root`.
    pub from_worktree: bool,
    /// `None` on a detached HEAD.
    pub current_branch: Option<String>,
    pub local_branches: Vec<String>,
    pub remotes: Vec<Remote>,
}

impl RepoInfo {
    pub fn remote(&self, name: &str) -> Option<&Remote> {
        self.remotes.iter().find(|r| r.name == name)
    }

    /// The remote proposed by default: `origin` if there is one.
    pub fn default_remote(&self) -> Option<&Remote> {
        self.remote("origin").or(self.remotes.first())
    }

    /// Whether `branch` exists locally or on `remote`.
    pub fn has_branch(&self, remote: &str, branch: &str) -> bool {
        self.local_branches.iter().any(|b| b == branch)
            || self
                .remote(remote)
                .is_some_and(|r| r.branches.iter().any(|b| b == branch))
    }

    /// Local and `remote` branches, without duplicates, for completion.
    pub fn branches(&self, remote: &str) -> Vec<String> {
        let mut branches = self.local_branches.clone();
        if let Some(remote) = self.remote(remote) {
            branches.extend(remote.branches.iter().cloned());
        }
        branches.sort();
        branches.dedup();
        branches
    }

    /// Base branch proposed for `remote`: its default branch, else a usual
    /// name that exists, else the current branch.
    pub fn proposed_base_branch(&self, remote: &str) -> Option<String> {
        if let Some(branch) = self.remote(remote).and_then(|r| r.default_branch.clone()) {
            return Some(branch);
        }
        ["develop", "main", "master"]
            .into_iter()
            .find(|b| self.has_branch(remote, b))
            .map(str::to_string)
            .or_else(|| self.current_branch.clone())
    }
}

/// Runs `git -C <dir> <args>` and returns its trimmed standard output.
fn git(dir: &Path, args: &[&str]) -> Result<String, GitError> {
    let output = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .output()
        .map_err(GitError::NotInstalled)?;
    if !output.status.success() {
        return Err(GitError::Command {
            args: args.join(" "),
            message: String::from_utf8_lossy(&output.stderr).trim().to_string(),
        });
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// Turns git's `C:/a/b` into the platform's form (`C:\a\b` on Windows).
fn native(path: &str) -> PathBuf {
    Path::new(path).components().collect()
}

pub fn inspect(path: &Path) -> Result<RepoInfo, GitError> {
    if !path.is_dir() {
        return Err(GitError::NoSuchFolder(path.to_owned()));
    }
    let not_a_repository = |_| GitError::NotARepository(path.to_owned());
    if git(path, &["rev-parse", "--is-bare-repository"]).map_err(not_a_repository)? == "true" {
        return Err(GitError::Bare(path.to_owned()));
    }
    let toplevel = native(&git(path, &["rev-parse", "--show-toplevel"]).map_err(not_a_repository)?);
    // In a linked worktree, the common git dir is the main repository's `.git`.
    let common = native(&git(
        path,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?);
    let root = match common.parent() {
        Some(parent) if common.file_name().is_some_and(|n| n == ".git") => parent.to_owned(),
        _ => toplevel.clone(),
    };
    let from_worktree = root != toplevel;

    let current_branch = git(&root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).ok();
    let names = git(&root, &["remote"])?;
    let mut remotes = Vec::new();
    for name in names.lines().filter(|n| !n.is_empty()) {
        remotes.push(Remote {
            name: name.to_string(),
            url: git(&root, &["remote", "get-url", name])?,
            default_branch: None,
            branches: Vec::new(),
        });
    }
    if remotes.is_empty() {
        return Err(GitError::NoRemote(root));
    }

    let refs = git(
        &root,
        &[
            "for-each-ref",
            "--format=%(refname)%09%(symref)",
            "refs/heads",
            "refs/remotes",
        ],
    )?;
    let mut local_branches = Vec::new();
    for line in refs.lines() {
        let (name, symref) = line.split_once('\t').unwrap_or((line, ""));
        if let Some(branch) = name.strip_prefix("refs/heads/") {
            local_branches.push(branch.to_string());
        } else if let Some(rest) = name.strip_prefix("refs/remotes/")
            && let Some((remote, branch)) = split_remote(&mut remotes, rest)
        {
            if branch == "HEAD" {
                remote.default_branch = symref
                    .strip_prefix("refs/remotes/")
                    .and_then(|s| s.strip_prefix(remote.name.as_str()))
                    .and_then(|s| s.strip_prefix('/'))
                    .map(str::to_string);
            } else {
                remote.branches.push(branch.to_string());
            }
        }
    }
    Ok(RepoInfo {
        root,
        from_worktree,
        current_branch,
        local_branches,
        remotes,
    })
}

/// Splits `origin/feature/x` into its remote and branch. Remote names may
/// contain `/`, so the longest matching remote wins.
fn split_remote<'a, 'r>(
    remotes: &'r mut [Remote],
    rest: &'a str,
) -> Option<(&'r mut Remote, &'a str)> {
    let remote = remotes
        .iter_mut()
        .filter(|r| {
            rest.strip_prefix(r.name.as_str())
                .is_some_and(|s| s.starts_with('/'))
        })
        .max_by_key(|r| r.name.len())?;
    let branch = &rest[remote.name.len() + 1..];
    Some((remote, branch))
}

/// Temporary repositories for tests.
#[cfg(test)]
pub mod testing {
    use super::*;

    /// Runs git in `dir` with a fixed identity, panicking on failure.
    pub fn run(dir: &Path, args: &[&str]) {
        let status = Command::new("git")
            .arg("-C")
            .arg(dir)
            .args(["-c", "user.name=Test", "-c", "user.email=test@example.com"])
            .args(args)
            .output()
            .unwrap();
        assert!(
            status.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&status.stderr)
        );
    }

    /// A repository on `main` with one commit, an `origin` remote whose
    /// default branch is `develop`, and a local `feature` branch.
    pub fn repository(parent: &Path) -> PathBuf {
        let root = parent.join("repo");
        std::fs::create_dir_all(&root).unwrap();
        run(&root, &["init", "--quiet", "-b", "main"]);
        run(&root, &["commit", "--quiet", "--allow-empty", "-m", "init"]);
        run(&root, &["branch", "feature"]);
        run(
            &root,
            &["remote", "add", "origin", "git@github.com:acme/repo.git"],
        );
        for branch in ["main", "develop"] {
            run(
                &root,
                &[
                    "update-ref",
                    &format!("refs/remotes/origin/{branch}"),
                    "HEAD",
                ],
            );
        }
        run(
            &root,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/develop",
            ],
        );
        root
    }
}

#[cfg(test)]
mod tests {
    use super::testing::*;
    use super::*;

    fn same(a: &Path, b: &Path) -> bool {
        a.canonicalize().unwrap() == b.canonicalize().unwrap()
    }

    #[test]
    fn reads_remotes_branches_and_the_default_branch() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path());
        let info = inspect(&root).unwrap();
        assert!(same(&info.root, &root));
        assert!(!info.from_worktree);
        assert_eq!(info.current_branch.as_deref(), Some("main"));
        assert_eq!(info.local_branches, ["feature", "main"]);
        let origin = info.remote("origin").unwrap();
        assert_eq!(origin.url, "git@github.com:acme/repo.git");
        assert_eq!(origin.default_branch.as_deref(), Some("develop"));
        assert_eq!(origin.branches, ["develop", "main"]);
        assert_eq!(
            info.proposed_base_branch("origin").as_deref(),
            Some("develop")
        );
        assert!(info.has_branch("origin", "develop"));
        assert!(!info.has_branch("origin", "nope"));
    }

    #[test]
    fn a_subfolder_or_a_linked_worktree_gives_the_main_repository() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path());
        std::fs::create_dir(root.join("src")).unwrap();
        assert!(same(&inspect(&root.join("src")).unwrap().root, &root));

        run(&root, &["worktree", "add", "--quiet", "../wt", "-b", "wt"]);
        let info = inspect(&dir.path().join("wt")).unwrap();
        assert!(same(&info.root, &root));
        assert!(info.from_worktree);
    }

    #[test]
    fn refuses_folders_that_are_not_usable_repositories() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("missing");
        assert!(matches!(inspect(&missing), Err(GitError::NoSuchFolder(_))));

        let plain = dir.path().join("plain");
        std::fs::create_dir(&plain).unwrap();
        let err = inspect(&plain).unwrap_err();
        assert!(matches!(err, GitError::NotARepository(_)), "{err}");

        let bare = dir.path().join("bare.git");
        std::fs::create_dir(&bare).unwrap();
        run(&bare, &["init", "--quiet", "--bare"]);
        assert!(matches!(inspect(&bare), Err(GitError::Bare(_))));

        let lonely = dir.path().join("lonely");
        std::fs::create_dir(&lonely).unwrap();
        run(&lonely, &["init", "--quiet", "-b", "main"]);
        assert!(matches!(inspect(&lonely), Err(GitError::NoRemote(_))));
    }

    #[test]
    fn without_a_remote_head_a_usual_branch_is_proposed() {
        let dir = tempfile::tempdir().unwrap();
        let root = repository(dir.path());
        run(
            &root,
            &["symbolic-ref", "--delete", "refs/remotes/origin/HEAD"],
        );
        run(
            &root,
            &[
                "remote",
                "add",
                "team/upstream",
                "https://example.com/x.git",
            ],
        );
        run(
            &root,
            &["update-ref", "refs/remotes/team/upstream/release/1", "HEAD"],
        );
        let info = inspect(&root).unwrap();
        assert_eq!(
            info.proposed_base_branch("origin").as_deref(),
            Some("develop")
        );
        assert_eq!(
            info.remote("team/upstream").unwrap().branches,
            ["release/1"]
        );
        assert_eq!(
            info.proposed_base_branch("team/upstream").as_deref(),
            Some("main")
        );
    }
}
