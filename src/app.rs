//! Application state for the interactive configuration picker.

use crate::config::{ConfigPreview, DiscoveredConfig};
use crate::validate::{FileRevision, ValidationStatus};
use crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickerAction {
    Continue,
    Cancel,
    Launch(ConfigPreview),
    Edit(PathBuf),
}

/// The validation verdict recorded for one file revision. Results are keyed
/// by path and revision so a stale background result can be discarded.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ValidationRecord {
    pub revision: FileRevision,
    pub status: ValidationStatus,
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
    validations: HashMap<PathBuf, ValidationRecord>,
    preview_scroll: usize,
}

impl Picker {
    pub fn new(entries: Vec<DiscoveredConfig>) -> Self {
        Self {
            entries,
            selected: 0,
            query: String::new(),
            searching: false,
            message: None,
            validations: HashMap::new(),
            preview_scroll: 0,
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

    pub fn set_message(&mut self, message: impl Into<String>) {
        self.message = Some(message.into());
    }

    /// Starts tracking a validation for `path` at `revision`, returning
    /// whether a new background validation is needed. A definitive verdict
    /// (`Valid` or `Invalid`) for the same content is reused instead of
    /// re-validating an unchanged file, and a validation already in flight
    /// for the same revision is not duplicated. `Unavailable` is retried:
    /// it records no verdict, so the validator may work now. Starting a
    /// validation for a new revision replaces any earlier verdict, which is
    /// what makes results for superseded revisions stale.
    pub fn begin_validation(&mut self, path: PathBuf, revision: FileRevision) -> bool {
        if let Some(record) = self.validations.get(&path)
            && record.revision == revision
            && matches!(
                record.status,
                ValidationStatus::Pending | ValidationStatus::Valid | ValidationStatus::Invalid(_)
            )
        {
            return false;
        }
        self.validations.insert(
            path,
            ValidationRecord {
                revision,
                status: ValidationStatus::Pending,
            },
        );
        true
    }

    /// Applies a background result only when it is still the pending verdict
    /// for the same path and revision. Returns whether it was applied.
    pub fn complete_validation(
        &mut self,
        path: PathBuf,
        revision: FileRevision,
        status: ValidationStatus,
    ) -> bool {
        let Some(record) = self.validations.get_mut(&path) else {
            return false;
        };
        if record.revision != revision || record.status != ValidationStatus::Pending {
            return false;
        }
        record.status = status;
        true
    }

    /// Records that validation cannot produce a verdict for `path` (missing
    /// file, spawn failure, ...). Launch stays allowed when the local parse
    /// succeeds, matching the unavailable verdict.
    pub fn mark_validation_unavailable(&mut self, path: PathBuf) {
        self.validations.insert(
            path,
            ValidationRecord {
                revision: FileRevision {
                    modified: None,
                    len: 0,
                    content_hash: 0,
                },
                status: ValidationStatus::Unavailable,
            },
        );
    }

    pub fn validation(&self, path: &Path) -> Option<&ValidationStatus> {
        self.validations.get(path).map(|record| &record.status)
    }

    pub fn selected_validation(&self) -> Option<&ValidationStatus> {
        self.selected_entry()
            .and_then(|entry| self.validation(entry.path()))
    }

    pub fn preview_scroll(&self) -> usize {
        self.preview_scroll
    }

    /// Replaces the discovered entries after an edit, preserving the query
    /// and the selection by path when the selected file still exists. When
    /// the selected file disappeared, the selection falls back to the first
    /// visible entry and a message says it was deleted.
    pub fn replace_entries(&mut self, entries: Vec<DiscoveredConfig>) {
        let selected_path = self
            .selected_entry()
            .map(|entry| entry.path().to_path_buf());
        self.entries = entries;
        self.searching = false;
        self.preview_scroll = 0;
        self.validations
            .retain(|path, _| self.entries.iter().any(|entry| entry.path() == path));
        let mut deleted = false;
        if let Some(path) = selected_path {
            match self
                .visible_indices()
                .into_iter()
                .position(|index| self.entries[index].path() == path)
            {
                Some(position) => self.selected = position,
                None => {
                    self.selected = 0;
                    deleted = !self.entries.iter().any(|entry| entry.path() == path);
                }
            }
        } else {
            self.selected = 0;
        }
        self.message = if deleted {
            Some("configuration was deleted".to_owned())
        } else {
            None
        };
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
            KeyCode::Char('e')
                if !key
                    .modifiers
                    .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
            {
                self.edit_selection()
            }
            KeyCode::PageDown => {
                self.preview_scroll = self.preview_scroll.saturating_add(5);
                PickerAction::Continue
            }
            KeyCode::PageUp => {
                self.preview_scroll = self.preview_scroll.saturating_sub(5);
                PickerAction::Continue
            }
            KeyCode::Home => {
                self.preview_scroll = 0;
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

    fn edit_selection(&mut self) -> PickerAction {
        match self.selected_entry() {
            Some(entry) => PickerAction::Edit(entry.path().to_path_buf()),
            None => {
                self.message = Some("no configuration selected".to_owned());
                PickerAction::Continue
            }
        }
    }

    fn launch_selection(&mut self) -> PickerAction {
        match self.selected_entry() {
            Some(DiscoveredConfig::Valid(preview)) => {
                if let Some(status) = self.selected_validation()
                    && status.blocks_launch()
                {
                    self.message = Some(match status {
                        ValidationStatus::Pending => "validating configuration…".to_owned(),
                        ValidationStatus::Invalid(_) => {
                            "configuration has validation errors".to_owned()
                        }
                        _ => unreachable!("only pending and invalid block launch"),
                    });
                    return PickerAction::Continue;
                }
                PickerAction::Launch(preview.clone())
            }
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
        self.preview_scroll = 0;
        self.message = None;
    }

    fn reset_selection(&mut self) {
        self.selected = 0;
        self.preview_scroll = 0;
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
                if let Some(base) = &model.base {
                    text.push_str(&base.to_lowercase());
                    text.push_str("adapter");
                }
                if !model.adapters.is_empty() {
                    text.push_str("adapter");
                    for adapter in &model.adapters {
                        text.push_str(&adapter.to_lowercase());
                    }
                }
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
            listen_fd: None,
            models: vec![ModelPreview {
                model: model.to_owned(),
                base: None,
                adapters: Vec::new(),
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

    fn revision(len: u64) -> FileRevision {
        FileRevision {
            modified: None,
            len,
            content_hash: len,
        }
    }

    #[test]
    fn e_edits_valid_and_invalid_selections() {
        let mut picker = Picker::new(vec![
            valid("basalt_config.alpha.json", "alpha.basalt"),
            DiscoveredConfig::Invalid {
                path: PathBuf::from("bad.json"),
                error: "bad JSON".to_owned(),
            },
        ]);
        assert_eq!(
            picker.handle_key(key(KeyCode::Char('e'))),
            PickerAction::Edit(PathBuf::from("basalt_config.alpha.json"))
        );
        picker.handle_key(key(KeyCode::Down));
        assert_eq!(
            picker.handle_key(key(KeyCode::Char('e'))),
            PickerAction::Edit(PathBuf::from("bad.json"))
        );
        let control_e = KeyEvent::new(KeyCode::Char('e'), KeyModifiers::CONTROL);
        assert_eq!(picker.handle_key(control_e), PickerAction::Continue);
    }

    #[test]
    fn e_is_literal_during_search() {
        let mut picker = Picker::new(vec![valid("basalt_config.eel.json", "eel.basalt")]);
        picker.handle_key(key(KeyCode::Char('/')));
        assert_eq!(
            picker.handle_key(key(KeyCode::Char('e'))),
            PickerAction::Continue
        );
        assert!(picker.searching());
        assert_eq!(picker.query(), "e");
    }

    #[test]
    fn pending_and_invalid_validation_block_launch_but_valid_and_unavailable_allow_it() {
        let path = PathBuf::from("basalt_config.alpha.json");
        let mut picker = Picker::new(vec![valid("basalt_config.alpha.json", "alpha.basalt")]);
        picker.begin_validation(path.clone(), revision(1));
        assert_eq!(
            picker.handle_key(key(KeyCode::Enter)),
            PickerAction::Continue
        );
        assert!(picker.complete_validation(
            path.clone(),
            revision(1),
            ValidationStatus::Invalid(vec![])
        ));
        assert_eq!(
            picker.handle_key(key(KeyCode::Enter)),
            PickerAction::Continue
        );
        // A second verdict for a completed revision is stale.
        assert!(!picker.complete_validation(path.clone(), revision(1), ValidationStatus::Valid));
        picker.begin_validation(path.clone(), revision(2));
        assert!(picker.complete_validation(
            path.clone(),
            revision(2),
            ValidationStatus::Unavailable
        ));
        assert!(matches!(
            picker.handle_key(key(KeyCode::Enter)),
            PickerAction::Launch(_)
        ));
    }

    #[test]
    fn begin_validation_reuses_definitive_verdicts_for_unchanged_content() {
        let path = PathBuf::from("a.json");
        let mut picker = Picker::new(vec![valid("a.json", "a.basalt")]);
        assert!(picker.begin_validation(path.clone(), revision(1)));
        // Already in flight for this revision: do not duplicate.
        assert!(!picker.begin_validation(path.clone(), revision(1)));
        assert!(picker.complete_validation(path.clone(), revision(1), ValidationStatus::Valid));
        // Unchanged content reuses the definitive verdict.
        assert!(!picker.begin_validation(path.clone(), revision(1)));
        assert_eq!(picker.selected_validation(), Some(&ValidationStatus::Valid));
        // Changed content (different hash) revalidates.
        assert!(picker.begin_validation(path.clone(), revision(2)));
        assert_eq!(
            picker.selected_validation(),
            Some(&ValidationStatus::Pending)
        );
        assert!(picker.complete_validation(
            path.clone(),
            revision(2),
            ValidationStatus::Invalid(vec![])
        ));
        assert!(!picker.begin_validation(path.clone(), revision(2)));
    }

    #[test]
    fn begin_validation_retries_unavailable_verdicts() {
        let path = PathBuf::from("a.json");
        let mut picker = Picker::new(vec![valid("a.json", "a.basalt")]);
        picker.begin_validation(path.clone(), revision(1));
        assert!(picker.complete_validation(
            path.clone(),
            revision(1),
            ValidationStatus::Unavailable
        ));
        // Unavailable is not a verdict: the next edit retries.
        assert!(picker.begin_validation(path.clone(), revision(1)));
        assert_eq!(
            picker.selected_validation(),
            Some(&ValidationStatus::Pending)
        );
    }

    #[test]
    fn stale_validation_results_are_discarded() {
        let path = PathBuf::from("a.json");
        let mut picker = Picker::new(vec![valid("a.json", "a.basalt")]);
        picker.begin_validation(path.clone(), revision(1));
        picker.begin_validation(path.clone(), revision(2));
        assert!(!picker.complete_validation(path.clone(), revision(1), ValidationStatus::Valid));
        assert_eq!(
            picker.selected_validation(),
            Some(&ValidationStatus::Pending)
        );
        assert!(picker.complete_validation(path.clone(), revision(2), ValidationStatus::Valid));
        assert_eq!(picker.selected_validation(), Some(&ValidationStatus::Valid));
    }

    #[test]
    fn replace_entries_preserves_selection_and_filter() {
        let mut picker = Picker::new(vec![
            valid("basalt_config.alpha.json", "alpha.basalt"),
            valid("basalt_config.beta.json", "beta.basalt"),
        ]);
        picker.handle_key(key(KeyCode::Char('/')));
        for character in "beta".chars() {
            picker.handle_key(key(KeyCode::Char(character)));
        }
        picker.handle_key(key(KeyCode::Enter)); // apply filter
        assert_eq!(
            picker.selected_entry().unwrap().path().to_str(),
            Some("basalt_config.beta.json")
        );
        picker.replace_entries(vec![
            valid("basalt_config.alpha.json", "alpha.basalt"),
            valid("basalt_config.beta.json", "beta.basalt"),
        ]);
        assert_eq!(picker.query(), "beta");
        assert_eq!(
            picker.selected_entry().unwrap().path().to_str(),
            Some("basalt_config.beta.json")
        );
        // Deleting the selected file (with the filter cleared) falls back
        // to the first visible entry.
        picker.handle_key(key(KeyCode::Char('/')));
        for _ in 0..4 {
            picker.handle_key(key(KeyCode::Backspace));
        }
        picker.handle_key(key(KeyCode::Enter));
        picker.handle_key(key(KeyCode::Down));
        assert_eq!(
            picker.selected_entry().unwrap().path().to_str(),
            Some("basalt_config.beta.json")
        );
        picker.replace_entries(vec![valid("basalt_config.alpha.json", "alpha.basalt")]);
        assert_eq!(
            picker.selected_entry().unwrap().path().to_str(),
            Some("basalt_config.alpha.json")
        );
        assert!(picker.message().is_some_and(|m| m.contains("deleted")));
    }

    #[test]
    fn page_keys_scroll_the_preview() {
        let mut picker = Picker::new(vec![valid("a.json", "a.basalt")]);
        picker.handle_key(key(KeyCode::PageDown));
        assert_eq!(picker.preview_scroll(), 5);
        picker.handle_key(key(KeyCode::PageUp));
        assert_eq!(picker.preview_scroll(), 0);
        picker.handle_key(key(KeyCode::PageDown));
        picker.handle_key(key(KeyCode::Home));
        assert_eq!(picker.preview_scroll(), 0);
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

    #[test]
    fn search_matches_adapter_keyword_base_and_path() {
        let adapter_entry = DiscoveredConfig::Valid(ConfigPreview {
            path: PathBuf::from("basalt_config.custom.json"),
            host: Some("127.0.0.1".to_owned()),
            port: Some("8080".to_owned()),
            listen_fd: None,
            models: vec![ModelPreview {
                model: "Qwen4".to_owned(),
                base: Some("Qwen4".to_owned()),
                adapters: vec![
                    "loras/pi/adapter_model.safetensors".to_owned(),
                    "loras/hermes/second.gguf".to_owned(),
                ],
                alias: Some("Qwen4-pi".to_owned()),
                context: Some("8192".to_owned()),
                quantization: Some("fp16".to_owned()),
                devices: Some("0".to_owned()),
            }],
        });
        let model_with_adapter = DiscoveredConfig::Valid(ConfigPreview {
            path: PathBuf::from("basalt_config.attached.json"),
            host: Some("127.0.0.1".to_owned()),
            port: Some("8080".to_owned()),
            listen_fd: None,
            models: vec![ModelPreview {
                model: "attached.basalt".to_owned(),
                base: None,
                adapters: vec!["loras/attached.gguf".to_owned()],
                alias: None,
                context: Some("8192".to_owned()),
                quantization: Some("fp16".to_owned()),
                devices: Some("0".to_owned()),
            }],
        });
        let other = valid("basalt_config.plain.json", "plain.basalt");
        for term in ["qwen4", "adapter_model", "second.gguf"] {
            let mut picker = Picker::new(vec![
                other.clone(),
                adapter_entry.clone(),
                model_with_adapter.clone(),
            ]);
            picker.handle_key(key(KeyCode::Char('/')));
            for ch in term.chars() {
                picker.handle_key(key(KeyCode::Char(ch)));
            }
            assert_eq!(
                picker.visible_indices(),
                &[1],
                "expected query {term:?} to match only adapter entry"
            );
        }
        let mut picker = Picker::new(vec![
            other.clone(),
            adapter_entry.clone(),
            model_with_adapter.clone(),
        ]);
        picker.handle_key(key(KeyCode::Char('/')));
        for ch in "adapter".chars() {
            picker.handle_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(picker.visible_indices(), &[1, 2]);

        let mut picker = Picker::new(vec![other, adapter_entry, model_with_adapter]);
        picker.handle_key(key(KeyCode::Char('/')));
        for ch in "attached.gguf".chars() {
            picker.handle_key(key(KeyCode::Char(ch)));
        }
        assert_eq!(picker.visible_indices(), &[2]);
    }
}
