mod keyset;
mod limit;

pub use keyset::*;

use diesel::helper_types::Offset;
use diesel::query_dsl::methods::{LimitDsl, OffsetDsl};
use via::request::query::QueryParamMap;
use via::request::{QueryParamVec, QueryParser};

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

impl<const MAX: i64> LimitAndOffset<MAX> {
    #[inline]
    fn new(limit: Option<Limit<MAX>>, offset: Option<i64>) -> Self {
        Self {
            limit: limit.unwrap_or_default(),
            offset: offset.unwrap_or_default().max(0),
        }
    }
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

impl<const MAX: i64> TryFrom<QueryParser<'_>> for LimitAndOffset<MAX> {
    type Error = via::Error;

    fn try_from(parser: QueryParser<'_>) -> via::Result<Self> {
        parser
            .collect::<via::Result<QueryParamVec>>()
            .and_then(|query| TryFrom::try_from(&query))
    }
}

impl<const MAX: i64> TryFrom<&'_ QueryParamVec<'_>> for LimitAndOffset<MAX> {
    type Error = via::Error;

    fn try_from(query: &QueryParamVec<'_>) -> Result<Self, Self::Error> {
        Ok(Self::new(
            query.first("limit").ok_and_then(str::parse)?,
            query.first("offset").ok_and_then(str::parse)?,
        ))
    }
}

impl<const MAX: i64> TryFrom<&'_ QueryParamMap<'_>> for LimitAndOffset<MAX> {
    type Error = via::Error;

    fn try_from(query: &QueryParamMap<'_>) -> Result<Self, Self::Error> {
        Ok(Self::new(
            query.get("limit").first().ok_and_then(str::parse)?,
            query.get("offset").first().ok_and_then(str::parse)?,
        ))
    }
}

impl<const MAX: i64> LimitAndPage<MAX> {
    #[inline]
    fn new(limit: Option<Limit<MAX>>, page: Option<i64>) -> via::Result<Self> {
        if page.is_some_and(|value| value < 1) {
            via::deny!(400, "page must be a positive integer");
        }

        Ok(Self {
            limit: limit.unwrap_or_default(),
            page: page.unwrap_or(1),
        })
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

impl<const MAX: i64> TryFrom<QueryParser<'_>> for LimitAndPage<MAX> {
    type Error = via::Error;

    fn try_from(parser: QueryParser<'_>) -> via::Result<Self> {
        parser
            .collect::<via::Result<QueryParamVec>>()
            .and_then(|query| TryFrom::try_from(&query))
    }
}

impl<const MAX: i64> TryFrom<&'_ QueryParamVec<'_>> for LimitAndPage<MAX> {
    type Error = via::Error;

    fn try_from(query: &QueryParamVec<'_>) -> via::Result<Self> {
        Self::new(
            query.first("limit").ok_and_then(str::parse)?,
            query.first("page").ok_and_then(str::parse)?,
        )
    }
}

impl<const MAX: i64> TryFrom<&'_ QueryParamMap<'_>> for LimitAndPage<MAX> {
    type Error = via::Error;

    fn try_from(query: &QueryParamMap<'_>) -> via::Result<Self> {
        Self::new(
            query.get("limit").first().ok_and_then(str::parse)?,
            query.get("page").first().ok_and_then(str::parse)?,
        )
    }
}
