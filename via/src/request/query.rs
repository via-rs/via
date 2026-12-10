use percent_encoding::{after_percent_sign, percent_decode_str};
use std::{borrow::Cow, mem, slice};

use crate::Error;

pub type QueryParamRange = [Option<usize>; 2];

pub struct QueryEntry<'a> {
    value: Cow<'a, str>,
    eq_at: Option<usize>,
}

pub struct QueryParser<'a> {
    input: &'a str,
    from: usize,
}

pub struct QueryParamsIter<'a> {
    iter: SplitDecodeInclusive<'a>,
}

enum MaybeDecoded {
    Unencoded(usize),
    Decoded(Vec<u8>),
}

struct SplitDecodeInclusive<'a> {
    value: &'a str,
    bytes: slice::Iter<'a, u8>,
    index: usize,
}

macro_rules! continue_if_empty {
    ($item:expr, $chunk:expr, || $ctor:expr) => {
        if $chunk.is_empty() {
            if $item.is_none() {
                return None;
            }
        } else {
            return Some(Ok($ctor));
        }
    };
}

impl<'a> Iterator for SplitDecodeInclusive<'a> {
    type Item = Result<QueryEntry<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut separator = None;
        let mut state = MaybeDecoded::Unencoded(self.index);

        loop {
            match self.bytes.next() {
                this @ (Some(&b'&') | None) => match state {
                    MaybeDecoded::Unencoded(start) => {
                        let chunk = self.value.get(start..self.index)?;

                        self.index += 1;
                        state = MaybeDecoded::Unencoded(self.index);

                        continue_if_empty!(this, chunk, || {
                            QueryEntry {
                                value: Cow::Borrowed(chunk),
                                eq_at: separator,
                            }
                        });
                    }
                    MaybeDecoded::Decoded(ref mut bytes) => {
                        match String::from_utf8(mem::take(bytes)) {
                            Ok(chunk) => {
                                self.index += 1;
                                state = MaybeDecoded::Unencoded(self.index);

                                continue_if_empty!(this, chunk.as_str(), || {
                                    QueryEntry {
                                        value: Cow::Owned(chunk),
                                        eq_at: separator,
                                    }
                                });
                            }
                            Err(error) => {
                                let error = crate::err!(400, "{}", &error);
                                self.bytes = [].iter();

                                return Some(Err(error));
                            }
                        }
                    }
                },
                Some(&b'%') => {
                    let Some(decoded) = after_percent_sign(&mut self.bytes) else {
                        let error = crate::err!(400, "invalid percent-encoding in uri query");
                        self.bytes = [].iter();

                        return Some(Err(error));
                    };

                    let end = self.index;
                    self.index += 3;

                    match state {
                        MaybeDecoded::Unencoded(start) => {
                            let mut chunk = vec![decoded];

                            if let Some(slice) = self.value.get(start..end) {
                                chunk.extend_from_slice(slice.as_bytes());
                                chunk.rotate_left(1);
                            }

                            state = MaybeDecoded::Decoded(chunk);
                        }
                        MaybeDecoded::Decoded(ref mut chunk) => {
                            chunk.push(decoded);
                        }
                    }
                }
                Some(&byte) => {
                    match &mut state {
                        MaybeDecoded::Unencoded(start) => {
                            if byte == b'=' && separator.is_none() {
                                separator = Some(self.index - *start);
                            }
                        }
                        MaybeDecoded::Decoded(bytes) => {
                            if byte == b'=' && separator.is_none() {
                                separator = Some(bytes.len());
                            }

                            bytes.push(byte);
                        }
                    }

                    self.index += 1;
                }
            };
        }
    }
}

impl<'a> QueryEntry<'a> {
    pub fn name(&self) -> &str {
        self.eq_at
            .and_then(|mid| self.param().get(..mid))
            .unwrap_or_else(|| self.param())
    }

    pub fn value(&self) -> Option<&str> {
        self.eq_at.and_then(|mid| match self.param().get(mid..) {
            Some("" | "=") | None => None,
            Some(value) => Some(&value[1..]),
        })
    }

    pub fn split(&self) -> (&str, Option<&str>) {
        match self.eq_at.map(|mid| self.param().split_at(mid)) {
            Some((name, "" | "=")) => (name, None),
            Some((name, value)) => (name, Some(&value[1..])),
            None => (self.param(), None),
        }
    }

    fn param(&self) -> &str {
        self.value.as_ref()
    }
}

fn decode(input: &str) -> Cow<'_, str> {
    percent_decode_str(input).decode_utf8_lossy()
}

fn take_name(input: &str, from: usize) -> (usize, Option<Cow<'_, str>>) {
    let len = input.len();

    let at = take_while(input, from, |byte| byte == b'&').map(|start| {
        match take_while(input, start, |byte| byte != b'=') {
            Some(end) => (start, end),
            None => (start, len),
        }
    });

    match at {
        Some((start, end)) => (end, input.get(start..end).map(decode)),
        None => (len, None),
    }
}

fn take_value(input: &str, from: usize) -> (usize, Option<QueryParamRange>) {
    let len = input.len();

    let at = take_while(input, from, |byte| byte == b'=').map(|start| {
        match take_while(input, start, |byte| byte != b'&') {
            Some(end) => [Some(start), Some(end)],
            None => [Some(start), None],
        }
    });

    match at {
        Some([_, Some(end)]) => (end, at),
        Some([_, None]) => (len, at),
        None => (len, None),
    }
}

fn take_while(input: &str, from: usize, f: impl Fn(u8) -> bool) -> Option<usize> {
    let rest = input.get(from..)?;

    rest.bytes()
        .enumerate()
        .find_map(|(to, byte)| if !f(byte) { from.checked_add(to) } else { None })
}

impl<'a> QueryParser<'a> {
    pub fn new(input: &'a str) -> Self {
        Self { input, from: 0 }
    }
}

impl<'a> Iterator for QueryParser<'a> {
    type Item = (Cow<'a, str>, Option<QueryParamRange>);

    fn next(&mut self) -> Option<Self::Item> {
        let (start, name) = take_name(self.input, self.from);
        let (end, at) = take_value(self.input, start);

        self.from = end;

        name.zip(Some(at))
    }
}

impl<'a> QueryParamsIter<'a> {
    pub(super) fn new(value: &'a str) -> Self {
        Self {
            iter: SplitDecodeInclusive {
                value,
                bytes: value.as_bytes().iter(),
                index: 0,
            },
        }
    }
}

impl<'a> Iterator for QueryParamsIter<'a> {
    type Item = Result<QueryEntry<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        self.iter.next()
    }
}

#[cfg(test)]
mod tests {
    use crate::{Error, request::query::QueryParamsIter};

    use super::QueryParser;

    #[test]
    fn parse_query_params_test() {
        let query_strings = vec![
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
            // Invalid UTF-8 characters
            "query=books&category=%80%80%80",
            "query=books&category=%C3%28",
            "query%C3%28=books&category=%C3%28",
        ];

        let expected_results = vec![
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("category", Some([Some(21), Some(28)])),
                ("sort", Some([Some(34), None])),
            ],
            vec![
                ("query", Some([Some(6), Some(19)])),
                ("category", Some([Some(29), None])),
            ],
            vec![
                ("category", Some([Some(9), Some(14)])),
                ("category", Some([Some(24), Some(35)])),
                ("category", Some([Some(45), None])),
            ],
            vec![("query", Some([Some(6), Some(11)])), ("category", None)],
            vec![
                ("query", Some([Some(6), Some(22)])),
                ("category", Some([Some(32), None])),
            ],
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("filter", Some([Some(19), None])),
            ],
            vec![
                ("items[]", Some([Some(8), Some(12)])),
                ("items[]", Some([Some(21), Some(24)])),
                ("items[]", Some([Some(33), None])),
            ],
            vec![],
            vec![("data", Some([Some(5), None]))],
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("category", Some([Some(21), None])),
            ],
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("category", Some([Some(22), None])),
            ],
            vec![
                ("query", Some([Some(7), Some(12)])),
                ("category", Some([Some(22), None])),
            ],
            vec![("query", Some([Some(6), Some(11)])), ("category", None)],
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("", Some([Some(13), None])),
            ],
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("category", Some([Some(21), Some(28)])),
            ],
            vec![
                ("query", Some([Some(8), Some(13)])),
                ("category", Some([Some(25), None])),
            ],
            vec![
                ("query", Some([Some(8), Some(13)])),
                ("category", Some([Some(25), None])),
            ],
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("category", Some([Some(23), None])),
            ],
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("category", Some([Some(21), None])),
            ],
            vec![
                ("query", Some([Some(6), Some(11)])),
                ("category", Some([Some(21), None])),
            ],
            vec![
                ("query�(", Some([Some(12), Some(17)])),
                ("category", Some([Some(27), None])),
            ],
        ];

        for (expected_result_index, query) in query_strings.iter().enumerate() {
            let mut actual_result = vec![];
            let expected_result = &expected_results[expected_result_index];

            actual_result.extend(QueryParser::new(query));

            assert_eq!(
                actual_result.len(),
                expected_result.len(),
                "Expected {} to have {} entries. Got {} instead. Query: '{}'.",
                expected_result_index,
                expected_result.len(),
                actual_result.len(),
                query
            );

            for (entry_index, (name, at)) in actual_result.into_iter().enumerate() {
                let expect = &expected_result[entry_index];

                assert_eq!(
                    name, expect.0,
                    "Expected name at index [{}, {}] to be {}. Got {} instead.",
                    expected_result_index, entry_index, expect.0, name
                );

                assert_eq!(
                    at, expect.1,
                    "Expected range at index [{}, {}] to be {:?}. Got {:?} instead.",
                    expected_result_index, entry_index, expect.1, at
                );
            }
        }
    }

    #[test]
    fn query_params_iter_test() -> crate::Result<()> {
        let query_strings = vec![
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
            // Invalid UTF-8 characters
            // "query=books&category=%80%80%80",
            // "query=books&category=%C3%28",
            // "query%C3%28=books&category=%C3%28",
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
            // vec![("query", Some("books")), ("category", Some("%80%80%80"))],
            // vec![("query", Some("books")), ("category", Some("%C3%28"))],
            // vec![("query�(", Some("books")), ("category", Some("✓"))],
        ];

        for (expected_result_index, input) in query_strings.into_iter().enumerate() {
            let entries = QueryParamsIter::new(input).collect::<Result<Vec<_>, _>>()?;

            let expected_result = &*expected_results[expected_result_index];
            let actual_result = entries
                .iter()
                .map(|entry| entry.split())
                .collect::<Vec<_>>();

            assert_eq!(expected_result, actual_result.as_slice(), "{}", input);
        }

        Ok(())
    }
}
