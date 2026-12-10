//! The runners of a shell script that starts the binary, and of the binary
//! on a terminal of its own.

use std::process::Command;
use std::process::Stdio;

use crate::support::Sandbox;

impl Sandbox {
    /// Builds the command that runs the shell `script` with the binary as
    /// `$0`, in the folder and the environment of [`Self::command`].
    #[expect(
        clippy::disallowed_methods,
        reason = "the script execs the binary, so the wait on the shell is the wait on the binary"
    )]
    pub(crate) fn shell(&self, script: &str) -> Command {
        let binary = self.command(&[]);
        // NOTE: the one shell the tests start, an exception to the org's rule
        // against shells: a test of what a shell does to the process it starts,
        // such as a signal its `trap` leaves ignored, needs the shell itself.
        let mut command = Command::new("sh");
        command
            .arg("-c")
            .arg(script)
            .arg(binary.get_program())
            .current_dir(self.work())
            .stdin(Stdio::null())
            .env_clear();
        for (variable, value) in binary.get_envs() {
            if let Some(value) = value {
                command.env(variable, value);
            }
        }
        command
    }

    /// Builds the command that runs the binary with `args` on a terminal of
    /// its own, which `script` opens for all three of its streams, in the
    /// folder and the environment of [`Self::command`]. What the binary
    /// writes to the terminal is the command's stdout.
    #[expect(
        clippy::disallowed_methods,
        reason = "`script` opens the terminal and execs the binary on it"
    )]
    pub(crate) fn terminal(&self, args: &[&str]) -> Command {
        let binary = self.command(args);
        let program = binary.get_program().to_string_lossy().into_owned();
        // NOTE: std opens no pseudo-terminal, so a test of what the binary
        // writes to a terminal alone runs it under `script`, whose options
        // differ between the BSD and the util-linux tool.
        let mut command = Command::new("script");
        if cfg!(target_os = "macos") {
            command.args(["-q", "/dev/null", &program]).args(args);
        } else {
            let line: Vec<String> = [program.as_str()]
                .iter()
                .chain(args)
                .map(|word| format!("'{}'", word.replace('\'', "'\\''")))
                .collect();
            command.args(["-q", "-e", "-c", &line.join(" "), "/dev/null"]);
        }
        command
            .current_dir(self.work())
            .stdin(Stdio::null())
            .env_clear();
        for (variable, value) in binary.get_envs() {
            if let Some(value) = value {
                command.env(variable, value);
            }
        }
        command
    }
}
