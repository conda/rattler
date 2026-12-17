use rattler_conda_types::{ParseStrictness, VersionWithSource};
use wasm_bindgen::prelude::wasm_bindgen;
use wasm_bindgen_futures::js_sys::JsString;

use crate::{JsError, parse_strictness::JsParseStrictness, version::JsVersion};

/// Holds a version and the string it was created from. This is useful if you
/// want to retain the original string the version was created from. This might
/// be useful in cases where you have multiple strings that are represented by
/// the same `Version` but you still want to be able to distinguish them.
///
/// The string `1.0` and `1.01` represent the same version. When you print the
/// parsed version though it will come out as `1.0`. You loose the original
/// representation. This struct stores the original source string.
///
/// @public
#[wasm_bindgen(js_name = "VersionWithSource")]
#[repr(transparent)]
#[derive(Clone, Eq, PartialEq)]
pub struct JsVersionWithSource {
    inner: VersionWithSource,
}

impl From<VersionWithSource> for JsVersionWithSource {
    fn from(value: VersionWithSource) -> Self {
        JsVersionWithSource { inner: value }
    }
}

impl From<JsVersionWithSource> for VersionWithSource {
    fn from(value: JsVersionWithSource) -> Self {
        value.inner
    }
}

impl AsRef<VersionWithSource> for JsVersionWithSource {
    fn as_ref(&self) -> &VersionWithSource {
        &self.inner
    }
}

#[wasm_bindgen(js_class = "VersionWithSource")]
impl JsVersionWithSource {
    /// Constructs a new `VersionWithSource` from a string representation.
    #[wasm_bindgen(constructor)]
    pub fn new(
        #[wasm_bindgen(param_description = "The string representation of the version.")]
        source: &str,
        #[wasm_bindgen(
            param_description = "The strictness of the parser. Defaults to `\"lenient\"`, which reads `-` as `_`, also in the stored source. `\"strict\"` rejects `-`."
        )]
        parse_strictness: Option<JsParseStrictness>,
    ) -> Result<Self, JsError> {
        let parse_strictness = parse_strictness
            .map(TryFrom::try_from)
            .transpose()?
            .unwrap_or(ParseStrictness::Lenient);

        Ok(Self {
            inner: VersionWithSource::from_str(source, parse_strictness)?,
        })
    }

    #[wasm_bindgen(getter)]
    pub fn version(&self) -> JsVersion {
        JsVersion::from(self.inner.version().clone())
    }

    #[wasm_bindgen(getter)]
    pub fn source(&self) -> JsString {
        let source: &str = &self.inner.as_str();
        JsString::from(source)
    }
}
