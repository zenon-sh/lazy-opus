//! A project's configuration, as shown in the main zone.

use std::path::Path;
use std::str::FromStr;

use ratatui::style::{Color, Stylize};
use ratatui::text::{Line, Span};

use crate::config::{Condition, HostingAuth, Platform, Project, Status};
use crate::{specs, statuses};

const LABEL_WIDTH: usize = 26;

/// `config_path` gives the default specs folder.
pub fn lines(project: &Project, config_path: &Path) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    let repo = &project.repository;
    section(&mut lines, "Dépôt");
    field(&mut lines, "Chemin", repo.path.display().to_string());
    field(&mut lines, "Remote", repo.remote.clone());
    field(&mut lines, "Branche de base", repo.base_branch.clone());
    field(&mut lines, "Nom des branches", repo.branch_template.clone());
    field(
        &mut lines,
        "Dossier des worktrees",
        repo.worktree_dir.clone(),
    );

    section(&mut lines, "Specs");
    let dir = specs::dir_of(config_path, project).display().to_string();
    if project.specs_dir.is_some() {
        field(&mut lines, "Dossier", dir);
    } else {
        field_spans(
            &mut lines,
            "Dossier",
            vec![Span::raw(dir), Span::raw("  (par défaut)").dim()],
        );
    }

    let hosting = &project.hosting;
    let (platform, cli) = match hosting.platform {
        Platform::GitHub => ("GitHub", "gh"),
        Platform::GitLab => ("GitLab", "glab"),
    };
    section(&mut lines, "Hébergement Git");
    field(&mut lines, "Plateforme", platform.to_string());
    field(&mut lines, "Hôte", hosting.host.clone());
    field(&mut lines, "Dépôt", hosting.repository.clone());
    let auth = match &hosting.auth {
        HostingAuth::Cli => format!("jeton de la CLI {cli}"),
        HostingAuth::Token { .. } => "jeton enregistré".to_string(),
    };
    field(&mut lines, "Authentification", auth);

    let tickets = &project.tickets;
    section(&mut lines, "Tickets");
    field(
        &mut lines,
        "Tickets basiques",
        format!(
            "clés {}-1, {}-2…",
            tickets.basic_prefix, tickets.basic_prefix
        ),
    );
    match &tickets.jira {
        None => field_dim(&mut lines, "Jira", "non configuré"),
        Some(jira) => {
            field(&mut lines, "Site Jira", jira.site.clone());
            field(&mut lines, "Compte", jira.email.clone());
            field(&mut lines, "Projet Jira", jira.project_key.clone());
            field(&mut lines, "Filtre des tickets", jira.jql.clone());
        }
    }

    statuses(&mut lines, project);
    worktree_prep(&mut lines, project);
    lines
}

/// The Statuts section.
fn statuses(lines: &mut Vec<Line<'static>>, project: &Project) {
    let statuses = &statuses::effective(project);
    section(lines, "Statuts");
    let steps = [
        (
            "Branche ou worktree créé",
            &statuses.transitions.branch_created,
        ),
        ("Prête pour la revue", &statuses.transitions.review_ready),
        ("Mergée", &statuses.transitions.merged),
    ];
    for (label, target) in steps {
        match target {
            None => field_dim(lines, label, "désactivé"),
            Some(id) => match statuses.list.iter().find(|s| &s.id == id) {
                Some(status) => field_spans(lines, label, status_spans(status)),
                None => field(lines, label, format!("statut {id} (inconnu)")),
            },
        }
    }
    if statuses.list.is_empty() {
        field_dim(lines, "Workflow", "aucun statut");
    } else {
        lines.push(Line::default());
        let (on_path, apart): (Vec<&Status>, Vec<&Status>) =
            statuses.list.iter().partition(|s| !s.off_path);
        for status in on_path {
            let mut spans = vec![Span::raw("  ")];
            spans.extend(status_spans(status));
            lines.push(Line::from(spans));
        }
        if !apart.is_empty() {
            lines.push(Line::from(Span::raw("  hors chemin").dim().italic()));
        }
        for status in apart {
            let mut spans = vec![Span::raw("  ")];
            spans.extend(status_spans(status));
            lines.push(Line::from(spans));
        }
    }
}

/// The Préparation des worktrees section.
fn worktree_prep(lines: &mut Vec<Line<'static>>, project: &Project) {
    let prep = &project.worktree_prep;
    section(lines, "Préparation des worktrees");
    match &prep.shell {
        Some(shell) => field(lines, "Shell", shell.clone()),
        None => field_dim(lines, "Shell", "par défaut"),
    }
    if prep.files.is_empty() {
        field_dim(lines, "Fichiers à copier", "aucun");
    } else {
        field(lines, "Fichiers à copier", String::new());
        for file in &prep.files {
            lines.push(Line::from(format!("    {}", file.display())));
        }
    }
    if prep.commands.is_empty() {
        field_dim(lines, "Commandes", "aucune");
    } else {
        field(lines, "Commandes", String::new());
        for (i, command) in prep.commands.iter().enumerate() {
            let condition = match &command.when {
                Condition::Always => "toujours".to_string(),
                Condition::FileChanged { path } => format!("si {} a changé", path.display()),
            };
            lines.push(Line::from(vec![
                Span::raw(format!("    {}. {}", i + 1, command.run)),
                Span::raw(format!("  ({condition})")).dim(),
            ]));
        }
    }
}

pub(super) fn status_spans(status: &Status) -> Vec<Span<'static>> {
    // An unknown color name falls back to the terminal's default color.
    let color = Color::from_str(&status.color).unwrap_or(Color::Reset);
    vec![
        Span::raw(status.icon.clone()).fg(color),
        Span::raw(format!(" {}", status.name)),
    ]
}

pub(super) fn section(lines: &mut Vec<Line<'static>>, title: &'static str) {
    if !lines.is_empty() {
        lines.push(Line::default());
    }
    lines.push(Line::from(title).bold().underlined());
}

fn label(label: &str) -> Span<'static> {
    Span::raw(format!("  {label:<LABEL_WIDTH$}")).dim()
}

pub(super) fn field(lines: &mut Vec<Line<'static>>, name: &str, value: String) {
    lines.push(Line::from(vec![label(name), Span::raw(value)]));
}

fn field_dim(lines: &mut Vec<Line<'static>>, name: &str, value: &'static str) {
    lines.push(Line::from(vec![
        label(name),
        Span::raw(value).dim().italic(),
    ]));
}

fn field_spans(lines: &mut Vec<Line<'static>>, name: &str, value: Vec<Span<'static>>) {
    let mut spans = vec![label(name)];
    spans.extend(value);
    lines.push(Line::from(spans));
}
