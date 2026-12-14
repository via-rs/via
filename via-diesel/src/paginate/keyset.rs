use diesel::dsl::{self as sql, IntoBoxed};
use diesel::expression::{AsExpression, Expression};
use diesel::expression_methods::{BoolExpressionMethods, ExpressionMethods};
use diesel::query_dsl::methods::{BoxedDsl, FilterDsl, LimitDsl};
use diesel::{QueryDsl, sql_types};
use std::fmt::Display;
use std::str::FromStr;
use via::request::query::{QueryParamMap, QueryParamVec, QueryParser};

use super::Paginate;
use super::limit::{DEFAULT_MAX_LIMIT, Limit};

#[cfg(feature = "postgres")]
type Db = diesel::pg::Pg;

#[cfg(feature = "mysql")]
type Db = diesel::mysql::Mysql;

#[cfg(feature = "sqlite")]
type Db = diesel::sqlite::Sqlite;

type PivotValueExpr<Pc, Pv> = <Pv as AsExpression<sql::SqlTypeOf<Pc>>>::Expression;
type TiebreakerValueExpr<Tc, Tv> = <Tv as AsExpression<sql::SqlTypeOf<Tc>>>::Expression;

type AfterKeyset<Pc, Tc, Pv, Tv> = sql::Or<
    sql::Gt<Pc, PivotValueExpr<Pc, Pv>>,
    sql::And<sql::Eq<Pc, PivotValueExpr<Pc, Pv>>, sql::Gt<Tc, TiebreakerValueExpr<Tc, Tv>>>,
>;

type BeforeKeyset<Pc, Tc, Pv, Tv> = sql::Or<
    sql::Lt<Pc, PivotValueExpr<Pc, Pv>>,
    sql::And<sql::Eq<Pc, PivotValueExpr<Pc, Pv>>, sql::Lt<Tc, TiebreakerValueExpr<Tc, Tv>>>,
>;

#[derive(Debug)]
pub struct Keyset<Pivot, Tiebreaker, const MAX: i64 = DEFAULT_MAX_LIMIT> {
    limit: Limit<MAX>,
    value: Option<KeysetArgs<Pivot, Tiebreaker>>,
}

pub struct KeysetOf<Pc, Tc, Pv, Tv, const MAX: i64> {
    lhs: (Pc, Tc),
    rhs: Keyset<Pv, Tv, MAX>,
}

#[derive(Debug)]
struct KeysetArgs<Pv, Tv> {
    after: bool,
    value: (Pv, Tv),
}

fn missing_tiebreaker(name: &str) -> via::Error {
    via::err!(400, "missing tiebreaker argument in keyset \"?{}\".", name)
}

fn parse_keyset_args<'a, I, Pv, Tv>(
    from: &'static str,
    mut iter: I,
) -> Option<via::Result<KeysetArgs<Pv, Tv>>>
where
    I: DoubleEndedIterator<Item = &'a str>,
    Pv: FromStr,
    <Pv as FromStr>::Err: Display,
    Tv: FromStr,
    <Tv as FromStr>::Err: Display,
{
    iter.next().map(|pivot| {
        let tiebreaker = iter.next_back().ok_or_else(|| missing_tiebreaker(from))?;

        Ok(KeysetArgs {
            after: from == "after",
            value: (
                parse_keyset_arg(from, pivot, 0)?,
                parse_keyset_arg(from, tiebreaker, 1)?,
            ),
        })
    })
}

fn parse_keyset_arg<T>(name: &str, input: &str, index: usize) -> via::Result<T>
where
    T: FromStr,
    <T as FromStr>::Err: Display,
{
    input.parse().map_err(|error| {
        via::err!(
            400,
            "failed to parse keyset argument in \"?{}[{}]\". {}.",
            name,
            index,
            &error,
        )
    })
}

impl<Pv, Tv, const MAX: i64> Keyset<Pv, Tv, MAX> {
    pub fn of<Pc, Tc>(self, pivot: Pc, tiebreaker: Tc) -> KeysetOf<Pc, Tc, Pv, Tv, MAX> {
        KeysetOf {
            lhs: (pivot, tiebreaker),
            rhs: self,
        }
    }
}

impl<Pv, Tv, const MAX: i64> TryFrom<QueryParser<'_>> for Keyset<Pv, Tv, MAX>
where
    Pv: FromStr,
    Tv: FromStr,
    <Pv as FromStr>::Err: Display,
    <Tv as FromStr>::Err: Display,
{
    type Error = via::Error;

    fn try_from(parser: QueryParser<'_>) -> Result<Self, Self::Error> {
        let query = parser.collect::<via::Result<_>>()?;
        TryFrom::<&QueryParamVec>::try_from(&query)
    }
}

impl<Pv, Tv, const MAX: i64> TryFrom<&'_ QueryParamVec<'_>> for Keyset<Pv, Tv, MAX>
where
    Pv: FromStr,
    Tv: FromStr,
    <Pv as FromStr>::Err: Display,
    <Tv as FromStr>::Err: Display,
{
    type Error = via::Error;

    fn try_from(query: &QueryParamVec<'_>) -> Result<Self, Self::Error> {
        Ok(Self {
            limit: query
                .first("limit")
                .ok_and_then(str::parse)?
                .unwrap_or_default(),

            value: parse_keyset_args("before", query.values("before"))
                .or_else(|| parse_keyset_args("after", query.values("after")))
                .transpose()?,
        })
    }
}

impl<Pv, Tv, const MAX: i64> TryFrom<&'_ QueryParamMap<'_>> for Keyset<Pv, Tv, MAX>
where
    Pv: FromStr,
    Tv: FromStr,
    <Pv as FromStr>::Err: Display,
    <Tv as FromStr>::Err: Display,
{
    type Error = via::Error;

    fn try_from(query: &QueryParamMap<'_>) -> Result<Self, Self::Error> {
        Ok(Self {
            limit: query
                .get("limit")
                .first()
                .ok_and_then(str::parse)?
                .unwrap_or_default(),

            value: parse_keyset_args("before", query.get("before").iter())
                .or_else(|| parse_keyset_args("after", query.get("after").iter()))
                .transpose()?,
        })
    }
}

impl<Pc, Tc, Pv, Tv, const MAX: i64> KeysetOf<Pc, Tc, Pv, Tv, MAX> {
    fn limit(&self) -> i64 {
        self.rhs.limit.value()
    }

    fn rhs(&self) -> Option<&KeysetArgs<Pv, Tv>> {
        self.rhs.value.as_ref()
    }
}

#[cfg(any(feature = "postgres", feature = "mysql", feature = "sqlite"))]
impl<Src, Pc, Tc, Pv, Tv, const MAX: i64> Paginate<KeysetOf<Pc, Tc, Pv, Tv, MAX>> for Src
where
    //
    // `Src` implements `QueryDsl` and `LimitDsl<i64>`.
    //
    Src: QueryDsl + LimitDsl,
    //
    // The output of `Src::limit` implements both `QueryDsl` and `BoxedDsl` for
    // `DB`.
    //
    <Src as LimitDsl>::Output: QueryDsl + BoxedDsl<'static, Db>,
    //
    // The output of `QueryDsl::into_boxed` can be filtered by an `AfterKeyset`
    // expression or a `BeforeKeyset` expression.
    //
    IntoBoxed<'static, <Src as LimitDsl>::Output, Db>: FilterDsl<
            AfterKeyset<Pc, Tc, Pv, Tv>,
            Output = IntoBoxed<'static, <Src as LimitDsl>::Output, Db>,
        > + FilterDsl<
            BeforeKeyset<Pc, Tc, Pv, Tv>,
            Output = IntoBoxed<'static, <Src as LimitDsl>::Output, Db>,
        >,
    //
    // The pivot column implements `Expression` with `ExpressionMethods` and
    // when evaluated, it's `SqlType` is not null.
    //
    Pc: Expression + ExpressionMethods + Copy + Send,
    <Pc as Expression>::SqlType: sql_types::SqlType<IsNull = sql_types::is_nullable::NotNull>,
    //
    // The tiebreaker column implements `Expression` with `ExpressionMethods`
    // and when evaluated, it's `SqlType` is not null.
    //
    Tc: Expression + ExpressionMethods + Copy + Send,
    <Tc as Expression>::SqlType: sql_types::SqlType<IsNull = sql_types::is_nullable::NotNull>,
    //
    // The value expressions have the same SqlType as their respective columns
    // and implement `Copy + Send`.
    //
    Pv: AsExpression<sql::SqlTypeOf<Pc>> + Copy + Send,
    Tv: AsExpression<sql::SqlTypeOf<Tc>> + Copy + Send,
    //
    // The equality and comparison expressions on the pivot column and value
    // evaluate to a `sql_types::Bool`.
    //
    sql::Eq<Pc, Pv>: Expression<SqlType = sql_types::Bool>,
    sql::Gt<Pc, Pv>: Expression<SqlType = sql_types::Bool>,
    sql::Lt<Pc, Pv>: Expression<SqlType = sql_types::Bool>,
{
    type Output = IntoBoxed<'static, <Src as LimitDsl>::Output, Db>;

    fn page(self, keyset: KeysetOf<Pc, Tc, Pv, Tv, MAX>) -> Self::Output {
        let query = LimitDsl::limit(self, keyset.limit()).into_boxed::<Db>();

        if let Some(rhs) = keyset.rhs() {
            let lhs = &keyset.lhs;
            let (pv, tv) = &rhs.value;

            if rhs.after {
                query.filter(lhs.0.gt(*pv).or(lhs.0.eq(*pv).and(lhs.1.gt(*tv))))
            } else {
                query.filter(lhs.0.lt(*pv).or(lhs.0.eq(*pv).and(lhs.1.lt(*tv))))
            }
        } else {
            query
        }
    }
}
