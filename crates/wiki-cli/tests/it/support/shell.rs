//! The runner of a shell script that starts the binary.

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
}
