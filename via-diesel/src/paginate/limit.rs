use std::str::FromStr;

use diesel::expression::AsExpression;
use diesel::sql_types;
use via::deny;

use super::PER_PAGE;

const MIN: i64 = 2;

pub const DEFAULT_MAX_LIMIT: i64 = 50;

#[derive(AsExpression, Clone, Debug)]
#[diesel(sql_type = sql_types::BigInt)]
pub struct Limit<const MAX: i64 = DEFAULT_MAX_LIMIT> {
    value: i64,
}

impl<const MAX: i64> Limit<MAX> {
    #[inline]
    pub(super) fn value(&self) -> i64 {
        self.value.min(MAX)
    }
}

impl<const MAX: i64> Default for Limit<MAX> {
    fn default() -> Self {
        Self {
            value: if MAX > PER_PAGE { PER_PAGE } else { MAX },
        }
    }
}

impl<const MAX: i64> FromStr for Limit<MAX> {
    type Err = via::Error;

    fn from_str(input: &str) -> Result<Self, Self::Err> {
        match input.parse()? {
            value if value > MAX => deny!(400, "limit exceeds maximum value of {}", MAX),
            value if value < MIN => deny!(400, "limit must be >= {}", MIN),
            value => Ok(Self { value }),
        }
    }
}
