//! One layout's routing results, so that identical placements are routed only once.

use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use crate::ir::NodeSpec;
use crate::layout::LayoutResult;

/// A routed drawing and its rank.
type Routed = (f64, LayoutResult);

/// What routing needs besides the placed nodes: the node specs of one document, and the drawings
/// already routed for it.
///
/// Many race variants differ only in settings that leave a strategy's placement unchanged, so
/// they ask for the same routes again. Routing is a pure function of the document and its key,
/// which makes reusing a drawing indistinguishable from routing it again. A `Routing` must only
/// be used with one document.
pub(super) struct Routing<'a> {
    /// The document's node specs by id.
    pub(super) specs: &'a BTreeMap<String, &'a NodeSpec>,
    routed: Mutex<HashMap<String, Arc<OnceLock<Routed>>>>,
}

impl<'a> Routing<'a> {
    /// An empty cache for a document with these node specs.
    pub(super) fn new(specs: &'a BTreeMap<String, &'a NodeSpec>) -> Self {
        Self {
            specs,
            routed: Mutex::default(),
        }
    }

    /// The drawing stored under `key`, calling `route` for it the first time. `key` must cover
    /// every input of `route`; a thread asking for a key being routed waits for that drawing.
    pub(super) fn get_or_route(&self, key: String, route: impl FnOnce() -> Routed) -> Routed {
        let cell = Arc::clone(
            self.routed
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(key)
                .or_default(),
        );
        cell.get_or_init(route).clone()
    }
}
