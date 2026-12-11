use delegate::delegate;
use smallvec::{SmallVec, smallvec};
use std::borrow::Cow;
use std::collections::HashMap;
use std::slice;
use std::str::FromStr;

use crate::{Error, ResultExt, err};

pub struct QueryParam<'a> {
    value: Cow<'a, str>,
    eq_at: usize,
}

pub struct QueryParams<'a> {
    params: Vec<QueryParam<'a>>,
}

pub struct QueryParamMap<'a> {
    source: QueryParams<'a>,
    values: HashMap<String, SmallVec<[usize; 1]>>,
}

pub struct QueryParamValue<'a> {
    name: &'static str,
    text: Option<&'a str>,
}

pub struct QueryParamValues<'a, 'b> {
    name: &'static str,
    source: &'b [QueryParam<'a>],
    indices: &'b [usize],
}

impl<'a> QueryParam<'a> {
    pub fn name(&'a self) -> &'a str {
        let param = self.param();
        param.get(..self.eq_at).unwrap_or(param)
    }

    pub fn value(&self) -> Option<&str> {
        self.split().1
    }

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

    fn param(&'a self) -> &'a str {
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

impl<'a> QueryParams<'a> {
    pub fn iter(&self) -> slice::Iter<'_, QueryParam<'a>> {
        self.params.iter()
    }

    pub fn contains(&self, predicate: &str) -> bool {
        self.iter().any(|param| param.name() == predicate)
    }

    pub fn first(&self, predicate: &'static str) -> QueryParamValue<'_> {
        QueryParamValue {
            name: predicate,
            text: self.iter().find_map(|param| {
                let (name, value) = param.split();
                if name == predicate { value } else { None }
            }),
        }
    }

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

impl<'a> FromIterator<QueryParam<'a>> for QueryParams<'a> {
    fn from_iter<I>(iter: I) -> Self
    where
        I: IntoIterator<Item = QueryParam<'a>>,
    {
        Self {
            params: FromIterator::from_iter(iter),
        }
    }
}

impl<'a> QueryParamMap<'a> {
    pub fn contains(&self, predicate: &str) -> bool {
        self.values.contains_key(predicate)
    }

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
        let source = iter.into_iter().collect::<QueryParams>();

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

impl<'a> QueryParamValue<'a> {
    /// Returns an `Option<&str>` that contains the value of the query param.
    pub fn ok(self) -> Option<&'a str> {
        self.text
    }

    /// Converts `self` into `Result<Option<T>, Error>` by calling the provided
    /// closure.
    ///
    /// This provides a way to apply a fallible operation to the optional value
    /// contained in `self` without bailing out of lazy evaluation.
    ///
    /// If an error occurs during the conversion, a 400 Bad Request response is
    /// returned.
    pub fn ok_and_then<F, T, E>(self, op: F) -> Result<Option<T>, Error>
    where
        F: FnOnce(&str) -> Result<T, E>,
        Error: From<E>,
    {
        self.ok()
            .map(|value| op(value).or_bad_request())
            .transpose()
    }

    /// Calls [`str::parse`] on the value if it exists and returns the result.
    /// If the param is missing an with a 400 Bad Request status code is
    /// returned.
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
            .ok_or_else(|| err!(400, "missing required query param: {}", self.name))
    }
}

impl<'a, 'b: 'a> QueryParamValues<'a, 'b> {
    pub fn iter(self) -> impl DoubleEndedIterator<Item = QueryParamValue<'a>> {
        self.indices.iter().map(move |index| QueryParamValue {
            name: self.name,
            text: self.source.get(*index).and_then(QueryParam::value),
        })
    }

    pub fn first(self) -> QueryParamValue<'a> {
        QueryParamValue {
            name: self.name,
            text: self.indices.first().and_then(|&index| {
                //
                self.source.get(index).and_then(QueryParam::value)
            }),
        }
    }

    pub fn last(self) -> QueryParamValue<'a> {
        QueryParamValue {
            name: self.name,
            text: self.indices.last().and_then(|&index| {
                //
                self.source.get(index).and_then(QueryParam::value)
            }),
        }
    }
}
