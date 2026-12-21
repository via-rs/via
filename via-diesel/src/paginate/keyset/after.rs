use diesel::dsl::{self as sql};
use diesel::expression::{AsExpression, Expression};
use diesel::expression_methods::{BoolExpressionMethods, ExpressionMethods};
use diesel::sql_types;
use std::fmt::Display;
use std::str::FromStr;
use via::request::query::QueryParam;

use super::Keyset;

pub(super) const PARAM: &str = "after";

#[derive(Clone)]
pub struct After<Gt, Or> {
    gt: Gt,
    or: Or,
}

pub(super) fn missing_tiebreaker() -> via::Error {
    via::err!(400, "missing tiebreaker argument for keyset in \"?after\".")
}

pub(super) fn parse_tiebreaker<T>(input: &str) -> via::Result<T>
where
    T: FromStr,
    T::Err: Display,
{
    input.parse().map_err(|error| {
        via::err!(
            400,
            "failed to parse tiebreaker argument for keyset in \"?after\". {}.",
            &error
        )
    })
}

pub(super) fn parse_gt<T>(input: &str) -> via::Result<T>
where
    T: FromStr,
    T::Err: Display,
{
    input.parse().map_err(|error| {
        via::err!(
            400,
            "failed to parse > argument for keyset in \"?after\". {}.",
            &error
        )
    })
}

impl<Gt, Or> After<Gt, Or>
where
    Gt: FromStr,
    Gt::Err: Display,
    Or: FromStr,
    Or::Err: Display,
{
    pub(super) fn try_from_parts(gt: &str, or: &str) -> via::Result<Self> {
        Ok(Self {
            gt: parse_gt(gt)?,
            or: parse_tiebreaker(or)?,
        })
    }
}

impl<Gt, Or> After<Gt, Or> {
    #[allow(clippy::type_complexity)]
    pub fn bind<'a, Lhs0, Lhs1>(
        &'a self,
        lhs0: Lhs0,
        lhs1: Lhs1,
    ) -> sql::Or<sql::Gt<Lhs0, &'a Gt>, sql::And<sql::Eq<Lhs0, &'a Gt>, sql::Gt<Lhs1, &'a Or>>>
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
        &'a Gt: AsExpression<sql::SqlTypeOf<Lhs0>>,
        &'a Or: AsExpression<sql::SqlTypeOf<Lhs1>>,
    {
        lhs0.gt(&self.gt)
            .or(lhs0.eq(&self.gt).and(lhs1.gt(&self.or)))
    }
}

impl<'a, 'b, Gt, Or> Keyset<&'a QueryParam<'b>> for After<Gt, Or>
where
    Gt: FromStr,
    Gt::Err: Display,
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

        if let Some(gt) = iter.next() {
            if let Some(or) = iter.next() {
                Ok(Some(Self::try_from_parts(gt, or)?))
            } else {
                Err(missing_tiebreaker())
            }
        } else {
            Ok(None)
        }
    }
}
