//! URI query-string parsing and parameter access.
//!
//! This module provides an iterator for parsing URI query strings and
//! collections for accessing the resulting parameters.
//!
//! [`QueryParser`] parses a query string lazily, percent-decodes parameter
//! names and values, and validates decoded UTF-8. Parameters are separated
//! by literal `&` characters, with the first literal `=` separating the
//! name from the value. Percent-encoded delimiters are treated as data,
//! not structural separators.
//!
//! Empty parameters are ignored, while repeated parameter names are
//! preserved in their original order. Malformed percent-encoding, invalid
//! UTF-8, and query strings exceeding the parser's byte limit produce
//! HTTP 400 Bad Request errors.
//!
//! # Parameter collections
//!
//! Parsed parameters can be collected into either [`QueryParams`] or
//! [`QueryParamMap`], depending on the desired access pattern.
//!
//! - [`QueryParams`] retains parameters in their original order and
//!   provides sequential lookup through [`first`](QueryParams::first)
//!   and [`last`](QueryParams::last).
//! - [`QueryParamMap`] indexes parameters by name, providing efficient
//!   lookup while retaining duplicate values and their original order.
//!
//! Both representations preserve repeated parameter names. Neither
//! collection implicitly resolves duplicate parameters into a single value.
//!
//! # Parameter values
//!
//! A parameter can exist without having a non-empty value. For example,
//! `?flag` and `?flag=` both represent a parameter named `flag` with no
//! value.
//!
//! [`QueryParam`] exposes the parameter name and optional value separately.
//! [`QueryParams`] and [`QueryParamMap`] provide lookup methods that return
//! [`QueryParamValue`], allowing optional values to be accessed, parsed, or
//! converted through fallible operations.
//!
//! Missing values are preserved as `None` when using optional accessors.
//! Required-value conversions return an HTTP 400 Bad Request error when
//! the value is absent or cannot be parsed.
//!
//! # Example
//!
//! ```
//! use via::request::query::{QueryParams, QueryParser};
//!
//! let input = "category=books&category=electronics&sort=asc";
//! let params = QueryParser::new(input).collect::<via::Result<QueryParams>>()?;
//!
//! assert_eq!(params.first("category").ok(), Some("books"));
//! assert_eq!(params.last("category").ok(), Some("electronics"));
//! # Ok::<(), via::Error>(())
//! ```

mod param;
mod parser;

pub use param::{QueryParam, QueryParamMap, QueryParamValue, QueryParamValues, QueryParams};
pub use parser::QueryParser;
