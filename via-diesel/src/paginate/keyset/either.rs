use diesel::backend::{Backend, DieselReserveSpecialization};
use diesel::dsl::{self as sql};
use diesel::expression::{AsExpression, Expression, ValidGrouping, is_aggregate};
use diesel::expression_methods::ExpressionMethods;
use diesel::query_builder::QueryFragment;
use diesel::{BoxableExpression, SelectableExpression, sql_types};
use std::fmt::Display;
use std::str::FromStr;
use via::request::query::QueryParam;

use super::Keyset;
use super::after::{self, After};
use super::before::{self, Before};

#[derive(Clone)]
pub struct BeforeOrAfter<Rhs0, Rhs1> {
    value: Occurring<Rhs0, Rhs1>,
}

#[derive(Clone)]
enum Occurring<Rhs0, Rhs1> {
    After(After<Rhs0, Rhs1>),
    Before(Before<Rhs0, Rhs1>),
}

impl<Rhs0, Rhs1> BeforeOrAfter<Rhs0, Rhs1> {
    #[allow(clippy::type_complexity)]
    pub fn bind<'a, QS, DB, Lhs0, Lhs1>(
        &'a self,
        lhs0: Lhs0,
        lhs1: Lhs1,
    ) -> Box<dyn BoxableExpression<QS, DB, SqlType = sql_types::Bool> + 'a>
    where
        Lhs0: Send,
        Lhs1: Send,
        // The pivot column implements `Expression` with `ExpressionMethods` and
        // when evaluated, it's `SqlType` is not null.
        //
        Lhs0: Expression
            + ExpressionMethods
            + ValidGrouping<(), IsAggregate = is_aggregate::No>
            + QueryFragment<DB>
            + SelectableExpression<QS>
            + Copy
            + 'a,
        <Lhs0 as Expression>::SqlType: sql_types::SqlType<IsNull = sql_types::is_nullable::NotNull>,
        //
        // The tiebreaker column implements `Expression` with `ExpressionMethods`
        // and when evaluated, it's `SqlType` is not null.
        //
        Lhs1: Expression
            + ExpressionMethods
            + ValidGrouping<(), IsAggregate = is_aggregate::No>
            + QueryFragment<DB>
            + SelectableExpression<QS>
            + Copy
            + 'a,
        <Lhs1 as Expression>::SqlType: sql_types::SqlType<IsNull = sql_types::is_nullable::NotNull>,
        //
        // The value expressions have the same SqlType as their respective columns
        // and implement `Copy + Send`.
        //
        &'a Rhs0: AsExpression<sql::SqlTypeOf<Lhs0>>,
        &'a Rhs1: AsExpression<sql::SqlTypeOf<Lhs1>>,
        <&'a Rhs0 as AsExpression<sql::SqlTypeOf<Lhs0>>>::Expression: ValidGrouping<(), IsAggregate = is_aggregate::Never>
            + QueryFragment<DB>
            + SelectableExpression<QS>
            + Send,
        <&'a Rhs1 as AsExpression<sql::SqlTypeOf<Lhs1>>>::Expression: ValidGrouping<(), IsAggregate = is_aggregate::Never>
            + QueryFragment<DB>
            + SelectableExpression<QS>
            + Send,
        //
        // The values returned by Before::bind and After::bind are boxable
        //
        DB: Backend + DieselReserveSpecialization,
    {
        match &self.value {
            Occurring::Before(before) => Box::new(before.bind(lhs0, lhs1)),
            Occurring::After(after) => Box::new(after.bind(lhs0, lhs1)),
        }
    }
}

impl<'a, 'b, Rhs0, Rhs1> Keyset<&'a QueryParam<'b>> for BeforeOrAfter<Rhs0, Rhs1>
where
    Rhs0: FromStr,
    Rhs0::Err: Display,
    Rhs1: FromStr,
    Rhs1::Err: Display,
{
    fn from_params<I>(params: I) -> via::Result<Option<Self>>
    where
        I: IntoIterator<Item = &'a QueryParam<'b>>,
    {
        let mut iter = params.into_iter();
        let Some((predicate, rhs0)) = iter.find_map(|param| {
            let (name, value) = param.split();
            if name == before::PARAM || name == after::PARAM {
                value.map(|rhs0| (name, rhs0))
            } else {
                None
            }
        }) else {
            return Ok(None);
        };

        match iter.find_map(|param| {
            let (name, value) = param.split();
            if name == predicate { value } else { None }
        }) {
            Some(rhs1) if predicate == before::PARAM => {
                let before = Before::try_from_parts(rhs0, rhs1)?;

                Ok(Some(Self {
                    value: Occurring::Before(before),
                }))
            }
            Some(rhs1) => {
                let after = After::try_from_parts(rhs0, rhs1)?;

                Ok(Some(Self {
                    value: Occurring::After(after),
                }))
            }
            None => {
                if predicate == before::PARAM {
                    Err(before::missing_tiebreaker())
                } else {
                    Err(after::missing_tiebreaker())
                }
            }
        }
    }
}
