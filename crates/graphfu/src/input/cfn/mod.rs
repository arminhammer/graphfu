//! `CloudFormation` templates, and the CDK stacks synthesized to them, as compound graphs.
//!
//! A template is read ([`Template::parse`]), its resources related to each other ([`Model`]:
//! where they run, what belongs to what, who acts on or uses whom) and drawn as a
//! [`GraphDocument`](graphfu_engine::GraphDocument) ([`to_document`]) for the layout
//! engine. The templates the CDK synthesizes (`cdk synth`) and plain `CloudFormation`, as JSON or
//! YAML with the short intrinsic tags, are read alike; the CDK's construct paths, when a
//! template has them, group what was made together.
//!
//! ```
//! use graphfu::input::cfn::{GraphOptions, templates_to_graph};
//!
//! let json = r#"{"Resources": {"Bucket": {"Type": "AWS::S3::Bucket"}}}"#;
//! let graph = templates_to_graph(json, &GraphOptions::default())?;
//! assert_eq!(graph.doc.leaf_node_count(), 1);
//! # Ok::<(), graphfu::input::cfn::TemplateError>(())
//! ```

#[cfg(not(target_arch = "wasm32"))]
pub mod assembly;
pub mod catalog;
pub mod graph;
pub mod model;
pub mod refs;
pub mod template;

pub use graph::{Graph, GraphOptions, Grouping, display_name, kind_label, to_document};
pub use model::{
    ContainerDef, Endpoint, Folded, Home, Model, Outside, Relation, RelationKind, ResourceKey,
    Stack, Task,
};
pub use template::{Resource, Template, TemplateError};

/// Split `text` into the templates it holds. A single template is one; several are separated by
/// lines that start with `---`, the rest of which names the stack that follows.
#[must_use]
pub fn split_templates(text: &str) -> Vec<(Option<String>, String)> {
    let mut documents: Vec<(Option<String>, String)> = Vec::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("---") {
            let name = rest.trim();
            documents.push(((!name.is_empty()).then(|| name.to_owned()), String::new()));
        } else {
            if documents.is_empty() {
                documents.push((None, String::new()));
            }
            if let Some((_, body)) = documents.last_mut() {
                body.push_str(line);
                body.push('\n');
            }
        }
    }
    documents.retain(|(_, body)| !body.trim().is_empty());
    documents
}

/// The name of a stack: the stack construct of the CDK's paths, or `template`.
fn stack_name(template: &Template, index: usize, count: usize) -> String {
    let from_path = template
        .resources
        .iter()
        .find_map(|r| r.cdk_path()?.split('/').next().map(str::to_owned));
    from_path.unwrap_or_else(|| {
        if count == 1 {
            "template".to_owned()
        } else {
            format!("template-{}", index.saturating_add(1))
        }
    })
}

/// Read `text` (one or several templates, see [`split_templates`]) as stacks. A stack of the
/// same name as an earlier one is numbered.
///
/// # Errors
///
/// Returns [`TemplateError`] when a document is not a template.
pub fn parse_stacks(text: &str) -> Result<Vec<Stack>, TemplateError> {
    let documents = split_templates(text);
    let count = documents.len();
    let mut stacks: Vec<Stack> = Vec::new();
    for (index, (name, body)) in documents.into_iter().enumerate() {
        let template = Template::parse(&body)?;
        let mut name = name.unwrap_or_else(|| stack_name(&template, index, count));
        let base = name.clone();
        let mut n = 2_usize;
        while stacks.iter().any(|s| s.name == name) {
            name = format!("{base}-{n}");
            n = n.saturating_add(1);
        }
        stacks.push(Stack { name, template });
    }
    if stacks.is_empty() {
        return Err(TemplateError::no_resources());
    }
    Ok(stacks)
}

/// Parse `text` as one or several templates and draw them.
///
/// # Errors
///
/// Returns [`TemplateError`] when a document is not a template.
pub fn templates_to_graph(text: &str, options: &GraphOptions) -> Result<Graph, TemplateError> {
    Ok(to_document(&Model::new(parse_stacks(text)?), options))
}

#[cfg(test)]
mod key_order_tests {
    use super::*;

    // `preserve_order` is on for `serde_json` (`d2-rs` enables it), so the reader sorts.
    #[test]
    fn the_order_of_a_templates_keys_does_not_change_the_drawing() {
        let queue = r#""Queue":{"Type":"AWS::SQS::Queue"}"#;
        let topic = r#""Topic":{"Type":"AWS::SNS::Topic"}"#;
        let draw = |first: &str, second: &str| {
            let text = format!(r#"{{"Resources":{{{first},{second}}}}}"#);
            templates_to_graph(&text, &GraphOptions::default()).unwrap()
        };
        assert_eq!(draw(queue, topic), draw(topic, queue));
    }
}
