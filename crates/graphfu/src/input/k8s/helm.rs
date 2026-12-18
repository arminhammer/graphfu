//! Render a Helm chart to manifests with the `helm` binary (`helm template`).
//!
//! Charts are Go templates with Sprig, `tpl`, subcharts and hooks; Helm itself is the only
//! faithful renderer, so this module runs it rather than reimplementing it. The binary is
//! `$HELM_BIN`, or `helm` on `PATH` (`mise install` provides the pinned version).

use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// A chart could not be rendered.
#[derive(Debug)]
pub struct HelmError {
    kind: Box<HelmErrorKind>,
    captured: Backtrace,
}

/// What went wrong.
#[derive(Debug)]
enum HelmErrorKind {
    Spawn { bin: String, source: std::io::Error },
    Template { chart: String, stderr: String },
}

impl HelmError {
    fn of(kind: HelmErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    pub(crate) fn spawn(bin: String, source: std::io::Error) -> Self {
        Self::of(HelmErrorKind::Spawn { bin, source })
    }

    pub(crate) fn template(chart: String, stderr: String) -> Self {
        Self::of(HelmErrorKind::Template { chart, stderr })
    }

    /// The `helm` binary could not be started.
    #[must_use]
    pub fn is_spawn(&self) -> bool {
        matches!(*self.kind, HelmErrorKind::Spawn { .. })
    }

    /// `helm template` failed.
    #[must_use]
    pub fn is_template(&self) -> bool {
        matches!(*self.kind, HelmErrorKind::Template { .. })
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for HelmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            HelmErrorKind::Spawn { bin, source } => write!(
                f,
                "could not run `{bin}` (install Helm, or run `mise install`): {source}"
            ),
            HelmErrorKind::Template { chart, stderr } => {
                write!(f, "helm template {chart} failed:\n{stderr}")
            }
        }
    }
}

impl Error for HelmError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &*self.kind {
            HelmErrorKind::Spawn { source, .. } => Some(source),
            HelmErrorKind::Template { .. } => None,
        }
    }
}

/// A chart to render, and the values to render it with.
#[derive(Debug, Clone, PartialEq, Eq)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct Chart {
    /// Chart directory, packaged `.tgz`, or `repo/name` reference.
    pub path: PathBuf,
    /// Release name (`.Release.Name`).
    pub release: String,
    /// Release namespace (`.Release.Namespace`); resources without one land here.
    pub namespace: String,
    /// Values files, in order (`-f`); later files win. Empty renders the chart's defaults.
    pub values: Vec<PathBuf>,
    /// `--set key=value` overrides, applied after the values files.
    pub set: Vec<String>,
    /// Fetch missing dependencies (subcharts) before rendering (`--dependency-update`).
    pub dependency_update: bool,
}

impl Chart {
    /// The chart at `path` with its default values, released as `release` in `namespace`.
    #[must_use]
    pub fn new(path: impl Into<PathBuf>, release: &str, namespace: &str) -> Self {
        Self {
            path: path.into(),
            release: release.to_owned(),
            namespace: namespace.to_owned(),
            values: Vec::new(),
            set: Vec::new(),
            dependency_update: false,
        }
    }

    /// The `helm template` arguments for this chart. CRDs are always included.
    #[must_use]
    pub fn args(&self) -> Vec<String> {
        let mut args = vec![
            "template".to_owned(),
            self.release.clone(),
            self.path.display().to_string(),
            "--namespace".to_owned(),
            self.namespace.clone(),
            "--include-crds".to_owned(),
        ];
        for file in &self.values {
            args.push("--values".to_owned());
            args.push(file.display().to_string());
        }
        for set in &self.set {
            args.push("--set".to_owned());
            args.push(set.clone());
        }
        if self.dependency_update {
            args.push("--dependency-update".to_owned());
        }
        args
    }

    /// Render the chart to multi-document YAML.
    ///
    /// # Errors
    ///
    /// Returns [`HelmError`] when Helm cannot be run or the chart does not render.
    pub fn render(&self) -> Result<String, HelmError> {
        let bin = std::env::var("HELM_BIN").unwrap_or_else(|_| "helm".to_owned());
        let output = Command::new(&bin)
            .args(self.args())
            .output()
            .map_err(|source| HelmError::spawn(bin.clone(), source))?;
        if !output.status.success() {
            return Err(HelmError::template(
                self.path.display().to_string(),
                String::from_utf8_lossy(&output.stderr).trim().to_owned(),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

/// Whether `path` looks like a Helm chart: a directory with a `Chart.yaml`, or a packaged
/// `.tgz` chart.
#[must_use]
pub fn is_chart(path: &Path) -> bool {
    if path.is_dir() {
        return path.join("Chart.yaml").is_file();
    }
    path.extension().is_some_and(|ext| ext == "tgz")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn args_put_values_files_before_sets() {
        let mut chart = Chart::new("charts/app", "rel", "ns");
        chart.values = vec!["a.yaml".into(), "b.yaml".into()];
        chart.set = vec!["x=1".to_owned()];
        assert_eq!(
            chart.args().join(" "),
            "template rel charts/app --namespace ns --include-crds --values a.yaml --values b.yaml --set x=1"
        );
    }
}
