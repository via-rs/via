use argon2::{Argon2, PasswordHash, PasswordVerifier};
use diesel::deserialize::{self, FromSql, FromSqlRow};
use diesel::dsl::count;
use diesel::helper_types::{AsSelect, Select};
use diesel::pg::{Pg, PgValue};
use diesel::serialize::{self, Output, ToSql};
use diesel::{
    AsChangeset, AsExpression, ExpressionMethods, Identifiable, QueryDsl, Queryable,
    QueryableByName, Selectable, SelectableHelper, sql_types,
};
use serde::{Deserialize, Deserializer, Serialize};
use std::fmt::{self, Debug, Formatter};
use time::OffsetDateTime;
use via_diesel::AsyncQueryDsl;
use zeroize::{Zeroize, Zeroizing};

use crate::app::Connection;
use crate::schema::users;
use crate::util::{Id, session::Unauthorized};

#[derive(Clone, Deserialize, Identifiable, Queryable, Selectable, Serialize)]
#[cfg_attr(test, derive(Debug, PartialEq))]
#[serde(rename_all = "camelCase")]
pub struct User {
    id: Id,
    email: String,
    username: String,

    #[serde(with = "time::serde::rfc3339")]
    created_at: OffsetDateTime,

    #[serde(with = "time::serde::rfc3339")]
    updated_at: OffsetDateTime,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewUser {
    email: String,
    username: String,
    password: Password,
    confirm_password: Zeroizing<String>,
}

#[derive(AsChangeset, Deserialize)]
#[diesel(table_name = users)]
pub struct ChangeSet {
    email: Option<String>,
    username: Option<String>,
}

#[derive(Debug, Deserialize, Queryable, QueryableByName, Selectable, Serialize)]
#[diesel(table_name = users)]
pub struct UserPreview {
    id: Id,
    email: String,
    username: String,
}

#[derive(Deserialize)]
#[cfg_attr(test, derive(Serialize))]
pub struct AuthParams {
    email: String,
    password: Zeroizing<String>,
}

#[cfg(test)]
#[derive(Deserialize)]
pub struct TestPassword(Password);

/// A write-only password credential.
///
/// This type should never expose plaintext password material.
///
/// When deserialized from request input, the plaintext password is immediately
/// hashed with Argon2id.
///
/// When loaded from the database, the stored PHC string is validated and
/// retained only for verification purposes.
#[derive(AsExpression, Deserialize, FromSqlRow)]
#[diesel(sql_type = sql_types::Text)]
#[serde(transparent)]
struct Password {
    #[serde(deserialize_with = "deserialize_password")]
    hash: Zeroizing<String>,
}

via_diesel::filters! {
    pub fn by_id(id == Id) on users;
    pub fn by_email(email == &str) on users;
}

via_diesel::sorts! {
    pub fn by_username_asc(username, id) on users;
}

/// Deserializes a plaintext password directly into an opaque password hash.
fn deserialize_password<'de, D>(deserializer: D) -> Result<Zeroizing<String>, D::Error>
where
    D: Deserializer<'de>,
{
    use argon2::{Argon2, PasswordHasher};
    use serde::de::Error;

    // Deserialize the password as plaintext wrapped in Zeroizing.
    //
    // This prevents the plaintext password from lingering in memory for
    // longer than it has to.
    let password = Zeroizing::new(String::deserialize(deserializer)?);

    // Shadow the plain text password so it can only be used as a byte slice.
    let password = password.as_bytes();

    Argon2::default()
        // Hash the plain text password using the Argon2id algorithm.
        .hash_password(password)
        // Extract a Zeroizing<String> of the hash from the result.
        .map_or_else(
            // If an error occurs, return an opaque error message.
            |_| Err(Error::custom("internal server error")),
            // Otherwise, map the password hash to a Zeroizing<String>.
            |hash| Ok(Zeroizing::new(hash.to_string())),
        )
}

#[inline]
fn verify_password(value: &[u8], hash: &PasswordHash) -> Result<(), Unauthorized> {
    Argon2::default()
        .verify_password(value, hash)
        .or(Err(Unauthorized))
}

impl User {
    pub async fn authenticate(
        connection: &mut Connection<'_>,
        params: AuthParams,
    ) -> via::Result<Self> {
        use diesel_async::RunQueryDsl;

        // Find user matching `AuthParams` along with their PHC string.
        if let Ok((user, ref password)) = users::table
            .select((Self::as_select(), users::password_hash))
            .filter(users::email.eq(&params.email))
            .first::<(Self, Password)>(connection)
            .await
        {
            verify_password(params.password.as_bytes(), &password.hash()?)?;
            Ok(user)
        } else {
            // Use a password hash stub to perform the same work that we would
            // do if there was user with credentials that match `params`.
            let password = Password::stub();

            // The try operator is expected to cause this function to return
            // early.
            verify_password(params.password.as_bytes(), &password.hash()?)?;

            // This branch is likely unreachable but not impossible to reach.
            Err(Unauthorized.into())
        }
    }

    pub async fn create(connection: &mut Connection<'_>, mut init: NewUser) -> via::Result<Self> {
        {
            // Parse a `PasswordHash` from the PHC string created when the
            // `NewUser` was deserialized.
            let password_hash = init.password.hash()?;

            // Verify the "confirmPassword" field against the password hash.
            let verify_result = verify_password(init.confirm_password.as_bytes(), &password_hash);

            // Eagerly zeroize the  plaintext "confirmPassword" field.
            init.confirm_password.zeroize();

            // If an error occurs, respond with a 400 Bad Request status code.
            if verify_result.is_err() {
                via::deny!(400, "passwords must match");
            }
        }

        // Perform the insert.
        diesel::insert_into(users::table)
            .values((
                users::email.eq(init.email),
                users::username.eq(init.username),
                users::password_hash.eq(init.password),
            ))
            .returning(Self::as_returning())
            .get_result_async(connection)
            .await
    }

    pub async fn destroy(connection: &mut Connection<'_>, id: Id) -> via::Result<usize> {
        diesel::delete(users::table)
            .filter(by_id(id))
            .execute_async(connection)
            .await
    }

    pub async fn update(
        connection: &mut Connection<'_>,
        id: &Id,
        change_set: ChangeSet,
    ) -> via::Result<Self> {
        diesel::update(users::table)
            .filter(users::id.eq(id))
            .set(change_set)
            .returning(Self::as_returning())
            .get_result_async(connection)
            .await
    }

    pub fn query() -> Select<users::table, AsSelect<Self, Pg>> {
        users::table.select(Self::as_select())
    }

    pub fn count_by_id(
        connection: &mut Connection<'_>,
        id: &Id,
    ) -> impl Future<Output = via::Result<i64>> {
        users::table
            .select(count(users::id))
            .filter(users::id.eq(id))
            .get_result_async(connection)
    }
}

impl UserPreview {
    pub fn query() -> Select<users::table, AsSelect<Self, Pg>> {
        users::table.select(Self::as_select())
    }

    pub fn id(&self) -> Id {
        self.id
    }
}

impl Password {
    /// A dummy password hash tha can be used to perform the same verification
    /// work in the error path of `User::authenticate`.
    fn stub() -> Self {
        let value = String::new()
            + "$argon2id"
            + "$v=19"
            + "$m=19456,t=2,p=1"
            + "$BDr1Qq0cfZ8ODa1/cULqIA$advVXIAy8veL9dwbbR1gUF7/SQmaa3k7tKyOKt/3KYo";

        Self { hash: value.into() }
    }

    #[inline]
    fn hash(&self) -> via::Result<PasswordHash> {
        match PasswordHash::new(self.hash.as_str()) {
            Ok(hash) => Ok(hash),
            Err(_) => Err(via::err!(500, "internal server error")),
        }
    }
}

impl Debug for Password {
    fn fmt(&self, f: &mut Formatter) -> fmt::Result {
        f.write_str("Password")
    }
}

impl FromSql<sql_types::Text, Pg> for Password {
    fn from_sql(value: PgValue<'_>) -> deserialize::Result<Self> {
        let value = str::from_utf8(value.as_bytes())?;
        let Ok(hash) = PasswordHash::new(value) else {
            return Err("internal server error".into());
        };

        Ok(Password {
            hash: Zeroizing::new(hash.to_string()),
        })
    }
}

impl ToSql<sql_types::Text, Pg> for Password {
    fn to_sql<'b>(&'b self, out: &mut Output<'b, '_, Pg>) -> serialize::Result {
        <str as ToSql<sql_types::Text, Pg>>::to_sql(&self.hash, out)
    }
}

#[cfg(test)]
impl AuthParams {
    pub fn new(email: &str, password: &str) -> Self {
        Self {
            email: email.to_owned(),
            password: password.to_owned().into(),
        }
    }
}

#[cfg(test)]
impl NewUser {
    pub fn new(
        email: String,
        username: String,
        password: TestPassword,
        confirm_password: Zeroizing<String>,
    ) -> Self {
        Self {
            email,
            username,
            password: password.0,
            confirm_password,
        }
    }
}

#[cfg(test)]
impl User {
    pub fn email(&self) -> &str {
        &self.email
    }
}
