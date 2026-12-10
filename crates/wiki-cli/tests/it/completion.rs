//! Tests for the `completion` command.

use test_case::test_case;

use crate::support::Sandbox;
use crate::support::TestResult;

/// The public commands, each of which a script completes.
const PUBLIC: &[&str] = &[
    "install",
    "init",
    "config",
    "read",
    "search",
    "match",
    "update",
    "new",
    "lint",
    "map",
    "completion",
];

/// Checks that the script is the command's product, on stdout with nothing
/// on stderr, and that it completes every public command and none of the
/// hidden ones, for each shell.
#[test_case("bash", "complete -F" ; "bash")]
#[test_case("elvish", "edit:completion:arg-completer[wiki]" ; "elvish")]
#[test_case("fish", "complete -c wiki" ; "fish")]
#[test_case("powershell", "Register-ArgumentCompleter" ; "powershell")]
#[test_case("zsh", "#compdef wiki" ; "zsh")]
fn completion_writes_the_script_of_the_public_commands(shell: &str, mark: &str) -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = sandbox.run(&["completion", shell])?;
    assert!(output.status.success(), "{output}");
    assert!(output.stderr.is_empty(), "{output}");
    assert!(output.stdout.contains(mark), "{shell}");
    for command in PUBLIC {
        assert!(output.stdout.contains(command), "{shell}: {command}");
    }
    for hidden in ["_merge", "_probe"] {
        assert!(!output.stdout.contains(hidden), "{shell}: {hidden}");
    }
    Ok(())
}

/// Checks that a shell the command does not know is a usage error.
#[test]
fn an_unknown_shell_is_a_usage_error() -> TestResult {
    let sandbox = Sandbox::new()?;
    let output = sandbox.run(&["completion", "tcsh"])?;
    assert_eq!(output.status.code(), Some(2), "{output}");
    assert!(output.stdout.is_empty(), "{output}");
    assert!(output.stderr.starts_with("error: "), "{output}");
    Ok(())
}
