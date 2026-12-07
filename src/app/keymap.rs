use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

use super::Panel;
use super::editor::Editor;
use super::text_field::TextEdit;

/// How keys are read: as shortcuts, or as text typed into a field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyMode {
    Navigation,
    Text,
}

/// What a key press asks the application to do, independent of the key itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    /// A key typed into a text field.
    Text(TextEdit),
    /// Tab in a text field: completes a path or a branch.
    Complete,
    /// `i` in the main view: types into the focused field.
    Insert,
    /// `Ctrl+c` in a field: back to browsing the fields.
    StopInsert,
    /// `Ctrl+s`: saves the project being created or edited.
    Save,
    /// `:` in the main view: opens the vim command line.
    Command,
    /// `o`: a new line below the focused one in a list, as in vim; on a
    /// status, sets it apart from the normal path, or back.
    OpenLine,
    /// `r` in the statuses: reads the Jira workflow again; in the specs
    /// panel, the specs folder.
    Reload,
    /// `Ctrl+h` / `Ctrl+l`: to the left column or the main view, as between
    /// vim windows; `Ctrl+j` / `Ctrl+k`: between the panels of the column.
    FocusLeft,
    FocusRight,
    FocusDown,
    FocusUp,
    Add,
    Next,
    Previous,
    First,
    Last,
    NextPanel,
    PreviousPanel,
    /// Zero-based index of the panel: key `1` focuses panel 0.
    FocusPanel(usize),
    /// Scrolls the main zone by a few lines, like `J` / `K` in lazygit.
    ScrollDown,
    ScrollUp,
    HalfPageDown,
    HalfPageUp,
    Open,
    /// Space: picks the selected element (activates a project).
    Select,
    Edit,
    Delete,
    Back,
    ToggleHelp,
    Quit,
}

/// Maps a key event to the global action it triggers, if any.
///
/// Only presses count: Windows also reports key releases, which would
/// otherwise trigger every action twice.
pub fn action_for(key: KeyEvent) -> Option<Action> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    if key.modifiers.contains(KeyModifiers::CONTROL) {
        return match key.code {
            KeyCode::Char('d') => Some(Action::HalfPageDown),
            KeyCode::Char('u') => Some(Action::HalfPageUp),
            KeyCode::Char('s') => Some(Action::Save),
            KeyCode::Char('h') => Some(Action::FocusLeft),
            KeyCode::Char('l') => Some(Action::FocusRight),
            KeyCode::Char('j') => Some(Action::FocusDown),
            KeyCode::Char('k') => Some(Action::FocusUp),
            _ => None,
        };
    }
    let action = match key.code {
        KeyCode::Char('j') | KeyCode::Down => Action::Next,
        KeyCode::Char('k') | KeyCode::Up => Action::Previous,
        KeyCode::Char('h') | KeyCode::Left => Action::PreviousPanel,
        KeyCode::Char('l') | KeyCode::Right => Action::NextPanel,
        KeyCode::Char('g') | KeyCode::Home => Action::First,
        KeyCode::Char('G') | KeyCode::End => Action::Last,
        KeyCode::Char('J') | KeyCode::PageDown => Action::ScrollDown,
        KeyCode::Char('K') | KeyCode::PageUp => Action::ScrollUp,
        KeyCode::Char(' ') => Action::Select,
        KeyCode::Char(c @ '1'..='9') => Action::FocusPanel(c as usize - '1' as usize),
        // Distinct actions: `e` must never confirm a popup.
        KeyCode::Enter => Action::Open,
        KeyCode::Char('a') => Action::Add,
        KeyCode::Char('i') => Action::Insert,
        KeyCode::Char(':') => Action::Command,
        KeyCode::Char('o') => Action::OpenLine,
        KeyCode::Char('r') => Action::Reload,
        KeyCode::Char('e') => Action::Edit,
        KeyCode::Char('d') => Action::Delete,
        KeyCode::Esc => Action::Back,
        KeyCode::Char('?') => Action::ToggleHelp,
        KeyCode::Char('q') => Action::Quit,
        _ => return None,
    };
    Some(action)
}

/// Maps a key event while a text field has the focus: every printable key is
/// typed, so `q` or `?` do not quit or open the help.
pub fn text_action_for(key: KeyEvent) -> Option<Action> {
    if key.kind != KeyEventKind::Press {
        return None;
    }
    if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('c') {
        return Some(Action::StopInsert);
    }
    if key.modifiers == KeyModifiers::CONTROL && key.code == KeyCode::Char('s') {
        return Some(Action::Save);
    }
    let edit = match key.code {
        KeyCode::Enter => return Some(Action::Open),
        KeyCode::Esc => return Some(Action::Back),
        KeyCode::Tab => return Some(Action::Complete),
        // To the next or previous field.
        KeyCode::Down => return Some(Action::Next),
        KeyCode::Up | KeyCode::BackTab => return Some(Action::Previous),
        // AltGr arrives as Ctrl+Alt on Windows (`@`, `{`…): it types too.
        KeyCode::Char(c)
            if key.modifiers.contains(KeyModifiers::CONTROL)
                == key.modifiers.contains(KeyModifiers::ALT) =>
        {
            TextEdit::Insert(c)
        }
        KeyCode::Backspace => TextEdit::DeleteBefore,
        KeyCode::Delete => TextEdit::DeleteAfter,
        KeyCode::Left => TextEdit::Left,
        KeyCode::Right => TextEdit::Right,
        KeyCode::Home => TextEdit::Home,
        KeyCode::End => TextEdit::End,
        _ => return None,
    };
    Some(Action::Text(edit))
}

/// A shortcut as shown to the user, in the bottom bar and in the help.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub keys: &'static str,
    pub description: &'static str,
}

const fn binding(keys: &'static str, description: &'static str) -> Binding {
    Binding { keys, description }
}

/// Global shortcuts listed in the help. Keys that do nothing yet are left out.
pub const GLOBAL_BINDINGS: &[Binding] = &[
    binding("j / k", "élément suivant / précédent"),
    binding("h / l", "panneau précédent / suivant"),
    binding("Ctrl+h / Ctrl+l", "liste des projets / vue du projet"),
    binding("1…", "aller directement au panneau numéroté"),
    binding("g / G", "premier / dernier élément"),
    binding("J / K", "faire défiler la zone principale"),
    binding("Ctrl+d / Ctrl+u", "descendre / remonter d'une demi-page"),
    binding("Échap", "revenir en arrière"),
    binding("?", "aide"),
    binding("q", "quitter"),
];

/// Shortcuts specific to a panel, listed in the help and in the bottom bar.
pub fn panel_bindings(panel: Panel) -> &'static [Binding] {
    const PROJECTS: &[Binding] = &[
        binding("Entrée/espace", "activer"),
        binding("a", "nouveau"),
        binding("e ou Ctrl+l", "modifier"),
        binding("d", "supprimer"),
    ];
    const SPECS: &[Binding] = &[binding("r", "relire le dossier")];
    match panel {
        Panel::Projects => PROJECTS,
        Panel::Specs => SPECS,
    }
}

/// Short reminders for the bottom bar, after the focused panel's own shortcuts.
pub const BAR_NAVIGATION: &[Binding] = &[binding("j/k", "naviguer"), binding("J/K", "défiler")];
pub const BAR_GENERAL: &[Binding] = &[binding("?", "aide"), binding("q", "quitter")];

pub const HELP_BAR_BINDINGS: &[Binding] = &[binding("Échap", "fermer"), binding("q", "quitter")];
pub const CONFIRM_BAR_BINDINGS: &[Binding] =
    &[binding("Entrée", "confirmer"), binding("Échap", "annuler")];

/// Shortcuts of the main view, where projects are created and edited.
pub const EDITOR_BINDINGS: &[Binding] = &[
    binding("j / k", "champ suivant / précédent"),
    binding("g / G", "premier / dernier champ"),
    binding("i ou Entrée", "éditer le champ"),
    binding("h / l, espace", "changer un choix"),
    binding("Échap / Ctrl+c", "terminer l'édition"),
    binding("Tab", "compléter (chemin, branche, projet Jira)"),
    binding("h / l, espace", "couleur d'un statut ; i son icône"),
    binding("o / d", "ajouter / supprimer une ligne (listes)"),
    binding("Ctrl+j / Ctrl+k", "descendre / monter la ligne (listes)"),
    binding("o", "statut hors chemin ou non"),
    binding("r", "relire le workflow Jira"),
    binding(":w ou Ctrl+s", "enregistrer"),
    binding(":wq ou :x", "enregistrer et revenir aux projets"),
    binding(":q / :q!", "revenir aux projets / en abandonnant"),
    binding("Ctrl+h ou Échap", "revenir aux projets"),
];

/// Bottom bar of the main view, while a project is edited there.
pub fn editor_bar_bindings(editor: &Editor) -> &'static [Binding] {
    const BROWSING: &[Binding] = &[
        binding("i", "éditer"),
        binding("j/k", "champ"),
        binding(":w", "enregistrer"),
        binding(":q", "quitter"),
        binding("Ctrl+h", "projets"),
        binding("?", "aide"),
    ];
    const CHOOSING: &[Binding] = &[
        binding("h/l", "changer"),
        binding("j/k", "champ"),
        binding(":w", "enregistrer"),
        binding(":q", "quitter"),
        binding("Ctrl+h", "projets"),
        binding("?", "aide"),
    ];
    const LIST: &[Binding] = &[
        binding("i", "éditer"),
        binding("o", "ajouter"),
        binding("d", "supprimer"),
        binding("Ctrl+j/k", "déplacer"),
        binding(":w", "enregistrer"),
        binding("?", "aide"),
    ];
    const STATUS: &[Binding] = &[
        binding("h/l", "couleur"),
        binding("i", "icône"),
        binding("o", "hors chemin"),
        binding("j/k", "champ"),
        binding(":w", "enregistrer"),
        binding("?", "aide"),
    ];
    const INSERTING: &[Binding] = &[
        binding("Échap/Ctrl+c", "terminer"),
        binding("Ctrl+s", "enregistrer"),
    ];
    const COMPLETING: &[Binding] = &[
        binding("Échap/Ctrl+c", "terminer"),
        binding("Tab", "compléter"),
        binding("Ctrl+s", "enregistrer"),
    ];
    const COMMAND: &[Binding] = &[binding("Entrée", "exécuter"), binding("Échap", "annuler")];
    const SAVING: &[Binding] = &[binding("Échap", "annuler l'enregistrement")];
    match () {
        _ if editor.saving => SAVING,
        _ if editor.command.is_some() => COMMAND,
        _ if editor.inserting && editor.focus_completes() => COMPLETING,
        _ if editor.inserting => INSERTING,
        _ if editor.focus_is_status() => STATUS,
        _ if editor.focus_in_list() && !editor.focus_is_choice() => LIST,
        _ if editor.focus_is_choice() => CHOOSING,
        _ => BROWSING,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::crossterm::event::KeyEventState;

    fn press(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn vim_keys_and_arrows_navigate() {
        assert_eq!(action_for(press(KeyCode::Char('j'))), Some(Action::Next));
        assert_eq!(action_for(press(KeyCode::Down)), Some(Action::Next));
        assert_eq!(
            action_for(press(KeyCode::Char('k'))),
            Some(Action::Previous)
        );
        assert_eq!(
            action_for(press(KeyCode::Char('h'))),
            Some(Action::PreviousPanel)
        );
        assert_eq!(
            action_for(press(KeyCode::Char('l'))),
            Some(Action::NextPanel)
        );
        assert_eq!(action_for(press(KeyCode::Char('g'))), Some(Action::First));
        assert_eq!(action_for(press(KeyCode::Char('G'))), Some(Action::Last));
    }

    #[test]
    fn shifted_capital_g_still_means_last() {
        let key = KeyEvent::new(KeyCode::Char('G'), KeyModifiers::SHIFT);
        assert_eq!(action_for(key), Some(Action::Last));
    }

    #[test]
    fn shifted_j_and_k_scroll_the_main_zone() {
        let shift = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::SHIFT);
        assert_eq!(action_for(shift('J')), Some(Action::ScrollDown));
        assert_eq!(action_for(shift('K')), Some(Action::ScrollUp));
        assert_eq!(
            action_for(press(KeyCode::PageDown)),
            Some(Action::ScrollDown)
        );
        assert_eq!(action_for(press(KeyCode::PageUp)), Some(Action::ScrollUp));
    }

    #[test]
    fn space_selects() {
        assert_eq!(action_for(press(KeyCode::Char(' '))), Some(Action::Select));
    }

    #[test]
    fn digits_focus_numbered_panels() {
        assert_eq!(
            action_for(press(KeyCode::Char('1'))),
            Some(Action::FocusPanel(0))
        );
        assert_eq!(
            action_for(press(KeyCode::Char('9'))),
            Some(Action::FocusPanel(8))
        );
        assert_eq!(action_for(press(KeyCode::Char('0'))), None);
    }

    #[test]
    fn control_d_scrolls_while_plain_d_deletes() {
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        assert_eq!(action_for(ctrl('d')), Some(Action::HalfPageDown));
        assert_eq!(action_for(ctrl('u')), Some(Action::HalfPageUp));
        assert_eq!(action_for(ctrl('j')), Some(Action::FocusDown));
        assert_eq!(action_for(press(KeyCode::Char('d'))), Some(Action::Delete));
    }

    #[test]
    fn enter_opens_e_edits_and_d_deletes() {
        assert_eq!(action_for(press(KeyCode::Enter)), Some(Action::Open));
        assert_eq!(action_for(press(KeyCode::Char('e'))), Some(Action::Edit));
    }

    #[test]
    fn a_adds_a_project() {
        assert_eq!(action_for(press(KeyCode::Char('a'))), Some(Action::Add));
        assert_eq!(action_for(press(KeyCode::Char('i'))), Some(Action::Insert));
        let ctrl = |c| KeyEvent::new(KeyCode::Char(c), KeyModifiers::CONTROL);
        assert_eq!(action_for(ctrl('h')), Some(Action::FocusLeft));
        assert_eq!(action_for(ctrl('l')), Some(Action::FocusRight));
        assert_eq!(action_for(ctrl('j')), Some(Action::FocusDown));
        assert_eq!(action_for(ctrl('k')), Some(Action::FocusUp));
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(text_action_for(ctrl_c), Some(Action::StopInsert));
        assert_eq!(action_for(press(KeyCode::Char(':'))), Some(Action::Command));
        let ctrl_s = KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL);
        assert_eq!(action_for(ctrl_s), Some(Action::Save));
        assert_eq!(text_action_for(ctrl_s), Some(Action::Save));
    }

    #[test]
    fn text_mode_types_letters_and_altgr_characters() {
        let typed = |c| Some(Action::Text(TextEdit::Insert(c)));
        assert_eq!(text_action_for(press(KeyCode::Char('q'))), typed('q'));
        let shift = KeyEvent::new(KeyCode::Char('Z'), KeyModifiers::SHIFT);
        assert_eq!(text_action_for(shift), typed('Z'));
        let altgr = KeyEvent::new(
            KeyCode::Char('@'),
            KeyModifiers::CONTROL | KeyModifiers::ALT,
        );
        assert_eq!(text_action_for(altgr), typed('@'));
        let ctrl = KeyEvent::new(KeyCode::Char('d'), KeyModifiers::CONTROL);
        assert_eq!(text_action_for(ctrl), None);
        assert_eq!(text_action_for(press(KeyCode::Enter)), Some(Action::Open));
        assert_eq!(text_action_for(press(KeyCode::Esc)), Some(Action::Back));
        assert_eq!(text_action_for(press(KeyCode::Tab)), Some(Action::Complete));
        assert_eq!(text_action_for(press(KeyCode::Down)), Some(Action::Next));
        assert_eq!(text_action_for(press(KeyCode::Up)), Some(Action::Previous));
        assert_eq!(
            text_action_for(press(KeyCode::Backspace)),
            Some(Action::Text(TextEdit::DeleteBefore))
        );
    }

    #[test]
    fn key_releases_are_ignored() {
        let release = KeyEvent::new_with_kind_and_state(
            KeyCode::Char('q'),
            KeyModifiers::NONE,
            KeyEventKind::Release,
            KeyEventState::NONE,
        );
        assert_eq!(action_for(release), None);
    }
}
