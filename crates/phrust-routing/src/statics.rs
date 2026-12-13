//! Serving files from the document root without involving PHP.

use std::path::Path;

/// Content type for a file, by extension.
///
/// Deliberately a short allow-list rather than a full database: anything not
/// listed is served as a download rather than guessed at, because a wrong
/// `text/html` on user-supplied content is an XSS vector.
pub fn content_type(path: &Path) -> &'static str {
    match path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(str::to_ascii_lowercase)
        .as_deref()
    {
        Some("html" | "htm") => "text/html; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("json") => "application/json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("jpg" | "jpeg") => "image/jpeg",
        Some("gif") => "image/gif",
        Some("webp") => "image/webp",
        Some("avif") => "image/avif",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("woff") => "font/woff",
        Some("ttf") => "font/ttf",
        Some("txt") => "text/plain; charset=utf-8",
        Some("xml") => "application/xml",
        Some("map") => "application/json",
        Some("pdf") => "application/pdf",
        Some("zip") => "application/zip",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn common_web_assets_get_their_type() {
        assert_eq!(
            content_type(&PathBuf::from("a/style.css")),
            "text/css; charset=utf-8"
        );
        assert_eq!(
            content_type(&PathBuf::from("a/app.JS")),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(content_type(&PathBuf::from("a/logo.svg")), "image/svg+xml");
    }

    #[test]
    fn unknown_types_are_never_guessed_as_html() {
        // Serving an unknown upload as text/html is an XSS vector.
        assert_eq!(
            content_type(&PathBuf::from("a/thing.bin")),
            "application/octet-stream"
        );
        assert_eq!(
            content_type(&PathBuf::from("a/noext")),
            "application/octet-stream"
        );
        assert_eq!(
            content_type(&PathBuf::from("a/x.phtml")),
            "application/octet-stream"
        );
    }
}
