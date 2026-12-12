use delegate::delegate;
use smallvec::{SmallVec, smallvec};
use std::borrow::Cow;
use std::collections::HashMap;
use std::slice;
use std::str::FromStr;

use crate::{Error, ResultExt};

/// A query parameter consisting of a name and an optional value.
///
/// The parameter's original representation is preserved, with the name and
/// value separated by the first literal `=` character.
///
/// A parameter without a value and a parameter with an empty value are both
/// represented as `None`.
///
/// For example, `?flag`, `?flag=`, and `?flag=value` have the following
/// representations:
///
/// | Parameter | `name()` | `value()` |
/// |---|---|---|
/// | `flag` | `flag` | `None` |
/// | `flag=` | `flag` | `None` |
/// | `flag=value` | `flag` | `Some("value")` |
#[derive(Clone, Debug)]
pub struct QueryParam<'a> {
    value: Cow<'a, str>,
    eq_at: usize,
}

/// A query parameter collection keyed by parameter name.
///
/// Unlike [`QueryParamVec`], this collection provides efficient lookup by
/// name. Duplicate parameters are retained and their original ordering is
/// preserved within each name.
///
/// [`QueryParamMap`] is preferred when a request is expected to have many
/// query params and the cost of allocating and hashing parameter names
/// outperforms the `O(n)` lookup cost associated with [`QueryParamVec`].
#[derive(Clone, Debug)]
pub struct QueryParamMap<'a> {
    source: QueryParamVec<'a>,
    values: HashMap<String, SmallVec<[usize; 1]>>,
}

/// An ordered collection of query parameters.
///
/// Parameters retain their original order, including duplicate names.
/// This allows callers to retrieve the first or last occurrence of a
/// parameter without discarding information about the original query.
#[derive(Clone, Debug)]
pub struct QueryParamVec<'a> {
    params: Vec<QueryParam<'a>>,
}

/// The optional value associated with a query parameter name.
///
/// This type distinguishes between a missing or valueless parameter and a
/// parameter containing a value. It also provides fallible conversion
/// methods for use when handling request parameters.
#[derive(Clone, Debug)]
pub struct QueryParamValue<'a> {
    name: &'static str,
    text: Option<&'a str>,
}

/// An ordered collection of values associated with a query parameter name.
///
/// Values are yielded in their original query-string order. Duplicate
/// parameters are retained.
#[derive(Clone, Debug)]
pub struct QueryParamValues<'a, 'b> {
    name: &'static str,
    source: &'b [QueryParam<'a>],
    indices: &'b [usize],
}

impl<'a> QueryParam<'a> {
    /// Returns the parameter name.
    pub fn name(&self) -> &str {
        let param = self.param();
        param.get(..self.eq_at).unwrap_or(param)
    }

    /// Returns the parameter value, if one exists.
    pub fn value(&self) -> Option<&str> {
        self.split().1
    }

    /// Splits the parameter into its name and optional value.
    pub fn split(&self) -> (&str, Option<&str>) {
        match self.param().split_at_checked(self.eq_at) {
            Some((name, "" | "=")) => (name, None),
            Some((name, value)) => (name, value.get(1..)),
            None => (self.param(), None),
        }
    }
}

impl<'a> QueryParam<'a> {
    pub(super) fn new(value: &'a str, eq_at: Option<usize>) -> Self {
        Self {
            value: Cow::Borrowed(value),
            eq_at: eq_at.unwrap_or(value.len()),
        }
    }

    delegate! {
        to self.param() {
            pub(super) fn is_empty(&self) -> bool;
        }
    }

    fn param(&self) -> &str {
        self.value.as_ref()
    }
}

impl QueryParam<'static> {
    #[inline]
    pub(super) fn owned(value: String, eq_at: Option<usize>) -> Self {
        let eq_at = eq_at.unwrap_or(value.len());

        Self {
            value: Cow::Owned(value),
            eq_at,
        }
    }
}

impl<'a> QueryParamMap<'a> {
    /// Returns `true` if a param with the provided name exists.
    pub fn contains(&self, predicate: &str) -> bool {
        self.values.contains_key(predicate)
    }

    /// Returns the values associated with the given parameter name.
    ///
    /// If the name occurs multiple times, all occurrences are retained
    /// in their original order.
    ///
    /// Returns an empty collection when no parameter with the given name
    /// exists.
    pub fn get(&self, name: &'static str) -> QueryParamValues<'a, '_> {
        QueryParamValues {
            name,
            source: self.source.as_slice(),
            indices: self.values.get(name).map_or(&[], AsRef::as_ref),
        }
    }
}

impl<'a> FromIterator<QueryParam<'a>> for QueryParamMap<'a> {
    fn from_iter<I>(iter: I) -> Self
    where
        I: IntoIterator<Item = QueryParam<'a>>,
    {
        let mut values = HashMap::<_, SmallVec<[usize; 1]>>::new();
        let source = iter.into_iter().collect::<QueryParamVec>();

        for (index, param) in source.iter().enumerate() {
            let key = param.name();

            if let Some(bucket) = values.get_mut(key) {
                bucket.push(index);
            } else {
                values.insert(key.to_owned(), smallvec![index]);
            }
        }

        Self { source, values }
    }
}

impl<'a> QueryParamVec<'a> {
    /// Returns an iterator over the parameters in their original order.
    pub fn iter(&self) -> slice::Iter<'_, QueryParam<'a>> {
        self.params.iter()
    }

    /// Returns `true` if a param with the provided name exists.
    pub fn contains(&self, predicate: &str) -> bool {
        self.iter().any(|param| param.name() == predicate)
    }

    /// Returns the first parameter with the given name.
    ///
    /// If the parameter occurs multiple times, only its first occurrence
    /// is considered. Returns a value of `None` if the parameter is absent
    /// or has no non-empty value.
    pub fn first(&self, predicate: &'static str) -> QueryParamValue<'_> {
        QueryParamValue {
            name: predicate,
            text: self
                .iter()
                .find_map(|param| {
                    let (name, value) = param.split();
                    (name == predicate).then_some(value)
                })
                .flatten(),
        }
    }

    /// Returns the last parameter with the given name.
    ///
    /// If the parameter occurs multiple times, only its last occurrence
    /// containing a non-empty value is considered. Returns a value of
    /// `None` if no matching parameter with a value exists.
    pub fn last(&self, predicate: &'static str) -> QueryParamValue<'_> {
        QueryParamValue {
            name: predicate,
            text: self.iter().rev().find_map(|param| {
                let (name, value) = param.split();
                if name == predicate { value } else { None }
            }),
        }
    }

    delegate! {
        to self.params {
            fn as_slice(&self) -> &[QueryParam<'a>];
        }
    }
}

impl<'a> FromIterator<QueryParam<'a>> for QueryParamVec<'a> {
    fn from_iter<I>(iter: I) -> Self
    where
        I: IntoIterator<Item = QueryParam<'a>>,
    {
        Self {
            params: FromIterator::from_iter(iter),
        }
    }
}

impl<'a> QueryParamValue<'a> {
    /// Returns the parameter value, if one exists.
    pub fn ok(self) -> Option<&'a str> {
        self.text
    }

    /// Applies a fallible operation to the parameter value, if one exists.
    ///
    /// Returns `Ok(None)` when the parameter has no value. Otherwise,
    /// invokes `op` with the parameter value and returns its result.
    ///
    /// Errors produced by `op` are converted into [`Error`] and mapped
    /// to a 400 Bad Request response.
    pub fn ok_and_then<F, T, E>(self, op: F) -> Result<Option<T>, Error>
    where
        F: FnOnce(&str) -> Result<T, E>,
        Error: From<E>,
    {
        self.ok()
            .map(|value| op(value).or_bad_request())
            .transpose()
    }

    /// Parses the parameter value using [`str::parse`].
    ///
    /// Returns an error with a 400 Bad Request status when the parameter
    /// has no value or parsing fails.
    pub fn parse<U>(self) -> Result<U, Error>
    where
        U: FromStr,
        Error: From<U::Err>,
    {
        self.into_result()
            .and_then(|value| value.parse().or_bad_request())
    }
}

impl<'a> ResultExt for QueryParamValue<'a> {
    type Output = &'a str;

    fn into_result(self) -> Result<Self::Output, Error> {
        self.text
            .ok_or_else(|| Error::require_query_param(self.name))
    }
}

impl<'a, 'b: 'a> QueryParamValues<'a, 'b> {
    /// Returns an iterator over the parameter values in their original order.
    ///
    /// Parameters without a non-empty value are also yielded, represented
    /// by [`QueryParamValue`] with `None`.
    pub fn iter(self) -> impl DoubleEndedIterator<Item = QueryParamValue<'a>> {
        self.indices.iter().map(move |index| QueryParamValue {
            name: self.name,
            text: self.source.get(*index).and_then(QueryParam::value),
        })
    }

    /// Returns the first occurrence of the parameter.
    ///
    /// Returns a [`QueryParamValue`] with no value when the parameter
    /// does not exist or its first occurrence has no non-empty value.
    pub fn first(self) -> QueryParamValue<'a> {
        QueryParamValue {
            name: self.name,
            text: self.indices.first().and_then(|&index| {
                self.source.get(index).and_then(QueryParam::value)
                //
            }),
        }
    }

    /// Returns the last occurrence of the parameter.
    ///
    /// Returns a [`QueryParamValue`] with no value when the parameter
    /// does not exist or its last occurrence has no non-empty value.
    pub fn last(self) -> QueryParamValue<'a> {
        QueryParamValue {
            name: self.name,
            text: self.indices.last().and_then(|&index| {
                self.source.get(index).and_then(QueryParam::value)
                //
            }),
        }
    }
}
