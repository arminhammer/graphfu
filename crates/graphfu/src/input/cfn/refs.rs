//! What a resource's properties refer to: `Ref`, `Fn::GetAtt`, `Fn::Sub` and `Fn::ImportValue`.

use serde_json::Value;

/// How a property refers to something.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub enum Via {
    /// `Ref`.
    Ref,
    /// `Fn::GetAtt`.
    GetAtt,
    /// `${Name}` or `${Name.Attribute}` in `Fn::Sub`.
    Sub,
    /// `DependsOn`.
    DependsOn,
}

/// One reference found in a resource.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Reference {
    /// Logical ID of a resource or parameter in the template.
    pub target: String,
    /// The attribute read (`Arn`, `Endpoint.Address`), for `GetAtt` and `Sub`.
    pub attribute: Option<String>,
    /// Where in the properties: the JSON pointer of the property holding the reference, without
    /// the array indices (`/Environment/Variables/TABLE`).
    pub path: String,
    /// How the property refers to it.
    pub via: Via,
}

/// What a resource imports from another stack (`Fn::ImportValue`).
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[non_exhaustive]
pub struct Import {
    /// The export name, as far as it can be read without evaluating the template.
    pub name: String,
    /// Where in the properties.
    pub path: String,
}

/// Everything `value` refers to, with the property path of each reference.
#[must_use]
pub fn references(value: &Value) -> (Vec<Reference>, Vec<Import>) {
    let mut refs = Vec::new();
    let mut imports = Vec::new();
    walk(value, &mut Vec::new(), &mut refs, &mut imports);
    (refs, imports)
}

/// Pseudo parameters (`AWS::Region`) are not resources.
fn is_pseudo(name: &str) -> bool {
    name.starts_with("AWS::")
}

fn pointer(path: &[String]) -> String {
    path.iter().fold(String::new(), |mut out, segment| {
        out.push('/');
        out.push_str(segment);
        out
    })
}

fn walk(
    value: &Value,
    path: &mut Vec<String>,
    refs: &mut Vec<Reference>,
    imports: &mut Vec<Import>,
) {
    let here = |path: &[String]| pointer(path);
    match value {
        Value::Object(map) if map.len() == 1 => {
            let Some((key, inner)) = map.iter().next() else {
                return;
            };
            match (key.as_str(), inner) {
                ("Ref", Value::String(target)) if !is_pseudo(target) => refs.push(Reference {
                    target: target.clone(),
                    attribute: None,
                    path: here(path),
                    via: Via::Ref,
                }),
                ("Fn::GetAtt", inner) => {
                    let (target, attribute) = match inner {
                        Value::Array(parts) => (
                            parts.first().and_then(Value::as_str).map(str::to_owned),
                            parts.get(1).and_then(Value::as_str).map(str::to_owned),
                        ),
                        Value::String(s) => match s.split_once('.') {
                            Some((t, a)) => (Some(t.to_owned()), Some(a.to_owned())),
                            None => (Some(s.clone()), None),
                        },
                        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => {
                            (None, None)
                        }
                    };
                    if let Some(target) = target.filter(|t| !is_pseudo(t)) {
                        refs.push(Reference {
                            target,
                            attribute,
                            path: here(path),
                            via: Via::GetAtt,
                        });
                    }
                }
                ("Fn::Sub", inner) => {
                    let (text, vars) = match inner {
                        Value::String(s) => (Some(s.as_str()), None),
                        Value::Array(parts) => (
                            parts.first().and_then(Value::as_str),
                            parts.get(1).and_then(Value::as_object),
                        ),
                        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Object(_) => {
                            (None, None)
                        }
                    };
                    if let Some(text) = text {
                        for name in substitutions(text) {
                            if vars.is_some_and(|v| v.contains_key(&name)) || is_pseudo(&name) {
                                continue;
                            }
                            let (target, attribute) = match name.split_once('.') {
                                Some((t, a)) => (t.to_owned(), Some(a.to_owned())),
                                None => (name, None),
                            };
                            refs.push(Reference {
                                target,
                                attribute,
                                path: here(path),
                                via: Via::Sub,
                            });
                        }
                    }
                    if let Some(vars) = vars {
                        for value in vars.values() {
                            walk(value, path, refs, imports);
                        }
                    }
                }
                ("Fn::ImportValue", inner) => imports.push(Import {
                    name: import_name(inner),
                    path: here(path),
                }),
                // Other intrinsics (`Fn::Join`, `Fn::If`) are not properties.
                (intrinsic, inner) if intrinsic.starts_with("Fn::") => {
                    walk(inner, path, refs, imports);
                }
                _ => {
                    path.push(key.clone());
                    walk(inner, path, refs, imports);
                    path.pop();
                }
            }
        }
        Value::Object(map) => {
            for (key, inner) in map {
                path.push(key.clone());
                walk(inner, path, refs, imports);
                path.pop();
            }
        }
        // Array indices are not part of the path: a list of subnets is one property.
        Value::Array(items) => {
            for item in items {
                walk(item, path, refs, imports);
            }
        }
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
    }
}

/// The names in the `${…}` of a `Fn::Sub` string; `${!Literal}` is not one.
fn substitutions(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    let mut rest = text;
    while let Some((_, after)) = rest.split_once("${") {
        let Some((name, tail)) = after.split_once('}') else {
            break;
        };
        if !name.starts_with('!') && !name.is_empty() {
            names.push(name.to_owned());
        }
        rest = tail;
    }
    names
}

/// An export name, with what cannot be known without evaluating (`${AWS::StackName}`) kept as
/// it is written.
fn import_name(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Object(map) => match map.get("Fn::Sub") {
            Some(Value::String(s)) => s.clone(),
            Some(Value::Array(parts)) => parts
                .first()
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            Some(_) | None => {
                map.get("Fn::Join")
                    .and_then(Value::as_array)
                    .map_or_else(String::new, |parts| {
                        let separator = parts.first().and_then(Value::as_str).unwrap_or("");
                        parts
                            .get(1)
                            .and_then(Value::as_array)
                            .map_or_else(String::new, |items| {
                                items
                                    .iter()
                                    .map(|item| {
                                        item.as_str().map_or_else(|| "…".to_owned(), str::to_owned)
                                    })
                                    .collect::<Vec<_>>()
                                    .join(separator)
                            })
                    })
            }
        },
        Value::Null | Value::Bool(_) | Value::Number(_) | Value::Array(_) => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_every_kind_of_reference_with_its_property() {
        let value = json!({
            "Role": {"Fn::GetAtt": ["Role", "Arn"]},
            "Vpc": {"Subnets": [{"Ref": "A"}, {"Ref": "B"}]},
            "Env": {"Variables": {
                "T": {"Ref": "Table"},
                "U": {"Fn::Join": ["", ["https://", {"Fn::GetAtt": "Api.Domain"}, {"Ref": "AWS::Region"}]]},
                "S": {"Fn::Sub": ["${Bucket.Arn}/${!Literal}/${Local}/${AWS::Region}", {"Local": {"Ref": "Other"}}]}
            }},
            "Imp": {"Fn::ImportValue": {"Fn::Sub": "${AWS::StackName}-vpc"}}
        });
        let (mut refs, imports) = references(&value);
        refs.sort();
        let found: Vec<(&str, Option<&str>, &str, Via)> = refs
            .iter()
            .map(|r| {
                (
                    r.target.as_str(),
                    r.attribute.as_deref(),
                    r.path.as_str(),
                    r.via,
                )
            })
            .collect();
        assert_eq!(
            found,
            [
                ("A", None, "/Vpc/Subnets", Via::Ref),
                ("Api", Some("Domain"), "/Env/Variables/U", Via::GetAtt),
                ("B", None, "/Vpc/Subnets", Via::Ref),
                ("Bucket", Some("Arn"), "/Env/Variables/S", Via::Sub),
                ("Other", None, "/Env/Variables/S", Via::Ref),
                ("Role", Some("Arn"), "/Role", Via::GetAtt),
                ("Table", None, "/Env/Variables/T", Via::Ref),
            ]
        );
        assert_eq!(imports.len(), 1);
        assert_eq!(imports[0].name, "${AWS::StackName}-vpc");
    }
}
