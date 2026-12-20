use super::theme;
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};
use unicode_width::UnicodeWidthStr;

pub(super) type Hint = (&'static str, &'static str);

/// Keep key and action together, dropping whole hints on narrow terminals.
pub(super) fn line(width: u16, color: bool, primary: Hint, hints: &[Hint]) -> Line<'static> {
    let bold = Style::default().add_modifier(Modifier::BOLD);
    let orange = theme::ACCENT;
    let (button, key_style) = if color {
        (bold.bg(orange).fg(theme::BG), bold.fg(orange))
    } else {
        (bold.add_modifier(Modifier::REVERSED), bold)
    };
    let (key, action) = primary;
    let width = usize::from(width);
    let mut label = format!(" {key} {action} ");
    if label.width() > width {
        label = format!(" {key} ");
    }
    let mut room = width.saturating_sub(label.width());
    let mut spans = vec![Span::styled(label, button)];
    let gap = match width {
        0..=41 => " ",
        42..=57 => "  ",
        _ => "   ",
    };
    for &(key, action) in hints {
        let needed = gap.len() + key.width() + 1 + action.width();
        if needed <= room {
            spans.extend([
                Span::raw(gap),
                Span::styled(key, key_style),
                Span::raw(format!(" {action}")),
            ]);
            room -= needed;
        }
    }
    Line::from(spans)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hints_fit_as_pairs_with_or_without_color() {
        for color in [true, false] {
            for width in 10..100 {
                let row = line(width, color, ("Enter", "Apply"), &[("Esc", "Close search")]);
                assert!(row.width() <= width as usize);
                assert_eq!(
                    row.to_string().contains("Esc"),
                    row.to_string().contains("Close search")
                );
                if !color {
                    assert!(
                        row.spans
                            .iter()
                            .all(|span| span.style.fg.is_none() && span.style.bg.is_none())
                    );
                }
            }
        }
    }
}
