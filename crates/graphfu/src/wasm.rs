//! JavaScript bindings exported through `wasm-bindgen`.
//!
//! Options are plain JS objects (see the TypeScript interfaces below); `undefined` or `null`
//! means "use the defaults". Errors are thrown as JS `Error`s.

use crate::diff::DiffView;
use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::{LayoutOptions, Scene};

#[wasm_bindgen(typescript_custom_section)]
const TS_TYPES: &str = r#"
export type Strategy =
  | "auto" | "layered" | "ortho-tree" | "grid-pack" | "constrained-stress" | "hola-arcol";

export interface SvgOptions {
  background?: string;
  fontFamily?: string;
  renderPorts?: boolean;
  edgeCornerRadius?: number;
  edgeHops?: boolean;
  animations?: boolean;
}

export type Projection = "flat" | "isometric" | "plan" | "switch";

export type LayoutProfile = "diagram" | "spatial";

export interface IconEntry {
  file: string;
  viewBox: [number, number, number, number];
  anchor: [number, number];
  footprintWidth: number;
}

export interface IconPack {
  name?: string;
  attribution?: string;
  icons: Record<string, IconEntry>;
}

export interface IsoOptions {
  footprint?: number;
  blockHeightRatio?: number;
  shadows?: boolean;
  iconPack?: IconPack;
  iconBaseUrl?: string;
  generatedIcons?: boolean;
  kinds?: Record<string, KindSpec>;
}

export interface KindSpec {
  like?: string;
  role?: "host" | "workload" | "replica-group" | "resource" | "network" | "storage" | "plain" | "zone";
  artwork?: string;
  shape?: string;
  color?: string;
  platform?: string;
  size?: number;
  everyHost?: boolean;
}

export type InputFormat = "d2" | "kubernetes" | "cloudformation" | "mermaid";

export interface KubernetesOptions {
  namespace?: string;
  grouping?: "namespace" | "component";
}

export interface CloudFormationOptions {
  grouping?: "stack" | "construct";
}

export interface LayoutOptions {
  input?: InputFormat;
  kubernetes?: KubernetesOptions;
  cloudformation?: CloudFormationOptions;
  strategy?: Strategy;
  targetAspectRatio?: number;
  octolinear?: boolean;
  svg?: SvgOptions;
  projection?: Projection;
  iso?: IsoOptions;
  profile?: LayoutProfile;
}
"#;

#[wasm_bindgen]
extern "C" {
    /// JS object matching the `LayoutOptions` TypeScript interface.
    #[wasm_bindgen(typescript_type = "LayoutOptions")]
    pub type JsLayoutOptions;
}

fn options(value: Option<JsValue>) -> Result<LayoutOptions, JsError> {
    let Some(value) = value.filter(|v| !v.is_null() && !v.is_undefined()) else {
        return Ok(LayoutOptions::default());
    };
    serde_wasm_bindgen::from_value(value)
        .map_err(|err| JsError::new(&format!("invalid options: {err}")))
}

fn to_js(value: &impl Serialize) -> Result<JsValue, JsError> {
    value
        .serialize(&serde_wasm_bindgen::Serializer::json_compatible())
        .map_err(|err| JsError::new(&err.to_string()))
}

/// Lay out D2 source and return the rendered SVG string.
///
/// # Errors
///
/// Throws if the options are malformed or the source cannot be parsed or laid out.
#[wasm_bindgen]
pub fn layout(source: &str, options: Option<JsLayoutOptions>) -> Result<String, JsError> {
    let options = self::options(options.map(Into::into))?;
    crate::layout_svg(source, &options).map_err(|err| JsError::new(&err.to_string()))
}

/// Lay out D2 source and return the raw geometry (nodes, ports, edges, canvas).
///
/// # Errors
///
/// Throws if the options are malformed or the source cannot be parsed or laid out.
#[wasm_bindgen(js_name = layoutGeometry)]
pub fn layout_geometry(source: &str, options: Option<JsLayoutOptions>) -> Result<JsValue, JsError> {
    let options = self::options(options.map(Into::into))?;
    let result =
        crate::layout_geometry(source, &options).map_err(|err| JsError::new(&err.to_string()))?;
    to_js(&result)
}

/// A diagram laid out once by [`layout_scene`], ready to draw in any view.
#[derive(Debug)]
#[wasm_bindgen(js_name = Scene)]
pub struct JsScene(Scene);

#[wasm_bindgen(js_class = Scene)]
impl JsScene {
    /// Draw the scene. Only the drawing options (`projection`, `svg`, `iso`) are used; the
    /// layout is never recomputed.
    ///
    /// # Errors
    ///
    /// Throws if the options are malformed.
    pub fn render(&self, options: Option<JsLayoutOptions>) -> Result<String, JsError> {
        let options = self::options(options.map(Into::into))?;
        Ok(crate::render_scene(&self.0, &options))
    }

    /// The laid-out geometry (nodes, ports, edges, canvas).
    ///
    /// # Errors
    ///
    /// Throws if the geometry cannot be converted to a JS value.
    pub fn geometry(&self) -> Result<JsValue, JsError> {
        to_js(&self.0.layout)
    }

    /// The layout profile the scene was computed with.
    #[must_use]
    pub fn profile(&self) -> String {
        match self.0.profile {
            crate::LayoutProfile::Diagram => "diagram",
            crate::LayoutProfile::Spatial => "spatial",
        }
        .to_owned()
    }
}

/// Lay out D2 source once and return a [`JsScene`] that can be drawn in several views, e.g.
/// toggled between isometric and top-down, without laying it out again.
///
/// # Errors
///
/// Throws if the options are malformed or the source cannot be parsed or laid out.
#[wasm_bindgen(js_name = layoutScene)]
pub fn layout_scene(source: &str, options: Option<JsLayoutOptions>) -> Result<JsScene, JsError> {
    let options = self::options(options.map(Into::into))?;
    crate::layout_scene(source, &options)
        .map(JsScene)
        .map_err(|err| JsError::new(&err.to_string()))
}

/// Lay out what changed from `before` to `after` and return `{ svg, changes }`, drawn as
/// `view`: `"diff"` (the default), `"before"` or `"after"`. The views share one layout.
///
/// # Errors
///
/// Throws if the options or view are malformed or a source cannot be parsed or laid out.
#[wasm_bindgen(js_name = layoutDiff)]
#[expect(
    clippy::needless_pass_by_value,
    reason = "wasm-bindgen takes JavaScript strings by value"
)]
pub fn layout_diff(
    before: &str,
    after: &str,
    options: Option<JsLayoutOptions>,
    view: Option<String>,
) -> Result<JsValue, JsError> {
    let options = self::options(options.map(Into::into))?;
    let view = match view.as_deref() {
        None | Some("diff") => DiffView::Diff,
        Some("before") => DiffView::Before,
        Some("after") => DiffView::After,
        Some("animation") => DiffView::Animation,
        Some(other) => return Err(JsError::new(&format!("unknown diff view: {other}"))),
    };
    let diff = crate::diff::layout_diff(before, after, &options)
        .map_err(|err| JsError::new(&err.to_string()))?;
    to_js(&serde_json::json!({
        "svg": crate::render_scene(&diff.view(view), &options),
        "changes": diff.entries,
    }))
}

/// Crate version string.
#[wasm_bindgen]
#[must_use]
pub fn version() -> String {
    crate::version().to_owned()
}
