//! Serving a document root: multiple entry points, static files, and the
//! security rules that decide what a client can reach.

use std::time::{Duration, Instant};

fn workspace(relative: &str) -> String {
    format!("{}/../../{relative}", env!("CARGO_MANIFEST_DIR"))
}

struct Server {
    child: std::process::Child,
    port: u16,
}

impl Server {
    fn start(port: u16) -> Self {
        let child = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
            .args([
                "serve",
                "--listen",
                &format!("127.0.0.1:{port}"),
                "--docroot",
                &workspace("fixtures/docroot"),
                "--children",
                "2",
                "--requests-per-child",
                "0",
            ])
            .spawn()
            .expect("spawn phrust");
        let server = Self { child, port };
        let deadline = Instant::now() + Duration::from_secs(60);
        while Instant::now() < deadline {
            if server.get("/").0 == 200 {
                return server;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        panic!("server never became ready");
    }

    /// Returns (status, body). `--path-as-is` matters: without it curl
    /// normalises `../` away and the traversal never reaches the server.
    fn get(&self, path: &str) -> (u16, String) {
        let output = std::process::Command::new("curl")
            .args([
                "-s",
                "-g",
                "--path-as-is",
                "--max-time",
                "20",
                "-w",
                "\n%{http_code}",
                &format!("http://127.0.0.1:{}{path}", self.port),
            ])
            .output()
            .expect("curl");
        let text = String::from_utf8_lossy(&output.stdout).into_owned();
        let (body, status) = text.rsplit_once('\n').unwrap_or(("", "0"));
        (status.trim().parse().unwrap_or(0), body.to_owned())
    }

    fn headers(&self, path: &str) -> String {
        let output = std::process::Command::new("curl")
            .args([
                "-s",
                "-D",
                "-",
                "-o",
                "/dev/null",
                &format!("http://127.0.0.1:{}{path}", self.port),
            ])
            .output()
            .expect("curl");
        String::from_utf8_lossy(&output.stdout).to_lowercase()
    }
}

/// Probes a port directly, for servers not started through `Server`.
fn get_at(port: u16, path: &str) -> (u16, String) {
    let output = std::process::Command::new("curl")
        .args([
            "-s", "-g", "--path-as-is", "--max-time", "20", "-w", "\n%{http_code}",
            &format!("http://127.0.0.1:{port}{path}"),
        ])
        .output()
        .expect("curl");
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    let (body, status) = text.rsplit_once('\n').unwrap_or(("", "0"));
    (status.trim().parse().unwrap_or(0), body.to_owned())
}

impl Drop for Server {
    fn drop(&mut self) {
        self.child.kill().ok();
        self.child.wait().ok();
    }
}

#[test]
fn a_document_root_serves_scripts_static_files_and_pretty_urls() {
    let server = Server::start(18150);

    let (status, body) = server.get("/");
    assert_eq!(status, 200);
    assert!(
        body.contains("front-controller") && body.contains("script=/index.php"),
        "the root did not reach the front controller: {body:?}"
    );

    // WordPress-shaped: a second entry point, not the front controller.
    let (status, body) = server.get("/wp-admin/index.php");
    assert_eq!(status, 200);
    assert!(
        body.contains("admin-entry") && body.contains("script=/wp-admin/index.php"),
        "a second entry point was not reachable: {body:?}"
    );

    // Framework-shaped: an unknown path routes through the front controller.
    let (status, body) = server.get("/blog/hello-world");
    assert_eq!(status, 200);
    assert!(
        body.contains("path_info=/blog/hello-world"),
        "pretty URLs did not reach the front controller with PATH_INFO: {body:?}"
    );

    // Static files are served by the master and never touch PHP.
    let (status, body) = server.get("/assets/style.css");
    assert_eq!(status, 200);
    assert!(body.contains("#c2542a"), "static file body wrong: {body:?}");
    assert!(
        server.headers("/assets/style.css").contains("content-type: text/css"),
        "static files need a correct content type"
    );
}

#[test]
fn nothing_outside_the_document_root_is_reachable() {
    let server = Server::start(18151);

    let attacks = [
        ("/.env", "hunter2"),
        ("/.hidden", "secret"),
        ("/../Cargo.toml", "phrust"),
        ("/../../etc/passwd", "root:"),
        ("/%2e%2e/Cargo.toml", "phrust"),
        ("/%2e%2e%2fCargo.toml", "phrust"),
        ("/sub/../../Cargo.toml", "phrust"),
        ("/escape.txt", "workspace"),
    ];

    for (path, leaked) in attacks {
        let (status, body) = server.get(path);
        assert_ne!(status, 200, "{path} was served (status 200): {body:?}");
        assert!(
            !body.contains(leaked),
            "{path} leaked content containing {leaked:?}: {body:?}"
        );
    }
}


#[test]
fn discovery_can_be_turned_off_in_the_configuration_file() {
    // Symfony and Sylius want every request on the front controller: nothing
    // else is reachable and there is no filesystem probe per request. Magento
    // wants the opposite, because pub/static.php is a real entry point.
    let port = 18152;
    let dir = std::env::temp_dir().join(format!("phrust-config-{port}"));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let config = dir.join("phrust.toml");
    std::fs::write(
        &config,
        format!(
            "[server]\nlisten = \"127.0.0.1:{port}\"\n\n             [php]\ndocroot = \"{}\"\n\n             [routing]\ndiscover = false\n\n             [pool]\nchildren = 2\n",
            workspace("fixtures/docroot")
        ),
    )
    .expect("write config");

    let mut server = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args(["serve", "--config", config.to_str().expect("utf-8")])
        .spawn()
        .expect("spawn phrust");

    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get_at(port, "/").0 != 200 {
        std::thread::sleep(Duration::from_millis(50));
    }

    let root = get_at(port, "/");
    let admin = get_at(port, "/wp-admin/index.php");
    let asset = get_at(port, "/assets/style.css");
    let traversal = get_at(port, "/../Cargo.toml");

    server.kill().ok();
    server.wait().ok();
    std::fs::remove_dir_all(&dir).ok();

    assert_eq!(root.0, 200, "the config file was not honoured at all");
    assert!(root.1.contains("front-controller"), "{:?}", root.1);
    assert!(
        admin.1.contains("path_info=/wp-admin/index.php"),
        "with discovery off a secondary entry point must not run: {:?}",
        admin.1
    );
    assert!(
        asset.1.contains("front-controller"),
        "with discovery off a static file must not be served: {:?}",
        asset.1
    );
    assert_ne!(
        traversal.0, 200,
        "the path refusals must still apply with discovery off"
    );
}

/// Starts a server on an arbitrary document root.
fn start_on(port: u16, docroot: &str) -> std::process::Child {
    let child = std::process::Command::new(env!("CARGO_BIN_EXE_phrust"))
        .args([
            "serve",
            "--listen",
            &format!("127.0.0.1:{port}"),
            "--docroot",
            &workspace(docroot),
            "--children",
            "2",
        ])
        .spawn()
        .expect("spawn phrust");
    let deadline = Instant::now() + Duration::from_secs(60);
    while Instant::now() < deadline && get_at(port, "/").0 != 200 {
        std::thread::sleep(Duration::from_millis(50));
    }
    child
}

#[test]
fn a_user_ini_in_the_document_root_is_applied() {
    // php-fpm reads .user.ini from the document root down to the script's own
    // directory. Magento ships one setting memory_limit and
    // max_execution_time, and phrust ignored it entirely — so a store's own
    // limits silently did not apply.
    let port = 18291;
    let mut server = start_on(port, "fixtures/userini/pub");

    let (status, body) = get_at(port, "/");
    // A nested .user.ini overrides the one above it, and settings it does not
    // mention are still inherited.
    let (nested_status, nested) = get_at(port, "/sub/");
    server.kill().ok();
    server.wait().ok();

    assert_eq!(status, 200, "{body:?}");
    assert!(
        body.contains("memory_limit=123M"),
        "the document root's .user.ini must apply, got {body:?}"
    );
    assert!(
        body.contains("max_execution_time=4321"),
        "every setting in it must apply, got {body:?}"
    );

    assert_eq!(nested_status, 200, "{nested:?}");
    assert!(
        nested.contains("memory_limit=234M"),
        "the closer .user.ini must win, got {nested:?}"
    );
    assert!(
        nested.contains("max_execution_time=4321"),
        "a setting the closer file does not mention is still inherited, got {nested:?}"
    );
}
