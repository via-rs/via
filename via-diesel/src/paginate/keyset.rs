use diesel::dsl::{self as sql};
use diesel::expression::{AsExpression, Expression};
use diesel::expression_methods::{BoolExpressionMethods, ExpressionMethods};
use diesel::sql_types;
use std::fmt::Display;
use std::str::FromStr;
use via::request::query::{QueryParamMap, QueryParamVec, QueryParser};

use super::limit::Limit;

pub trait Keyset {
    type Pivot;
    type Tiebreaker;

    const NAME: &'static str;
}

pub struct AfterKeyset<Pivot, Tiebreaker> {
    pivot: Pivot,
    tiebreaker: Tiebreaker,
}

pub struct BeforeKeyset<Pivot, Tiebreaker> {
    pivot: Pivot,
    tiebreaker: Tiebreaker,
}

pub struct KeysetAndLimit<T, const MAX: i64> {
    keyset: Option<T>,
    limit: Limit<MAX>,
}

fn missing_tiebreaker_in(name: &str) -> via::Error {
    via::err!(
        400,
        "missing tiebreaker argument in keyset query param \"{}\".",
        name
    )
}

fn parse_keyset_arg<T>(ty: &str, name: &str, input: &str) -> via::Result<T>
where
    T: FromStr,
    <T as FromStr>::Err: Display,
{
    input.parse().map_err(|error| {
        via::err!(
            400,
            "failed to parse keyset {} argument in query param \"{}\". {}.",
            ty,
            name,
            &error,
        )
    })
}

impl<Pivot, Tiebreaker> AfterKeyset<Pivot, Tiebreaker> {
    #[allow(clippy::type_complexity)]
    pub fn bind<'a, Lhs0, Lhs1>(
        &'a self,
        lhs0: Lhs0,
        lhs1: Lhs1,
    ) -> sql::Or<
        sql::Gt<Lhs0, &'a Pivot>,
        sql::And<sql::Eq<Lhs0, &'a Pivot>, sql::Gt<Lhs1, &'a Tiebreaker>>,
    >
    where
        // The pivot column implements `Expression` with `ExpressionMethods` and
        // when evaluated, it's `SqlType` is not null.
        //
        Lhs0: Expression + ExpressionMethods + Copy,
        <Lhs0 as Expression>::SqlType: sql_types::SqlType<IsNull = sql_types::is_nullable::NotNull>,
        //
        // The tiebreaker column implements `Expression` with `ExpressionMethods`
        // and when evaluated, it's `SqlType` is not null.
        //
        Lhs1: Expression + ExpressionMethods + Copy,
        <Lhs1 as Expression>::SqlType: sql_types::SqlType<IsNull = sql_types::is_nullable::NotNull>,
        //
        // The value expressions have the same SqlType as their respective columns
        // and implement `Copy + Send`.
        //
        &'a Pivot: AsExpression<sql::SqlTypeOf<Lhs0>>,
        &'a Tiebreaker: AsExpression<sql::SqlTypeOf<Lhs1>>,
    {
        lhs0.gt(&self.pivot)
            .or(lhs0.eq(&self.pivot).and(lhs1.gt(&self.tiebreaker)))
    }
}

impl<Pivot, Tiebreaker> Keyset for AfterKeyset<Pivot, Tiebreaker> {
    type Pivot = Pivot;
    type Tiebreaker = Tiebreaker;

    const NAME: &'static str = "after";
}

impl<Pivot, Tiebreaker> From<(Pivot, Tiebreaker)> for AfterKeyset<Pivot, Tiebreaker> {
    fn from(value: (Pivot, Tiebreaker)) -> Self {
        Self {
            pivot: value.0,
            tiebreaker: value.1,
        }
    }
}

impl<Pivot, Tiebreaker> Keyset for BeforeKeyset<Pivot, Tiebreaker> {
    type Pivot = Pivot;
    type Tiebreaker = Tiebreaker;

    const NAME: &'static str = "before";
}

impl<Pivot, Tiebreaker> BeforeKeyset<Pivot, Tiebreaker> {
    #[allow(clippy::type_complexity)]
    pub fn bind<'a, Lhs0, Lhs1>(
        &'a self,
        lhs0: Lhs0,
        lhs1: Lhs1,
    ) -> sql::Or<
        sql::Lt<Lhs0, &'a Pivot>,
        sql::And<sql::Eq<Lhs0, &'a Pivot>, sql::Lt<Lhs1, &'a Tiebreaker>>,
    >
    where
        // The pivot column implements `Expression` with `ExpressionMethods` and
        // when evaluated, it's `SqlType` is not null.
        //
        Lhs0: Expression + ExpressionMethods + Copy,
        <Lhs0 as Expression>::SqlType: sql_types::SqlType<IsNull = sql_types::is_nullable::NotNull>,
        //
        // The tiebreaker column implements `Expression` with `ExpressionMethods`
        // and when evaluated, it's `SqlType` is not null.
        //
        Lhs1: Expression + ExpressionMethods + Copy,
        <Lhs1 as Expression>::SqlType: sql_types::SqlType<IsNull = sql_types::is_nullable::NotNull>,
        //
        // The value expressions have the same SqlType as their respective columns
        // and implement `Copy + Send`.
        //
        &'a Pivot: AsExpression<sql::SqlTypeOf<Lhs0>>,
        &'a Tiebreaker: AsExpression<sql::SqlTypeOf<Lhs1>>,
    {
        lhs0.lt(&self.pivot)
            .or(lhs0.eq(&self.pivot).and(lhs1.lt(&self.tiebreaker)))
    }
}

impl<Pivot, Tiebreaker> From<(Pivot, Tiebreaker)> for BeforeKeyset<Pivot, Tiebreaker> {
    fn from(value: (Pivot, Tiebreaker)) -> Self {
        Self {
            pivot: value.0,
            tiebreaker: value.1,
        }
    }
}

impl<T, const MAX: i64> KeysetAndLimit<T, MAX> {
    pub fn limit(&self) -> i64 {
        self.limit.value()
    }
}

impl<Pivot, Tiebreaker, const MAX: i64> KeysetAndLimit<AfterKeyset<Pivot, Tiebreaker>, MAX> {
    pub fn after(&self) -> Option<&AfterKeyset<Pivot, Tiebreaker>> {
        self.keyset.as_ref()
    }
}

impl<Pivot, Tiebreaker, const MAX: i64> KeysetAndLimit<BeforeKeyset<Pivot, Tiebreaker>, MAX> {
    pub fn before(&self) -> Option<&BeforeKeyset<Pivot, Tiebreaker>> {
        self.keyset.as_ref()
    }
}

impl<T, const MAX: i64> TryFrom<QueryParser<'_>> for KeysetAndLimit<T, MAX>
where
    T: Keyset + From<(T::Pivot, T::Tiebreaker)>,
    T::Pivot: FromStr,
    <T::Pivot as FromStr>::Err: Display,
    T::Tiebreaker: FromStr,
    <T::Tiebreaker as FromStr>::Err: Display,
{
    type Error = via::Error;

    fn try_from(parser: QueryParser<'_>) -> via::Result<Self> {
        let query = parser.collect::<via::Result<_>>()?;
        TryFrom::<&QueryParamVec>::try_from(&query)
    }
}

impl<T, const MAX: i64> TryFrom<&'_ QueryParamVec<'_>> for KeysetAndLimit<T, MAX>
where
    T: Keyset + From<(T::Pivot, T::Tiebreaker)>,
    T::Pivot: FromStr,
    <T::Pivot as FromStr>::Err: Display,
    T::Tiebreaker: FromStr,
    <T::Tiebreaker as FromStr>::Err: Display,
{
    type Error = via::Error;

    fn try_from(query: &QueryParamVec<'_>) -> Result<Self, Self::Error> {
        let keyset_opt = {
            let mut iter = query.values(T::NAME);
            iter.next().map(|pivot| {
                iter.next_back()
                    .ok_or_else(|| missing_tiebreaker_in(T::NAME))
                    .and_then(|tiebreaker| {
                        Ok(T::from((
                            parse_keyset_arg("pivot", T::NAME, pivot)?,
                            parse_keyset_arg("tiebreaker", T::NAME, tiebreaker)?,
                        )))
                    })
            })
        };

        Ok(Self {
            keyset: keyset_opt.transpose()?,
            limit: query
                .first("limit")
                .ok_and_then(str::parse)?
                .unwrap_or_default(),
        })
    }
}

impl<T, const MAX: i64> TryFrom<&'_ QueryParamMap<'_>> for KeysetAndLimit<T, MAX>
where
    T: Keyset + From<(T::Pivot, T::Tiebreaker)>,
    T::Pivot: FromStr,
    <T::Pivot as FromStr>::Err: Display,
    T::Tiebreaker: FromStr,
    <T::Tiebreaker as FromStr>::Err: Display,
{
    type Error = via::Error;

    fn try_from(query: &QueryParamMap<'_>) -> Result<Self, Self::Error> {
        let keyset_opt = {
            let mut iter = query.get(T::NAME).iter();
            iter.next().map(|pivot| {
                iter.next_back()
                    .ok_or_else(|| missing_tiebreaker_in(T::NAME))
                    .and_then(|tiebreaker| {
                        Ok(T::from((
                            parse_keyset_arg("pivot", T::NAME, pivot)?,
                            parse_keyset_arg("tiebreaker", T::NAME, tiebreaker)?,
                        )))
                    })
            })
        };

        Ok(Self {
            keyset: keyset_opt.transpose()?,
            limit: query
                .get("limit")
                .first()
                .ok_and_then(str::parse)?
                .unwrap_or_default(),
        })
    }
}
