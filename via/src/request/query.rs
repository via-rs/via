use delegate::delegate;
use percent_encoding::after_percent_sign;
use std::{borrow::Cow, mem};

use crate::{Error, err};

const MAX_BYTES: usize = 2048;

pub struct QueryEntry<'a> {
    value: Cow<'a, str>,
    eq_at: Option<usize>,
}

pub struct QueryParser<'a> {
    decoder: SplitDecodeInclusive<'a>,
}

pub(super) struct SplitDecodeInclusive<'a> {
    bytes: &'a [u8],
    index: usize,
    count: usize,
}

enum MaybeDecoded {
    Unencoded(usize),
    Decoded(Vec<u8>),
}

impl<'a> QueryEntry<'a> {
    pub fn get(&self, predicate: &str) -> Option<&str> {
        match self
            .eq_at
            .and_then(|eq_at| self.param().split_at_checked(eq_at))
        {
            Some((_, "" | "=")) | None => None,
            Some((name, value)) => {
                if name == predicate {
                    value.get(1..)
                } else {
                    None
                }
            }
        }
    }

    pub fn name(&self) -> &str {
        let param = self.param();

        self.eq_at
            .and_then(|eq_at| param.get(..eq_at))
            .unwrap_or(param)
    }

    pub fn split(&self) -> Option<(&str, Option<&str>)> {
        let param = self.param();

        match self.eq_at.and_then(|eq_at| param.split_at_checked(eq_at)) {
            Some((name, "" | "=")) => Some((name, None)),
            Some((name, value)) => Some((name, value.get(1..))),
            None => Some((param, None)),
        }
    }

    pub fn value(&self) -> Option<&str> {
        self.eq_at
            .and_then(|eq_at| match self.param().get(eq_at..) {
                Some("" | "=") | None => None,
                Some(value) => value.get(1..),
            })
    }
}

impl<'a> QueryEntry<'a> {
    delegate! {
        to self.param() {
            fn is_empty(&self) -> bool;
        }
    }

    #[inline]
    fn new(value: &'a str, eq_at: Option<usize>) -> Self {
        Self {
            value: Cow::Borrowed(value),
            eq_at,
        }
    }

    fn param(&self) -> &str {
        self.value.as_ref()
    }
}

impl QueryEntry<'static> {
    #[inline]
    fn owned(value: String, eq_at: Option<usize>) -> Self {
        Self {
            value: Cow::Owned(value),
            eq_at,
        }
    }
}

impl<'a> QueryParser<'a> {
    pub(super) fn new(input: &'a str) -> Self {
        Self {
            decoder: SplitDecodeInclusive::new(input.as_bytes()),
        }
    }
}

impl<'a> Iterator for QueryParser<'a> {
    type Item = Result<QueryEntry<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        self.decoder.next()
    }
}

impl MaybeDecoded {
    fn decode(&mut self, bytes: &[u8], end: usize, byte: u8) {
        match self {
            MaybeDecoded::Unencoded(start) => {
                let mut buf = vec![byte];

                if let Some(slice) = bytes.get(*start..end) {
                    buf.extend_from_slice(slice);
                    buf.rotate_left(1);
                }

                *self = MaybeDecoded::Decoded(buf);
            }
            MaybeDecoded::Decoded(buf) => {
                buf.push(byte);
            }
        }
    }

    fn push(&mut self, end: usize, byte: &u8) -> Option<usize> {
        match self {
            MaybeDecoded::Unencoded(start) => (*byte == b'=').then(|| end - *start),
            MaybeDecoded::Decoded(bytes) => {
                let &byte = byte;
                let ret = (byte == b'=').then_some(bytes.len());

                bytes.push(byte);
                ret
            }
        }
    }
}

impl<'a> SplitDecodeInclusive<'a> {
    fn new(bytes: &'a [u8]) -> Self {
        Self {
            bytes,
            index: 0,
            count: 0,
        }
    }

    fn chunk(
        &mut self,
        state: &mut MaybeDecoded,
        eq_at: Option<usize>,
    ) -> Option<Result<QueryEntry<'a>, Error>> {
        match state {
            MaybeDecoded::Unencoded(start) => {
                let bytes = self.bytes.get(*start..self.index)?;

                // Safety:
                //
                // SplitDecodeInclusive can only be constructed with a
                // &str guaranteeing that self.input contains valid
                // UTF-8.
                let value = unsafe { str::from_utf8_unchecked(bytes) };

                Some(Ok(QueryEntry::new(value, eq_at)))
            }
            MaybeDecoded::Decoded(bytes) => {
                // Decoded bytes can contain invalid UTF-8.
                if let Ok(value) = String::from_utf8(mem::take(bytes)) {
                    Some(Ok(QueryEntry::owned(value, eq_at)))
                } else {
                    Some(Err(err!(400, "invalid utf8 sequence in uri query")))
                }
            }
        }
    }
}

impl<'a> Iterator for SplitDecodeInclusive<'a> {
    type Item = Result<QueryEntry<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut bytes = self.bytes.get(self.index..)?.iter();
        let mut state = MaybeDecoded::Unencoded(self.index);
        let mut eq_at = None;

        loop {
            match bytes.next() {
                this @ (Some(&b'&') | None) => {
                    match self.chunk(&mut state, eq_at)? {
                        Ok(next) => {
                            self.index += 1;
                            if next.is_empty() {
                                if this.is_none() {
                                    return None;
                                } else {
                                    state = MaybeDecoded::Unencoded(self.index);
                                }
                            } else {
                                return Some(Ok(next));
                            }
                        }
                        Err(error) => {
                            self.index = self.bytes.len();
                            return Some(Err(error));
                        }
                    };
                }
                Some(&b'%') => {
                    if let Some(byte) = after_percent_sign(&mut bytes) {
                        state.decode(self.bytes, self.index, byte);
                        self.index += 3;
                    } else {
                        self.index = self.bytes.len();
                        return Some(Err(err!(400, "invalid percent-encoding in uri query")));
                    }
                }
                Some(byte) => {
                    if let Some(ref pos) = state.push(self.index, byte) {
                        if eq_at.is_none() {
                            eq_at = Some(*pos);
                        }
                    }

                    self.index += 1;
                }
            };

            self.count += 1;

            if self.count > MAX_BYTES {
                self.index = self.bytes.len();
                return Some(Err(err!(400, "invalid percent-encoding in uri query")));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::QueryParser;
    use crate::{Error, request::query::MAX_BYTES};

    #[test]
    fn query_parser_test() -> crate::Result<()> {
        let invalid_query_strings = vec![
            // Invalid UTF-8 characters
            "query=books&category=%80%80%80",
            "query=books&category=%C3%28",
            "query%C3%28=books&category=%C3%28",
        ];

        let valid_query_strings = vec![
            "query=books&category=fiction&sort=asc",
            "query=hello%20world&category=%E2%9C%93",
            "category=books&category=electronics&category=clothing",
            "query=books&category=",
            "query=100%25%20organic&category=food",
            "query=books&filter={\"price\":\"low\",\"rating\":5}",
            "items[]=book&items[]=pen&items[]=notebook",
            "",
            "data={\"name\":\"John\",\"age\":30,\"city\":\"New York\"}",
            "query=books&category=fiction#section2",
            // Invalid query strings
            "query=books&&category=fiction", // Double ampersand
            "query==books&category=fiction", // Double equal sign
            "query=books&category",          // Key without value
            "query=books&=fiction",          // Value without key
            "query=books&category=fiction&", // Trailing ampersand
            // Percent-encoded keys
            "qu%65ry=books&ca%74egory=fiction",
            "%71uery=books&%63ategory=fiction",
            "query=books&ca%74egory=fic%74ion",
        ];

        let expected_results: Vec<Vec<(&str, Option<&str>)>> = vec![
            vec![
                ("query", Some("books")),
                ("category", Some("fiction")),
                ("sort", Some("asc")),
            ],
            vec![("query", Some("hello world")), ("category", Some("✓"))],
            vec![
                ("category", Some("books")),
                ("category", Some("electronics")),
                ("category", Some("clothing")),
            ],
            vec![("query", Some("books")), ("category", None)],
            vec![("query", Some("100% organic")), ("category", Some("food"))],
            vec![
                ("query", Some("books")),
                ("filter", Some("{\"price\":\"low\",\"rating\":5}")),
            ],
            vec![
                ("items[]", Some("book")),
                ("items[]", Some("pen")),
                ("items[]", Some("notebook")),
            ],
            vec![],
            vec![(
                "data",
                Some("{\"name\":\"John\",\"age\":30,\"city\":\"New York\"}"),
            )],
            vec![
                ("query", Some("books")),
                ("category", Some("fiction#section2")),
            ],
            vec![("query", Some("books")), ("category", Some("fiction"))],
            vec![("query", Some("=books")), ("category", Some("fiction"))],
            vec![("query", Some("books")), ("category", None)],
            vec![("query", Some("books")), ("", Some("fiction"))],
            vec![("query", Some("books")), ("category", Some("fiction"))],
            vec![("query", Some("books")), ("category", Some("fiction"))],
            vec![("query", Some("books")), ("category", Some("fiction"))],
            vec![("query", Some("books")), ("category", Some("fiction"))],
        ];

        let mut remaining = expected_results.len();

        'inputs: for (i, &input) in valid_query_strings.iter().enumerate() {
            for (j, result) in QueryParser::new(input).enumerate() {
                if let Some(param) = result?.split() {
                    assert_eq!(expected_results[i][j], param, "{}", input);
                } else {
                    continue 'inputs;
                }
            }

            remaining -= 1;
        }

        assert_eq!(remaining, 0, "failed to parse every query string");

        for &input in &invalid_query_strings {
            let result: Result<Vec<_>, Error> = QueryParser::new(input).collect();
            assert!(result.is_err(), "parser emitted invalid UTF-8");
        }

        let overflow = "a".repeat(MAX_BYTES) + "=1";
        let result: Result<Vec<_>, Error> = QueryParser::new(&overflow).collect();

        assert!(result.is_err(), "parser exceed MAX_BYTES");

        Ok(())
    }
}
