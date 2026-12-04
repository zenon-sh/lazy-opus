//! What a remote URL says about its hosting: platform, host and repository.

use crate::config::Platform;

/// Hosting deduced from a remote URL. The platform is `None` when the host
/// name does not tell (a self-hosted instance with another name).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detected {
    pub platform: Option<Platform>,
    /// Host of the web interface and API: with its port for an HTTP remote,
    /// without it for SSH (the SSH port is not the API's).
    pub host: String,
    /// `owner/name` on GitHub, the full project path (subgroups included) on GitLab.
    pub repository: String,
}

/// Parses `https://host[:port]/path`, `ssh://[user@]host[:port]/path` and
/// `[user@]host:path`, with or without a trailing `.git`.
pub fn detect(url: &str) -> Option<Detected> {
    let url = url.trim();
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        let (authority, path) = rest.split_once('/')?;
        let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
        let host = match scheme {
            "http" | "https" => authority,
            // The SSH port is not the web one.
            _ => authority.split(':').next().unwrap_or(authority),
        };
        (host, path)
    } else {
        // scp-like syntax: `git@host:path`. A drive letter (`C:/…`) is a local path.
        let (authority, path) = url.split_once(':')?;
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        if host.len() < 2 || host.contains('/') {
            return None;
        }
        (host, path)
    };
    let repository = path
        .trim_matches('/')
        .trim_end_matches(".git")
        .trim_end_matches('/')
        .to_string();
    if host.is_empty() || !repository.contains('/') {
        return None;
    }
    let host = match host.to_lowercase().as_str() {
        // SSH over the HTTPS port.
        "ssh.github.com" => "github.com".to_string(),
        "altssh.gitlab.com" => "gitlab.com".to_string(),
        other => other.to_string(),
    };
    let platform = if host.contains("github") {
        Some(Platform::GitHub)
    } else if host.contains("gitlab") {
        Some(Platform::GitLab)
    } else {
        None
    };
    Some(Detected {
        platform,
        host,
        repository,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detected(platform: Option<Platform>, host: &str, repository: &str) -> Option<Detected> {
        Some(Detected {
            platform,
            host: host.into(),
            repository: repository.into(),
        })
    }

    #[test]
    fn github_remotes() {
        let github = detected(Some(Platform::GitHub), "github.com", "acme/zenon");
        assert_eq!(detect("https://github.com/acme/zenon.git"), github);
        assert_eq!(detect("https://github.com/acme/zenon"), github);
        assert_eq!(detect("git@github.com:acme/zenon.git"), github);
        assert_eq!(detect("ssh://git@github.com/acme/zenon.git"), github);
        assert_eq!(
            detect("ssh://git@ssh.github.com:443/acme/zenon.git"),
            github
        );
        assert_eq!(detect("https://user@github.com/acme/zenon/"), github);
        assert_eq!(
            detect("https://github.example.org/team/app.git"),
            detected(Some(Platform::GitHub), "github.example.org", "team/app")
        );
    }

    #[test]
    fn gitlab_remotes_keep_subgroups_and_http_ports() {
        assert_eq!(
            detect("git@gitlab.example.com:team/sub/app.git"),
            detected(Some(Platform::GitLab), "gitlab.example.com", "team/sub/app")
        );
        assert_eq!(
            detect("https://gitlab.example.com:8443/team/sub/app.git"),
            detected(
                Some(Platform::GitLab),
                "gitlab.example.com:8443",
                "team/sub/app"
            )
        );
        assert_eq!(
            detect("ssh://git@gitlab.example.com:2222/team/app.git"),
            detected(Some(Platform::GitLab), "gitlab.example.com", "team/app")
        );
    }

    #[test]
    fn unknown_hosts_and_local_paths() {
        assert_eq!(
            detect("https://git.example.com/team/app.git"),
            detected(None, "git.example.com", "team/app")
        );
        assert_eq!(detect("C:/dev/repo"), None);
        assert_eq!(detect("/srv/git/repo.git"), None);
        assert_eq!(detect("https://github.com/"), None);
    }
}
