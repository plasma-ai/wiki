//! The one path from a command to stdout and stderr.

use std::collections::BTreeMap;
use std::error::Error as _;
use std::fs::File;
use std::io;
use std::io::BufWriter;
use std::io::IsTerminal as _;
use std::io::Write;
use std::os::fd::AsFd as _;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use anstream::AutoStream;
use anstyle::AnsiColor;
use anstyle::Effects;
use anstyle::Style;
use clap::ColorChoice;
use serde::Serialize;
use wiki_core::notice::Level;
use wiki_core::notice::Notice;

use crate::app::outcome::CommandError;
use crate::app::output::stream::Stream;

mod stream;

/// The style of the `error:` and `caused by:` labels.
const ERROR: Style = AnsiColor::Red.on_default().effects(Effects::BOLD);

/// The style of the `warning:` label.
const WARNING: Style = AnsiColor::Yellow.on_default().effects(Effects::BOLD);

/// The style of the `hint:` label.
const HINT: Style = AnsiColor::Cyan.on_default().effects(Effects::BOLD);

/// Controls indentation for JSON output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum JsonFormat {
    Pretty,
    Compact,
}

/// Serializes `value` as JSON using the requested formatting style.
pub(crate) fn json_string<T: Serialize>(value: &T, format: JsonFormat) -> String {
    match format {
        JsonFormat::Pretty => serde_json::to_string_pretty(value),
        JsonFormat::Compact => serde_json::to_string(value),
    }
    .expect("report serializes to JSON")
}

/// Reports the list at the top level and its count under the same
/// name in `summary`.
pub(crate) fn counted_list<T: Serialize>(key: &str, items: &[T]) -> String {
    counted_list_json(key, items, JsonFormat::Pretty)
}

/// Reports the list at the top level and its count under the same
/// name in `summary`, formatted with `format`.
pub(crate) fn counted_list_json<T: Serialize>(
    key: &str,
    items: &[T],
    format: JsonFormat,
) -> String {
    #[derive(Serialize)]
    struct Report<'a, T> {
        #[serde(flatten)]
        items: BTreeMap<&'a str, &'a [T]>,
        summary: BTreeMap<&'a str, usize>,
    }

    let report = Report {
        items: BTreeMap::from([(key, items)]),
        summary: BTreeMap::from([(key, items.len())]),
    };
    json_string(&report, format)
}

pub(crate) fn plural(count: usize) -> &'static str {
    if count == 1 { "" } else { "s" }
}

/// The label a line on stderr prints after.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Label {
    /// Unlabelled status or diagnostic.
    Plain,
    /// `warning:`, for what a run skipped or tolerated.
    Warning,
    /// `hint:`, for what the reader may do next.
    Hint,
}

/// One line on stderr: its text, and the label it prints after.
#[derive(Debug, PartialEq, Eq)]
pub(crate) struct Line {
    /// The label the text prints after.
    pub(crate) label: Label,
    /// The text, with no newline.
    pub(crate) text: String,
}

impl Line {
    /// Preserves the severity when a group of notices shares one line.
    pub(crate) fn of(notice: &Notice, text: String) -> Self {
        let label = match notice.level() {
            Level::Warning => Label::Warning,
            Level::Info => Label::Plain,
        };
        Self { label, text }
    }

    /// Returns the diagnostic line for `notice` on stderr.
    pub(crate) fn notice(notice: &Notice) -> Self {
        Self::of(notice, notice.diagnostic())
    }

    /// Returns a line of `text` with `label`.
    pub(crate) fn new(label: Label, text: impl Into<String>) -> Self {
        Self {
            label,
            text: text.into(),
        }
    }
}

/// Buffers command data on stdout and flushes it before each diagnostic
/// on stderr. Color applies only to labels. The command's own bytes pass
/// through unchanged, even when redirected.
///
/// Each stream has its own writer thread so a signal can interrupt a write
/// to a stalled reader. Errors on stderr never change the exit status.
pub(crate) struct Output {
    stdout: BufWriter<Stream>,
    stderr: Stream,
    /// Flush every write on a terminal.
    interactive: bool,
    /// Show terminal-only guidance when stderr has a human reader.
    stderr_terminal: bool,
    /// Color choice for `--color auto`.
    auto_color: bool,
    color: bool,
    quiet: bool,
}

impl Output {
    /// Opens both streams with automatic color selection.
    ///
    /// Use a duplicate of stdout when possible. The standard library's
    /// stdout can silently accept writes to a read-only descriptor.
    ///
    /// # Errors
    ///
    /// Returns the operating system's error if either writer cannot start.
    #[expect(
        clippy::disallowed_methods,
        reason = "this is the one place that opens stdout and stderr"
    )]
    pub(crate) fn new(stop: Arc<AtomicBool>) -> io::Result<Self> {
        let stdout = io::stdout();
        let interactive = stdout.is_terminal();
        let stdout: Box<dyn Write + Send> = match stdout.as_fd().try_clone_to_owned() {
            Ok(descriptor) => Box::new(File::from(descriptor)),
            Err(_) => Box::new(stdout),
        };
        let stderr = io::stderr();
        let auto_color = AutoStream::choice(&stderr) != anstream::ColorChoice::Never;
        Ok(Self {
            interactive,
            stderr_terminal: stderr.is_terminal(),
            auto_color,
            color: auto_color,
            quiet: false,
            stdout: BufWriter::new(Stream::new(stdout, Arc::clone(&stop))?),
            stderr: Stream::new(stderr, stop)?,
        })
    }

    /// Applies the global options: when labels take a color, and whether
    /// narration and a command's own hints are silenced.
    pub(crate) fn configure(&mut self, color: ColorChoice, quiet: bool) {
        self.color = match color {
            ColorChoice::Auto => self.auto_color,
            ColorChoice::Always => true,
            ColorChoice::Never => false,
        };
        self.quiet = quiet;
    }

    /// Writes one line of the command's product to stdout.
    ///
    /// Keep the terminator in the same write so a reader closing after a
    /// long line cannot leave just the newline to fail on the next flush.
    pub(crate) fn data(&mut self, line: impl Into<String>) -> Result<(), WriteError> {
        let mut line = line.into();
        // Avoid doubling the capacity of a full map for a single byte.
        line.reserve_exact(1);
        line.push('\n');
        self.data_text(&line)
    }

    /// Writes text of the command's product to stdout as it is, with no
    /// newline added.
    pub(crate) fn data_text(&mut self, text: &str) -> Result<(), WriteError> {
        self.stdout.write_all(text.as_bytes()).map_err(WriteError)?;
        if self.interactive {
            self.flush()?;
        }
        Ok(())
    }

    /// Writes one line of narration, what a command says it did, to stderr,
    /// unless `--quiet` is set.
    pub(crate) fn status(&mut self, line: &str) -> Result<(), WriteError> {
        if self.quiet {
            return Ok(());
        }
        self.line(&Line::new(Label::Plain, line))
    }

    /// Writes one hint that the command prints on its own, as `hint:` and
    /// `text`, to stderr, unless `--quiet` is set ([`Self::line`]).
    pub(crate) fn hint(&mut self, text: &str) -> Result<(), WriteError> {
        self.line(&Line::new(Label::Hint, text))
    }

    /// Writes one hint meant for a person alone, as [`Self::hint`] does, where
    /// stderr is a terminal: a script has no use for it.
    pub(crate) fn terminal_hint(&mut self, text: &str) -> Result<(), WriteError> {
        if !self.stderr_terminal {
            return Ok(());
        }
        self.hint(text)
    }

    /// Writes one warning, as `warning:` and `text`, to stderr.
    pub(crate) fn warning(&mut self, text: &str) -> Result<(), WriteError> {
        self.line(&Line::new(Label::Warning, text))
    }

    /// Writes a diagnostic such as a search miss even in quiet mode.
    pub(crate) fn notice(&mut self, line: &str) -> Result<(), WriteError> {
        self.line(&Line::new(Label::Plain, line))
    }

    /// Writes an engine notice even in quiet mode.
    pub(crate) fn event(&mut self, notice: &Notice) -> Result<(), WriteError> {
        self.line(&Line::notice(notice))
    }

    /// Prints warnings in order, including those preceding a failed operation.
    pub(crate) fn warnings(&mut self, notices: &[Notice]) -> Result<(), WriteError> {
        for notice in notices {
            if notice.level() == Level::Warning {
                self.event(notice)?;
            }
        }
        Ok(())
    }

    /// Writes a diagnostic after flushing stdout. Quiet mode suppresses hints.
    ///
    /// # Errors
    ///
    /// Returns the stdout flush error, if any.
    pub(crate) fn line(&mut self, line: &Line) -> Result<(), WriteError> {
        if self.quiet && line.label == Label::Hint {
            return Ok(());
        }
        self.flush()?;
        let label = match line.label {
            Label::Plain => String::new(),
            Label::Warning => self.label(WARNING, "warning:") + " ",
            Label::Hint => self.label(HINT, "hint:") + " ",
        };
        self.write_stderr(&format!("{label}{}\n", line.text));
        Ok(())
    }

    /// Prints the final error without retrying a failed stdout flush.
    /// Usage errors already include clap's formatting.
    pub(crate) fn error(&mut self, error: &CommandError) {
        let text = match error {
            CommandError::Usage(error) => error.render().to_string(),
            error => {
                let mut text = format!("{} {error}", self.label(ERROR, "error:"));
                let diagnostic = error.diagnostic();
                let mut cause = error.source();
                while let Some(source) = cause {
                    if diagnostic.inline_causes {
                        text.push_str(&format!(": {source}"));
                    } else {
                        let label = self.label(ERROR, "caused by:");
                        text.push_str(&format!("\n{label} {source}"));
                    }
                    cause = source.source();
                }
                text.push('\n');
                if let Some(remedy) = diagnostic.hint {
                    text.push_str(&format!("{} {remedy}\n", self.label(HINT, "hint:")));
                }
                text
            }
        };
        self.write_stderr(&text);
    }

    /// Forward a child process's bytes, flushing stdout before stderr.
    pub(crate) fn passthrough(&mut self, stdout: &[u8], stderr: &[u8]) -> Result<(), WriteError> {
        self.stdout.write_all(stdout).map_err(WriteError)?;
        self.flush()?;
        let _ = self.stderr.write_all(stderr);
        Ok(())
    }

    /// Writes what is buffered for stdout.
    pub(crate) fn flush(&mut self) -> Result<(), WriteError> {
        self.stdout.flush().map_err(WriteError)
    }

    /// Returns `text`, a label, in `style` where labels take a color.
    fn label(&self, style: Style, text: &str) -> String {
        if self.color {
            format!("{style}{text}{style:#}")
        } else {
            text.to_owned()
        }
    }

    /// A failed stderr write has nowhere to report its own error.
    fn write_stderr(&mut self, text: &str) {
        let _ = self.stderr.write_all(text.as_bytes());
    }
}

/// A failed stdout write with its operating system error.
#[derive(Debug, thiserror::Error)]
#[error("cannot write to stdout: {0}")]
pub(crate) struct WriteError(io::Error);

impl WriteError {
    /// Returns whether the reader closed the pipe, which is not a failure.
    pub(crate) fn is_closed_pipe(&self) -> bool {
        self.0.kind() == io::ErrorKind::BrokenPipe
    }
}

#[cfg(test)]
mod tests {
    use std::io::Read as _;

    use super::*;

    impl Output {
        /// Returns the bytes of a short diagnostic sent to a pipe.
        pub(in crate::app) fn capture_error(error: &CommandError) -> io::Result<Vec<u8>> {
            let (mut reader, writer) = io::pipe()?;
            let stop = Arc::new(AtomicBool::new(false));
            let mut output = Self::new(Arc::clone(&stop))?;
            output.configure(ColorChoice::Never, false);
            output.stderr = Stream::new(writer, stop)?;
            output.error(error);
            drop(output);
            let mut bytes = Vec::new();
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        }
    }
}
