//! The `phrust.toml` configuration file.
//!
//! Every field has a default, so a minimal file is a few lines. Command-line
//! flags override the file, and an unknown key is an error rather than a
//! silent no-op — a typo in a security-relevant setting must not look like it
//! worked.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use phrust_zygote::Isolation;
use serde::Deserialize;

/// A parsed `phrust.toml`.
#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Listening address and related settings.
    #[serde(default)]
    pub server: Server,
    /// What PHP runs.
    #[serde(default)]
    pub php: Php,
    /// How request paths become scripts.
    #[serde(default)]
    pub routing: Routing,
    /// Worker pool sizing.
    #[serde(default)]
    pub pool: Pool,
}

/// `[server]`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Server {
    /// Address to listen on.
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    /// Address for health and metrics, if any.
    ///
    /// A separate listener rather than a path, because the application owns its
    /// URL space and because filtering a status path by source address is a
    /// documented way to take a cluster down: block it outright and every
    /// replica's health check 404s, so the balancer marks all upstreams
    /// unhealthy. Bind it somewhere only the operator can reach; it is not
    /// authenticated.
    #[serde(default)]
    pub status_listen: Option<SocketAddr>,
    /// Seconds to let in-flight requests finish after a stop signal.
    ///
    /// Bounded on purpose. An unbounded grace period does not end: the server
    /// stops accepting, drains, and then waits on open connections for as long
    /// as they live — leaving drained-but-running processes that no health
    /// check notices, because the listener is already free and the replacement
    /// started cleanly.
    ///
    /// `0` stops immediately, dropping whatever was in flight.
    #[serde(default = "default_shutdown_grace")]
    pub shutdown_grace: u64,
}

/// `[php]`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Php {
    /// Document root to serve. Use this or `handler`.
    pub docroot: Option<PathBuf>,
    /// Front controller inside the document root.
    #[serde(default = "default_index")]
    pub index: String,
    /// A single script that answers every request. Use this or `docroot`.
    pub handler: Option<PathBuf>,
    /// Script run once in the zygote, before any fork.
    pub boot: Option<PathBuf>,
    /// Script that boots the application and loops, under worker mode.
    ///
    /// The application owns the request loop and calls
    /// `phrust_handle_request()`; nothing between requests rebuilds it.
    pub worker: Option<PathBuf>,
    /// Newline-separated ini overrides.
    #[serde(default)]
    pub ini: String,
}

/// `[routing]`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Routing {
    /// Probe the document root for the requested path.
    ///
    /// On: secondary entry points and static files are reachable — Magento
    /// needs this for `pub/static.php`. Off: every request runs the front
    /// controller, which is what Symfony and Sylius want.
    #[serde(default = "yes")]
    pub discover: bool,
    /// Serve static files found in the document root. Only consulted when
    /// `discover` is on.
    #[serde(default = "yes")]
    pub static_files: bool,
    /// Directories whose missing files a script generates, as
    /// `[[routing.fallback]]` tables.
    ///
    /// Magento needs two: `/static/` to `static.php` and `/media/` to
    /// `get.php`. Without them a missing asset reaches the front controller and
    /// comes back as an HTML error page.
    #[serde(default, rename = "fallback")]
    pub fallbacks: Vec<Fallback>,
    /// Directories, relative to the document root, where a `.php` file must
    /// never be executed.
    ///
    /// Every `.php` under a document root is executable — the same rule
    /// php-fpm follows, and the reason Apache deployments ship a `.htaccess`
    /// turning the engine off in the directories an application can write to.
    /// phrust cannot read that file, because dotfiles are invisible to it by
    /// design, so name those directories here: `["/media", "/static"]` for
    /// Magento, `["/wp-content/uploads"]` for WordPress. Without it, an upload
    /// that lands a `.php` in a writable directory is remote code execution.
    #[serde(default)]
    pub no_execute: Vec<String>,
}

/// One `[[routing.fallback]]` table.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fallback {
    /// URL prefix, with both slashes: `/static/`.
    pub prefix: String,
    /// Script that generates the file, relative to the document root.
    pub script: String,
    /// Query parameter carrying the requested path, if the script wants one.
    #[serde(default)]
    pub query: Option<String>,
    /// Drop a leading `version.../` segment after the prefix.
    #[serde(default)]
    pub strip_version: bool,
}

impl Fallback {
    /// Renders as one `--fallback` argument for the zygote.
    pub fn to_arg(&self) -> String {
        let mut out = format!("prefix={},script={}", self.prefix, self.script);
        if let Some(query) = &self.query {
            out.push_str(&format!(",query={query}"));
        }
        if self.strip_version {
            out.push_str(",strip_version=true");
        }
        out
    }

    /// Parses what `to_arg` produced.
    pub fn from_arg(text: &str) -> Result<Self, String> {
        let mut prefix = None;
        let mut script = None;
        let mut query = None;
        let mut strip_version = false;
        for field in text.split(',') {
            let (name, value) = field
                .split_once('=')
                .ok_or_else(|| format!("fallback field is not name=value: {field}"))?;
            match name {
                "prefix" => prefix = Some(value.to_owned()),
                "script" => script = Some(value.to_owned()),
                "query" => query = Some(value.to_owned()),
                "strip_version" => strip_version = value == "true",
                other => return Err(format!("unknown fallback field: {other}")),
            }
        }
        Ok(Self {
            prefix: prefix.ok_or("fallback needs a prefix")?,
            script: script.ok_or("fallback needs a script")?,
            query,
            strip_version,
        })
    }

    /// Converts to the routing crate's type.
    pub fn to_routing(&self) -> phrust_master::Fallback {
        phrust_master::Fallback {
            prefix: self.prefix.clone(),
            script: self.script.clone(),
            query: self.query.clone(),
            strip_version: self.strip_version,
        }
    }
}

/// `[[pool.route]]`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Route {
    /// URL prefix this pool serves: `/rest/` or `/rest`.
    ///
    /// Matched on segment boundaries, so `/rest` owns `/rest` and
    /// `/rest/V1/orders` but not `/restaurant`. With the trailing slash it
    /// behaves as in nginx: `/rest/` owns everything under the directory and
    /// not the bare `/rest`.
    pub prefix: String,
    /// Worker script this pool boots.
    pub worker: PathBuf,
    /// Children in this pool.
    #[serde(default = "default_children")]
    pub children: usize,
    /// Environment for this pool's zygote.
    ///
    /// How an application is told which area it is serving. There is nowhere
    /// later to say it: the pool is already booted by the time a request
    /// arrives, and the area is fixed for the process's life.
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
}

/// `[pool]`
#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pool {
    /// Number of children, and therefore the concurrency limit.
    #[serde(default = "default_children")]
    pub children: usize,
    /// Requests a child serves before exiting. `0` means never recycle.
    ///
    /// Absent, this follows the isolation model: never for `worker`, once for
    /// `fork-per-request`. Pinning it to `1` under `worker` would fork a child
    /// per request anyway and lose the only thing that model is for.
    pub requests_per_child: Option<u32>,
    /// How a request is isolated from the next one.
    #[serde(default, deserialize_with = "deserialize_isolation")]
    pub mode: Isolation,
    /// Let each child accept connections itself, with `SO_REUSEPORT`.
    ///
    /// Only meaningful under `worker`, where the application does its own
    /// routing and the master has nothing left to decide. It takes the master
    /// out of the request path entirely: profiled under load the relaying cost
    /// more than two cores while the children idled a quarter of the time.
    #[serde(default)]
    pub direct: bool,
    /// Boot the worker script in the zygote and fork children into it.
    ///
    /// Worker mode otherwise boots the application once per child, so N workers
    /// hold N copies of the container and a recycled child rebuilds it from
    /// scratch. Booting once in the zygote and forking there gives every child
    /// the same application copy-on-write, and turns a recycle into a fork.
    ///
    /// Off by default: it makes the worker script subject to the same rule as a
    /// boot script — it must not open a network connection, because every child
    /// would then share that one socket.
    #[serde(default)]
    pub preboot: bool,
    /// Children in a second, request-cycle pool that runs routing fallback
    /// scripts. `0` disables it.
    ///
    /// A fallback script generates an asset that was not on disk — Magento's
    /// `static.php` and `get.php`. That is developer-mode work and must not run
    /// inside a resident worker holding a booted application: it would build
    /// state in a process that never exits. With this set, the master sends
    /// those requests to their own request-cycle children instead, and the
    /// worker never sees them.
    ///
    /// Worker mode only. Under the other models the whole pool already tears
    /// down between requests, so there is nothing to protect.
    #[serde(default)]
    pub fallback_children: usize,
    /// Extra worker pools, each bound to a URL prefix.
    ///
    /// Magento binds an area for the life of a worker process, so a deployment
    /// needs one worker per area — storefront, REST, admin — and a request has
    /// to reach the right one. A route names the prefix, the script, how many
    /// children, and the environment that tells the application which area it
    /// is serving.
    #[serde(default)]
    pub route: Vec<Route>,
}

fn deserialize_isolation<'de, D>(deserializer: D) -> Result<Isolation, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let name = String::deserialize(deserializer)?;
    name.parse().map_err(serde::de::Error::custom)
}

fn default_listen() -> SocketAddr {
    "0.0.0.0:8080".parse().expect("a valid default address")
}
fn default_index() -> String {
    "index.php".to_owned()
}
fn yes() -> bool {
    true
}
/// Long enough for a slow page, short enough that a deploy ends.
fn default_shutdown_grace() -> u64 {
    30
}

fn default_children() -> usize {
    4
}


impl Default for Php {
    /// Serde's field defaults apply only when deserializing, so a derived
    /// `Default` would leave `index` empty — and an empty front controller name
    /// makes every path resolve to the document root directory itself, which is
    /// not a file, so every request 404s.
    fn default() -> Self {
        Self {
            docroot: None,
            index: default_index(),
            handler: None,
            boot: None,
            worker: None,
            ini: String::new(),
        }
    }
}

impl Default for Server {
    fn default() -> Self {
        Self {
            listen: default_listen(),
            status_listen: None,
            shutdown_grace: default_shutdown_grace(),
        }
    }
}
impl Default for Routing {
    fn default() -> Self {
        Self {
            discover: yes(),
            static_files: yes(),
            fallbacks: Vec::new(),
            no_execute: Vec::new(),
        }
    }
}
/// Lines in `php.ini` that PHP will not understand.
///
/// PHP's ini format takes `key = value` and `;` comments. A `#` comment — the
/// habit every other config format teaches — is not a comment here: it
/// invalidates the rest of the block, and every directive after it is silently
/// dropped. That failure is invisible, because the server starts fine and
/// simply runs with different settings than the file appears to ask for.
pub fn suspect_ini_lines(ini: &str) -> Vec<String> {
    ini.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && !line.starts_with(';'))
        .filter(|line| {
            // A directive is `name = value`, where the name is what PHP accepts
            // for one: letters, digits, dots and underscores.
            match line.split_once('=') {
                None => true,
                Some((name, _)) => {
                    let name = name.trim();
                    name.is_empty()
                        || !name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
                }
            }
        })
        .map(str::to_owned)
        .collect()
}

impl Default for Pool {
    fn default() -> Self {
        Self {
            children: default_children(),
            requests_per_child: None,
            mode: Isolation::default(),
            direct: false,
            preboot: false,
            fallback_children: 0,
            route: Vec::new(),
        }
    }
}

impl Pool {
    /// Requests a child serves before exiting, resolved against the model.
    pub fn requests_per_child(&self) -> u32 {
        self.requests_per_child
            .unwrap_or_else(|| self.mode.default_requests_per_child())
    }
}

impl Config {
    /// Reads and parses a configuration file.
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path)
            .map_err(|error| format!("cannot read {}: {error}", path.display()))?;
        Self::parse(&text).map_err(|error| format!("{}: {error}", path.display()))
    }

    /// Parses configuration from TOML text.
    pub fn parse(text: &str) -> Result<Self, String> {
        let config: Self = toml::from_str(text).map_err(|error| error.message().to_owned())?;
        config.validate()?;
        Ok(config)
    }

    fn validate(&self) -> Result<(), String> {
        match (&self.php.docroot, &self.php.handler) {
            (None, None) => return Err("set either php.docroot or php.handler".to_owned()),
            (Some(_), Some(_)) => {
                return Err("set php.docroot or php.handler, not both".to_owned());
            }
            _ => {}
        }
        for route in &self.pool.route {
            // A prefix is matched against the request path, and every request
            // path starts with '/'. One that cannot match anything is a typo,
            // and a typo in routing must not look like it worked.
            if !route.prefix.starts_with('/') {
                return Err(format!(
                    "pool.route prefix \"{}\" must start with '/'",
                    route.prefix
                ));
            }
        }
        Ok(())
    }

    /// Settings that `pool.direct` disarms, each with the reason.
    ///
    /// Direct mode takes the master out of the request path, so anything the
    /// master would have done per request — dispatching fallback scripts,
    /// routing prefixes to their pools, draining on a stop signal — cannot
    /// happen. Each entry here is warned about at startup, because a documented
    /// feature that silently does nothing is how a misconfiguration ships:
    /// asset generation runs inside the resident worker it was configured to
    /// stay out of, and every deploy drops in-flight requests despite the grace.
    pub fn direct_disarms(&self) -> Vec<String> {
        // Only effective direct mode disarms anything. With another isolation
        // model the master still serves, and the warning about `direct` itself
        // covers that combination.
        if !(self.pool.direct && self.pool.mode == Isolation::Worker) {
            return Vec::new();
        }
        let mut disarmed = Vec::new();
        if self.pool.fallback_children > 0 {
            disarmed.push(
                "pool.fallback_children: the master dispatches fallback scripts, and \
                 direct mode takes it out of the request path — generated assets would \
                 run inside the resident worker. The pool is not started."
                    .to_owned(),
            );
        }
        if !self.pool.route.is_empty() {
            disarmed.push(
                "pool.route: the master routes prefixes to their pools, and direct \
                 mode takes it out of the request path — every request would reach \
                 the default worker. The pools are not started."
                    .to_owned(),
            );
        }
        if self.server.shutdown_grace != default_shutdown_grace() {
            disarmed.push(
                "server.shutdown_grace: draining happens in the master's accept loop, \
                 which direct mode does not run — a stop signal ends the children \
                 immediately, in-flight requests included."
                    .to_owned(),
            );
        }
        disarmed
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_defaults_used_without_a_config_file_are_the_same_as_with_one() {
        // Regression: `Php` derived Default, so running without --config left
        // the front controller name empty and every request 404'd, while a
        // config file that set nothing worked fine.
        let defaults = Config::default();
        let from_file = Config::parse("[php]\ndocroot = \"/srv/app\"\n").expect("parses");

        assert_eq!(defaults.php.index, "index.php");
        assert_eq!(defaults.php.index, from_file.php.index);
        assert_eq!(defaults.pool.children, from_file.pool.children);
        assert_eq!(
            defaults.pool.requests_per_child,
            from_file.pool.requests_per_child
        );
        assert_eq!(defaults.routing.discover, from_file.routing.discover);
        assert_eq!(defaults.server.listen, from_file.server.listen);
    }

    #[test]
    fn recycling_follows_the_isolation_model_unless_pinned() {
        // The trap this exists to prevent: worker mode with
        // requests_per_child = 1 forks a child per request anyway, throwing
        // away the only thing worker mode is for.
        let default = Config::parse("[php]\ndocroot = \"/a\"\n").expect("parses");
        assert_eq!(
            default.pool.mode,
            Isolation::RequestCycle,
            "the default must be the model that asks nothing of the application"
        );
        assert_eq!(
            default.pool.requests_per_child(),
            0,
            "reusing the child is the whole point of not forking"
        );

        let worker = Config::parse("[php]\ndocroot = \"/a\"\n\n[pool]\nmode = \"worker\"\n")
            .expect("parses");
        assert_eq!(worker.pool.mode, Isolation::Worker);
        assert_eq!(worker.pool.requests_per_child(), 0, "workers must not recycle by default");

        let forking = Config::parse(
            "[php]\ndocroot = \"/a\"\n\n[pool]\nmode = \"fork-per-request\"\n",
        )
        .expect("parses");
        assert_eq!(forking.pool.mode, Isolation::ForkPerRequest);
        assert_eq!(forking.pool.requests_per_child(), 1, "a forked child serves one request");

        let pinned = Config::parse(
            "[php]\ndocroot = \"/a\"\n\n[pool]\nrequests_per_child = 500\n",
        )
        .expect("parses");
        assert_eq!(pinned.pool.requests_per_child(), 500, "an explicit value wins");
    }

    #[test]
    fn an_unknown_isolation_model_is_refused() {
        let error = Config::parse("[php]\ndocroot = \"/a\"\n\n[pool]\nmode = \"forking\"\n")
            .expect_err("must be refused");
        assert!(error.contains("forking"), "the error must name it: {error}");
    }

    #[test]
    fn a_minimal_file_gets_sensible_defaults() {
        let config = Config::parse("[php]\ndocroot = \"/srv/app/public\"\n").expect("parses");

        assert_eq!(config.server.listen.port(), 8080);
        assert_eq!(config.php.index, "index.php");
        assert_eq!(config.pool.children, 4);
        assert_eq!(
            config.pool.requests_per_child(),
            0,
            "worker mode must not recycle after every request"
        );
        assert!(config.routing.discover);
        assert!(config.routing.static_files);
    }

    #[test]
    fn every_field_can_be_set() {
        let config = Config::parse(
            r#"
            [server]
            listen = "127.0.0.1:9000"

            [php]
            docroot = "/srv/app/public"
            index = "app.php"
            boot = "/srv/app/warm.php"
            ini = "memory_limit=512M"

            [routing]
            discover = false
            static_files = false

            [pool]
            children = 16
            requests_per_child = 500
            mode = "fork-per-request"
            direct = true
            preboot = true
            "#,
        )
        .expect("parses");

        assert_eq!(config.server.listen.to_string(), "127.0.0.1:9000");
        assert_eq!(config.php.index, "app.php");
        assert_eq!(config.php.boot.as_deref(), Some(Path::new("/srv/app/warm.php")));
        assert_eq!(config.php.ini, "memory_limit=512M");
        assert!(!config.routing.discover);
        assert!(!config.routing.static_files);
        assert_eq!(config.pool.mode, Isolation::ForkPerRequest);
        assert_eq!(config.pool.children, 16);
        assert_eq!(config.pool.requests_per_child(), 500);
        // Both of these were missing while the test was called
        // "every field can be set", so neither was covered by the name that
        // claimed to cover them.
        assert!(config.pool.direct);
        assert!(config.pool.preboot);
    }

    #[test]
    fn an_unknown_key_is_an_error_that_names_it() {
        // A typo in a security-relevant setting must not look like it worked.
        let error = Config::parse("[routing]\ndiscovery = true\n").expect_err("must be refused");
        assert!(
            error.contains("discovery"),
            "the error must name the unknown key: {error}"
        );
    }

    #[test]
    fn an_unknown_section_is_an_error() {
        let error = Config::parse("[php]\ndocroot = \"/a\"\n\n[cache]\nsize = 1\n")
            .expect_err("must be refused");
        assert!(error.contains("cache"), "the error must name the section: {error}");
    }

    #[test]
    fn a_document_root_or_a_handler_is_required() {
        let error = Config::parse("[pool]\nchildren = 2\n").expect_err("must be refused");
        assert!(error.contains("docroot"), "{error}");
    }

    #[test]
    fn a_document_root_and_a_handler_together_are_refused() {
        let error = Config::parse("[php]\ndocroot = \"/a\"\nhandler = \"/a/i.php\"\n")
            .expect_err("must be refused");
        assert!(error.contains("not both"), "{error}");
    }

    #[test]
    fn a_route_prefix_without_a_leading_slash_is_refused() {
        // A prefix is matched against the request path, and every request path
        // starts with '/'. A prefix that cannot match anything is a typo, and a
        // typo in routing must not look like it worked.
        let error = Config::parse(
            "[php]\ndocroot = \"/a\"\n\n[[pool.route]]\nprefix = \"rest/\"\nworker = \"/w.php\"\n",
        )
        .expect_err("must be refused");
        assert!(error.contains("rest/"), "the error must name the prefix: {error}");
    }

    #[test]
    fn direct_mode_names_the_settings_it_disarms() {
        let config = Config::parse(
            r#"
            [server]
            shutdown_grace = 60

            [php]
            docroot = "/a"
            worker = "/a/worker.php"

            [pool]
            mode = "worker"
            direct = true
            fallback_children = 2

            [[pool.route]]
            prefix = "/rest/"
            worker = "/a/webapi.php"
            "#,
        )
        .expect("parses");
        let disarmed = config.direct_disarms();
        assert_eq!(disarmed.len(), 3, "{disarmed:?}");
        assert!(
            disarmed.iter().any(|d| d.contains("pool.fallback_children")),
            "{disarmed:?}"
        );
        assert!(disarmed.iter().any(|d| d.contains("pool.route")), "{disarmed:?}");
        assert!(
            disarmed.iter().any(|d| d.contains("server.shutdown_grace")),
            "{disarmed:?}"
        );
    }

    #[test]
    fn direct_without_worker_mode_disarms_nothing() {
        // Direct is the setting being ignored there — the master still serves,
        // so fallback and route pools work — and its own warning covers it.
        let config = Config::parse(
            "[php]\ndocroot = \"/a\"\n\n[pool]\ndirect = true\nfallback_children = 2\n",
        )
        .expect("parses");
        assert!(config.direct_disarms().is_empty());
    }

    #[test]
    fn direct_mode_with_nothing_else_set_disarms_nothing() {
        let config = Config::parse(
            "[php]\ndocroot = \"/a\"\nworker = \"/a/w.php\"\n\n[pool]\nmode = \"worker\"\ndirect = true\n",
        )
        .expect("parses");
        assert!(config.direct_disarms().is_empty());
    }

    #[test]
    fn a_hash_comment_in_php_ini_is_reported() {
        // This cost an afternoon: opcache.jit sat after a "#" comment and was
        // never applied, while the server started happily and reported the
        // default. PHP's ini comment character is ";".
        let ini = "opcache.memory_consumption=512\n\
                   # tracing JIT, measured\n\
                   opcache.jit=tracing\n";
        let suspect = suspect_ini_lines(ini);
        assert_eq!(suspect, vec!["# tracing JIT, measured".to_owned()]);
    }

    #[test]
    fn well_formed_ini_is_not_reported() {
        let ini = "; a comment\n\
                   opcache.jit = tracing\n\
                   opcache.jit_buffer_size=64M\n\
                   \n\
                   auto_globals_jit=0\n";
        assert!(suspect_ini_lines(ini).is_empty(), "{:?}", suspect_ini_lines(ini));
    }

    #[test]
    fn a_line_that_is_not_a_directive_at_all_is_reported() {
        assert_eq!(
            suspect_ini_lines("just some words\n"),
            vec!["just some words".to_owned()]
        );
    }
}
