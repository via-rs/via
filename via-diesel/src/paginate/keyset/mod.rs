mod after;
mod before;
mod either;

pub use after::After;
pub use before::Before;
pub use either::BeforeOrAfter;

use via::request::query::{QueryParam, QueryParamVec, QueryParser};

use super::limit::Limit;

trait Keyset<Param>: Sized {
    fn from_params<I>(params: I) -> via::Result<Option<Self>>
    where
        I: IntoIterator<Item = Param>;
}

pub struct KeysetAndLimit<T, const MAX: i64> {
    keyset: Option<T>,
    limit: Limit<MAX>,
}

impl<T, const MAX: i64> KeysetAndLimit<T, MAX> {
    pub fn limit(&self) -> i64 {
        self.limit.value()
    }
}

impl<Gt, Or, const MAX: i64> KeysetAndLimit<After<Gt, Or>, MAX> {
    pub fn after(&self) -> Option<&After<Gt, Or>> {
        self.keyset.as_ref()
    }
}

impl<Lt, Or, const MAX: i64> KeysetAndLimit<Before<Lt, Or>, MAX> {
    pub fn before(&self) -> Option<&Before<Lt, Or>> {
        self.keyset.as_ref()
    }
}

impl<Rhs0, Rhs1, const MAX: i64> KeysetAndLimit<BeforeOrAfter<Rhs0, Rhs1>, MAX> {
    pub fn values(&self) -> Option<&BeforeOrAfter<Rhs0, Rhs1>> {
        self.keyset.as_ref()
    }
}

impl<T, const MAX: i64> TryFrom<QueryParser<'_>> for KeysetAndLimit<T, MAX>
where
    for<'a, 'b> T: Keyset<&'a QueryParam<'b>>,
{
    type Error = via::Error;

    fn try_from(parser: QueryParser<'_>) -> via::Result<Self> {
        let query = parser.collect::<via::Result<_>>()?;
        TryFrom::<&QueryParamVec>::try_from(&query)
    }
}

impl<T, const MAX: i64> TryFrom<&'_ QueryParamVec<'_>> for KeysetAndLimit<T, MAX>
where
    for<'a, 'b> T: Keyset<&'a QueryParam<'b>>,
{
    type Error = via::Error;

    fn try_from(query: &QueryParamVec<'_>) -> Result<Self, Self::Error> {
        Ok(Self {
            keyset: T::from_params(query.iter())?,
            limit: query
                .first("limit")
                .ok_and_then(str::parse)?
                .unwrap_or_default(),
        })
    }
}

// impl<T, const MAX: i64> TryFrom<&'_ QueryParamMap<'_>> for KeysetAndLimit<T, MAX>
// where
//     for<'a> T: Keyset + TryFrom<(&'a str, Option<&'a str>), Error = via::Error>,
//     T::Pivot: FromStr,
//     <T::Pivot as FromStr>::Err: Display,
//     T::Tiebreaker: FromStr,
//     <T::Tiebreaker as FromStr>::Err: Display,
// {
//     type Error = via::Error;
//
//     fn try_from(query: &QueryParamMap<'_>) -> Result<Self, Self::Error> {
//         let mut iter = query.get(T::NAME).iter();
//
//         Ok(Self {
//             keyset: iter
//                 .next()
//                 .map(|pivot| {
//                     let tiebreaker = iter.next();
//                     T::try_from((pivot, tiebreaker))
//                 })
//                 .transpose()?,
//             limit: query
//                 .get("limit")
//                 .first()
//                 .ok_and_then(str::parse)?
//                 .unwrap_or_default(),
//         })
//     }
// }
