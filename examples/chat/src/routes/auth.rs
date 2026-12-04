//! The /api/auth namespace.

use diesel::{ExpressionMethods, QueryDsl};
use http::StatusCode;
use std::ops::ControlFlow;
use via::request::Payloadz;
use via::{Error, Response, deny, err};
use via_diesel::AsyncQueryDsl;
use via_pubsub::{Dispatch, OurEvent};

use crate::models::user::{User, by_id};
use crate::schema::users;
use crate::util::{Authenticator, Session, hurry};
use crate::{Next, Request};

/// Authenticates the user identified by the credentials in the request body.
///
/// If successful, the authenticated user will be returned in the response
/// and the session cookie will be set to the authenticated users identity.
///
/// If there is already a session associated with the request, a 403 Forbidden
/// response is returned.
pub async fn login(request: Request, _: Next) -> via::Result {
    // Deny the request if it comes from an authenticated user.
    if request.me().is_err() {
        // Read the request body and then deserialize AuthParams from the
        // "data" field of the JSON object in the request body.
        let (body, app) = request.into_future();
        let params = body.timeout_after_secs(2).await?.be_z_data()?;
        //                                             ^^^^^^^^^
        // Best-effort zeroization of the original request body containing the
        // plain text password prevents a secret from lingering in memory.

        // Find the user with the matching set of credentials.
        let user = hurry!(async {
            let mut connection = app.database().get().await?;
            User::authenticate(&mut connection, params).await
        })?;

        app.login(&user)
    } else {
        // Build a response with the auth error as json.
        let mut response = Response::build()
            .status(StatusCode::UNAUTHORIZED)
            .errors(via::err!(401, "unauthorized"))?;

        // Instruct the client to delete their session cookie.
        request.app().logout(&mut response);

        Ok(response)
    }
}

/// Ends the session associated with the request.
///
/// If successful, an empty 204 No Content response is returned.
///
/// If there is not a session associated with the request, 403 Forbidden.
pub async fn logout(request: Request, _: Next) -> via::Result {
    let mut response = if let Ok(ref me) = request.me() {
        // Dispatch a logout event to end ws sessions.
        request.app().pubsub().dispatch(OurEvent::logout(*me));

        // Build an empty response with a 204 status code.
        Response::build().status(StatusCode::NO_CONTENT).finish()?
    } else {
        // Build an eager error response so we can destroy the session.
        Response::build()
            .status(StatusCode::FORBIDDEN)
            .errors(Error::new("forbidden".to_owned()))?
    };

    // Instruct the client to remove the session cookie.
    request.app().logout(&mut response);

    Ok(response)
}

/// Find the user associated with the request.
///
/// If there is an session associated with the request, the user will be
/// returned in the response along with a fresh identity token expiry.
///
/// If there is not an active user session associated with the request, a 404
/// Not Found response is returned.
pub async fn me(request: Request, _: Next) -> via::Result {
    // Get the active user id from the session.
    let id = request.me()?;

    // Find the current user by id.
    let user = hurry!(async {
        let mut connection = request.app().database().get().await?;

        User::query()
            .filter(users::id.eq(&id))
            .first_async(&mut connection)
            .await
    })?;

    Response::build().data(&user)
}

#[cfg(test)]
mod tests {
    use http::{StatusCode, header::COOKIE};
    use via::{Request, test::Client};
    use via_diesel::AsyncQueryDsl;

    use crate::app::SESSION;
    use crate::models::user::{AuthParams, User};
    use crate::util::{Authenticator, test};

    #[tokio::test]
    async fn me() -> via::Result<()> {
        // Create a test client.
        let mut client = test::setup().await?;

        // First, try to GET /api/auth/me without a session.
        let response = client.get("/api/auth/me").await?;

        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "GET /api/auth/me without a session responds with 401 Unauthorized.",
        );

        // Create a test user and authenticate a client session with them.
        let user = test::login(&mut client).await?;

        // Now, let's try again with a valid session.
        let response = client.get("/api/auth/me").await?;

        assert_eq!(
            response.status(),
            StatusCode::OK,
            "GET /api/auth/me responds with 200 OK for requests made with a valid session."
        );

        assert_eq!(
            user,
            response.data::<User>().await?,
            "The payload contained in the response is equal to the current user."
        );

        // Remove the test user and logout.
        test::logout(&mut client, user).await?;

        Ok(())
    }

    #[tokio::test]
    async fn logout() -> via::Result<()> {
        // Create a test client.
        let mut client = test::setup().await?;

        // First, try to DELETE /api/auth without a session.
        let response = client.delete("/api/auth").await?;

        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "DELETE /api/auth without a session responds with 403 Forbidden.",
        );

        // Create a test user and authenticate a client session with them.
        let user = test::login(&mut client).await?;

        // Now, let's try again with a valid session.
        let response = client.delete("/api/auth").await?;

        assert_eq!(
            response.status(),
            StatusCode::NO_CONTENT,
            "DELETE /api/auth with a valid session responds with 204 No Content."
        );

        // Finally, GET /api/auth/me to confirm that logout was successful.
        let response = client.get("/api/auth/me").await?;

        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "GET /api/auth/me responds with 401 Unauthorized after logout."
        );

        // Remove the test user and logout.
        test::logout(&mut client, user).await?;

        Ok(())
    }

    #[tokio::test]
    async fn login() -> via::Result<()> {
        // Create a test client.
        let mut client = test::setup().await?;

        // Create a test user and authenticate a client session with them.
        let user = test::login(&mut client).await?;

        // First, try to POST /api/auth/login with an existing session.
        let response = Request::post("/api/auth")
            .data(AuthParams::new(user.email(), "password"))
            .send(&mut client)
            .await?;

        assert_eq!(
            response.status(),
            StatusCode::FORBIDDEN,
            "POST /api/auth with an active session responds with 403 Forbidden.",
        );

        // Remove the session cookie from the client so we can test login.
        *client.cookies_mut() = Default::default();

        // Now, let's try to POST /api/auth with the wrong password.
        let response = Request::post("/api/auth")
            .data(AuthParams::new(user.email(), "password"))
            .send(&mut client)
            .await?;

        assert_eq!(
            response.status(),
            StatusCode::UNAUTHORIZED,
            "POST /api/auth with invalid credentials responds with 401 Unauthorized.",
        );

        // Now, let's try to POST /api/auth with valid credentials.
        let response = Request::post("/api/auth")
            .data(AuthParams::new(user.email(), test::DROWSSAP))
            .send(&mut client)
            .await?;

        assert_eq!(
            response.status(),
            StatusCode::CREATED,
            "POST /api/auth with valid credentials responds with 201 Created.",
        );

        assert_eq!(
            user,
            response.data::<User>().await?,
            "The payload contained in the response is equal to the current user.",
        );

        // Finally, GET /api/auth/me to confirm that login was successful.
        let response = client.get("/api/auth/me").await?;

        assert_eq!(
            response.status(),
            StatusCode::OK,
            "GET /api/auth/me responds with 200 OK for requests made with a valid session."
        );

        assert_eq!(
            user,
            response.data::<User>().await?,
            "The payload contained in the response is equal to the current user."
        );

        // Remove the test user and logout.
        test::logout(&mut client, user).await?;

        Ok(())
    }
}
