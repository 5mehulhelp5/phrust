//! Mapping a request path onto a file in the document root.
//!
//! This is the security boundary. Everything a client can reach is decided
//! here, so the rules are explicit and each has a test:
//!
//! - a path may never escape the document root, before or after decoding, and
//!   not via a symlink either;
//! - dotfiles are invisible, because `.env` and `.git` live next to the code;
//! - only files that exist are served or executed — anything else falls through
//!   to the front controller, which is what makes pretty URLs work.

use std::path::{Component, Path, PathBuf};

/// What a request path resolves to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Resolution {
    /// Execute this PHP script.
    Script {
        /// Absolute path of the script to run.
        path: PathBuf,
        /// Value for `SCRIPT_NAME`.
        script_name: String,
        /// Value for `PATH_INFO`, empty when the script was addressed directly.
        path_info: String,
    },
    /// Send this file back verbatim.
    Static {
        /// Absolute path of the file.
        path: PathBuf,
    },
    /// Nothing may be served for this path.
    NotFound,
}

/// Percent-decodes a path, returning `None` if it is not valid UTF-8.
fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// Joins `path` onto `docroot`, refusing anything that leaves the root.
///
/// Traversal is rejected on the decoded, component-split path rather than by
/// string matching, so `%2e%2e%2f` and `..%2f` are caught along with `../`.
fn safe_join(docroot: &Path, path: &str) -> Option<PathBuf> {
    let decoded = percent_decode(path)?;
    // A NUL truncates the path for the OS but not for us; refuse outright.
    if decoded.contains('\0') {
        return None;
    }

    let mut joined = docroot.to_path_buf();
    for component in Path::new(&decoded).components() {
        match component {
            Component::Normal(part) => {
                // Dotfiles are never reachable: .env, .git, .htaccess.
                if part.to_string_lossy().starts_with('.') {
                    return None;
                }
                joined.push(part);
            }
            // A leading `/` is expected and means "the document root".
            Component::RootDir => {}
            // `..` and `.` are refused rather than normalised: normalising
            // would silently accept a path the client should not have sent.
            Component::ParentDir | Component::CurDir => return None,
            Component::Prefix(_) => return None,
        }
    }
    Some(joined)
}

/// Confirms a resolved path really sits inside the document root.
///
/// `safe_join` already refuses `..`, but a symlink inside the root can still
/// point outside it, and only the filesystem knows that.
fn within(docroot: &Path, candidate: &Path) -> Option<PathBuf> {
    let root = docroot.canonicalize().ok()?;
    let real = candidate.canonicalize().ok()?;
    real.starts_with(&root).then_some(real)
}

/// Resolves a request path against the document root.
///
/// `index` is the front controller, used both for directories and for paths
/// that do not exist — the latter is what makes framework routing work.
pub fn resolve(docroot: &Path, request_path: &str, index: &str) -> Resolution {
    let Some(joined) = safe_join(docroot, request_path) else {
        return Resolution::NotFound;
    };

    // A directory serves its index, if it has one.
    let candidate = if joined.is_dir() {
        joined.join(index)
    } else {
        joined
    };

    // `symlink_metadata` rather than `exists`, so a symlink pointing at nothing
    // still counts as present and is refused below rather than falling through.
    if candidate.symlink_metadata().is_ok() {
        let Some(real) = within(docroot, &candidate) else {
            // The path exists but resolves outside the document root - a
            // symlink escape. Refused outright rather than handed to the
            // application, so that it behaves exactly like `../` traversal.
            return Resolution::NotFound;
        };
        if !real.is_file() {
            return Resolution::NotFound;
        }
        return if real.extension().is_some_and(|ext| ext == "php") {
            let script_name = script_name_of(docroot, &real);
            Resolution::Script {
                path: real,
                script_name,
                path_info: String::new(),
            }
        } else {
            Resolution::Static { path: real }
        };
    }

    // Nothing on disk: hand it to the front controller with the original path
    // as PATH_INFO, which is how every PHP framework routes.
    let front = docroot.join(index);
    match within(docroot, &front) {
        Some(real) if real.is_file() => Resolution::Script {
            path: real,
            script_name: format!("/{index}"),
            path_info: request_path.to_owned(),
        },
        _ => Resolution::NotFound,
    }
}

fn script_name_of(docroot: &Path, script: &Path) -> String {
    match docroot.canonicalize().ok().and_then(|root| {
        script
            .strip_prefix(root)
            .ok()
            .map(|rest| format!("/{}", rest.display()))
    }) {
        Some(name) => name,
        None => "/index.php".to_owned(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn docroot() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../fixtures/docroot")
    }

    fn resolve_path(path: &str) -> Resolution {
        resolve(&docroot(), path, "index.php")
    }

    #[test]
    fn the_root_serves_the_front_controller() {
        let Resolution::Script { script_name, path_info, .. } = resolve_path("/") else {
            panic!("expected the front controller");
        };
        assert_eq!(script_name, "/index.php");
        assert_eq!(path_info, "");
    }

    #[test]
    fn an_existing_script_is_executed_directly() {
        let Resolution::Script { script_name, path_info, .. } = resolve_path("/wp-admin/index.php")
        else {
            panic!("expected the admin entry point");
        };
        assert_eq!(script_name, "/wp-admin/index.php");
        assert_eq!(path_info, "", "a directly addressed script has no PATH_INFO");
    }

    #[test]
    fn an_existing_file_is_served_statically() {
        let Resolution::Static { path } = resolve_path("/assets/style.css") else {
            panic!("expected a static file");
        };
        assert!(path.ends_with("style.css"));
    }

    #[test]
    fn a_missing_path_falls_through_to_the_front_controller() {
        // This is what makes /blog/hello-world work in any framework.
        let Resolution::Script { script_name, path_info, .. } = resolve_path("/blog/hello-world")
        else {
            panic!("expected the front controller");
        };
        assert_eq!(script_name, "/index.php");
        assert_eq!(path_info, "/blog/hello-world");
    }

    #[test]
    fn a_directory_serves_its_index() {
        let Resolution::Script { script_name, .. } = resolve_path("/sub/") else {
            panic!("expected the directory index");
        };
        assert_eq!(script_name, "/sub/index.php");
    }

    #[test]
    fn traversal_is_refused() {
        for attempt in [
            "/../Cargo.toml",
            "/../../etc/passwd",
            "/sub/../../Cargo.toml",
            "/./../Cargo.toml",
        ] {
            assert_eq!(
                resolve_path(attempt),
                Resolution::NotFound,
                "traversal was not refused: {attempt}"
            );
        }
    }

    #[test]
    fn encoded_traversal_is_refused() {
        // String-matching on "../" misses every one of these.
        for attempt in [
            "/%2e%2e/Cargo.toml",
            "/%2e%2e%2fCargo.toml",
            "/sub/%2E%2E/%2E%2E/Cargo.toml",
            "/%2e%2e%2f%2e%2e%2fetc%2fpasswd",
        ] {
            assert_eq!(
                resolve_path(attempt),
                Resolution::NotFound,
                "encoded traversal was not refused: {attempt}"
            );
        }
    }

    #[test]
    fn dotfiles_are_invisible() {
        // .env sits next to the code in every modern PHP application.
        for attempt in ["/.env", "/.hidden", "/sub/../.env", "/%2e env"] {
            assert_eq!(
                resolve_path(attempt),
                Resolution::NotFound,
                "a dotfile was reachable: {attempt}"
            );
        }
    }

    #[test]
    fn a_symlink_out_of_the_document_root_is_refused() {
        // The component check cannot catch this: every component is ordinary.
        // Only asking the filesystem where the path really lands does.
        for attempt in ["/escape.txt", "/escapedir/phrust-master/Cargo.toml"] {
            assert_eq!(
                resolve_path(attempt),
                Resolution::NotFound,
                "a symlink escaped the document root: {attempt}"
            );
        }
    }

    #[test]
    fn a_nul_byte_is_refused() {
        assert_eq!(resolve_path("/index.php%00.txt"), Resolution::NotFound);
    }
}
