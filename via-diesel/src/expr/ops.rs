use diesel::AppearsOnTable;
use diesel::backend::Backend;
use diesel::expression::{Expression, MixedAggregates, ValidGrouping};
use diesel::query_builder::{AstPass, QueryFragment, QueryId};
use diesel::result::QueryResult;
use diesel::sql_types::{Bool, SqlType};

pub struct EqOpt<Lhs, Rhs> {
    col: Lhs,
    val: Option<Rhs>,
}

impl<Lhs, Rhs> EqOpt<Lhs, Rhs> {
    pub(super) fn new(col: Lhs, val: Option<Rhs>) -> Self {
        Self { col, val }
    }
}

impl<Lhs, Rhs> Expression for EqOpt<Lhs, Rhs>
where
    Lhs: Expression,
    Lhs::SqlType: SqlType,
    Rhs: Expression<SqlType = Lhs::SqlType>,
{
    type SqlType = Bool;
}

impl<Lhs, Rhs, QS> AppearsOnTable<QS> for EqOpt<Lhs, Rhs>
where
    Lhs: Expression + AppearsOnTable<QS>,
    Lhs::SqlType: SqlType,
    Rhs: Expression<SqlType = Lhs::SqlType> + AppearsOnTable<QS>,
{
}

impl<Lhs, Rhs, GB> ValidGrouping<GB> for EqOpt<Lhs, Rhs>
where
    Lhs: ValidGrouping<GB>,
    Lhs::IsAggregate: MixedAggregates<Rhs::IsAggregate>,
    Rhs: ValidGrouping<GB>,
{
    type IsAggregate = <Lhs::IsAggregate as MixedAggregates<Rhs::IsAggregate>>::Output;
}

impl<Lhs, Rhs, DB> QueryFragment<DB> for EqOpt<Lhs, Rhs>
where
    Lhs: Expression + QueryFragment<DB>,
    Lhs::SqlType: SqlType,
    Rhs: Expression<SqlType = Lhs::SqlType> + QueryFragment<DB>,
    DB: Backend,
{
    fn walk_ast<'b>(&'b self, mut out: AstPass<'_, 'b, DB>) -> QueryResult<()> {
        out.unsafe_to_cache_prepared();

        self.col.walk_ast(out.reborrow())?;

        if let Some(val) = self.val.as_ref() {
            out.push_sql(" = ");
            val.walk_ast(out.reborrow())?;
        } else {
            out.push_sql(" IS NULL");
        }

        Ok(())
    }
}

impl<Lhs, Rhs> QueryId for EqOpt<Lhs, Rhs> {
    type QueryId = ();

    const HAS_STATIC_QUERY_ID: bool = false;

    fn query_id() -> Option<std::any::TypeId> {
        None
    }
}
