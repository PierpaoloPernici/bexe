//! Opening the selected configuration in the system editor.
//!
//! The editor comes from `VISUAL`, then `EDITOR`, then `nano` / `vim` / `vi`
//! on Unix and `notepad` on Windows. No shell is involved: the editor spec
//! is split into a program and arguments, so paths with spaces and editors
//! invoked with flags (e.g. `code --wait`) work unchanged. Terminal
//! suspension is the caller's job; this module only spawns and waits.

use std::ffi::{OsStr, OsString};
use std::io;
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};

/// An editor invocation: program plus its fixed arguments. The file path is
/// appended as the final argument at spawn time.
pub type EditorCommand = (OsString, Vec<OsString>);

/// Splits an editor spec such as `code --wait` or `"my editor" --flag` into a
/// program and arguments. Single and double quotes group words; on Unix a
/// backslash escapes the next character. Returns `None` for a blank spec.
pub fn parse_editor_spec(spec: &str) -> Option<EditorCommand> {
    let mut words: Vec<OsString> = Vec::new();
    let mut current = String::new();
    let mut quoted: Option<char> = None;
    let mut escaped = false;
    let mut any = false;
    for character in spec.chars() {
        if escaped {
            current.push(character);
            escaped = false;
            any = true;
            continue;
        }
        if quoted.is_some() {
            if Some(character) == quoted {
                quoted = None;
            } else {
                current.push(character);
            }
            any = true;
            continue;
        }
        match character {
            '\'' | '"' => {
                quoted = Some(character);
                any = true;
            }
            // Backslash is an escape only on Unix; on Windows it is a path
            // separator and must be kept literally.
            '\\' if !cfg!(windows) => escaped = true,
            character if character.is_whitespace() => {
                if any || !current.is_empty() {
                    words.push(OsString::from(current.clone()));
                    current.clear();
                    any = false;
                }
            }
            character => {
                current.push(character);
                any = true;
            }
        }
    }
    if escaped {
        current.push('\\');
    }
    if any || !current.is_empty() {
        words.push(OsString::from(current));
    }
    let mut words = words.into_iter();
    let program = words.next()?;
    if program.is_empty() {
        return None;
    }
    Some((program, words.collect()))
}

/// Resolves the editor to use, honouring `VISUAL` then `EDITOR` from
/// `lookup` (a non-empty value wins), then the platform default. The default
/// search looks for `nano`, `vim`, `vi` on `PATH` and falls back to `vi`
/// when none is found, so a spawn error is reported by the caller instead
/// of being guessed away here.
pub fn resolve_editor(lookup: impl Fn(&str) -> Option<String>) -> EditorCommand {
    for variable in ["VISUAL", "EDITOR"] {
        if let Some(value) = lookup(variable)
            && let Some(command) = parse_editor_spec(value.trim())
        {
            return command;
        }
    }
    default_editor()
}

fn default_editor() -> EditorCommand {
    #[cfg(windows)]
    {
        return (OsString::from("notepad"), Vec::new());
    }
    #[cfg(not(windows))]
    {
        for candidate in ["nano", "vim", "vi"] {
            if find_on_path(candidate).is_some() {
                return (OsString::from(candidate), Vec::new());
            }
        }
        (OsString::from("vi"), Vec::new())
    }
}

/// Finds `name` in `PATH` without invoking a shell. On Unix the candidate
/// must be an executable regular file.
#[cfg(not(windows))]
fn find_on_path(name: &str) -> Option<std::path::PathBuf> {
    let paths = std::env::var_os("PATH")?;
    for directory in std::env::split_paths(&paths) {
        let candidate = directory.join(name);
        if is_executable(&candidate) {
            return Some(candidate);
        }
    }
    None
}

#[cfg(unix)]
fn is_executable(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|metadata| metadata.is_file() && metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(any(unix, windows)))]
fn is_executable(path: &Path) -> bool {
    path.is_file()
}

/// The editor selected from the process environment.
pub fn editor_from_env() -> EditorCommand {
    resolve_editor(|name| std::env::var(name).ok())
}

/// Opens `path` in `editor`, inheriting the terminal so the editor owns the
/// screen, and waits for it. A spawn failure is an `Err`; a non-zero exit
/// status is returned as `Ok` so the caller can still re-read and validate
/// the file after the editor closed.
pub fn edit(path: &Path, editor: &EditorCommand) -> io::Result<ExitStatus> {
    let mut command = Command::new(&editor.0);
    command
        .args(&editor.1)
        .arg(OsStr::new(path.as_os_str()))
        .stdin(Stdio::inherit())
        .stdout(Stdio::inherit())
        .stderr(Stdio::inherit());
    command.status()
}

/// Opens `path` in the editor resolved from the environment.
pub fn edit_file(path: &Path) -> io::Result<ExitStatus> {
    let editor = editor_from_env();
    edit(path, &editor)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn lookup(entries: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let map: HashMap<&str, &str> = entries.iter().copied().collect();
        move |name| map.get(name).map(|value| (*value).to_owned())
    }

    #[test]
    fn parses_plain_quoted_and_flagged_specs() {
        assert_eq!(
            parse_editor_spec("nano"),
            Some((OsString::from("nano"), vec![]))
        );
        assert_eq!(
            parse_editor_spec("code --wait"),
            Some((OsString::from("code"), vec![OsString::from("--wait")]))
        );
        assert_eq!(
            parse_editor_spec("\"my editor\" --flag 'a b'"),
            Some((
                OsString::from("my editor"),
                vec![OsString::from("--flag"), OsString::from("a b")]
            ))
        );
        assert_eq!(parse_editor_spec("  "), None);
        assert_eq!(parse_editor_spec(""), None);
    }

    #[test]
    fn visual_beats_editor_and_blank_values_are_skipped() {
        assert_eq!(
            resolve_editor(lookup(&[("VISUAL", "code --wait"), ("EDITOR", "nano")])),
            (OsString::from("code"), vec![OsString::from("--wait")])
        );
        assert_eq!(
            resolve_editor(lookup(&[("VISUAL", " "), ("EDITOR", "vim")])),
            (OsString::from("vim"), vec![])
        );
        let fallback = resolve_editor(lookup(&[]));
        #[cfg(windows)]
        assert_eq!(fallback, (OsString::from("notepad"), vec![]));
        #[cfg(not(windows))]
        assert!(matches!(
            fallback.0.to_string_lossy().as_ref(),
            "nano" | "vim" | "vi"
        ));
    }

    #[test]
    fn edit_reports_missing_editor_and_accepts_editor_status() {
        let temporary = tempfile::tempdir().unwrap();
        let target = temporary.path().join("config with spaces.json");
        std::fs::write(&target, "{}").unwrap();
        assert!(
            edit(
                &target,
                &(OsString::from("bexe-nonexistent-editor"), vec![])
            )
            .is_err()
        );
        let status = edit(&target, &(OsString::from("true"), vec![])).unwrap();
        assert!(status.success());
        let status = edit(&target, &(OsString::from("false"), vec![])).unwrap();
        assert!(!status.success());
    }

    #[cfg(unix)]
    #[test]
    fn edit_runs_editor_with_path_as_argument() {
        use std::os::unix::fs::PermissionsExt;
        let temporary = tempfile::tempdir().unwrap();
        let target = temporary.path().join("config with spaces.json");
        std::fs::write(&target, "{}").unwrap();
        let script = temporary.path().join("editor.sh");
        std::fs::write(&script, "#!/bin/sh\nprintf 'edited' > \"$1\"\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let editor: EditorCommand = (script.into_os_string(), vec![]);
        assert!(edit(&target, &editor).unwrap().success());
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "edited");
    }
}
