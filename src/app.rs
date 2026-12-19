//! Application state for the interactive configuration picker.

use crate::config::{ConfigPreview, DiscoveredConfig};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerAction {
    Continue,
    Cancel,
    Launch(ConfigPreview),
}

/// Picker state is independent of the terminal so navigation and search can be
/// tested without a TTY.
#[derive(Debug)]
pub struct Picker {
    entries: Vec<DiscoveredConfig>,
    selected: usize,
    query: String,
    searching: bool,
    message: Option<String>,
}

impl Picker {
    pub fn new(entries: Vec<DiscoveredConfig>) -> Self {
        Self {
            entries,
            selected: 0,
            query: String::new(),
            searching: false,
            message: None,
        }
    }

    pub fn entries(&self) -> &[DiscoveredConfig] {
        &self.entries
    }

    pub fn visible_indices(&self) -> Vec<usize> {
        self.entries
            .iter()
            .enumerate()
            .filter(|(_, entry)| self.matches(entry))
            .map(|(index, _)| index)
            .collect()
    }

    pub fn selected_entry(&self) -> Option<&DiscoveredConfig> {
        self.visible_indices()
            .get(self.selected)
            .and_then(|index| self.entries.get(*index))
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn searching(&self) -> bool {
        self.searching
    }

    pub fn message(&self) -> Option<&str> {
        self.message.as_deref()
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> PickerAction {
        if !matches!(key.kind, KeyEventKind::Press | KeyEventKind::Repeat) {
            return PickerAction::Continue;
        }
        if key.code == KeyCode::Char('c') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return PickerAction::Cancel;
        }
        if self.searching {
            return self.handle_search_key(key);
        }
        match key.code {
            KeyCode::Char('q') if !key.modifiers.contains(KeyModifiers::CONTROL) => {
                PickerAction::Cancel
            }
            KeyCode::Esc => PickerAction::Cancel,
            KeyCode::Char('/') => {
                self.searching = true;
                self.message = None;
                PickerAction::Continue
            }
            KeyCode::Up => {
                self.move_selection(-1);
                PickerAction::Continue
            }
            KeyCode::Down => {
                self.move_selection(1);
                PickerAction::Continue
            }
            KeyCode::Enter => self.launch_selection(),
            _ => PickerAction::Continue,
        }
    }

    fn handle_search_key(&mut self, key: KeyEvent) -> PickerAction {
        match key.code {
            KeyCode::Esc | KeyCode::Enter => {
                self.searching = false;
                self.message = None;
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.reset_selection();
            }
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::Char(character)
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.query.push(character);
                self.reset_selection();
            }
            _ => {}
        }
        PickerAction::Continue
    }

    fn launch_selection(&mut self) -> PickerAction {
        match self.selected_entry() {
            Some(DiscoveredConfig::Valid(preview)) => PickerAction::Launch(preview.clone()),
            Some(DiscoveredConfig::Invalid { .. }) => {
                self.message = Some("the selected configuration is invalid".to_owned());
                PickerAction::Continue
            }
            None => {
                self.message = Some("no configuration selected".to_owned());
                PickerAction::Continue
            }
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let length = self.visible_indices().len();
        if length == 0 {
            self.selected = 0;
            return;
        }
        self.selected = if delta < 0 {
            self.selected.saturating_sub(1)
        } else {
            (self.selected + 1).min(length - 1)
        };
        self.message = None;
    }

    fn reset_selection(&mut self) {
        self.selected = 0;
        self.message = None;
    }

    fn matches(&self, entry: &DiscoveredConfig) -> bool {
        if self.query.is_empty() {
            return true;
        }
        let query = self.query.to_lowercase();
        let mut text = entry.path().to_string_lossy().to_lowercase();
        if let Some(preview) = entry.preview() {
            text.push_str(&preview.host.clone().unwrap_or_default().to_lowercase());
            text.push_str(&preview.port.clone().unwrap_or_default().to_lowercase());
            for model in &preview.models {
                text.push_str(&model.model.to_lowercase());
                text.push_str(&model.alias.clone().unwrap_or_default().to_lowercase());
            }
        }
        text.contains(&query)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ConfigPreview, ModelPreview};
    use std::path::PathBuf;

    fn valid(path: &str, model: &str) -> DiscoveredConfig {
        DiscoveredConfig::Valid(ConfigPreview {
            path: PathBuf::from(path),
            host: Some("127.0.0.1".to_owned()),
            port: Some("8080".to_owned()),
            models: vec![ModelPreview {
                model: model.to_owned(),
                alias: None,
                context: Some("8192".to_owned()),
                quantization: Some("fp16".to_owned()),
                devices: Some("0".to_owned()),
            }],
        })
    }

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn arrows_search_and_enter_select_the_visible_entry() {
        let mut picker = Picker::new(vec![
            valid("basalt_config.alpha.json", "alpha.basalt"),
            valid("basalt_config.beta.json", "beta.basalt"),
        ]);
        assert_eq!(
            picker.handle_key(key(KeyCode::Down)),
            PickerAction::Continue
        );
        assert_eq!(picker.selected(), 1);
        picker.handle_key(key(KeyCode::Char('/')));
        for character in "beta".chars() {
            picker.handle_key(key(KeyCode::Char(character)));
        }
        assert_eq!(picker.visible_indices().len(), 1);
        assert_eq!(picker.selected(), 0);
        picker.handle_key(key(KeyCode::Enter));
        assert!(!picker.searching());
        let PickerAction::Launch(preview) = picker.handle_key(key(KeyCode::Enter)) else {
            panic!("expected launch");
        };
        assert_eq!(preview.path, PathBuf::from("basalt_config.beta.json"));
    }

    #[test]
    fn q_and_ctrl_c_cancel_without_launching() {
        let mut picker = Picker::new(vec![valid("config.json", "model.basalt")]);
        assert_eq!(
            picker.handle_key(key(KeyCode::Char('q'))),
            PickerAction::Cancel
        );
        let control_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(picker.handle_key(control_c), PickerAction::Cancel);
    }

    #[test]
    fn invalid_entries_cannot_be_launched() {
        let mut picker = Picker::new(vec![DiscoveredConfig::Invalid {
            path: PathBuf::from("bad.json"),
            error: "bad JSON".to_owned(),
        }]);
        assert_eq!(
            picker.handle_key(key(KeyCode::Enter)),
            PickerAction::Continue
        );
        assert!(picker.message().is_some());
    }
}
