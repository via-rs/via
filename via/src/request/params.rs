use std::borrow::Cow;
use std::str::FromStr;

use crate::error::{Error, ResultExt};
use crate::util::UriEncoding;

pub struct PathParam<'a, 'b> {
    encoding: UriEncoding,
    source: &'a str,
    param: Option<&'a via_router::PathParam>,
    name: &'b str,
}

#[derive(Clone, Copy)]
pub struct PathParams<'a> {
    path: &'a str,
    spans: &'a [via_router::PathParam],
}

pub(crate) fn get<'a>(
    spans: &'a [via_router::PathParam],
    name: &str,
) -> Option<&'a via_router::PathParam> {
    spans.iter().find(|param| name == param.ident())
}

impl<'a> PathParams<'a> {
    pub(crate) fn new(path: &'a str, spans: &'a [via_router::PathParam]) -> Self {
        Self { path, spans }
    }

    pub fn get<'b>(&self, name: &'b str) -> PathParam<'a, 'b> {
        PathParam::new(self.path, get(self.spans, name), name)
    }
}

impl<'a, 'b> PathParam<'a, 'b> {
    #[inline]
    pub(crate) fn new(
        source: &'a str,
        param: Option<&'a via_router::PathParam>,
        name: &'b str,
    ) -> Self {
        Self {
            encoding: UriEncoding::Unencoded,
            source,
            param,
            name,
        }
    }

    /// Returns a new `Param` that will percent-decode the parameter value with
    /// when the parameter is converted to a result.
    ///
    #[inline]
    pub fn percent_decode(self) -> Self {
        Self {
            encoding: UriEncoding::Percent,
            ..self
        }
    }

    /// Calls [`str::parse`] on the parameter value if it exists and returns the
    /// result. If the param is encoded, it will be decoded before it is parsed.
    ///
    pub fn parse<U>(self) -> Result<U, Error>
    where
        U: FromStr,
        Error: From<U::Err>,
    {
        self.into_result()
            .and_then(|value| value.as_ref().parse().or_bad_request())
    }

    pub fn ok(self) -> Result<Option<Cow<'a, str>>, Error> {
        self.param
            .and_then(|param| param.slice(self.source))
            .map(|value| self.encoding.decode_as(self.name, value))
            .transpose()
    }

    /// Converts `self` into `Result<Option<T>, Error>` by calling the provided
    /// closure.
    ///
    /// This provides a way to apply a fallible operation to the optional value
    /// contained in `self` without bailing out of lazy evaluation.
    ///
    /// If an error occurs during the conversion, a 400 Bad Request response is
    /// returned.
    ///
    /// # Example
    ///
    /// ```
    /// use uuid::Uuid;
    /// use via::{Next, Request, Response};
    ///
    /// async fn hello(request: Request, _: Next) -> via::Result {
    ///     // Parse errors occur when the conversion is performed.
    ///     let id_opt: Option<Uuid> = request.param("id").ok_and_then(str::parse)?;
    ///
    ///     if let Some(id) = id_opt {
    ///         Response::build().text(format!("Hello, {}!", id))
    ///     } else {
    ///         Response::build().status(404).text("not found.")
    ///     }
    /// }
    /// ```
    pub fn ok_and_then<F, T, E>(self, op: F) -> Result<Option<T>, Error>
    where
        F: FnOnce(&str) -> Result<T, E>,
        Error: From<E>,
    {
        let Some(encoded) = self.param.and_then(|param| param.slice(self.source)) else {
            return Ok(None);
        };

        self.encoding
            .decode_as(self.name, encoded)
            .and_then(|decoded| op(decoded.as_ref()).or_bad_request())
            .map(Some)
    }
}

impl<'a, 'b> ResultExt for PathParam<'a, 'b> {
    type Output = Cow<'a, str>;

    /// Returns a result with the parameter value if it exists.
    #[inline]
    fn into_result(self) -> Result<Self::Output, Error> {
        self.param
            .and_then(|param| param.slice(self.source))
            .ok_or_else(|| Error::require_path_param(self.name))
            .and_then(|value| self.encoding.decode_as(self.name, value))
    }
}
