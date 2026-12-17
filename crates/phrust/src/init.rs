//! Detecting what kind of PHP application a directory holds, and writing the
//! configuration that runs it.
//!
//! The point is that phrust should run any PHP application without the operator
//! having to learn phrust first. Detection decides two things: where the
//! document root is, and whether there is a worker recipe we have actually
//! proven for that framework. Where there is not, the generated configuration
//! uses `request-cycle`, which asks nothing of the application and behaves like
//! php-fpm — so the answer to "will my app run" is always yes.

use std::io::{ErrorKind, Write};
use std::path::{Path, PathBuf};

/// A PHP application phrust knows how to configure.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Application {
    Symfony,
    Laravel,
    WordPress,
    Magento,
    /// Any other PHP: a front controller, or a directory of scripts.
    Plain,
}

/// How far worker mode has actually been taken for a framework.
///
/// This is a claim about evidence, not about difficulty. `Proven` means a test
/// in this repository runs the framework in worker mode and checks that its own
/// defences still hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkerSupport {
    /// A worker script ships with phrust and is covered by tests.
    Proven,
    /// A worker script ships, but nothing here proves it on a real install.
    #[allow(dead_code)]
    Untested,
    /// No recipe. request-cycle is the answer.
    None,
}

impl Application {
    pub fn name(self) -> &'static str {
        match self {
            Self::Symfony => "Symfony",
            Self::Laravel => "Laravel",
            Self::WordPress => "WordPress",
            Self::Magento => "Magento",
            Self::Plain => "PHP",
        }
    }

    /// Where the front controller lives, relative to the application root.
    ///
    /// WordPress is the odd one: it serves from the installation root rather
    /// than a `public/` subdirectory, which is also why its files sit next to
    /// the code they include.
    pub fn docroot(self, root: &Path) -> PathBuf {
        match self {
            Self::Symfony | Self::Laravel => root.join("public"),
            Self::Magento => root.join("pub"),
            Self::WordPress => root.to_path_buf(),
            Self::Plain => {
                for candidate in ["public", "web", "htdocs"] {
                    let dir = root.join(candidate);
                    if dir.join("index.php").is_file() {
                        return dir;
                    }
                }
                root.to_path_buf()
            }
        }
    }

    /// Directories this application writes to, which must therefore never
    /// execute a `.php`.
    ///
    /// Under Apache both of these ship a `.htaccess` turning the PHP engine off
    /// in exactly these places. phrust cannot read it — dotfiles are invisible
    /// to it by design — so the generated configuration has to say it instead,
    /// or an upload that lands a `.php` in one of them is remote code
    /// execution. Written out even where a fallback would already cover it: the
    /// protection should not depend on another setting staying switched on.
    pub fn no_execute(self) -> &'static [&'static str] {
        match self {
            Self::Magento => &["/media", "/static"],
            Self::WordPress => &["/wp-content/uploads"],
            // Symfony and Laravel serve from public/, which the application
            // does not write to; a plain application's layout is unknown.
            Self::Symfony | Self::Laravel | Self::Plain => &[],
        }
    }

    pub fn worker_support(self) -> WorkerSupport {
        match self {
            Self::Symfony | Self::Laravel => WorkerSupport::Proven,
            // WordPress is here on evidence, not for lack of trying: see
            // worker_recipe() and docs/worker-mode.md.
            Self::WordPress | Self::Magento | Self::Plain => WorkerSupport::None,
        }
    }
}

/// Identifies the application in `root`.
///
/// Ordered most specific first: a Magento install also has a composer.json full
/// of Symfony components, and Laravel's `public/index.php` looks like anyone's.
/// The marker files are the ones each framework's own tooling relies on.
pub fn detect(root: &Path) -> Application {
    if root.join("bin/magento").is_file() || root.join("app/etc/di.xml").is_file() {
        return Application::Magento;
    }
    if root.join("artisan").is_file() {
        return Application::Laravel;
    }
    if root.join("wp-load.php").is_file() || root.join("wp-includes/version.php").is_file() {
        return Application::WordPress;
    }
    if root.join("bin/console").is_file() && root.join("src/Kernel.php").is_file() {
        return Application::Symfony;
    }
    Application::Plain
}

/// The worker script phrust ships for a framework, if it has one.
///
/// Returned as source rather than a path because `phrust init` writes it into
/// the application, where the operator can read and edit it. A worker script is
/// application code: it decides what survives a request.
pub fn worker_recipe(app: Application) -> Option<(&'static str, &'static str)> {
    match app {
        Application::Symfony => Some((
            "public/phrust-worker.php",
            include_str!("../../../docs/fixtures/symfony/public/phrust-worker.php"),
        )),
        Application::Laravel => Some((
            "public/phrust-worker.php",
            include_str!("../../../docs/fixtures/laravel/public/phrust-worker.php"),
        )),
        // No WordPress recipe, deliberately. Worker mode was built for it and
        // measured against request-cycle: the pages come back HTTP 200 with the
        // right <title> and silently missing their stylesheets, because
        // WordPress records which assets it has printed on globals that now
        // outlive the request. Shipping a script that serves subtly broken pages
        // is worse than shipping none. See docs/worker-mode.md.
        Application::WordPress | Application::Magento | Application::Plain => None,
    }
}

/// Renders a `phrust.toml` for an application.
///
/// The generated configuration always starts in `request-cycle`, whatever the
/// framework: it behaves like php-fpm and asks the application for nothing, so
/// the first thing an operator does with phrust always works. Worker mode is
/// written in alongside it, commented, with the reason it is not the default —
/// it is a change to how the application behaves, and that is the operator's
/// call to make deliberately.
pub fn render_config(app: Application, root: &Path) -> String {
    let docroot = app.docroot(root);
    let mut out = String::new();

    out.push_str(&format!(
        "# phrust configuration for a detected {} application.\n\
         # Generated by `phrust init`; edit freely.\n\n",
        app.name()
    ));

    out.push_str("[server]\nlisten = \"127.0.0.1:8080\"\n\n");
    out.push_str(&format!(
        "[php]\ndocroot = {}\nindex   = \"index.php\"\n",
        toml::Value::String(docroot.display().to_string())
    ));

    if let Some((relative, _)) = worker_recipe(app) {
        // TOML may encode a path containing a newline as a multiline string.
        // Keep every line of the optional recipe inside the comment.
        let worker = toml::Value::String(root.join(relative).display().to_string());
        out.push_str("# worker = ");
        out.push_str(&worker.to_string().replace('\n', "\n# "));
        out.push('\n');
    }

    out.push_str(
        "# Optional main PHP configuration, relative to this file.\n\
         # ini_file = \"php.ini\"\n\n\
         # [php.directives]\n\
         # memory_limit = \"512M\"\n\
         # \"opcache.enable\" = true\n",
    );

    let no_execute = app.no_execute();
    if !no_execute.is_empty() {
        let list = no_execute
            .iter()
            .map(|dir| format!("\"{dir}\""))
            .collect::<Vec<_>>()
            .join(", ");
        out.push_str(&format!(
            "\n[routing]\n\
             # Directories {} writes to, which must never execute a .php file.\n\
             # Apache deployments get this from a .htaccess in each of them;\n\
             # phrust cannot read those, so it is said here. Without it, an\n\
             # upload that lands a .php in one of them is remote code execution.\n\
             no_execute = [{}]\n",
            app.name(),
            list
        ));
    }

    out.push_str("\n[pool]\n");
    out.push_str("# request-cycle rebuilds the application for every request, exactly as\n");
    out.push_str("# php-fpm does. Nothing is asked of the application, so this always works.\n");
    out.push_str("mode     = \"request-cycle\"\n");
    out.push_str("children = 4\n\n");

    if worker_recipe(app).is_some() {
        out.push_str("# Optional in worker mode with the RC2 worker script. Default is cgi.\n");
        out.push_str("# request_format = \"native\"\n");
    }
    match app.worker_support() {
        WorkerSupport::Proven => out.push_str(&format!(
            "# Worker mode: the application boots once and serves many requests.\n\
             # phrust's tests run {} this way and check that its own session and\n\
             # authorization defences still hold. Uncomment worker above and\n\
             # change the existing mode to \"worker\". See docs/worker-mode.md.\n",
            app.name()
        )),
        WorkerSupport::Untested => out.push_str(&format!(
            "# Worker mode: a {} worker script has been written next to this file,\n\
             # but nothing in phrust proves it against a real installation of your\n\
             # application. Try it, and check your own behaviour carefully before\n\
             # trusting it. Uncomment worker above and change the existing mode\n\
             # to \"worker\". See docs/worker-mode.md.\n",
            app.name()
        )),
        WorkerSupport::None if app == Application::WordPress => out.push_str(
            "# phrust ships no WordPress worker script, deliberately. Worker mode was\n\
             # built for it and measured: pages come back HTTP 200 with the right title\n\
             # and silently missing their stylesheets, because WordPress records which\n\
             # assets it has printed on globals that now outlive the request. For most\n\
             # WordPress sites the database is the bottleneck anyway, not the bootstrap.\n\
             # See docs/worker-mode.md.\n",
        ),
        WorkerSupport::None => out.push_str(&format!(
            "# There is no proven worker recipe for {}. Worker mode needs a script\n\
             # that boots the application once and loops on phrust_handle_request();\n\
             # writing one is documented in docs/worker-mode.md.\n",
            app.name()
        )),
    }

    out
}

/// Writes a configuration for the application in `root`.
///
/// Refuses to overwrite without `force`, because the file it would replace is
/// one somebody may have edited.
pub fn run(root: Option<PathBuf>, force: bool) -> Result<(), String> {
    let root = root.unwrap_or_else(|| PathBuf::from("."));
    let root = root
        .canonicalize()
        .map_err(|error| format!("{}: {error}", root.display()))?;

    let app = detect(&root);
    let docroot = app.docroot(&root);
    println!("Detected {} in {}", app.name(), root.display());

    // Say so rather than writing a configuration that cannot serve anything.
    // An operator who ran this in the wrong directory should find out here.
    if !docroot.join("index.php").is_file() {
        println!(
            "  warning: no index.php in {} — check this is the application root",
            docroot.display()
        );
    }

    let config_path = root.join("phrust.toml");
    if config_path.exists() && !force {
        return Err(format!(
            "{} already exists; pass --force to replace it",
            config_path.display()
        ));
    }
    std::fs::write(&config_path, render_config(app, &root))
        .map_err(|error| format!("{}: {error}", config_path.display()))?;
    println!("  wrote {}", config_path.display());

    if let Some((relative, source)) = worker_recipe(app) {
        let worker_path = root.join(relative);
        // --force applies only to phrust.toml. Create the recipe exclusively
        // so an existing application script can never be truncated.
        match std::fs::File::create_new(&worker_path) {
            Ok(mut file) => {
                file.write_all(source.as_bytes())
                    .map_err(|error| format!("{}: {error}", worker_path.display()))?;
                println!("  wrote {}", worker_path.display());
            }
            Err(error) if error.kind() == ErrorKind::AlreadyExists => {
                println!("  kept {} (already present)", worker_path.display());
            }
            Err(error) => return Err(format!("{}: {error}", worker_path.display())),
        }
    }

    println!();
    println!("Run it:");
    println!("  phrust serve --config {}", config_path.display());
    println!();
    match app.worker_support() {
        WorkerSupport::Proven => println!(
            "This starts in request-cycle, which behaves like php-fpm. {} also runs\n\
             in worker mode, where it boots once and serves many requests — see the\n\
             commented lines in phrust.toml and docs/worker-mode.md.",
            app.name()
        ),
        WorkerSupport::Untested => println!(
            "This starts in request-cycle, which behaves like php-fpm. A {} worker\n\
             script has been written next to it, but phrust has not proven it against\n\
             a real installation — treat worker mode as something to verify, not to\n\
             assume.",
            app.name()
        ),
        WorkerSupport::None => println!(
            "This starts in request-cycle, which behaves like php-fpm and asks nothing\n\
             of the application. There is no proven worker recipe for {} yet.",
            app.name()
        ),
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("phrust-init-{name}"));
        std::fs::remove_dir_all(&dir).ok();
        std::fs::create_dir_all(&dir).expect("scratch dir");
        dir
    }

    fn touch(root: &Path, relative: &str) {
        let path = root.join(relative);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(&path, "<?php\n").expect("write");
    }

    #[test]
    fn magento_is_recognised_before_symfony() {
        // Magento's composer.json is full of Symfony components and it ships a
        // bin/console-alike, so a naive check identifies it as Symfony and
        // generates a worker configuration Magento cannot use.
        let root = scratch("magento");
        touch(&root, "bin/magento");
        touch(&root, "bin/console");
        touch(&root, "src/Kernel.php");
        assert_eq!(detect(&root), Application::Magento);
        assert_eq!(detect(&root).docroot(&root), root.join("pub"));
    }

    #[test]
    fn laravel_is_recognised_by_artisan() {
        let root = scratch("laravel");
        touch(&root, "artisan");
        touch(&root, "public/index.php");
        assert_eq!(detect(&root), Application::Laravel);
        assert_eq!(detect(&root).docroot(&root), root.join("public"));
    }

    #[test]
    fn wordpress_serves_from_its_own_root() {
        let root = scratch("wordpress");
        touch(&root, "wp-load.php");
        touch(&root, "index.php");
        assert_eq!(detect(&root), Application::WordPress);
        assert_eq!(detect(&root).docroot(&root), root);
    }

    #[test]
    fn symfony_needs_both_markers() {
        let root = scratch("symfony");
        touch(&root, "bin/console");
        touch(&root, "src/Kernel.php");
        touch(&root, "public/index.php");
        assert_eq!(detect(&root), Application::Symfony);
        assert_eq!(detect(&root).worker_support(), WorkerSupport::Proven);
    }

    #[test]
    fn anything_else_is_plain_php_and_still_runs() {
        // The guarantee that matters: an unrecognised application is not an
        // error. It gets request-cycle, which asks nothing of it.
        let root = scratch("plain");
        touch(&root, "web/index.php");
        assert_eq!(detect(&root), Application::Plain);
        assert_eq!(detect(&root).docroot(&root), root.join("web"));
        assert_eq!(detect(&root).worker_support(), WorkerSupport::None);
    }

    #[test]
    fn a_bare_directory_of_scripts_serves_from_itself() {
        let root = scratch("bare");
        touch(&root, "index.php");
        assert_eq!(detect(&root).docroot(&root), root);
    }

    #[test]
    fn an_application_with_writable_directories_gets_them_marked_no_execute() {
        // The upload-directory hole is a default, not an advanced setting: an
        // operator who never reads docs/deployment.md should still not be one
        // upload away from remote code execution.
        let root = scratch("no-execute-init");
        touch(&root, "bin/magento");
        let magento = render_config(Application::Magento, &root);
        assert!(magento.contains("no_execute"), "{magento}");
        assert!(magento.contains("\"/media\""), "{magento}");

        let wordpress = render_config(Application::WordPress, &root);
        assert!(wordpress.contains("\"/wp-content/uploads\""), "{wordpress}");

        // Symfony serves from public/, which the application does not write to,
        // so it gets no such section rather than a reflexive one.
        let symfony = render_config(Application::Symfony, &root);
        assert!(!symfony.contains("no_execute"), "{symfony}");
    }

    #[test]
    fn a_generated_config_parses_back() {
        // The generator and the parser must agree. phrust's config refuses
        // unknown fields, so a stray key here is a startup failure for whoever
        // ran init — the worst possible first experience.
        let root = scratch("roundtrip");
        touch(&root, "bin/console");
        touch(&root, "src/Kernel.php");
        for app in [
            Application::Symfony,
            Application::Laravel,
            Application::WordPress,
            Application::Magento,
            Application::Plain,
        ] {
            let rendered = render_config(app, &root);
            if worker_recipe(app).is_some() {
                let enabled = rendered
                    .replace("# worker = ", "worker = ")
                    .replace("mode     = \"request-cycle\"", "mode     = \"worker\"");
                let config = crate::config::Config::parse(&enabled).unwrap();
                assert!(config.php.worker.is_some());
                assert_eq!(config.pool.mode, phrust_zygote::Isolation::Worker);
            }
            let parsed = crate::config::Config::parse(&rendered).unwrap_or_else(|error| {
                panic!("{} config rejected: {error}\n{rendered}", app.name())
            });
            assert_eq!(
                parsed.pool.mode,
                phrust_zygote::Isolation::RequestCycle,
                "{} must start in the model that always works",
                app.name()
            );
        }
    }

    #[test]
    fn every_framework_with_a_recipe_ships_a_real_script() {
        // A recipe that does not call phrust_handle_request() is not a worker
        // script, and an include_str! of the wrong file would still compile.
        for app in [Application::Symfony, Application::Laravel] {
            let (path, source) =
                worker_recipe(app).unwrap_or_else(|| panic!("{} claims a recipe", app.name()));
            assert!(path.ends_with(".php"), "{}: {path}", app.name());
            assert!(
                source.contains("phrust_handle_request"),
                "{} recipe never enters the worker loop",
                app.name()
            );
        }
        assert!(worker_recipe(Application::Magento).is_none());
        assert!(worker_recipe(Application::WordPress).is_none());
    }

    #[test]
    fn a_framework_without_a_proven_recipe_says_so_in_the_file() {
        let root = scratch("honesty");
        let wordpress = render_config(Application::WordPress, &root);
        assert!(
            wordpress.contains("silently missing their stylesheets"),
            "WordPress must say why there is no worker recipe:\n{wordpress}"
        );
        assert!(
            worker_recipe(Application::WordPress).is_none(),
            "a recipe that serves broken pages must not ship"
        );
        let magento = render_config(Application::Magento, &root);
        assert!(
            magento.contains("no proven worker recipe"),
            "a framework with no recipe must say so:\n{magento}"
        );
    }

    #[test]
    fn force_preserves_existing_recipes_and_quotes_generated_paths() {
        for app in [Application::Laravel, Application::Symfony] {
            let root = scratch(&format!("{}-paths", app.name())).join("site \"demo\" \\ 'x'");
            touch(&root, "public/index.php");
            if app == Application::Laravel {
                touch(&root, "artisan");
            } else {
                touch(&root, "bin/console");
                touch(&root, "src/Kernel.php");
            }
            let worker = root.join("public/phrust-worker.php");
            std::fs::write(&worker, "<?php // customized").unwrap();
            for force in [false, true] {
                run(Some(root.clone()), force).unwrap();
                assert_eq!(
                    std::fs::read_to_string(&worker).unwrap(),
                    "<?php // customized"
                );
                let config = std::fs::read_to_string(root.join("phrust.toml")).unwrap();
                let enabled = config.replace("# worker = ", "worker = ");
                let parsed: toml::Table = toml::from_str(&enabled).unwrap();
                assert_eq!(
                    parsed["php"]["docroot"].as_str(),
                    root.join("public").to_str()
                );
                assert_eq!(parsed["php"]["worker"].as_str(), worker.to_str());
            }
        }
    }

    #[test]
    fn multiline_paths_leave_the_worker_commented_out() {
        let root = Path::new("/srv/site\nsecond line");
        let config = render_config(Application::Laravel, root);
        let parsed: toml::Table = toml::from_str(&config).unwrap();
        assert_eq!(
            parsed["php"]["docroot"].as_str(),
            root.join("public").to_str()
        );
        assert!(parsed["php"].get("worker").is_none());
    }

    #[test]
    fn init_writes_a_config_and_refuses_to_clobber_it() {
        let root = scratch("run");
        touch(&root, "bin/console");
        touch(&root, "src/Kernel.php");
        touch(&root, "public/index.php");

        run(Some(root.clone()), false).expect("first run");
        let config = root.join("phrust.toml");
        let worker = root.join("public/phrust-worker.php");
        assert!(config.is_file(), "no phrust.toml written");
        assert!(worker.is_file(), "no worker script written for Symfony");

        // The file may have been edited by hand; replacing it silently is the
        // kind of thing that loses somebody an afternoon.
        std::fs::write(&config, "# edited\n").expect("edit");
        let error = run(Some(root.clone()), false).expect_err("must refuse");
        assert!(error.contains("--force"), "the error must say how: {error}");
        assert_eq!(
            std::fs::read_to_string(&config).expect("read"),
            "# edited\n"
        );

        run(Some(root.clone()), true).expect("forced run");
        assert!(
            std::fs::read_to_string(&config)
                .expect("read")
                .contains("[pool]")
        );
    }
}
