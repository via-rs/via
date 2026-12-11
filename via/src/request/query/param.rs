use delegate::delegate;
use smallvec::SmallVec;
use std::borrow::Cow;
use std::collections::HashMap;
use std::slice;

pub struct QueryParam<'a> {
    value: Cow<'a, str>,
    eq_at: Option<usize>,
}

pub struct QueryParams<'a> {
    params: Vec<QueryParam<'a>>,
}

pub struct QueryParamMap<'a> {
    source: QueryParams<'a>,
    params: HashMap<&'a str, SmallVec<[usize; 1]>>,
}

pub struct QueryParamValues<'a, 'b> {
    source: &'b QueryParams<'a>,
    values: &'b [usize],
}

impl<'a> QueryParam<'a> {
    pub fn name(&self) -> &str {
        let param = self.param();

        self.eq_at
            .and_then(|eq_at| param.get(..eq_at))
            .unwrap_or(param)
    }

    pub fn value(&self) -> Option<&str> {
        self.eq_at
            .and_then(|eq| self.param().split_at_checked(eq))
            .and_then(|(_, value)| value.get(1..))
    }

    pub fn split(&self) -> (&str, Option<&str>) {
        let param = self.param();

        match self.eq_at.and_then(|eq| param.split_at_checked(eq)) {
            Some((name, "" | "=")) => (name, None),
            Some((name, value)) => (name, value.get(1..)),
            None => (param, None),
        }
    }
}

impl<'a> QueryParam<'a> {
    delegate! {
        to self.param() {
            pub(super) fn is_empty(&self) -> bool;
        }
    }

    pub(super) fn new(value: &'a str, eq_at: Option<usize>) -> Self {
        Self {
            value: Cow::Borrowed(value),
            eq_at,
        }
    }

    fn param(&self) -> &str {
        self.value.as_ref()
    }
}

impl QueryParam<'static> {
    #[inline]
    pub(super) fn owned(value: String, eq_at: Option<usize>) -> Self {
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

    pub fn first(&self, predicate: &str) -> Option<&str> {
        self.iter().find_map(|param| {
            let (name, value) = param.split();
            if name == predicate { value } else { None }
        })
    }

    pub fn last(&self, predicate: &str) -> Option<&str> {
        self.iter().rev().find_map(|param| {
            let (name, value) = param.split();
            if name == predicate { value } else { None }
        })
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
