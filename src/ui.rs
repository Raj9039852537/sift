use std::borrow::Cow;
use std::fs;
use std::path::Path;
use wry::http::{header::CONTENT_TYPE, Request, Response, StatusCode};

pub const CHROME_HTML: &str = include_str!("../ui/chrome.html");
pub const TOKENS_CSS: &str = include_str!("../ui/tokens.css");
pub const MOTION_JS: &str = include_str!("../ui/motion.js");

/// Serves `sift://` internal UI files and user-picked local theme images.
pub fn handle_custom_protocol(
    req: Request<Vec<u8>>,
    theme_image_path: Option<&str>,
) -> Response<Cow<'static, [u8]>> {
    let uri = req.uri().to_string();
    let path = req.uri().path();

    if path == "/chrome" || path == "/chrome.html" || uri.ends_with("/chrome") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "text/html; charset=utf-8")
            .body(Cow::Borrowed(CHROME_HTML.as_bytes()))
            .unwrap();
    }
    if path == "/tokens.css" || uri.ends_with("/tokens.css") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "text/css; charset=utf-8")
            .body(Cow::Borrowed(TOKENS_CSS.as_bytes()))
            .unwrap();
    }
    if path == "/motion.js" || uri.ends_with("/motion.js") {
        return Response::builder()
            .status(StatusCode::OK)
            .header(CONTENT_TYPE, "application/javascript; charset=utf-8")
            .body(Cow::Borrowed(MOTION_JS.as_bytes()))
            .unwrap();
    }
    if path.starts_with("/theme-image") {
        if let Some(p) = theme_image_path {
            if let Ok(bytes) = fs::read(Path::new(p)) {
                let mime = guess_image_mime(p);
                return Response::builder()
                    .status(StatusCode::OK)
                    .header(CONTENT_TYPE, mime)
                    .body(Cow::Owned(bytes))
                    .unwrap();
            }
        }
    }

    Response::builder()
        .status(StatusCode::NOT_FOUND)
        .header(CONTENT_TYPE, "text/plain")
        .body(Cow::Borrowed(b"Not found".as_slice()))
        .unwrap()
}

fn guess_image_mime(path: &str) -> &'static str {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".png") {
        "image/png"
    } else if lower.ends_with(".webp") {
        "image/webp"
    } else if lower.ends_with(".gif") {
        "image/gif"
    } else if lower.ends_with(".svg") {
        "image/svg+xml"
    } else {
        "image/jpeg"
    }
}
