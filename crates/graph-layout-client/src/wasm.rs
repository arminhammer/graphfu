//! JavaScript bindings exported through `wasm-bindgen`.
//!
//! Options are plain JS objects (see the TypeScript interfaces below); `undefined` or `null`
//! means "use the defaults". Errors are thrown as JS `Error`s.

use serde::Serialize;
use wasm_bindgen::prelude::*;

use crate::LayoutOptions;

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
}

export type Projection = "flat" | "isometric";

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
}

export interface LayoutOptions {
  strategy?: Strategy;
  targetAspectRatio?: number;
  octolinear?: boolean;
  svg?: SvgOptions;
  projection?: Projection;
  iso?: IsoOptions;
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

/// Crate version string.
#[wasm_bindgen]
#[must_use]
pub fn version() -> String {
    crate::version().to_owned()
}
