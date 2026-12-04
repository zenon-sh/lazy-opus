//! Branch and worktree names built from a ticket, and checks of their templates.

use std::path::{Component, Path, PathBuf};

pub const KEY: &str = "{key}";
pub const SLUG: &str = "{slug}";
pub const BRANCH: &str = "{branch}";

/// Longest slug kept from a ticket title, so branch and folder names stay usable.
const MAX_SLUG: usize = 50;

/// Lowercase ASCII words joined by `-`: `Corriger la déconnexion SAML` →
/// `corriger-la-deconnexion-saml`. Empty when nothing usable is left.
pub fn slug(text: &str) -> String {
    let mut slug = String::new();
    for c in text
        .chars()
        .flat_map(fold_accent)
        .flat_map(char::to_lowercase)
    {
        if c.is_ascii_alphanumeric() {
            slug.push(c);
        } else if !slug.is_empty() && !slug.ends_with('-') {
            slug.push('-');
        }
    }
    if slug.len() > MAX_SLUG {
        // Cut at a word boundary when there is one.
        slug.truncate(MAX_SLUG);
        if let Some(end) = slug.rfind('-') {
            slug.truncate(end);
        }
    }
    slug.trim_end_matches('-').to_string()
}

/// Removes French diacritics, so that `Zénon` gives `zenon`.
fn fold_accent(c: char) -> Vec<char> {
    let folded = match c.to_lowercase().next().unwrap_or(c) {
        'à' | 'â' | 'ä' => "a",
        'é' | 'è' | 'ê' | 'ë' => "e",
        'î' | 'ï' => "i",
        'ô' | 'ö' => "o",
        'ù' | 'û' | 'ü' => "u",
        'ÿ' => "y",
        'ç' => "c",
        'œ' => "oe",
        'æ' => "ae",
        _ => return vec![c],
    };
    folded.chars().collect()
}

/// The branch for a ticket, from a template such as `{key}-{slug}`.
pub fn branch_name(template: &str, key: &str, title: &str) -> String {
    template.replace(KEY, key).replace(SLUG, &slug(title))
}

/// Checks a branch name template: the ticket key first, known placeholders
/// only, and a valid branch name once filled.
pub fn check_template(template: &str) -> Result<(), String> {
    if !template.starts_with(KEY) {
        return Err(format!(
            "Le modèle doit commencer par {KEY} : c'est la clé qui relie une branche à son ticket."
        ));
    }
    check_placeholders(template, &[KEY, SLUG])?;
    let example = branch_name(template, "ABC-1", "exemple de titre");
    if !is_valid_branch_name(&example) {
        return Err(format!(
            "« {example} » n'est pas un nom de branche Git valide (espaces, .., ~ ^ : ? * [ \\ interdits)."
        ));
    }
    Ok(())
}

fn check_placeholders(template: &str, known: &[&str]) -> Result<(), String> {
    let mut rest = template;
    while let Some(start) = rest.find('{') {
        let end = rest[start..]
            .find('}')
            .map(|e| start + e + 1)
            .ok_or_else(|| "Une accolade { n'est pas refermée.".to_string())?;
        let placeholder = &rest[start..end];
        if !known.contains(&placeholder) {
            return Err(format!(
                "{placeholder} est inconnu : seuls {} sont disponibles.",
                known.join(" et ")
            ));
        }
        rest = &rest[end..];
    }
    Ok(())
}

/// The rules of `git check-ref-format --branch`, without running git.
pub fn is_valid_branch_name(name: &str) -> bool {
    let forbidden = |c: char| c.is_control() || " ~^:?*[\\".contains(c);
    !name.is_empty()
        && !name.contains(forbidden)
        && !name.contains("..")
        && !name.contains("@{")
        && !name.contains("//")
        && name != "@"
        && !name.starts_with(['-', '/'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && name
            .split('/')
            .all(|part| !part.starts_with('.') && !part.ends_with(".lock"))
}

/// Checks a worktree folder template such as `../{branch}`, relative to the
/// repository: lazy-opus never creates anything inside a repository.
pub fn check_worktree_dir(template: &str, root: &Path) -> Result<(), String> {
    if !template.contains(BRANCH) {
        return Err(format!(
            "Le dossier doit contenir {BRANCH}, sinon tous les worktrees auraient le même dossier."
        ));
    }
    check_placeholders(template, &[BRANCH])?;
    let example = worktree_path(template, root, "ABC-1-exemple");
    if example.starts_with(normalize(root)) {
        return Err("Les worktrees ne peuvent pas être dans le dépôt : choisis un dossier à côté, comme ../{branch}.".into());
    }
    Ok(())
}

/// Folder of the worktree for `branch`. A branch such as `feature/x` gives
/// nested folders, as with `git worktree add`.
pub fn worktree_path(template: &str, root: &Path, branch: &str) -> PathBuf {
    normalize(&root.join(template.replace(BRANCH, branch)))
}

/// Resolves `.` and `..` without touching the disk.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn slugs_are_short_lowercase_ascii() {
        assert_eq!(
            slug("Corriger la déconnexion SAML"),
            "corriger-la-deconnexion-saml"
        );
        assert_eq!(slug("  L'Œuvre de Zénon ! "), "l-oeuvre-de-zenon");
        assert_eq!(slug("日本"), "");
        let long = slug(&"mot ".repeat(30));
        assert!(long.len() <= MAX_SLUG && !long.ends_with('-'), "{long}");
    }

    #[test]
    fn branch_names_fill_the_template() {
        assert_eq!(
            branch_name("{key}-{slug}", "WIDGET-5196", "SAML logout"),
            "WIDGET-5196-saml-logout"
        );
        assert_eq!(branch_name("{key}/{slug}", "ZEN-1", "Été"), "ZEN-1/ete");
    }

    #[test]
    fn templates_must_start_with_the_key_and_be_valid() {
        assert_eq!(check_template("{key}-{slug}"), Ok(()));
        assert_eq!(check_template("{key}"), Ok(()));
        assert!(
            check_template("feature/{key}")
                .unwrap_err()
                .contains("commencer par {key}")
        );
        assert!(
            check_template("{key}-{title}")
                .unwrap_err()
                .contains("{title} est inconnu")
        );
        assert!(
            check_template("{key} {slug}")
                .unwrap_err()
                .contains("n'est pas un nom de branche")
        );
        assert!(
            check_template("{key}-{slug")
                .unwrap_err()
                .contains("refermée")
        );
    }

    #[test]
    fn branch_name_rules() {
        for valid in ["main", "ABC-1-x", "feature/ABC-1", "a.b"] {
            assert!(is_valid_branch_name(valid), "{valid}");
        }
        for invalid in [
            "", "a b", "a..b", "a/", "/a", "-a", "a.lock", "a/.b", "a@{1}", "a:b", "a.",
        ] {
            assert!(!is_valid_branch_name(invalid), "{invalid}");
        }
    }

    #[test]
    fn worktrees_go_next_to_the_repository() {
        let root = Path::new("/dev/repo");
        assert_eq!(
            worktree_path("../{branch}", root, "ABC-1-x"),
            Path::new("/dev/ABC-1-x")
        );
        assert_eq!(
            worktree_path("../worktrees/{branch}", root, "feature/x"),
            Path::new("/dev/worktrees/feature/x")
        );
        assert_eq!(check_worktree_dir("../{branch}", root), Ok(()));
        assert!(
            check_worktree_dir("../wt", root)
                .unwrap_err()
                .contains("{branch}")
        );
        assert!(
            check_worktree_dir(".worktrees/{branch}", root)
                .unwrap_err()
                .contains("dans le dépôt")
        );
        assert!(
            check_worktree_dir("../{branch}-{key}", root)
                .unwrap_err()
                .contains("inconnu")
        );
    }
}
