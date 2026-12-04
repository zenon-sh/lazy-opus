//! Tokens of the platform CLIs (`gh`, `glab`), read at each use and never
//! copied: the CLI stays the owner of its token.

use std::process::Command;

use crate::config::Platform;

pub fn name(platform: Platform) -> &'static str {
    match platform {
        Platform::GitHub => "gh",
        Platform::GitLab => "glab",
    }
}

/// The token the CLI uses for `host`, if it is installed and logged in.
pub fn token(platform: Platform, host: &str) -> Option<String> {
    match platform {
        Platform::GitHub => run("gh", &["auth", "token", "--hostname", host]),
        // glab has no `auth token`: the token is in its config file, or else
        // in the system keyring, which only `auth status` reads.
        Platform::GitLab => {
            run("glab", &["config", "get", "token", "--host", host]).or_else(|| {
                let status = run_all(
                    "glab",
                    &["auth", "status", "--hostname", host, "--show-token"],
                )?;
                status.lines().find_map(|line| {
                    let token = line.split_once("Token found:")?.1.trim();
                    (!token.is_empty() && !token.chars().all(|c| c == '*'))
                        .then(|| token.to_string())
                })
            })
        }
    }
}

/// Standard output of a successful command, if not empty.
fn run(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    let text = String::from_utf8_lossy(&output.stdout).trim().to_string();
    (output.status.success() && !text.is_empty()).then_some(text)
}

/// Both outputs of a command, whatever its exit code (`glab auth status`
/// fails when any host is unreachable).
fn run_all(program: &str, args: &[&str]) -> Option<String> {
    let output = Command::new(program).args(args).output().ok()?;
    Some(format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    ))
}
