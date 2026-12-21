pub mod session;

mod box_connection;
mod hurry;
mod id;
mod timestamp;

pub(crate) use hurry::hurry;

pub use box_connection::BoxConnection;
pub use id::{Id, ParamStore};
pub use session::{Authenticator, Session};
pub use timestamp::Iso8601;

use diesel::{BoxableExpression, pg::Pg, sql_types};

pub type BoxedFilterExpr<'a, T> =
    Box<dyn BoxableExpression<T, Pg, SqlType = sql_types::Nullable<sql_types::Bool>> + 'a>;

#[cfg(test)]
pub mod test {
    use diesel::Identifiable;
    use http::header::ACCEPT;
    use std::path::{Path, PathBuf};
    use uuid::Uuid;
    use via::test::{TestService, service};

    use super::session::Authenticator;
    use crate::app::{SESSION, Unicorn};
    use crate::models::user::{NewUser, User};

    pub const DROWSSAP: &str = "drowssap";

    pub type Client = TestService<Unicorn>;

    /// Create a test user and authenticate a session for them in `client`.
    pub async fn login(client: &mut Client) -> via::Result<User> {
        let user = {
            // Use a UUID as a suffix to prevent key collisions.
            let uuid = Uuid::new_v4();

            let email = format!("test-user-{}@kontinue.boo", uuid);
            let username = format!("test-user-{}", uuid);

            // Zeroizing behavior in tests is not pedantic.
            //
            // For example, the plaintext value of the password is a `const`.
            //
            // This is preferred to giving other modules authority to hash
            // passwords. Albeit it is tempting to zeroize everything.

            let password = serde_json::from_str(&format!("\"{}\"", DROWSSAP))?;
            let confirm_password = DROWSSAP.to_owned().into();

            User::create(
                &mut client.app().database().get().await?,
                NewUser::new(email, username, password, confirm_password),
            )
            .await?
        };

        // Keeping a clone of the signing key on the stack is fine for tests.
        // However, this is not something we would do in release builds.
        let signer = client.app().signer().clone();

        // Authenticate the user using the implementation of `Authenticator`
        // for `Unicorn`. Then, extract the cookie from the returned response.
        let Some(session) = client
            .app()
            .login(&user)?
            .cookies()
            .signed(&signer)
            .get(SESSION)
            .map(|cookie| cookie.to_owned())
        else {
            via::deny!(401, "unauthorized");
        };

        // Add the session cookie to the client's signed cookie jar with the
        // same signing key that would have been used to generate the
        // "set-cookie" header.
        client
            .cookies_mut()
            .signed_mut(&signer)
            .add_original(session);

        Ok(user)
    }

    /// Destroy the test user and remove the client's session cookie.
    pub async fn logout(client: &mut Client, user: User) -> via::Result<()> {
        let affected_rows = {
            // Checkout a database connection.
            let mut connection = client.app().database().get().await?;

            // Destroy the user.
            User::destroy(&mut connection, *user.id()).await?
        };

        // If the number of rows affected is < 1, 404 not found.
        if let ..1 = affected_rows {
            via::deny!(404, "not found");
        };

        // Remove the session cookie.
        client.cookies_mut().remove(SESSION);

        Ok(())
    }

    /// Create a test client for `unicorn` with the routes defined in `main.rs`.
    pub async fn setup() -> via::Result<Client> {
        let env_file_path = resolve_env_file();

        if dotenvy::from_filename(&env_file_path).is_err() {
            log!(warn(setup = 0), ".env not found at {:?}", &env_file_path);
        }

        let router = via::Router::new(crate::routes);
        let (_, unicorn) = Unicorn::new().await?;

        service(router, unicorn).header(ACCEPT, "application/json; charset=utf-8")
    }

    /// Resolves the path to the `.env` file regardless of the working
    /// directory in which the `cargo` command is executed.
    fn resolve_env_file() -> PathBuf {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"));

        if path.ends_with("examples") {
            path.join("chat/.env")
        } else {
            path.join("examples/chat/.env")
        }
    }
}
