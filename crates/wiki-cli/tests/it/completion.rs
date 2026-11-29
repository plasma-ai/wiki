//! Tests for the `completion` command.

use crate::support::Sandbox;
use crate::support::TestResult;

/// Checks that the script is the command's product: on stdout, with nothing
/// on stderr.
#[test]
fn completion_writes_the_script_to_stdout() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = sandbox.run(&["completion", "bash"])?;
    assert!(output.status.success(), "{output}");
    assert!(output.stdout.contains("complete -F"), "{output}");
    assert!(output.stderr.is_empty(), "{output}");
    Ok(())
}

/// Checks that every shell's script completes what the help of the root
/// lists and leaves out a hidden command, which is for a harness. A shell
/// spells an option its own way, so each is looked for by its word.
#[test]
fn completion_leaves_out_hidden_commands() -> TestResult {
    let sandbox = Sandbox::new()?;
    for shell in ["bash", "elvish", "fish", "powershell", "zsh"] {
        let output = sandbox.run(&["completion", shell])?;
        assert!(output.status.success(), "{output}");
        for shown in ["install", "completion", "quiet", "version"] {
            assert!(
                output.stdout.contains(shown),
                "{shell} lacks {shown}: {output}"
            );
        }
        assert!(!output.stdout.contains("_probe"), "{output}");
    }
    Ok(())
}
