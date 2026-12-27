//! Requests that another website makes the user's browser send.
//!
//! Any page on the internet can do that to a server on the same computer. It
//! never sees the answer, and what takes a JSON body is not sent at all (the
//! browser asks first and gets no yes here). But STOP and "clear all locks"
//! have no body: a website could end a solve and throw the locks away.
//! Browsers say where a request comes from. A script that uses the API does
//! not, and works as before.

use axum::{
    extract::Request,
    http::{Method, StatusCode},
    middleware::Next,
    response::{IntoResponse, Response},
};

pub(crate) async fn refuse(req: Request, next: Next) -> Response {
    let from = req.headers().get("sec-fetch-site");
    if req.method() != Method::GET && from.is_some_and(|v| v == "cross-site") {
        let why = "only GTOpen's own page and programs on your side may do this";
        return (StatusCode::FORBIDDEN, why).into_response();
    }
    next.run(req).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{stop_solve, AppState};
    use axum::{body::Body, routing::post, Router};
    use std::sync::Arc;
    use tower::ServiceExt;

    #[tokio::test]
    async fn another_website_cannot_stop_a_solve() {
        let app = Router::new()
            .route("/api/stop", post(stop_solve).get(|| async { "read" }))
            .layer(axum::middleware::from_fn(refuse))
            .with_state(Arc::new(AppState::default()));
        let ask = |method: Method, from: Option<&'static str>| {
            let app = app.clone();
            let mut req = Request::builder().method(method).uri("/api/stop");
            if let Some(from) = from {
                req = req.header("sec-fetch-site", from);
            }
            async move {
                let res = app.oneshot(req.body(Body::empty()).unwrap());
                res.await.unwrap().status()
            }
        };
        assert_eq!(
            ask(Method::POST, Some("cross-site")).await,
            StatusCode::FORBIDDEN
        );
        // the page itself, a page of the same computer, an address typed in, a script
        for from in [Some("same-origin"), Some("same-site"), Some("none"), None] {
            assert_eq!(ask(Method::POST, from).await, StatusCode::OK, "{from:?}");
        }
        assert_eq!(
            ask(Method::GET, Some("cross-site")).await,
            StatusCode::OK,
            "a link to GTOpen from somewhere else opens it"
        );
    }
}
