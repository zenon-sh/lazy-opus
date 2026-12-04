//! Confirmation popups. The bottom bar shows `Entrée confirmer · Échap annuler`.

use ratatui::Frame;
use ratatui::style::{Color, Stylize};
use ratatui::text::Line;
use ratatui::widgets::{Paragraph, Wrap};

use super::popup;
use crate::app::Modal;

/// Preferred text width; the popup grows with the screen.
const TEXT_WIDTH: u16 = 60;

pub fn render(frame: &mut Frame, modal: &Modal) {
    let (title, lines) = match modal {
        Modal::DeleteProject { name, .. } => (
            "Supprimer le projet",
            vec![
                Line::from(format!("Retirer « {name} » de la configuration ?")).bold(),
                Line::default(),
                Line::from("Le dépôt, l'hébergement Git et Jira ne sont pas modifiés.").dim(),
            ],
        ),
        Modal::DeleteSecrets {
            project_name,
            secrets,
            shared,
        } => {
            let mut lines = vec![
                Line::from(format!(
                    "Supprimer aussi les jetons de « {project_name} » du gestionnaire d'identification ?"
                ))
                .bold(),
                Line::default(),
            ];
            lines.extend(secrets.iter().map(|s| Line::from(format!("  • {}", s.0))));
            if !shared.is_empty() {
                lines.push(Line::default());
                lines.push(Line::from("Conservés, car utilisés par un autre projet :").dim());
                lines.extend(
                    shared
                        .iter()
                        .map(|s| Line::from(format!("  • {}", s.0)).dim()),
                );
            }
            ("Supprimer les jetons", lines)
        }
        Modal::DiscardChanges { name, .. } => (
            "Modifications non enregistrées",
            vec![
                Line::from(format!("Abandonner les modifications de « {name} » ?")).bold(),
                Line::default(),
                Line::from("Échap revient au projet ; :w l'enregistre.").dim(),
            ],
        ),
        Modal::SaveDespiteFailure { message, .. } => (
            "Test de connexion échoué",
            vec![
                Line::from(message.as_str()),
                Line::default(),
                Line::from("Enregistrer quand même ?").bold(),
                Line::from("Échap revient au champ pour corriger.").dim(),
            ],
        ),
    };
    let width = popup::width(frame.area(), TEXT_WIDTH);
    let text_width = usize::from(width.saturating_sub(6)).max(1);
    // Word wrapping may need a line more than this character count.
    let wrapped: usize = lines
        .iter()
        .map(|line| line.width().div_ceil(text_width).max(1))
        .sum();
    let inner = popup::frame(frame, title, Color::Yellow, width, wrapped as u16 + 1);
    frame.render_widget(Paragraph::new(lines).wrap(Wrap { trim: false }), inner);
}
