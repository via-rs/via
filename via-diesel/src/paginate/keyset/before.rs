use diesel::dsl::{self as sql};
use diesel::expression::{AsExpression, Expression};
use diesel::expression_methods::{BoolExpressionMethods, ExpressionMethods};
use diesel::sql_types;
use std::fmt::Display;
use std::str::FromStr;
use via::request::query::QueryParam;

use super::Keyset;

pub(super) const PARAM: &str = "before";

#[derive(Clone)]
pub struct Before<Lt, Or> {
    pub(super) lt: Lt,
    pub(super) or: Or,
}

pub(super) fn missing_tiebreaker() -> via::Error {
    via::err!(
        400,
        "missing tiebreaker argument for keyset in \"?before\"."
    )
}

pub(super) fn parse_tiebreaker<T>(input: &str) -> via::Result<T>
where
    T: FromStr,
    T::Err: Display,
{
    input.parse().map_err(|error| {
        via::err!(
            400,
            "failed to parse tiebreaker argument for keyset in \"?before\". {}.",
            &error
        )
    })
}

pub(super) fn parse_lt<T>(input: &str) -> via::Result<T>
where
    T: FromStr,
    T::Err: Display,
{
    input.parse().map_err(|error| {
        via::err!(
            400,
            "failed to parse < argument for keyset in \"?before\". {}.",
            &error
        )
    })
}

impl<Lt, Or> Before<Lt, Or> {
    #[allow(clippy::type_complexity)]
    pub fn bind<'a, Lhs0, Lhs1>(
        &'a self,
        lhs0: Lhs0,
        lhs1: Lhs1,
    ) -> sql::Or<sql::Lt<Lhs0, &'a Lt>, sql::And<sql::Eq<Lhs0, &'a Lt>, sql::Lt<Lhs1, &'a Or>>>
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
        &'a Lt: AsExpression<sql::SqlTypeOf<Lhs0>>,
        &'a Or: AsExpression<sql::SqlTypeOf<Lhs1>>,
    {
        lhs0.lt(&self.lt)
            .or(lhs0.eq(&self.lt).and(lhs1.lt(&self.or)))
    }
}

impl<Lt, Or> Before<Lt, Or>
where
    Lt: FromStr,
    Lt::Err: Display,
    Or: FromStr,
    Or::Err: Display,
{
    pub(super) fn try_from_parts(lt: &str, or: &str) -> via::Result<Self> {
        Ok(Self {
            lt: parse_lt(lt)?,
            or: parse_tiebreaker(or)?,
        })
    }
}

impl<'a, 'b, Lt, Or> Keyset<&'a QueryParam<'b>> for Before<Lt, Or>
where
    Lt: FromStr,
    Lt::Err: Display,
    Or: FromStr,
    Or::Err: Display,
{
    fn from_params<I>(params: I) -> via::Result<Option<Self>>
    where
        I: IntoIterator<Item = &'a QueryParam<'b>>,
    {
        let mut iter = params.into_iter().filter_map(|param| {
            let (name, value) = param.split();
            if name == PARAM { value } else { None }
        });

        if let Some(lt) = iter.next() {
            if let Some(or) = iter.next() {
                Ok(Some(Self::try_from_parts(lt, or)?))
            } else {
                Err(missing_tiebreaker())
            }
        } else {
            Ok(None)
        }
    }
}
