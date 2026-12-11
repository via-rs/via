mod keyset;
mod limit;

pub use keyset::*;

use diesel::helper_types::Offset;
use diesel::query_dsl::methods::{LimitDsl, OffsetDsl};
use via::request::{QueryParams, QueryParser};

use limit::{DEFAULT_MAX_LIMIT, Limit};

/// The default number of rows returned by a paginated query.
pub const PER_PAGE: i64 = 25;

pub trait Paginate<T> {
    type Output;
    fn page(self, cursor: T) -> Self::Output;
}

#[derive(Debug)]
pub struct LimitAndPage<const MAX: i64 = DEFAULT_MAX_LIMIT> {
    limit: Limit<MAX>,
    page: i64,
}

#[derive(Debug)]
pub struct LimitAndOffset<const MAX: i64 = DEFAULT_MAX_LIMIT> {
    limit: Limit<MAX>,
    offset: i64,
}

impl<T, const MAX: i64> Paginate<LimitAndOffset<MAX>> for T
where
    T: LimitDsl,
    <T as LimitDsl>::Output: OffsetDsl,
{
    type Output = Offset<<T as LimitDsl>::Output>;

    fn page(self, cursor: LimitAndOffset<MAX>) -> Self::Output {
        self.limit(cursor.limit.value()).offset(cursor.offset)
    }
}

impl<T, const MAX: i64> Paginate<LimitAndPage<MAX>> for T
where
    T: LimitDsl,
    <T as LimitDsl>::Output: OffsetDsl,
{
    type Output = Offset<<T as LimitDsl>::Output>;

    fn page(self, cursor: LimitAndPage<MAX>) -> Self::Output {
        let limit = cursor.limit.value();
        let offset = limit.saturating_mul(cursor.page.max(1) - 1);

        self.limit(limit).offset(offset)
    }
}

impl<const MAX: i64> TryFrom<QueryParser<'_>> for LimitAndOffset<MAX> {
    type Error = via::Error;

    fn try_from(parser: QueryParser<'_>) -> via::Result<Self> {
        let query = parser.collect::<via::Result<QueryParams>>()?;

        Ok(Self {
            limit: query
                .first("limit")
                .map(str::parse)
                .transpose()?
                .unwrap_or_default(),

            offset: query
                .first("offset")
                .map(str::parse::<i64>)
                .transpose()?
                .unwrap_or_default()
                .max(0),
        })
    }
}

impl<const MAX: i64> TryFrom<QueryParser<'_>> for LimitAndPage<MAX> {
    type Error = via::Error;

    fn try_from(parser: QueryParser<'_>) -> via::Result<Self> {
        let query = parser.collect::<via::Result<QueryParams>>()?;
        let this = Self {
            limit: query
                .first("limit")
                .map(str::parse)
                .transpose()?
                .unwrap_or_default(),

            page: query
                .first("page")
                .map(str::parse::<i64>)
                .transpose()?
                .unwrap_or(1),
        };

        if this.page < 1 {
            via::deny!(400, "page must be a positive integer");
        } else {
            Ok(this)
        }
    }
}
