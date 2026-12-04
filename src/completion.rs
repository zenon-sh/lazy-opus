//! Completion of typed text: folder and file paths (reads the disk) and plain
//! lists.

use std::path::{Path, PathBuf, is_separator};

/// `~` or `~/…` from the home folder; anything else unchanged.
pub fn expand_home(typed: &str) -> PathBuf {
    let rest = typed.strip_prefix('~');
    match (rest, dirs::home_dir()) {
        (Some(""), Some(home)) => home,
        (Some(rest), Some(home)) if rest.starts_with(is_separator) => {
            home.join(rest.trim_start_matches(is_separator))
        }
        _ => PathBuf::from(typed),
    }
}

/// Folders whose path starts with `typed`, written as `typed` is (`~` kept).
/// Unreadable folders give no candidate.
pub fn directories(typed: &str) -> Vec<String> {
    let split = typed.rfind(is_separator).map_or(0, |i| i + 1);
    let (dir, prefix) = typed.split_at(split);
    let listed = if dir.is_empty() {
        PathBuf::from(".")
    } else {
        expand_home(dir)
    };
    let Ok(entries) = std::fs::read_dir(listed) else {
        return Vec::new();
    };
    let prefix = prefix.to_lowercase();
    let mut found: Vec<String> = entries
        .filter_map(Result::ok)
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|name| name.to_lowercase().starts_with(&prefix))
        .map(|name| format!("{dir}{name}"))
        .collect();
    found.sort_by_key(|c| c.to_lowercase());
    found
}

/// Files and folders of `root` whose relative path starts with `typed`,
/// written as `typed` is; folders end with `/`. `.git` is left out.
pub fn files(root: &Path, typed: &str) -> Vec<String> {
    let split = typed.rfind(is_separator).map_or(0, |i| i + 1);
    let (dir, prefix) = typed.split_at(split);
    let Ok(entries) = std::fs::read_dir(root.join(dir)) else {
        return Vec::new();
    };
    let prefix = prefix.to_lowercase();
    let mut found: Vec<String> = entries
        .filter_map(Result::ok)
        .filter_map(|e| {
            let name = e.file_name().into_string().ok()?;
            let folder = e.file_type().is_ok_and(|t| t.is_dir());
            Some((name, folder))
        })
        .filter(|(name, _)| name != ".git" && name.to_lowercase().starts_with(&prefix))
        .map(|(name, folder)| {
            let slash = if folder { "/" } else { "" };
            format!("{dir}{name}{slash}")
        })
        .collect();
    found.sort_by_key(|c| c.to_lowercase());
    found
}

/// What a completion key does with the `candidates` for `typed`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Completed {
    pub value: String,
    /// The choices left, when there are several.
    pub choices: Vec<String>,
}

/// Completes `typed` to the longest prefix shared by the `candidates`
/// (ignoring case). A single candidate is taken whole, followed by `suffix`.
pub fn complete(typed: &str, candidates: &[String], suffix: &str) -> Completed {
    match candidates {
        [] => Completed {
            value: typed.to_string(),
            choices: Vec::new(),
        },
        [only] => Completed {
            value: format!("{only}{suffix}"),
            choices: Vec::new(),
        },
        [first, rest @ ..] => {
            let mut shared = first.chars().count();
            for other in rest {
                shared = first
                    .chars()
                    .zip(other.chars())
                    .take(shared)
                    .take_while(|(a, b)| a.to_lowercase().eq(b.to_lowercase()))
                    .count();
            }
            let prefix: String = first.chars().take(shared).collect();
            Completed {
                // Never shorten what was typed.
                value: if prefix.chars().count() >= typed.chars().count() {
                    prefix
                } else {
                    typed.to_string()
                },
                choices: candidates.to_vec(),
            }
        }
    }
}

/// The separator to add after a completed folder: the one already typed.
pub fn separator_in(typed: &str) -> char {
    typed
        .chars()
        .rev()
        .find(|&c| is_separator(c))
        .unwrap_or(std::path::MAIN_SEPARATOR)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(items: &[&str]) -> Vec<String> {
        items.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn lists_matching_folders_only_ignoring_case() {
        let dir = tempfile::tempdir().unwrap();
        for name in ["Zenon", "zeta", "other"] {
            std::fs::create_dir(dir.path().join(name)).unwrap();
        }
        std::fs::write(dir.path().join("zfile"), "").unwrap();
        let typed = format!("{}/z", dir.path().display());
        let base = format!("{}/", dir.path().display());
        assert_eq!(
            directories(&typed),
            [format!("{base}Zenon"), format!("{base}zeta")]
        );
        assert!(directories(&format!("{base}missing/x")).is_empty());
    }

    #[test]
    fn lists_files_and_folders_relative_to_a_root() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("config").join("local")).unwrap();
        std::fs::create_dir(root.join(".git")).unwrap();
        std::fs::write(root.join(".env"), "").unwrap();
        std::fs::write(root.join(".env.local"), "").unwrap();
        std::fs::write(root.join("config").join("Keys.json"), "").unwrap();
        assert_eq!(files(root, ".e"), [".env", ".env.local"]);
        assert_eq!(files(root, "."), [".env", ".env.local"]);
        assert_eq!(
            files(root, "config/"),
            ["config/Keys.json", "config/local/"]
        );
        assert_eq!(files(root, "config/k"), ["config/Keys.json"]);
        assert!(files(root, "missing/x").is_empty());
    }

    #[test]
    fn a_single_candidate_is_taken_with_a_separator() {
        let done = complete("C:/dev/ze", &strings(&["C:/dev/zenon"]), "/");
        assert_eq!(done.value, "C:/dev/zenon/");
        assert!(done.choices.is_empty());
    }

    #[test]
    fn several_candidates_complete_their_shared_prefix() {
        let candidates = strings(&["C:/dev/Zenon", "C:/dev/zeta"]);
        let done = complete("C:/dev/z", &candidates, "/");
        assert_eq!(done.value, "C:/dev/Ze");
        assert_eq!(done.choices, candidates);
        let done = complete("C:/dev/zet", &strings(&["C:/dev/zeta", "C:/dev/zetb"]), "/");
        assert_eq!(done.value, "C:/dev/zet");
    }

    #[test]
    fn no_candidate_keeps_the_text() {
        assert_eq!(complete("abc", &[], "/").value, "abc");
    }

    #[test]
    fn home_is_expanded() {
        let home = dirs::home_dir().unwrap();
        assert_eq!(expand_home("~"), home);
        assert_eq!(expand_home("~/git"), home.join("git"));
        assert_eq!(expand_home("a~"), PathBuf::from("a~"));
        assert_eq!(separator_in("C:\\dev/x"), '/');
    }
}
