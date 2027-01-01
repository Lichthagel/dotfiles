use std::cell::{Cell, RefCell};
use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::Duration;

use similar::TextDiff;
use zeroize::Zeroizing;

use crate::cli::{TerminalIo, TerminalKey};
use crate::error::{InstallError, Result};
use crate::platform::FileApplyResult;

pub struct FileReview<'a> {
    terminal: RefCell<&'a mut dyn TerminalIo>,
    declined: Cell<bool>,
    enabled: bool,
    progress: &'a dyn Fn(FileProgress<'_>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReviewDecision {
    Approve,
    Decline,
    MarkApplied,
}

pub enum FileProgress<'a> {
    Started(&'a Path),
    Applied(&'a FileApplyResult),
    Kept(&'a Path, ReviewDecision),
}

pub trait ReplacementReview {
    fn approve(&self, path: &Path, proposed: &[u8], sensitive: bool) -> Result<ReviewDecision>;

    fn enabled(&self) -> bool {
        true
    }

    fn checkpoint(&self) -> Result<()> {
        Ok(())
    }

    fn file_progress(&self, _progress: FileProgress<'_>) {}
}

#[derive(PartialEq)]
pub(crate) enum ExistingFile {
    Missing,
    Regular(Zeroizing<Vec<u8>>),
    Symlink(PathBuf),
    Other,
}

impl<'a> FileReview<'a> {
    pub fn new(terminal: &'a mut dyn TerminalIo) -> Self {
        Self::for_install(terminal, true, &|_| {})
    }

    pub(crate) fn for_install(
        terminal: &'a mut dyn TerminalIo,
        enabled: bool,
        progress: &'a dyn Fn(FileProgress<'_>),
    ) -> Self {
        Self {
            terminal: RefCell::new(terminal),
            declined: Cell::new(false),
            enabled,
            progress,
        }
    }

    pub fn declined(&self) -> bool {
        self.declined.get()
    }
}

impl ReplacementReview for FileReview<'_> {
    fn enabled(&self) -> bool {
        self.enabled
    }

    fn checkpoint(&self) -> Result<()> {
        self.terminal.borrow().checkpoint()
    }

    fn file_progress(&self, progress: FileProgress<'_>) {
        (self.progress)(progress);
    }

    fn approve(&self, path: &Path, proposed: &[u8], sensitive: bool) -> Result<ReviewDecision> {
        self.checkpoint()?;
        if !self.enabled {
            return Ok(ReviewDecision::Approve);
        }
        let current = existing_file(path)?;
        if current == ExistingFile::Missing
            || matches!(&current, ExistingFile::Regular(bytes) if bytes.as_slice() == proposed)
        {
            return Ok(ReviewDecision::Approve);
        }

        let mut terminal = self.terminal.borrow_mut();
        if !terminal.is_interactive() {
            return Err(InstallError::Usage(format!(
                "replacing {} requires a terminal; use --yes to proceed noninteractively",
                path.display()
            )));
        }

        let name = terminal_text(&path.to_string_lossy());
        let diff = if sensitive {
            vec!["Diff hidden because this file can contain credentials.".into()]
        } else if let Some((old, new)) = text_pair(&current, proposed) {
            let diff = TextDiff::configure()
                .timeout(Duration::from_secs(1))
                .diff_lines(old, new);
            diff.unified_diff()
                .context_radius(3)
                .header("current", "proposed")
                .to_string()
                .lines()
                .map(terminal_text)
                .collect()
        } else {
            vec!["Diff unavailable for this file type or encoding.".into()]
        };
        if let Some(decision) = terminal.review_replacement(&name, &diff)? {
            match decision {
                ReviewDecision::Approve => validate_snapshot(path, &current)?,
                ReviewDecision::Decline => self.declined.set(true),
                ReviewDecision::MarkApplied => {}
            }
            return Ok(decision);
        }
        terminal.write_line(&format!("Existing configuration: {name}"))?;
        for line in diff {
            terminal.write_diff_line(&line)?;
        }

        let _raw = terminal.enter_raw_mode()?;
        terminal.write_line("Replace this file? [y/N/m] (m = mark as applied, keep file)")?;
        loop {
            match terminal.read_key()? {
                TerminalKey::Char('y' | 'Y') => break,
                TerminalKey::Char('m' | 'M') => {
                    terminal.write_line(&format!("marked as applied: {name}"))?;
                    return Ok(ReviewDecision::MarkApplied);
                }
                TerminalKey::Enter
                | TerminalKey::Escape
                | TerminalKey::Char('n' | 'N' | 'q' | 'Q') => {
                    terminal.write_line(&format!("skipped: {name}"))?;
                    self.declined.set(true);
                    return Ok(ReviewDecision::Decline);
                }
                _ => {}
            }
        }
        validate_snapshot(path, &current)?;
        Ok(ReviewDecision::Approve)
    }
}

fn text_pair<'a>(current: &'a ExistingFile, proposed: &'a [u8]) -> Option<(&'a str, &'a str)> {
    let ExistingFile::Regular(bytes) = current else {
        return None;
    };
    let old = std::str::from_utf8(bytes).ok()?;
    let new = std::str::from_utf8(proposed).ok()?;
    (!old.contains('\0') && !new.contains('\0')).then_some((old, new))
}

pub(crate) fn existing_file(path: &Path) -> Result<ExistingFile> {
    match fs::symlink_metadata(path) {
        Ok(metadata) if metadata.is_file() => {
            Ok(ExistingFile::Regular(Zeroizing::new(fs::read(path)?)))
        }
        Ok(metadata) if metadata.file_type().is_symlink() => {
            Ok(ExistingFile::Symlink(fs::read_link(path)?))
        }
        Ok(_) => Ok(ExistingFile::Other),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(ExistingFile::Missing),
        Err(error) => Err(error.into()),
    }
}

pub(crate) fn terminal_text(text: &str) -> String {
    let mut escaped = String::new();
    for character in text.chars() {
        if character.is_control() && character != '\t' {
            escaped.extend(character.escape_debug());
        } else {
            escaped.push(character);
        }
    }
    escaped
}

pub(crate) fn validate_snapshot(path: &Path, snapshot: &ExistingFile) -> Result<()> {
    if existing_file(path)? != *snapshot {
        return Err(InstallError::Mapping(format!(
            "configuration changed during review: {}; rerun to review the latest version",
            terminal_text(&path.to_string_lossy())
        )));
    }
    Ok(())
}
