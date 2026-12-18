//! Step definitions for the command-line features.

#![expect(
    clippy::expect_used,
    clippy::needless_pass_by_value,
    clippy::needless_pass_by_ref_mut,
    reason = "BDD steps assert by panicking, and cucumber fixes step signatures"
)]

use std::io::Write as _;
use std::path::PathBuf;
use std::process::{Command, Output, Stdio};

use cucumber::gherkin::Step;
use cucumber::{given, then, when};

/// Stands for the workspace root in a command's arguments.
const REPO: &str = "{repo}";

/// One scenario's working folder and the last command run in it.
#[derive(Debug, cucumber::World)]
#[world(init = Self::new)]
pub(crate) struct CliWorld {
    dir: tempfile::TempDir,
    output: Option<Output>,
}

impl CliWorld {
    fn new() -> Self {
        Self {
            dir: tempfile::tempdir().expect("temporary folder"),
            output: None,
        }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// Run the binary.
    fn run(&mut self, args: &str, stdin: &str) {
        let repo = concat!(env!("CARGO_MANIFEST_DIR"), "/../..");
        let mut child = Command::new(env!("CARGO_BIN_EXE_graphfu"))
            .args(args.split_whitespace().map(|a| a.replace(REPO, repo)))
            .current_dir(self.dir.path())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .expect("graphfu starts");
        // A command that does not read stdin may have closed it already.
        if let Err(err) = child
            .stdin
            .take()
            .expect("stdin")
            .write_all(stdin.as_bytes())
        {
            assert_eq!(err.kind(), std::io::ErrorKind::BrokenPipe, "{err}");
        }
        self.output = Some(child.wait_with_output().expect("graphfu finishes"));
    }

    const fn output(&self) -> &Output {
        self.output.as_ref().expect("a command was run")
    }

    fn printed(&self) -> String {
        let out = self.output();
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        )
    }

    fn read(&self, name: &str) -> Vec<u8> {
        std::fs::read(self.path(name)).expect("the file was written")
    }
}

fn docstring(step: &Step) -> &str {
    step.docstring.as_deref().expect("a docstring").trim_start()
}

#[given(expr = "a file {string} containing")]
fn a_file(world: &mut CliWorld, step: &Step, name: String) {
    let path = world.path(&name);
    std::fs::create_dir_all(path.parent().expect("a parent")).expect("folder");
    std::fs::write(path, docstring(step)).expect("file written");
}

#[given(expr = "a program {string} containing")]
fn a_program(world: &mut CliWorld, step: &Step, name: String) {
    use std::os::unix::fs::PermissionsExt as _;
    let path = world.path(&name);
    std::fs::write(&path, docstring(step)).expect("file written");
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).expect("executable");
}

#[when(regex = r"^I run graphfu (.+)$")]
fn run(world: &mut CliWorld, args: String) {
    world.run(&args, "");
}

#[when(regex = r"^I pipe the text into graphfu (.+)$")]
fn pipe(world: &mut CliWorld, step: &Step, args: String) {
    world.run(&args, docstring(step));
}

#[then("it succeeds")]
fn succeeds(world: &mut CliWorld) {
    assert!(world.output().status.success(), "{}", world.printed());
}

#[then(expr = "it fails saying {string}")]
fn fails(world: &mut CliWorld, text: String) {
    assert!(!world.output().status.success(), "it succeeded");
    assert!(world.printed().contains(&text), "{}", world.printed());
}

#[then(expr = "it prints {string}")]
fn prints(world: &mut CliWorld, text: String) {
    assert!(world.printed().contains(&text), "{}", world.printed());
}

#[then(expr = "the file {string} contains {string}")]
fn file_contains(world: &mut CliWorld, name: String, text: String) {
    let content = String::from_utf8(world.read(&name)).expect("UTF-8");
    assert!(content.contains(&text), "{text} is not in {name}");
}

#[then(expr = "the file {string} is a still PNG")]
fn still_png(world: &mut CliWorld, name: String) {
    let png = world.read(&name);
    assert!(png.starts_with(b"\x89PNG"), "{name} is not a PNG");
    assert!(!png.windows(4).any(|w| w == b"acTL"), "{name} is animated");
}

#[then(expr = "the file {string} is an animated PNG")]
fn animated_png(world: &mut CliWorld, name: String) {
    let png = world.read(&name);
    assert!(png.starts_with(b"\x89PNG"), "{name} is not a PNG");
    assert!(png.windows(4).any(|w| w == b"acTL"), "{name} is still");
}
