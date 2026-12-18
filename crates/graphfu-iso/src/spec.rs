//! Kinds defined as data, e.g. from JSON options.
use crate::icon::{Catalog, Container, Mount, tone};
use crate::{Body, Kind, Registry, Role};
use serde::{Deserialize, Serialize};
use std::backtrace::Backtrace;
use std::error::Error;
use std::fmt;

/// A kind described as data, for adding or overriding kinds from JSON.
///
/// ```json
/// { "like": "k8s/pod", "color": "grape" }
/// { "role": "storage", "artwork": "aws/aurora", "shape": "disk-stack" }
/// { "role": "host", "shape": "host", "platform": "nomad" }
/// ```
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default, deny_unknown_fields)]
#[expect(
    clippy::exhaustive_structs,
    reason = "sibling crates build this field by field"
)]
pub struct KindSpec {
    /// Start from the kind of this key, e.g. `k8s/pod`.
    pub like: Option<String>,
    /// `host`, `workload`, `replica-group`, `resource`, `network`, `storage`, `plain` or
    /// `zone`.
    pub role: Option<String>,
    /// Embedded artwork ID, e.g. `aws/aurora`.
    pub artwork: Option<String>,
    /// Body: `compute`, `network`, `bucket` or `disk-stack` (carrying `artwork`), a container
    /// shape (`cargo`, `software-package`, …), a catalog shape (`server/server-cube`), `host`
    /// (an empty chassis) or `none`.
    pub shape: Option<String>,
    /// Panel or front color: `#rrggbb` or a palette name (`grape`, `emeraude`, …).
    pub color: Option<String>,
    /// Runtime platform shown on host chassis.
    pub platform: Option<String>,
    /// Footprint scale.
    pub size: Option<f64>,
    /// Copy this replica group onto every host beside it.
    pub every_host: Option<bool>,
}

/// A [`KindSpec`] that does not describe a kind.
#[derive(Debug)]
pub struct SpecError {
    key: String,
    kind: SpecErrorKind,
    captured: Backtrace,
}

/// How the spec is wrong.
#[derive(Debug)]
enum SpecErrorKind {
    /// `like` names no kind.
    UnknownBase { like: String },
    /// A field has a value outside its set.
    UnknownValue { field: &'static str, value: String },
    /// The shape draws artwork, but none is given.
    NeedsArtwork { shape: String },
}

impl SpecError {
    fn of(key: &str, kind: SpecErrorKind) -> Self {
        Self {
            key: key.to_owned(),
            kind,
            captured: Backtrace::capture(),
        }
    }

    fn unknown_base(key: &str, like: &str) -> Self {
        Self::of(
            key,
            SpecErrorKind::UnknownBase {
                like: like.to_owned(),
            },
        )
    }

    fn unknown_value(key: &str, field: &'static str, value: &str) -> Self {
        Self::of(
            key,
            SpecErrorKind::UnknownValue {
                field,
                value: value.to_owned(),
            },
        )
    }

    fn needs_artwork(key: &str, shape: &str) -> Self {
        Self::of(
            key,
            SpecErrorKind::NeedsArtwork {
                shape: shape.to_owned(),
            },
        )
    }

    /// The kind being defined.
    #[must_use]
    pub fn key(&self) -> &str {
        &self.key
    }

    /// `like` names no kind.
    #[must_use]
    pub const fn is_unknown_base(&self) -> bool {
        matches!(self.kind, SpecErrorKind::UnknownBase { .. })
    }

    /// A role, shape or color is outside its set.
    #[must_use]
    pub const fn is_unknown_value(&self) -> bool {
        matches!(self.kind, SpecErrorKind::UnknownValue { .. })
    }

    /// The shape draws artwork, but none is given.
    #[must_use]
    pub const fn is_needs_artwork(&self) -> bool {
        matches!(self.kind, SpecErrorKind::NeedsArtwork { .. })
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for SpecError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let key = &self.key;
        match &self.kind {
            SpecErrorKind::UnknownBase { like } => {
                write!(f, "kind '{key}': `like` names no kind: {like}")
            }
            SpecErrorKind::UnknownValue { field, value } => {
                write!(f, "kind '{key}': unknown {field} '{value}'")
            }
            SpecErrorKind::NeedsArtwork { shape } => {
                write!(f, "kind '{key}': shape '{shape}' needs `artwork`")
            }
        }
    }
}

impl Error for SpecError {}

impl Role {
    /// Look up a role by its kebab-case name, e.g. `replica-group`.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        Some(match name {
            "host" => Self::Host,
            "workload" => Self::Workload,
            "replica-group" => Self::ReplicaGroup,
            "resource" => Self::Resource,
            "network" => Self::Network,
            "storage" => Self::Storage,
            "plain" => Self::Plain,
            "zone" => Self::Zone,
            _ => return None,
        })
    }
}

/// Parse `#rrggbb` or a palette name.
fn color(value: &str) -> Option<[u8; 3]> {
    if let Some(hex) = value.strip_prefix('#').filter(|h| h.len() == 6) {
        let channel = |i: usize| u8::from_str_radix(hex.get(i..i.saturating_add(2))?, 16).ok();
        return Some([channel(0)?, channel(2)?, channel(4)?]);
    }
    tone(value)
}

impl Registry {
    /// Add or replace the kind for `key` from a [`KindSpec`].
    ///
    /// # Errors
    /// Returns an error when `like` names no kind, or a role, shape or color is unknown.
    pub fn define(&mut self, key: &str, spec: &KindSpec) -> Result<(), SpecError> {
        let unknown =
            |field: &'static str, value: &str| SpecError::unknown_value(key, field, value);
        let mut kind = match &spec.like {
            Some(like) => self
                .kind(like)
                .ok_or_else(|| SpecError::unknown_base(key, like))?,
            None => Kind::new(Role::Plain, Body::None),
        };
        let tint = spec
            .color
            .as_deref()
            .map(|c| color(c).ok_or_else(|| unknown("color", c)))
            .transpose()?;
        if let Some(name) = &spec.role {
            kind.role = Role::from_name(name).ok_or_else(|| unknown("role", name))?;
        }
        kind.body = match (spec.shape.as_deref(), &spec.artwork) {
            (Some("host"), _) => Body::Host,
            (Some("none"), _) => Body::None,
            (Some(shape), artwork) if Mount::from_name(shape).is_some() => {
                let id = artwork
                    .clone()
                    .ok_or_else(|| SpecError::needs_artwork(key, shape))?;
                Body::Artwork {
                    id,
                    mount: Mount::from_name(shape),
                    color: tint,
                }
            }
            (Some(shape), _) if Container::from_name(shape).is_some() => Body::Container {
                shape: Container::from_name(shape).ok_or_else(|| unknown("shape", shape))?,
                color: tint,
            },
            (Some(shape), _) => {
                if Catalog::load(shape).is_err() {
                    return Err(unknown("shape", shape));
                }
                Body::Catalog(shape.to_owned())
            }
            (None, Some(id)) => Body::Artwork {
                id: id.clone(),
                mount: None,
                color: tint,
            },
            (None, None) => recolor(kind.body, tint),
        };
        if let Some(platform) = &spec.platform {
            kind.platform = Some(platform.clone());
        }
        if let Some(size) = spec.size {
            kind.size = size;
        }
        if let Some(every) = spec.every_host {
            kind.every_host = every;
        }
        self.insert(key, kind);
        Ok(())
    }
}

/// `body` in `tint`, where it has a color.
fn recolor(body: Body, tint: Option<[u8; 3]>) -> Body {
    let Some(tint) = tint else {
        return body;
    };
    match body {
        Body::Artwork { id, mount, .. } => Body::Artwork {
            id,
            mount,
            color: Some(tint),
        },
        Body::Module { svg, .. } => Body::Module { svg, color: tint },
        Body::Container { shape, .. } => Body::Container {
            shape,
            color: Some(tint),
        },
        other @ (Body::Catalog(_) | Body::Host | Body::None) => other,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn spec(json: &str) -> KindSpec {
        serde_json::from_str(json).unwrap()
    }

    #[test]
    fn specs_extend_and_override_the_registry() {
        let mut registry = Registry::builtin();
        registry
            .define("my/worker", &spec(r#"{"like":"k8s/pod","color":"grape"}"#))
            .unwrap();
        let worker = registry.kind("my/worker").unwrap();
        assert_eq!(worker.role, Role::Workload);
        assert!(matches!(worker.body, Body::Module { color, .. } if Some(color) == tone("grape")));

        registry
            .define(
                "nomad/client",
                &spec(r#"{"role":"host","shape":"host","platform":"nomad"}"#),
            )
            .unwrap();
        let host = registry.kind("nomad/client").unwrap();
        assert_eq!((host.role, host.body), (Role::Host, Body::Host));
        assert_eq!(host.platform.as_deref(), Some("nomad"));

        registry
            .define(
                "k8s/pod",
                &spec(r##"{"like":"k8s/pod","shape":"cargo","color":"#112233"}"##),
            )
            .unwrap();
        assert_eq!(
            registry.kind("k8s/pod").unwrap().body,
            Body::Container {
                shape: Container::Cargo,
                color: Some([0x11, 0x22, 0x33])
            }
        );
        registry
            .define("box", &spec(r#"{"shape":"server/server-cube","size":2}"#))
            .unwrap();
        assert_eq!(registry.kind("box").unwrap().size, 2.0);
    }

    #[test]
    fn bad_specs_are_rejected() {
        let mut registry = Registry::builtin();
        for (json, error) in [
            (r#"{"like":"nope"}"#, "`like` names no kind"),
            (r#"{"role":"boss"}"#, "unknown role 'boss'"),
            (r#"{"shape":"network"}"#, "needs `artwork`"),
            (r#"{"shape":"blob"}"#, "unknown shape 'blob'"),
            (r##"{"color":"#12"}"##, "unknown color"),
        ] {
            let message = registry.define("x", &spec(json)).unwrap_err().to_string();
            assert!(message.contains(error), "{message}");
        }
        assert!(serde_json::from_str::<KindSpec>(r#"{"colour":"red"}"#).is_err());
    }
}
