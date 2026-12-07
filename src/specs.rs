//! A project's specs: the `.md` files of its specs folder, which always lies
//! outside its repository.

use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use crate::config::Project;

/// A spec file, read whole: specs are short.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Spec {
    pub path: PathBuf,
    /// The first heading, else the file name without its extension.
    pub title: String,
    pub text: String,
}

/// `<folder of config.toml>/specs/<project id>`: next to the configuration,
/// so `LAZY_OPUS_CONFIG` moves the specs with it.
pub fn default_dir(config_path: &Path, id: &str) -> PathBuf {
    config_path
        .parent()
        .unwrap_or(Path::new(""))
        .join("specs")
        .join(id)
}

/// The project's specs folder: the chosen one, else the default one.
pub fn dir_of(config_path: &Path, project: &Project) -> PathBuf {
    project
        .specs_dir
        .clone()
        .unwrap_or_else(|| default_dir(config_path, &project.id))
}

/// The `.md` files of `dir`, sorted by name. A missing folder has no specs
/// yet: it is only created when a first spec is written.
pub fn list(dir: &Path) -> Result<Vec<Spec>, String> {
    let read_error =
        |path: &Path, e: io::Error| format!("lecture de {} impossible : {e}", path.display());
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(read_error(dir, e)),
    };
    let mut paths: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        })
        .collect();
    paths.sort_by_key(|path| path.file_name().map(|n| n.to_string_lossy().to_lowercase()));
    paths
        .into_iter()
        .map(|path| {
            let bytes = fs::read(&path).map_err(|e| read_error(&path, e))?;
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Ok(Spec {
                title: title(&text, &path),
                path,
                text,
            })
        })
        .collect()
}

/// The first Markdown heading of `text`, else the file name.
pub fn title(text: &str, path: &Path) -> String {
    let heading = text.lines().find_map(|line| {
        let rest = line.trim_start().strip_prefix('#')?;
        let rest = rest.trim_start_matches('#');
        // `#tag` is not a heading.
        (rest.is_empty() || rest.starts_with(' '))
            .then(|| rest.trim().trim_end_matches('#').trim())
            .filter(|title| !title.is_empty())
    });
    match heading {
        Some(title) => title.to_string(),
        None => path
            .file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_default(),
    }
}

/// Whether `dir` is `repository` or lies inside it. Compared on the paths
/// as written, `.` and `..` resolved, and case-insensitively on Windows.
pub fn is_inside(dir: &Path, repository: &Path) -> bool {
    let dir = normalize(dir);
    let repository = normalize(repository);
    !repository.as_os_str().is_empty() && dir.starts_with(repository)
}

fn normalize(path: &Path) -> PathBuf {
    let mut normalized = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                normalized.pop();
            }
            other => normalized.push(other),
        }
    }
    if cfg!(windows) {
        // Both separators and any case name the same folder.
        PathBuf::from(
            normalized
                .to_string_lossy()
                .replace('/', "\\")
                .to_lowercase(),
        )
    } else {
        normalized
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::fixtures::basic_project;

    #[test]
    fn the_default_folder_is_next_to_the_configuration() {
        let config = Path::new("conf").join("config.toml");
        assert_eq!(
            default_dir(&config, "zenon"),
            Path::new("conf").join("specs").join("zenon")
        );
        let mut project = basic_project("zenon", "Zénon");
        assert_eq!(dir_of(&config, &project), default_dir(&config, "zenon"));
        project.specs_dir = Some(PathBuf::from("elsewhere"));
        assert_eq!(dir_of(&config, &project), PathBuf::from("elsewhere"));
    }

    #[test]
    fn a_missing_folder_has_no_specs() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(list(&dir.path().join("specs")), Ok(Vec::new()));
    }

    #[test]
    fn only_markdown_files_are_listed_by_name() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("b-export.md"), "# Export CSV\n\nDu texte.").unwrap();
        fs::write(dir.path().join("A-login.MD"), "Sans titre").unwrap();
        fs::write(dir.path().join("notes.txt"), "# Pas une spec").unwrap();
        fs::create_dir(dir.path().join("dossier.md")).unwrap();
        let specs = list(dir.path()).unwrap();
        let titles: Vec<&str> = specs.iter().map(|s| s.title.as_str()).collect();
        assert_eq!(titles, ["A-login", "Export CSV"]);
        assert_eq!(specs[1].text, "# Export CSV\n\nDu texte.");
        assert_eq!(specs[1].path, dir.path().join("b-export.md"));
    }

    #[test]
    fn the_title_is_the_first_heading() {
        let path = Path::new("spec.md");
        assert_eq!(title("intro\n## Détails ##\n# Titre", path), "Détails");
        assert_eq!(title("#tag\n#\n#  Titre  ", path), "Titre");
        assert_eq!(title("", path), "spec");
    }

    #[test]
    fn a_folder_inside_the_repository_is_detected() {
        let repo = Path::new("/dev/acme");
        assert!(is_inside(Path::new("/dev/acme"), repo));
        assert!(is_inside(Path::new("/dev/acme/docs/specs"), repo));
        assert!(is_inside(Path::new("/dev/other/../acme/./specs"), repo));
        assert!(!is_inside(Path::new("/dev/acme-specs"), repo));
        assert!(!is_inside(Path::new("/dev/acme/../specs"), repo));
        assert!(!is_inside(Path::new("/dev/specs"), Path::new("")));
    }

    #[cfg(windows)]
    #[test]
    fn case_and_separators_do_not_matter_on_windows() {
        assert!(is_inside(
            Path::new(r"c:\DEV\Acme\specs"),
            Path::new("C:/dev/acme")
        ));
    }
}
