pub mod ops;

use diesel::AppearsOnTable;
use diesel::backend::{Backend, DieselReserveSpecialization};
use diesel::dsl::AsExpr;
use diesel::expression::{AsExpression, Expression, ValidGrouping};
use diesel::query_builder::{AstPass, QueryFragment, QueryId};
use diesel::result::QueryResult;
use diesel::sql_types::{DieselNumericOps, SingleValue, SqlType};

pub type EqOpt<Lhs, Rhs> = Parens<ops::EqOpt<Lhs, AsExpr<Rhs, Lhs>>>;

#[derive(Debug, Copy, Clone, QueryId, Default, DieselNumericOps)]
#[doc(hidden)]
pub struct Parens<T>(pub(super) T);

pub trait ExpressionExt: Expression + Sized {
    fn eq_opt<T>(self, opt: Option<T>) -> EqOpt<Self, T>
    where
        Self::SqlType: SqlType,
        T: AsExpression<Self::SqlType>,
    {
        Parens(ops::EqOpt::new(self, opt.map(T::as_expression)))
    }
}

impl<T: Expression> Expression for Parens<T> {
    type SqlType = T::SqlType;
}

impl<T: ValidGrouping<GB>, GB> ValidGrouping<GB> for Parens<T> {
    type IsAggregate = T::IsAggregate;
}

impl<T, QS> AppearsOnTable<QS> for Parens<T> where T: Expression + AppearsOnTable<QS> {}

impl<T, DB> QueryFragment<DB> for Parens<T>
where
    T: QueryFragment<DB>,
    DB: Backend + DieselReserveSpecialization,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        out.push_sql("(");
        self.0.walk_ast(out.reborrow())?;
        out.push_sql(")");
        Ok(())
    }
}

impl<T> ExpressionExt for T
where
    T: Expression,
    T::SqlType: SingleValue,
{
}
