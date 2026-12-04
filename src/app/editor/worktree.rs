//! Worktree preparation: the shell, the files copied from the main
//! repository and the commands run in order, each always or only when a file
//! differs from the main repository's. Lists are edited vim-style: `o` adds a
//! line, `d` deletes it, `Ctrl+j`/`Ctrl+k` move it.

use std::path::{Component, Path, PathBuf};

use crate::app::text_field::{TextEdit, TextField};
use crate::completion::{self, Completed};
use crate::config::{Condition, PrepCommand, WorktreePrep};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PrepField {
    Shell,
    /// Shown while there is no file to copy: `o` adds one.
    NoFile,
    File(usize),
    /// Shown while there is no command: `o` adds one.
    NoCommand,
    Command(usize),
    /// Always, or only when a file changed.
    When(usize),
    /// The file whose change runs the command.
    Watched(usize),
}

impl PrepField {
    /// The list the field belongs to.
    fn list(self) -> Option<List> {
        match self {
            PrepField::Shell => None,
            PrepField::NoFile => Some(List::Files(None)),
            PrepField::File(i) => Some(List::Files(Some(i))),
            PrepField::NoCommand => Some(List::Commands(None)),
            PrepField::Command(i) | PrepField::When(i) | PrepField::Watched(i) => {
                Some(List::Commands(Some(i)))
            }
        }
    }
}

/// A list and its focused line, if any.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum List {
    Files(Option<usize>),
    Commands(Option<usize>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CommandRow {
    pub run: TextField,
    /// Run only when `watched` differs from the main repository's.
    pub on_change: bool,
    pub watched: TextField,
}

impl CommandRow {
    fn new(command: &PrepCommand) -> Self {
        let watched = match &command.when {
            Condition::Always => String::new(),
            Condition::FileChanged { path } => path.display().to_string(),
        };
        Self {
            run: TextField::new(command.run.clone()),
            on_change: command.when != Condition::Always,
            watched: TextField::new(watched),
        }
    }

    fn command(&self) -> PrepCommand {
        PrepCommand {
            run: self.run.value().trim().to_string(),
            when: if self.on_change {
                Condition::FileChanged {
                    path: PathBuf::from(self.watched.value().trim()),
                }
            } else {
                Condition::Always
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PrepForm {
    pub focus: PrepField,
    pub shell: TextField,
    pub files: Vec<TextField>,
    pub commands: Vec<CommandRow>,
    /// Completion choices of the focused path, shown under it.
    pub choices: Vec<String>,
    /// The files to copy as last checked in the main repository, and those
    /// it lacks.
    checked: Option<(PathBuf, Vec<String>)>,
    pub missing: Vec<String>,
}

impl PrepForm {
    pub fn new(prep: &WorktreePrep) -> Self {
        Self {
            focus: PrepField::Shell,
            shell: TextField::new(prep.shell.clone().unwrap_or_default()),
            files: prep
                .files
                .iter()
                .map(|f| TextField::new(f.display().to_string()))
                .collect(),
            commands: prep.commands.iter().map(CommandRow::new).collect(),
            choices: Vec::new(),
            checked: None,
            missing: Vec::new(),
        }
    }

    pub fn fields(&self) -> Vec<PrepField> {
        let mut fields = vec![PrepField::Shell];
        if self.files.is_empty() {
            fields.push(PrepField::NoFile);
        }
        fields.extend((0..self.files.len()).map(PrepField::File));
        if self.commands.is_empty() {
            fields.push(PrepField::NoCommand);
        }
        for (i, command) in self.commands.iter().enumerate() {
            fields.extend([PrepField::Command(i), PrepField::When(i)]);
            if command.on_change {
                fields.push(PrepField::Watched(i));
            }
        }
        fields
    }

    pub fn prep(&self) -> WorktreePrep {
        let shell = self.shell.value().trim();
        WorktreePrep {
            shell: (!shell.is_empty()).then(|| shell.to_string()),
            files: self
                .files
                .iter()
                .map(|f| PathBuf::from(f.value().trim()))
                .collect(),
            commands: self.commands.iter().map(CommandRow::command).collect(),
        }
    }

    /// Whether the focused field is in a list, where `o`, `d` and
    /// `Ctrl+j`/`Ctrl+k` work.
    pub fn focus_in_list(&self) -> bool {
        self.focus.list().is_some()
    }

    fn focused_text(&mut self) -> Option<&mut TextField> {
        match self.focus {
            PrepField::Shell => Some(&mut self.shell),
            PrepField::File(i) => self.files.get_mut(i),
            PrepField::Command(i) => self.commands.get_mut(i).map(|c| &mut c.run),
            PrepField::Watched(i) => self.commands.get_mut(i).map(|c| &mut c.watched),
            PrepField::NoFile | PrepField::NoCommand | PrepField::When(_) => None,
        }
    }

    pub fn edit(&mut self, edit: TextEdit) {
        if let PrepField::When(i) = self.focus {
            if matches!(edit, TextEdit::Left | TextEdit::Right)
                && let Some(command) = self.commands.get_mut(i)
            {
                command.on_change = !command.on_change;
            }
            return;
        }
        if let Some(field) = self.focused_text() {
            field.apply(edit);
            self.choices.clear();
        }
    }

    /// `o`: a new empty line after the focused one, focused. `false` when
    /// the focus is not in a list.
    pub fn add_line(&mut self) -> bool {
        match self.focus.list() {
            Some(List::Files(at)) => {
                let at = at.map_or(0, |i| i + 1);
                self.files.insert(at, TextField::default());
                self.focus = PrepField::File(at);
            }
            Some(List::Commands(at)) => {
                let at = at.map_or(0, |i| i + 1);
                self.commands.insert(at, CommandRow::default());
                self.focus = PrepField::Command(at);
            }
            None => return false,
        }
        true
    }

    /// `d`: deletes the focused line (a whole command); the focus goes to
    /// the line that took its place.
    pub fn delete_line(&mut self) {
        match self.focus.list() {
            Some(List::Files(Some(i))) if i < self.files.len() => {
                self.files.remove(i);
                self.focus = match self.files.len() {
                    0 => PrepField::NoFile,
                    len => PrepField::File(i.min(len - 1)),
                };
            }
            Some(List::Commands(Some(i))) if i < self.commands.len() => {
                self.commands.remove(i);
                self.focus = match self.commands.len() {
                    0 => PrepField::NoCommand,
                    len => PrepField::Command(i.min(len - 1)),
                };
            }
            _ => {}
        }
    }

    /// `Ctrl+j` (1) / `Ctrl+k` (-1): moves the focused line down or up.
    pub fn move_line(&mut self, offset: isize) {
        match self.focus.list() {
            Some(List::Files(Some(i))) => {
                if let Some(to) = target(i, offset, self.files.len()) {
                    self.files.swap(i, to);
                    self.focus = PrepField::File(to);
                }
            }
            Some(List::Commands(Some(i))) => {
                if let Some(to) = target(i, offset, self.commands.len()) {
                    self.commands.swap(i, to);
                    self.focus = match self.focus {
                        PrepField::When(_) => PrepField::When(to),
                        PrepField::Watched(_) => PrepField::Watched(to),
                        _ => PrepField::Command(to),
                    };
                }
            }
            _ => {}
        }
    }

    /// What `Tab` completes: the typed path of a file to copy or watch.
    pub fn path_to_complete(&self) -> Option<String> {
        match self.focus {
            PrepField::File(i) => self.files.get(i).map(|f| f.value().to_string()),
            PrepField::Watched(i) => self.commands.get(i).map(|c| c.watched.value().to_string()),
            _ => None,
        }
    }

    /// The files and folders found for `typed` (ignored if the text changed).
    pub fn complete_path(&mut self, typed: &str, found: &[String]) {
        if self.path_to_complete().as_deref() != Some(typed) {
            return;
        }
        let Completed { value, choices } = completion::complete(typed, found, "");
        if let Some(field) = self.focused_text() {
            *field = TextField::new(value);
        }
        self.choices = choices;
    }

    /// The files to copy, when they changed since they were last checked
    /// in the main repository at `root`.
    pub fn files_to_check(&self, root: &Path) -> Option<Vec<String>> {
        let files: Vec<String> = self
            .files
            .iter()
            .map(|f| f.value().trim().to_string())
            .filter(|f| !f.is_empty() && relative_path_error(f).is_none())
            .collect();
        let current = (root.to_path_buf(), files);
        (self.checked.as_ref() != Some(&current)).then_some(current.1)
    }

    pub fn files_checked(&mut self, root: PathBuf, files: Vec<String>, missing: Vec<String>) {
        self.checked = Some((root, files));
        self.missing = missing;
    }

    /// Whether the file to copy on `line` is missing from the main repository.
    pub fn is_missing(&self, line: usize) -> bool {
        self.files
            .get(line)
            .is_some_and(|f| self.missing.iter().any(|m| m == f.value().trim()))
    }

    pub fn field_error(&self, field: PrepField) -> Option<String> {
        match field {
            PrepField::File(i) => {
                let value = self.files.get(i)?.value().trim();
                if value.is_empty() {
                    return Some("Chemin vide : saisis-le, ou supprime la ligne avec d.".into());
                }
                if let Some(error) = relative_path_error(value) {
                    return Some(error);
                }
                let earlier = self.files[..i].iter().any(|f| f.value().trim() == value);
                earlier.then(|| format!("{value} est déjà dans la liste."))
            }
            PrepField::Command(i) => self
                .commands
                .get(i)?
                .run
                .value()
                .trim()
                .is_empty()
                .then(|| "Commande vide : saisis-la, ou supprime-la avec d.".into()),
            PrepField::Watched(i) => {
                let value = self.commands.get(i)?.watched.value().trim();
                if value.is_empty() {
                    return Some("Le fichier dont le changement lance la commande.".into());
                }
                relative_path_error(value)
            }
            PrepField::Shell | PrepField::NoFile | PrepField::NoCommand | PrepField::When(_) => {
                None
            }
        }
    }

    pub fn first_error(&self) -> Option<(PrepField, String)> {
        self.fields()
            .into_iter()
            .find_map(|f| self.field_error(f).map(|e| (f, e)))
    }
}

/// The line `offset` away from `line`, if it is in the list.
fn target(line: usize, offset: isize, len: usize) -> Option<usize> {
    line.checked_add_signed(offset).filter(|&to| to < len)
}

/// Paths are relative to the main repository and stay inside it.
fn relative_path_error(value: &str) -> Option<String> {
    let path = Path::new(value);
    // `C:…` is checked by hand: it is relative on other systems.
    let drive = value.chars().nth(1) == Some(':');
    let absolute = drive
        || path.has_root()
        || path
            .components()
            .any(|c| matches!(c, Component::Prefix(_) | Component::RootDir));
    if absolute {
        return Some(format!(
            "{value} : un chemin relatif au dépôt principal est attendu (ex. .env)."
        ));
    }
    path.components()
        .any(|c| c == Component::ParentDir)
        .then(|| format!("{value} sort du dépôt principal (..)."))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_must_stay_inside_the_repository() {
        assert_eq!(relative_path_error(".env"), None);
        assert_eq!(relative_path_error("config/keys.json"), None);
        assert!(relative_path_error("/etc/hosts").is_some());
        assert!(relative_path_error("C:/dev/.env").is_some());
        assert!(relative_path_error("../other/.env").is_some());
        assert!(relative_path_error("config/../../x").is_some());
    }
}
