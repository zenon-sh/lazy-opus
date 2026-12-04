//! Ticket statuses: the fixed workflow of basic tickets, the defaults given
//! to a Jira workflow, and the status each Git step moves a ticket to.

use crate::config::{GitTransitions, Project, Status, StatusCategory, Statuses};

/// Colors offered for a status, in the order `h`/`l` goes through them.
pub const PALETTE: &[&str] = &[
    "gray", "yellow", "blue", "green", "red", "magenta", "cyan", "white",
];

/// French name of a palette color; other colors (`#rrggbb`) as written.
pub fn color_name(color: &str) -> &str {
    match color {
        "gray" => "gris",
        "yellow" => "jaune",
        "blue" => "bleu",
        "green" => "vert",
        "red" => "rouge",
        "magenta" => "magenta",
        "cyan" => "cyan",
        "white" => "blanc",
        other => other,
    }
}

/// The color after (`step` = 1) or before (-1) `color` in the palette.
pub fn next_color(color: &str, step: isize) -> &'static str {
    let len = PALETTE.len() as isize;
    let index = PALETTE
        .iter()
        .position(|&c| c == color)
        .map_or(if step > 0 { -1 } else { 0 }, |i| i as isize);
    PALETTE[(index + step).rem_euclid(len) as usize]
}

/// A status as Jira (or the basic workflow) defines it, before it gets an
/// icon and a color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkflowStatus {
    pub id: String,
    pub name: String,
    pub category: StatusCategory,
}

/// Whether the name says the status is a review (`Code Review`, `En revue`).
pub fn is_review(name: &str) -> bool {
    let name = name.to_lowercase();
    name.contains("review") || name.contains("revue")
}

/// Whether the name says the status is off the normal path.
pub fn looks_off_path(name: &str) -> bool {
    const WORDS: &[&str] = &[
        "block", "bloqu", "pause", "hold", "attente", "cancel", "annul", "reject", "rejet",
        "abandon", "won't", "wontfix",
    ];
    let name = name.to_lowercase();
    WORDS.iter().any(|word| name.contains(word))
}

/// Icon and color proposed for a status.
pub fn default_look(
    name: &str,
    category: StatusCategory,
    off_path: bool,
) -> (&'static str, &'static str) {
    match category {
        _ if off_path => ("⊘", "red"),
        StatusCategory::Todo => ("○", "gray"),
        StatusCategory::InProgress if is_review(name) => ("◑", "blue"),
        StatusCategory::InProgress => ("◐", "yellow"),
        StatusCategory::Done => ("●", "green"),
    }
}

/// A status with its proposed look; off the path when its name says so.
pub fn with_defaults(found: WorkflowStatus) -> Status {
    let off_path = looks_off_path(&found.name);
    let (icon, color) = default_look(&found.name, found.category, off_path);
    Status {
        id: found.id,
        name: found.name,
        category: found.category,
        icon: icon.into(),
        color: color.into(),
        off_path,
    }
}

/// The fixed workflow of basic tickets.
pub fn basic_workflow() -> Vec<Status> {
    let status = |id: &str, name: &str, category| {
        with_defaults(WorkflowStatus {
            id: id.into(),
            name: name.into(),
            category,
        })
    };
    vec![
        status("todo", "À faire", StatusCategory::Todo),
        status("in_progress", "En cours", StatusCategory::InProgress),
        status("review", "En revue", StatusCategory::InProgress),
        status("done", "Terminé", StatusCategory::Done),
        status("blocked", "Bloqué", StatusCategory::InProgress),
        status("cancelled", "Annulé", StatusCategory::Done),
    ]
}

/// A Jira workflow with the proposed looks, in the order of its categories.
pub fn from_jira(found: Vec<WorkflowStatus>) -> Vec<Status> {
    let mut list: Vec<Status> = found.into_iter().map(with_defaults).collect();
    list.sort_by_key(|s| match s.category {
        StatusCategory::Todo => 0,
        StatusCategory::InProgress => 1,
        StatusCategory::Done => 2,
    });
    sort(&mut list);
    list
}

/// Statuses on the normal path first, the others set apart at the end;
/// each group keeps its order.
pub fn sort(list: &mut [Status]) {
    list.sort_by_key(|s| s.off_path);
}

/// A newly read workflow, keeping the look already chosen for the statuses
/// that are still there.
pub fn merge(new: Vec<Status>, old: &[Status]) -> Vec<Status> {
    let mut list: Vec<Status> = new
        .into_iter()
        .map(|status| match old.iter().find(|o| o.id == status.id) {
            Some(old) => Status {
                icon: old.icon.clone(),
                color: old.color.clone(),
                off_path: old.off_path,
                ..status
            },
            None => status,
        })
        .collect();
    sort(&mut list);
    list
}

/// The proposed mapping: branch created → first "in progress" status,
/// ready for review → a review status, merged → first "done" status.
pub fn default_transitions(list: &[Status]) -> GitTransitions {
    let on_path = || list.iter().filter(|s| !s.off_path);
    let in_progress = || on_path().filter(|s| s.category == StatusCategory::InProgress);
    let id = |s: &Status| s.id.clone();
    GitTransitions {
        branch_created: in_progress()
            .find(|s| !is_review(&s.name))
            .or_else(|| in_progress().next())
            .map(id),
        review_ready: in_progress().find(|s| is_review(&s.name)).map(id),
        merged: on_path()
            .find(|s| s.category == StatusCategory::Done)
            .map(id),
    }
}

/// `transitions` once the workflow became `list`: a step aiming at a status
/// that is gone gets its proposed status again.
pub fn keep_transitions(transitions: &GitTransitions, list: &[Status]) -> GitTransitions {
    let proposed = default_transitions(list);
    let keep = |current: &Option<String>, proposed: Option<String>| match current {
        Some(id) if !list.iter().any(|s| &s.id == id) => proposed,
        current => current.clone(),
    };
    GitTransitions {
        branch_created: keep(&transitions.branch_created, proposed.branch_created),
        review_ready: keep(&transitions.review_ready, proposed.review_ready),
        merged: keep(&transitions.merged, proposed.merged),
    }
}

/// The statuses of a basic workflow, with the proposed mapping.
pub fn basic() -> Statuses {
    let list = basic_workflow();
    Statuses {
        transitions: default_transitions(&list),
        list,
    }
}

/// A project's statuses as used: a project with basic tickets only and no
/// saved workflow follows the basic workflow.
pub fn effective(project: &Project) -> Statuses {
    if project.statuses.list.is_empty() && project.tickets.jira.is_none() {
        basic()
    } else {
        project.statuses.clone()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn found(id: &str, name: &str, category: StatusCategory) -> WorkflowStatus {
        WorkflowStatus {
            id: id.into(),
            name: name.into(),
            category,
        }
    }

    fn ids(list: &[Status]) -> Vec<&str> {
        list.iter().map(|s| s.id.as_str()).collect()
    }

    fn jira() -> Vec<Status> {
        from_jira(vec![
            found("10", "Done", StatusCategory::Done),
            found("3", "In Progress", StatusCategory::InProgress),
            found("1", "To Do", StatusCategory::Todo),
            found("4", "Blocked", StatusCategory::InProgress),
            found("5", "Code Review", StatusCategory::InProgress),
            found("11", "Cancelled", StatusCategory::Done),
        ])
    }

    #[test]
    fn a_jira_workflow_is_ordered_with_off_path_statuses_apart() {
        let list = jira();
        assert_eq!(ids(&list), ["1", "3", "5", "10", "4", "11"]);
        let looks: Vec<(&str, &str, bool)> = list
            .iter()
            .map(|s| (s.icon.as_str(), s.color.as_str(), s.off_path))
            .collect();
        assert_eq!(
            looks,
            [
                ("○", "gray", false),
                ("◐", "yellow", false),
                ("◑", "blue", false),
                ("●", "green", false),
                ("⊘", "red", true),
                ("⊘", "red", true),
            ]
        );
    }

    #[test]
    fn git_steps_get_their_proposed_statuses() {
        assert_eq!(
            default_transitions(&jira()),
            GitTransitions {
                branch_created: Some("3".into()),
                review_ready: Some("5".into()),
                merged: Some("10".into()),
            }
        );
        let basic = basic();
        assert_eq!(
            basic.transitions,
            GitTransitions {
                branch_created: Some("in_progress".into()),
                review_ready: Some("review".into()),
                merged: Some("done".into()),
            }
        );
        // No review status: that step is disabled.
        let list = from_jira(vec![
            found("1", "To Do", StatusCategory::Todo),
            found("3", "Doing", StatusCategory::InProgress),
        ]);
        let transitions = default_transitions(&list);
        assert_eq!(transitions.review_ready, None);
        assert_eq!(transitions.merged, None);
    }

    #[test]
    fn a_new_reading_keeps_the_chosen_looks_and_valid_steps() {
        let mut old = jira();
        old[1].icon = "▶".into();
        old[1].color = "cyan".into();
        old[0].off_path = true;
        let new = from_jira(vec![
            found("1", "To Do", StatusCategory::Todo),
            found("3", "In Progress", StatusCategory::InProgress),
            found("12", "Shipped", StatusCategory::Done),
        ]);
        let list = merge(new, &old);
        assert_eq!(ids(&list), ["3", "12", "1"]);
        assert_eq!(
            (list[0].icon.as_str(), list[0].color.as_str()),
            ("▶", "cyan")
        );
        assert!(list[2].off_path);

        let transitions = GitTransitions {
            branch_created: Some("3".into()),
            review_ready: None,
            merged: Some("10".into()),
        };
        assert_eq!(
            keep_transitions(&transitions, &list),
            GitTransitions {
                branch_created: Some("3".into()),
                review_ready: None,
                merged: Some("12".into()),
            }
        );
    }

    #[test]
    fn colors_cycle_through_the_palette() {
        assert_eq!(next_color("gray", 1), "yellow");
        assert_eq!(next_color("gray", -1), "white");
        assert_eq!(next_color("white", 1), "gray");
        assert_eq!(next_color("#ff0000", 1), "gray");
        assert_eq!(next_color("#ff0000", -1), "white");
        assert_eq!(color_name("yellow"), "jaune");
        assert_eq!(color_name("#ff0000"), "#ff0000");
    }

    #[test]
    fn off_path_names_are_recognized() {
        assert!(looks_off_path("Blocked"));
        assert!(looks_off_path("En pause"));
        assert!(looks_off_path("Annulé"));
        assert!(looks_off_path("Won't Do"));
        assert!(!looks_off_path("In Progress"));
    }
}
