use std::slice;

use super::param::QueryParam;
use crate::{Error, err};

const MAX_BYTES: usize = 2048;

/// An iterator that parses and percent-decodes a URI query string.
///
/// Parameters are separated by literal `&` characters. The first literal
/// `=` character in each parameter separates its name from its value.
///
/// Percent-encoded bytes are decoded as parameter content and are never
/// interpreted as structural delimiters. Decoded parameter contents must
/// form valid UTF-8.
///
/// Empty parameters are ignored. Repeated parameter names are preserved
/// in their original order.
///
/// The parser rejects malformed percent-encoding, invalid UTF-8 sequences,
/// and query strings exceeding `2048` bytes.
///
/// Parsing errors are returned as HTTP 400 Bad Request errors.
pub struct QueryParser<'a> {
    decoder: DecodeAndSplit<'a>,
}

#[derive(Debug)]
enum MaybeDecoded {
    Unencoded(usize),
    Decoded(Vec<u8>),
}

struct DecodeAndSplit<'a> {
    bytes: &'a [u8],
    index: usize,
    total: usize,
}

// Vendered from the percent-encoding crate until #1199 makes its way into a
// release.
//
// https://github.com/servo/rust-url/pull/1199
// https://github.com/servo/rust-url/blob/main/LICENSE-APACHE
// https://github.com/servo/rust-url/blob/main/LICENSE-MIT
#[inline(always)]
fn after_percent_sign(iter: &mut slice::Iter<'_, u8>) -> Option<u8> {
    let mut cloned_iter = iter.clone();
    let h = char::from(*cloned_iter.next()?).to_digit(16)?;
    let l = char::from(*cloned_iter.next()?).to_digit(16)?;
    *iter = cloned_iter;
    Some(h as u8 * 0x10 + l as u8)
}

fn byte_limit_exceeded() -> Error {
    err!(400, "uri query exceeds {} byte limit", MAX_BYTES)
}

impl<'a> QueryParser<'a> {
    /// Creates a parser for the given query string.
    ///
    /// The input is borrowed and is not modified. Percent-decoding and
    /// parameter splitting are performed lazily as the iterator advances.
    ///
    /// The parser accepts at most `2048` bytes of query-string input.
    #[inline]
    pub fn new(input: &'a str) -> Self {
        Self {
            decoder: DecodeAndSplit {
                index: 0,
                bytes: input.as_bytes(),
                total: 0,
            },
        }
    }
}

impl<'a> Iterator for QueryParser<'a> {
    type Item = Result<QueryParam<'a>, Error>;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        self.decoder.next()
    }
}

impl MaybeDecoded {
    fn chunk<'a>(
        &mut self,
        bytes: &'a [u8],
        eq_at: Option<usize>,
    ) -> Option<Result<QueryParam<'a>, Error>> {
        match self {
            Self::Unencoded(start) => {
                let bytes = bytes.get(*start..)?;

                // Safety:
                //
                // SplitDecodeInclusive can only be constructed with a
                // &str guaranteeing that self.input contains valid
                // UTF-8.
                let value = unsafe { str::from_utf8_unchecked(bytes) };

                Some(Ok(QueryParam::new(value, eq_at)))
            }
            Self::Decoded(bytes) => {
                // Decoded bytes can contain invalid UTF-8.
                if let Ok(value) = String::from_utf8(std::mem::take(bytes)) {
                    Some(Ok(QueryParam::owned(value, eq_at)))
                } else {
                    Some(Err(err!(400, "invalid UTF-8 sequence in uri query")))
                }
            }
        }
    }

    fn decode(&mut self, bytes: &[u8], byte: u8) {
        match self {
            MaybeDecoded::Unencoded(start) => {
                let mut buf = vec![byte];

                if let Some(slice) = bytes.get(*start..) {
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
                let byte = *byte;
                let ret = (byte == b'=').then_some(bytes.len());

                bytes.push(byte);
                ret
            }
        }
    }
}

impl<'a> Iterator for DecodeAndSplit<'a> {
    type Item = Result<QueryParam<'a>, Error>;

    fn next(&mut self) -> Option<Self::Item> {
        let mut bytes = self.bytes.get(self.index..)?.iter();
        let mut state = MaybeDecoded::Unencoded(self.index);
        let mut eq_at = None;

        loop {
            match bytes.next() {
                Some(&b'&') => {
                    // Safety:
                    //
                    // The validity of self.index is reestablished on every
                    // invocation of next and it is only ever incremented when
                    // a valid byte or byte sequence is emitted from the bytes
                    // iterator at self.bytes.
                    let seen = unsafe { self.bytes.get_unchecked(..self.index) };

                    self.index += 1;
                    self.total += 1;

                    match if self.total <= MAX_BYTES {
                        state.chunk(seen, eq_at)?
                    } else {
                        Err(byte_limit_exceeded())
                    } {
                        Ok(next) if next.len() > 0 => {
                            return Some(Ok(next));
                        }
                        Ok(_) => {
                            state = MaybeDecoded::Unencoded(self.index);
                        }
                        Err(error) => {
                            self.index = self.bytes.len();
                            return Some(Err(error));
                        }
                    };
                }
                Some(&b'%') => {
                    if let Err(error) = after_percent_sign(&mut bytes)
                        .ok_or_else(|| err!(400, "invalid percent-encoding in uri query"))
                        .and_then(|byte| {
                            // percent-encoded chars are 3 bytes
                            if self.total + 3 < MAX_BYTES {
                                // Safety:
                                //
                                // The validity of self.index is reestablished on
                                // every invocation of next and it is only ever
                                // incremented when a valid byte or byte
                                // sequence is emitted from the bytes
                                // iterator at self.bytes.
                                let seen = unsafe { self.bytes.get_unchecked(..self.index) };

                                self.index += 3;
                                self.total += 3;

                                state.decode(seen, byte);

                                Ok(())
                            } else {
                                self.total = MAX_BYTES;
                                Err(byte_limit_exceeded())
                            }
                        })
                    {
                        self.index = self.bytes.len();
                        return Some(Err(error));
                    }
                }
                Some(byte) => {
                    if self.total < MAX_BYTES {
                        if let Some(pos) = state.push(self.index, byte)
                            && eq_at.is_none()
                        {
                            eq_at = Some(pos);
                        }

                        self.index += 1;
                        self.total += 1;
                    } else {
                        self.index = self.bytes.len();
                        return Some(Err(byte_limit_exceeded()));
                    }
                }
                None => {
                    // Safety:
                    //
                    // The validity of self.index is reestablished on every
                    // invocation of next and it is only ever incremented when
                    // a valid byte or byte sequence is emitted from the bytes
                    // iterator at self.bytes.
                    let seen = unsafe { self.bytes.get_unchecked(..self.index) };

                    return match state.chunk(seen, eq_at)? {
                        Ok(next) => (next.len() > 0).then_some(Ok(next)),
                        Err(error) => Some(Err(error)),
                    };
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{MAX_BYTES, QueryParser};
    use crate::Error;

    #[test]
    fn query_parser_test() -> Result<(), Error> {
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
            vec![("query", Some("books")), ("category", Some(""))],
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
            vec![("query", Some("books")), ("category", Some(""))],
            vec![("query", Some("books")), ("", Some("fiction"))],
            vec![("query", Some("books")), ("category", Some("fiction"))],
            vec![("query", Some("books")), ("category", Some("fiction"))],
            vec![("query", Some("books")), ("category", Some("fiction"))],
            vec![("query", Some("books")), ("category", Some("fiction"))],
        ];

        let mut remaining = expected_results.len();

        for (i, &input) in valid_query_strings.iter().enumerate() {
            for (j, result) in QueryParser::new(input).enumerate() {
                assert_eq!(expected_results[i][j], result?.split(), "{}", input);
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

    #[test]
    fn query_parser_index_never_exceeds_input_length() {
        let sources = vec![
            "",
            "&",
            "&&",
            "a",
            "a&",
            "a&&",
            "a&&b",
            "a=b",
            "a=b&c=d",
            "%",
            "%0",
            "%GG",
            "%00",
            "%FF",
            "a=%",
            "a=%0",
            "a=%GG",
            "a=%00",
            "a=%FF",
            "a=%20&",
            "a=%20&&b=%30",
        ];

        let mut inputs = vec![
            "a".repeat(MAX_BYTES),
            "a".repeat(MAX_BYTES + 1),
            format!("{}=", "a".repeat(MAX_BYTES)),
            format!("{}%20", "a".repeat(MAX_BYTES - 3)),
            format!("{}%20", "a".repeat(MAX_BYTES - 2)),
            format!("{}&b=c", "a".repeat(MAX_BYTES)),
        ];

        inputs.extend(sources.iter().map(|&input| input.to_owned()));

        for (i, input) in inputs.iter().map(String::as_str).enumerate() {
            let mut parser = QueryParser::new(input);
            let len = input.len();

            loop {
                assert!(
                    parser.decoder.index <= len,
                    "self.index {} exceeds input len {} at inputs[{}]",
                    parser.decoder.index,
                    len,
                    i,
                );

                if parser.next().is_none() {
                    break;
                }

                assert!(
                    parser.decoder.index <= len,
                    "self.index {} exceeds input len {} at inputs[{}] after calling next()",
                    parser.decoder.index,
                    len,
                    i,
                );
            }
        }
    }
}
