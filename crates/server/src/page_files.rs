//! How a browser may keep the files of the page.

use axum::{
    body::Body,
    extract::Request,
    http::{
        header::{
            CACHE_CONTROL, CONTENT_LENGTH, ETAG, IF_MODIFIED_SINCE, IF_NONE_MATCH, LAST_MODIFIED,
        },
        HeaderMap, HeaderValue, StatusCode,
    },
    middleware::Next,
    response::Response,
};

/// The page is a set of ES modules without a build step. Without a
/// Cache-Control a browser keeps them for a while and runs old ones after an
/// update. `no-cache` makes it ask every time, and "you have it" is a short
/// answer.
///
/// That answer is right only for the very file the browser has. By date,
/// `ServeDir` gives it for every file that is not newer, and the files of
/// another GTOpen, an older version in a folder of its own, are older. The
/// page then was a mix of the two, and stayed half empty when a module of the
/// one asked for something the other does not have.
///
/// So a file goes out with a mark (an ETag) and without its date. An older
/// GTOpen does not know the mark and sends its own file, so going back to it
/// works too.
pub(crate) async fn keep_only_the_same(mut req: Request, next: Next) -> Response {
    let has = req.headers_mut().remove(IF_NONE_MATCH);
    req.headers_mut().remove(IF_MODIFIED_SINCE);
    let mut res = next.run(req).await;
    if let Some(mark) = mark(&res) {
        // (a tunnel or proxy that packs the file hands the mark on as `W/"..."`)
        let has = has.as_ref().map(|has| has.as_bytes());
        if has.is_some_and(|has| has.strip_prefix(b"W/").unwrap_or(has) == mark.as_bytes()) {
            *res.status_mut() = StatusCode::NOT_MODIFIED;
            *res.body_mut() = Body::empty();
            res.headers_mut().remove(CONTENT_LENGTH);
        }
        res.headers_mut().remove(LAST_MODIFIED);
        res.headers_mut().insert(ETAG, mark);
    }
    res.headers_mut()
        .insert(CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    res
}

/// Which file this is: the second it was written and its length. The answers
/// of the API have no date and get no mark.
fn mark(res: &Response) -> Option<HeaderValue> {
    if res.status() != StatusCode::OK {
        return None;
    }
    let text = |headers: &HeaderMap, name| Some(headers.get(name)?.to_str().ok()?.to_string());
    let written = text(res.headers(), LAST_MODIFIED)?.replace([' ', ','], "");
    let length = text(res.headers(), CONTENT_LENGTH)?;
    HeaderValue::from_str(&format!("\"{written}-{length}\"")).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{routing::get, Router};
    use std::time::{Duration, SystemTime};
    use tower::ServiceExt;
    use tower_http::services::ServeDir;

    #[tokio::test]
    async fn a_browser_keeps_a_file_only_while_it_is_the_same() {
        let folder = std::env::temp_dir().join(format!("gtopen-page-files-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        let path = folder.join("page.js");
        let write = |text: &str, days_ago: u64| {
            std::fs::write(&path, text).unwrap();
            let when = SystemTime::now() - Duration::from_secs(days_ago * 86_400);
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(when).unwrap();
        };
        // an older GTOpen serves the folder as it is
        let older = Router::new().fallback_service(ServeDir::new(&folder));
        let page = older
            .clone()
            .route("/api/version", get(|| async { "{}" }))
            .layer(axum::middleware::from_fn(keep_only_the_same));
        let ask = |app: &Router, path: &str, has: Option<(_, &HeaderValue)>| {
            let mut req = Request::get(path);
            if let Some((name, value)) = has {
                req = req.header::<axum::http::HeaderName, _>(name, value);
            }
            let answer = app.clone().oneshot(req.body(Body::empty()).unwrap());
            async move {
                let (head, body) = answer.await.unwrap().into_parts();
                let text = axum::body::to_bytes(body, 1000).await.unwrap();
                let text = String::from_utf8(text.to_vec()).unwrap();
                (head.status, text, head.headers)
            }
        };

        write("version two", 1);
        let (status, text, two) = ask(&page, "/page.js", None).await;
        assert_eq!((status, &text[..]), (StatusCode::OK, "version two"));
        assert_eq!(two[CACHE_CONTROL], "no-cache");
        assert!(!two.contains_key(LAST_MODIFIED), "{two:?}");
        let two = Some((IF_NONE_MATCH, &two[ETAG]));
        let (status, text, _) = ask(&page, "/page.js", two.clone()).await;
        assert_eq!((status, &text[..]), (StatusCode::NOT_MODIFIED, ""));
        // (the same through a tunnel that packs the files)
        let packed = format!("W/{}", two.as_ref().unwrap().1.to_str().unwrap());
        let packed = HeaderValue::from_str(&packed).unwrap();
        let (status, _, _) = ask(&page, "/page.js", Some((IF_NONE_MATCH, &packed))).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);

        // another folder on the same address: its file is older
        write("version one", 30);
        let (status, text, one) = ask(&page, "/page.js", two.clone()).await;
        assert_eq!((status, &text[..]), (StatusCode::OK, "version one"));
        // ... also when that folder is an older GTOpen
        let (status, text, dated) = ask(&older, "/page.js", two).await;
        assert_eq!((status, &text[..]), (StatusCode::OK, "version one"));
        // an update after that
        write("version three", 0);
        let has = Some((IF_NONE_MATCH, &one[ETAG]));
        let (status, text, _) = ask(&page, "/page.js", has).await;
        assert_eq!((status, &text[..]), (StatusCode::OK, "version three"));
        // what the browser has from an older GTOpen, it knows by its date
        write("version one", 40);
        let has = Some((IF_MODIFIED_SINCE, &dated[LAST_MODIFIED]));
        let (status, _, _) = ask(&older, "/page.js", has.clone()).await;
        assert_eq!(status, StatusCode::NOT_MODIFIED);
        let (status, text, _) = ask(&page, "/page.js", has).await;
        assert_eq!((status, &text[..]), (StatusCode::OK, "version one"));

        let (_, text, api) = ask(&page, "/api/version", None).await;
        assert_eq!((&text[..], api.get(ETAG)), ("{}", None));
        assert_eq!(api[CACHE_CONTROL], "no-cache");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
