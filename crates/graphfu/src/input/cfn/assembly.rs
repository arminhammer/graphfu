//! Read the stacks of a directory: a CDK cloud assembly (`cdk.out`, from `cdk synth`) or a
//! directory of templates.
//!
//! The result is the text [`parse_stacks`](crate::input::cfn::parse_stacks) reads: every template, each
//! after a `--- <stack name>` line.

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use serde_json::Value;

/// A directory of stacks could not be read.
#[derive(Debug)]
pub struct AssemblyError {
    kind: Box<AssemblyErrorKind>,
    captured: Backtrace,
}

/// What went wrong.
#[derive(Debug)]
enum AssemblyErrorKind {
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    Empty {
        dir: PathBuf,
    },
}

impl AssemblyError {
    fn of(kind: AssemblyErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    pub(crate) fn io(path: PathBuf, source: std::io::Error) -> Self {
        Self::of(AssemblyErrorKind::Io { path, source })
    }

    pub(crate) fn empty(dir: PathBuf) -> Self {
        Self::of(AssemblyErrorKind::Empty { dir })
    }

    /// A file or directory could not be read.
    #[must_use]
    pub fn is_io(&self) -> bool {
        matches!(*self.kind, AssemblyErrorKind::Io { .. })
    }

    /// The directory holds no templates.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        matches!(*self.kind, AssemblyErrorKind::Empty { .. })
    }

    /// The file or directory involved.
    #[must_use]
    pub fn path(&self) -> &Path {
        match &*self.kind {
            AssemblyErrorKind::Io { path, .. } => path,
            AssemblyErrorKind::Empty { dir } => dir,
        }
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for AssemblyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            AssemblyErrorKind::Io { path, source } => write!(f, "{}: {source}", path.display()),
            AssemblyErrorKind::Empty { dir } => {
                write!(f, "{} holds no CloudFormation templates", dir.display())
            }
        }
    }
}

impl Error for AssemblyError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &*self.kind {
            AssemblyErrorKind::Io { source, .. } => Some(source),
            AssemblyErrorKind::Empty { .. } => None,
        }
    }
}

fn read(path: &Path) -> Result<String, AssemblyError> {
    std::fs::read_to_string(path).map_err(|source| AssemblyError::io(path.to_path_buf(), source))
}

/// Whether `path` is a directory of stacks: a cloud assembly, or a directory of templates.
#[must_use]
pub fn is_assembly(path: &Path) -> bool {
    path.is_dir() && (path.join("manifest.json").is_file() || !template_files(path).is_empty())
}

/// The template files of `dir`, by name.
fn template_files(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                n.ends_with(".template.json")
                    || n.ends_with(".template.yaml")
                    || n.ends_with(".template.yml")
            })
        })
        .collect();
    files.sort();
    files
}

/// The name of the stack in `file`: its name without `.template.json`.
fn stem(file: &Path) -> String {
    let name = file
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    name.split(".template.")
        .next()
        .unwrap_or(name)
        .trim_end_matches(".nested")
        .to_owned()
}

/// Every stack of the directory `dir`, as the text [`parse_stacks`](crate::input::cfn::parse_stacks) reads.
///
/// A cloud assembly's stacks are named as its manifest names them; nested stacks (the
/// `*.nested.template.json` files the CDK writes beside them) are named `<stack>/<construct>`
/// after the resource that deploys each. Other directories hold one stack per template.
///
/// # Errors
///
/// Returns [`AssemblyError`] when a file cannot be read or there are no templates.
pub fn read_dir(dir: &Path) -> Result<String, AssemblyError> {
    let mut stacks: Vec<(String, PathBuf)> = Vec::new();
    let manifest = dir.join("manifest.json");
    if manifest.is_file() {
        let mut manifest: Value = serde_json::from_str(&read(&manifest)?).unwrap_or(Value::Null);
        // Sorted: `preserve_order` is on for `serde_json` in this build.
        manifest.sort_all_objects();
        if let Some(artifacts) = manifest.get("artifacts").and_then(Value::as_object) {
            for (name, artifact) in artifacts {
                if artifact.get("type").and_then(Value::as_str) != Some("aws:cloudformation:stack")
                {
                    continue;
                }
                if let Some(file) = artifact
                    .pointer("/properties/templateFile")
                    .and_then(Value::as_str)
                {
                    stacks.push((name.clone(), dir.join(file)));
                }
            }
        }
    }
    if stacks.is_empty() {
        stacks = template_files(dir)
            .into_iter()
            .filter(|f| !f.to_string_lossy().ends_with(".nested.template.json"))
            .map(|f| (stem(&f), f))
            .collect();
    }
    let mut out = String::new();
    let mut nested: Vec<(String, PathBuf)> = Vec::new();
    for (name, file) in &stacks {
        let text = read(file)?;
        writeln!(out, "--- {name}\n{}", text.trim_end()).unwrap_or_default();
        // Each nested stack is named after the construct that deploys it.
        let mut template = serde_json::from_str::<Value>(&text).unwrap_or_default();
        template.sort_all_objects();
        if let Value::Object(root) = template
            && let Some(Value::Object(resources)) = root.get("Resources")
        {
            for resource in resources.values() {
                let asset = resource
                    .pointer("/Metadata/aws:asset:path")
                    .and_then(Value::as_str)
                    .filter(|p| p.ends_with(".nested.template.json"));
                let path = resource
                    .pointer("/Metadata/aws:cdk:path")
                    .and_then(Value::as_str);
                if let (Some(asset), Some(path)) = (asset, path) {
                    let construct = path.split('/').nth(1).unwrap_or(asset);
                    nested.push((
                        format!("{name}/{}", construct.trim_end_matches(".NestedStack")),
                        dir.join(asset),
                    ));
                }
            }
        }
    }
    for (name, file) in nested {
        if file.is_file() {
            writeln!(out, "--- {name}\n{}", read(&file)?.trim_end()).unwrap_or_default();
        }
    }
    if out.is_empty() {
        return Err(AssemblyError::empty(dir.to_path_buf()));
    }
    Ok(out)
}
