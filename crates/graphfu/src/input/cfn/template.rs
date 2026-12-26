//! A `CloudFormation` template, as JSON or YAML (including the short intrinsic tags such as
//! `!Ref` and `!GetAtt`), read into resources.

use std::backtrace::Backtrace;
use std::collections::BTreeMap;
use std::error::Error;
use std::fmt;

use serde_json::{Map, Value};

/// A `CloudFormation` template could not be read.
#[derive(Debug)]
pub struct TemplateError {
    kind: Box<TemplateErrorKind>,
    captured: Backtrace,
}

/// What went wrong.
#[derive(Debug)]
enum TemplateErrorKind {
    Syntax { message: String },
    NoResources,
    NoType { id: String },
}

impl TemplateError {
    fn of(kind: TemplateErrorKind) -> Self {
        Self {
            kind: Box::new(kind),
            captured: Backtrace::capture(),
        }
    }

    pub(crate) fn syntax(message: String) -> Self {
        Self::of(TemplateErrorKind::Syntax { message })
    }

    pub(crate) fn no_resources() -> Self {
        Self::of(TemplateErrorKind::NoResources)
    }

    pub(crate) fn no_type(id: String) -> Self {
        Self::of(TemplateErrorKind::NoType { id })
    }

    /// The text is not JSON or YAML.
    #[must_use]
    pub fn is_syntax(&self) -> bool {
        matches!(*self.kind, TemplateErrorKind::Syntax { .. })
    }

    /// The document has no `Resources` mapping.
    #[must_use]
    pub fn is_no_resources(&self) -> bool {
        matches!(*self.kind, TemplateErrorKind::NoResources)
    }

    /// A resource has no `Type`.
    #[must_use]
    pub fn is_no_type(&self) -> bool {
        matches!(*self.kind, TemplateErrorKind::NoType { .. })
    }

    /// Where the error was created; empty unless `RUST_BACKTRACE` is set.
    #[must_use]
    pub const fn backtrace(&self) -> &Backtrace {
        &self.captured
    }
}

impl fmt::Display for TemplateError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &*self.kind {
            TemplateErrorKind::Syntax { message } => write!(f, "not a valid template: {message}"),
            TemplateErrorKind::NoResources => {
                f.write_str("not a CloudFormation template: no `Resources`")
            }
            TemplateErrorKind::NoType { id } => write!(f, "resource `{id}` has no `Type`"),
        }
    }
}

impl Error for TemplateError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match &*self.kind {
            TemplateErrorKind::Syntax { .. }
            | TemplateErrorKind::NoResources
            | TemplateErrorKind::NoType { .. } => None,
        }
    }
}

/// One resource of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Resource {
    /// Logical ID.
    pub id: String,
    /// Resource type, e.g. `AWS::Lambda::Function` or `Custom::Thing`.
    pub kind: String,
    /// `Properties` (`null` when there are none).
    pub properties: Value,
    /// `DependsOn`, as a list.
    pub depends_on: Vec<String>,
    /// `Condition`.
    pub condition: Option<String>,
    /// `Metadata`.
    pub metadata: Value,
}

impl Resource {
    /// The value at JSON `pointer` in the properties.
    #[must_use]
    pub fn property(&self, pointer: &str) -> Option<&Value> {
        self.properties.pointer(pointer)
    }

    /// The string at `pointer` in the properties.
    #[must_use]
    pub fn str_property(&self, pointer: &str) -> Option<&str> {
        self.property(pointer)?.as_str()
    }

    /// The CDK construct path (`Stack/Construct/Child/Resource`) the resource was synthesized
    /// from, if the template comes from the CDK.
    #[must_use]
    pub fn cdk_path(&self) -> Option<&str> {
        self.metadata.get("aws:cdk:path")?.as_str()
    }

    /// The service namespace, e.g. `Lambda` for `AWS::Lambda::Function`; the first segment for
    /// custom resources.
    #[must_use]
    pub fn service(&self) -> &str {
        let mut parts = self.kind.split("::");
        match (parts.next(), parts.next()) {
            (Some("AWS"), Some(service)) => service,
            (Some(first), _) => first,
            (None, _) => "",
        }
    }
}

/// An output of a template.
#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub struct Output {
    /// Name of the output.
    pub name: String,
    /// `Value`.
    pub value: Value,
    /// `Export.Name`, when other stacks can import it.
    pub export: Option<Value>,
}

/// A parsed template.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
#[non_exhaustive]
pub struct Template {
    /// Resources in logical ID order.
    pub resources: Vec<Resource>,
    /// Parameter names.
    pub parameters: Vec<String>,
    /// Outputs.
    pub outputs: Vec<Output>,
}

impl Template {
    /// Read `text` as a template.
    ///
    /// # Errors
    ///
    /// Returns [`TemplateError`] when `text` is not a template.
    pub fn parse(text: &str) -> Result<Self, TemplateError> {
        let mut root = if text.trim_start().starts_with('{') {
            serde_json::from_str::<Value>(text).map_err(|e| TemplateError::syntax(e.to_string()))?
        } else {
            let yaml = serde_norway::from_str::<serde_norway::Value>(text)
                .map_err(|e| TemplateError::syntax(e.to_string()))?;
            from_yaml(yaml)
        };
        // Sorted, so that key order never changes a drawing: `d2-rs` turns on `serde_json`'s
        // `preserve_order` for the whole build.
        root.sort_all_objects();
        let resources = root
            .get("Resources")
            .and_then(Value::as_object)
            .ok_or_else(TemplateError::no_resources)?;
        let resources = resources
            .iter()
            .map(|(id, body)| {
                let kind = body
                    .get("Type")
                    .and_then(Value::as_str)
                    .ok_or_else(|| TemplateError::no_type(id.clone()))?;
                let depends_on = match body.get("DependsOn") {
                    Some(Value::String(one)) => vec![one.clone()],
                    Some(Value::Array(many)) => many
                        .iter()
                        .filter_map(|v| v.as_str().map(str::to_owned))
                        .collect(),
                    _ => Vec::new(),
                };
                Ok(Resource {
                    id: id.clone(),
                    kind: kind.to_owned(),
                    properties: body.get("Properties").cloned().unwrap_or(Value::Null),
                    depends_on,
                    condition: body
                        .get("Condition")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    metadata: body.get("Metadata").cloned().unwrap_or(Value::Null),
                })
            })
            .collect::<Result<Vec<_>, TemplateError>>()?;
        let parameters = root
            .get("Parameters")
            .and_then(Value::as_object)
            .map_or_else(Vec::new, |p| p.keys().cloned().collect());
        let outputs =
            root.get("Outputs")
                .and_then(Value::as_object)
                .map_or_else(Vec::new, |outputs| {
                    outputs
                        .iter()
                        .map(|(name, body)| Output {
                            name: name.clone(),
                            value: body.get("Value").cloned().unwrap_or(Value::Null),
                            export: body.pointer("/Export/Name").cloned(),
                        })
                        .collect()
                });
        Ok(Self {
            resources,
            parameters,
            outputs,
        })
    }

    /// The resource with logical ID `id`.
    #[must_use]
    pub fn resource(&self, id: &str) -> Option<&Resource> {
        self.resources.iter().find(|r| r.id == id)
    }

    /// Resource counts by type.
    #[must_use]
    pub fn type_counts(&self) -> BTreeMap<&str, usize> {
        let mut counts = BTreeMap::new();
        for resource in &self.resources {
            {
                let slot: &mut usize = counts.entry(resource.kind.as_str()).or_default();
                *slot = slot.saturating_add(1);
            };
        }
        counts
    }
}

/// YAML as JSON, with the short intrinsic tags (`!Ref x`, `!GetAtt a.b`, `!Sub …`) in their
/// long form (`{"Ref": "x"}`, `{"Fn::GetAtt": ["a", "b"]}`, `{"Fn::Sub": …}`).
fn from_yaml(value: serde_norway::Value) -> Value {
    use serde_norway::Value as Yaml;
    match value {
        Yaml::Null => Value::Null,
        Yaml::Bool(b) => Value::Bool(b),
        Yaml::Number(n) => n
            .as_i64()
            .map(Value::from)
            .or_else(|| n.as_u64().map(Value::from))
            .or_else(|| n.as_f64().map(Value::from))
            .unwrap_or(Value::Null),
        Yaml::String(s) => Value::String(s),
        Yaml::Sequence(items) => Value::Array(items.into_iter().map(from_yaml).collect()),
        Yaml::Mapping(map) => Value::Object(
            map.into_iter()
                .map(|(k, v)| {
                    let key = match k {
                        Yaml::String(s) => s,
                        other @ (Yaml::Null
                        | Yaml::Bool(_)
                        | Yaml::Number(_)
                        | Yaml::Sequence(_)
                        | Yaml::Mapping(_)
                        | Yaml::Tagged(_)) => serde_norway::to_string(&other)
                            .unwrap_or_default()
                            .trim()
                            .to_owned(),
                    };
                    (key, from_yaml(v))
                })
                .collect::<Map<_, _>>(),
        ),
        Yaml::Tagged(tagged) => {
            let tag = tagged.tag.to_string();
            let tag = tag.trim_start_matches('!');
            let inner = from_yaml(tagged.value);
            let (key, inner) = match tag {
                "Ref" => ("Ref".to_owned(), inner),
                "Condition" => ("Condition".to_owned(), inner),
                // `!GetAtt a.b` is `["a", "b"]`; the first dot splits resource from attribute.
                "GetAtt" => (
                    "Fn::GetAtt".to_owned(),
                    match inner {
                        Value::String(s) => {
                            Value::Array(s.splitn(2, '.').map(Value::from).collect())
                        }
                        other @ (Value::Null
                        | Value::Bool(_)
                        | Value::Number(_)
                        | Value::Array(_)
                        | Value::Object(_)) => other,
                    },
                ),
                other => (format!("Fn::{other}"), inner),
            };
            Value::Object(Map::from_iter([(key, inner)]))
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn counts_resources_by_type() {
        let template = Template::parse(
            r#"{"Resources": {"A": {"Type": "AWS::SQS::Queue"}, "B": {"Type": "AWS::SQS::Queue"}}}"#,
        )
        .unwrap();
        assert_eq!(template.type_counts().get("AWS::SQS::Queue"), Some(&2));
    }

    use super::*;

    #[test]
    fn yaml_short_tags_become_long_intrinsics() {
        let text = "Resources:\n  Fn:\n    Type: AWS::Lambda::Function\n    DependsOn: Role\n    Properties:\n      Role: !GetAtt Role.Arn\n      Bucket: !Ref Bucket\n      Name: !Sub '${AWS::StackName}-${Bucket}'\n";
        let template = Template::parse(text).unwrap();
        let fun = template.resource("Fn").unwrap();
        assert_eq!(
            fun.property("/Role"),
            Some(&serde_json::json!({"Fn::GetAtt": ["Role", "Arn"]}))
        );
        assert_eq!(
            fun.property("/Bucket"),
            Some(&serde_json::json!({"Ref": "Bucket"}))
        );
        assert_eq!(fun.depends_on, ["Role"]);
        assert_eq!(fun.service(), "Lambda");
    }

    #[test]
    fn json_templates_and_errors() {
        let json = r#"{"Resources": {"B": {"Type": "AWS::S3::Bucket", "Metadata": {"aws:cdk:path": "S/B/Resource"}}}}"#;
        let template = Template::parse(json).unwrap();
        assert_eq!(template.resources[0].cdk_path(), Some("S/B/Resource"));
        assert!(Template::parse("{}").is_err_and(|e| e.is_no_resources()));
        assert!(Template::parse(r#"{"Resources": {"A": {}}}"#).is_err_and(|e| e.is_no_type()));
    }
}
