//! The `phrust.toml` configuration file.
//!
//! Every field has a default, so a minimal file is a few lines. Command-line
//! flags override the file, and an unknown key is an error rather than a
//! silent no-op — a typo in a security-relevant setting must not look like it
//! worked.

use std::collections::BTreeMap;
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
    /// Optional worker-shared cache and session storage.
    pub store: Option<phrust_store::Config>,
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
    /// Wall-clock limit in seconds for each PHP request.
    #[serde(default = "default_request_timeout")]
    pub request_timeout: u32,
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
    /// Main PHP configuration file. Relative paths in TOML use the config directory.
    pub ini_file: Option<PathBuf>,
    /// Typed TOML settings compiled once into the startup overrides.
    #[serde(default)]
    directives: BTreeMap<String, toml::Value>,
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

/// Input delivered by phrust_handle_request in this worker pool.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Deserialize, clap::ValueEnum)]
#[serde(rename_all = "lowercase")]
pub enum RequestFormat {
    /// Build the usual PHP CGI globals.
    #[default]
    Cgi,
    /// Pass a scoped Phrust request to the callback.
    Native,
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
    /// Override the default worker pool's request format.
    pub request_format: Option<RequestFormat>,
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
    /// Number of workers. In AMPHP mode each worker has its own slots.
    #[serde(default = "default_children")]
    pub children: usize,
    /// Requests a child serves before exiting. `0` means never recycle.
    ///
    /// Absent, this follows the isolation model: never for `worker`, once for
    /// `fork-per-request`. Pinning it to `1` under `worker` would fork a child
    /// per request anyway and lose the only thing that model is for.
    pub requests_per_child: Option<u32>,
    /// Retire a resident worker when its PHP heap reaches this many MiB.
    pub recycle_memory_mib: Option<usize>,
    /// How a request is isolated from the next one.
    #[serde(default, deserialize_with = "deserialize_isolation")]
    pub mode: Isolation,
    /// Input for phrust_handle_request. CGI by default.
    #[serde(default)]
    pub request_format: RequestFormat,
    /// Let each child accept connections itself, with `SO_REUSEPORT`.
    ///
    /// Only meaningful under `worker`, where the application does its own
    /// routing and the master has nothing left to decide. It takes the master
    /// out of the request path entirely: profiled under load the relaying cost
    /// more than two cores while the children idled a quarter of the time.
    #[serde(default)]
    pub direct: bool,
    /// Run PHP worker threads inside the HTTP process with a ZTS build.
    #[serde(default)]
    pub in_process: bool,
    /// Opt in to the local RC2 AMPHP driver. Requires an async-aware worker.
    #[serde(default)]
    pub amphp: bool,
    /// Maximum concurrent handlers per AMPHP worker.
    pub amphp_concurrency: Option<usize>,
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
fn default_request_timeout() -> u32 {
    60
}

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
            ini_file: None,
            directives: BTreeMap::new(),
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
            request_timeout: default_request_timeout(),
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

/// Keep strings literal when the PHP INI scanner sees them. In particular,
/// do not expand constants, environment variables or embedded comments.
fn append_directive(ini: &mut String, key: &str, value: toml::Value) -> Result<(), String> {
    let invalid = |reason: &str| format!("invalid [php.directives] key {key:?}: {reason}");
    if key.is_empty()
        || !key
            .bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'.' | b'-'))
        || matches!(
            key.to_ascii_lowercase().as_str(),
            "on" | "off" | "true" | "false" | "yes" | "no" | "none" | "null"
        )
    {
        return Err(invalid(
            "expected a PHP directive name, for example \"opcache.enable\"",
        ));
    }

    if !ini.is_empty() && !ini.ends_with('\n') {
        ini.push('\n');
    }
    ini.push_str(key);
    ini.push('=');
    match value {
        toml::Value::Boolean(v) => ini.push(if v { '1' } else { '0' }),
        toml::Value::Integer(v) => ini.push_str(&v.to_string()),
        toml::Value::Float(v) if v.is_finite() => ini.push_str(&v.to_string()),
        toml::Value::String(v) => {
            if v.contains(['\r', '\n', '\0']) {
                return Err(invalid(
                    "strings must be single-line and contain no NUL bytes",
                ));
            }
            ini.push('"');
            for c in v.chars() {
                if matches!(c, '\\' | '"' | '$') {
                    ini.push('\\');
                }
                ini.push(c);
            }
            ini.push('"');
        }
        toml::Value::Table(_) => {
            return Err(invalid(
                "nested tables are unsupported. Quote dotted keys, e.g. \"opcache.enable\" = true",
            ));
        }
        _ => {
            return Err(invalid(
                "expected a string, boolean, integer or finite float",
            ));
        }
    }
    ini.push('\n');
    Ok(())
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
            // for one: letters, digits, dots, hyphens and underscores.
            match line.split_once('=') {
                None => true,
                Some((name, _)) => {
                    let name = name.trim();
                    name.is_empty()
                        || !name
                            .chars()
                            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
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
            recycle_memory_mib: None,
            mode: Isolation::default(),
            request_format: RequestFormat::Cgi,
            direct: false,
            in_process: false,
            amphp: false,
            amphp_concurrency: None,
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
        let mut config =
            Self::decode(&text).map_err(|error| format!("{}: {error}", path.display()))?;
        if let Some(file) = &mut config.php.ini_file
            && file.is_relative()
            && !file.as_os_str().is_empty()
            && let Some(base) = path.parent()
        {
            *file = base.join(&*file);
        }
        // Validate the effective file after the CLI has applied --php-ini.
        Ok(config)
    }

    fn decode(text: &str) -> Result<Self, String> {
        let mut config: Self = toml::from_str(text).map_err(|error| error.to_string())?;
        let php = &mut config.php;
        if php.ini.contains('\0') {
            return Err("php.ini cannot contain a NUL byte".into());
        }
        for (key, value) in std::mem::take(&mut php.directives) {
            append_directive(&mut php.ini, &key, value)?;
        }
        Ok(config)
    }

    /// Parses configuration from TOML text.
    #[cfg(test)]
    pub fn parse(text: &str) -> Result<Self, String> {
        let config = Self::decode(text)?;
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), String> {
        // Keep a valid cap when switching the driver off. The cap alone
        // never changes which request model runs.
        if !(1..=32).contains(&self.pool.amphp_concurrency.unwrap_or(1)) {
            return Err("pool.amphp_concurrency must be in 1..=32".into());
        }
        if self.pool.amphp {
            if !cfg!(feature = "amphp") {
                return Err("pool.amphp requires a build with --features amphp".into());
            }
            if !self.pool.in_process || self.pool.request_format != RequestFormat::Native {
                return Err(
                    "pool.amphp requires in_process=true and request_format=\"native\"".into(),
                );
            }
            if !self
                .pool
                .children
                .checked_mul(self.pool.amphp_concurrency.unwrap_or(1))
                .is_some_and(phrust_master::Pool::supports_concurrency)
            {
                return Err("invalid pool.children × pool.amphp_concurrency capacity".into());
            }
            if !self.server.listen.ip().is_loopback() {
                return Err("experimental pool.amphp requires a loopback listener".into());
            }
            if self.pool.requests_per_child() != 0
                || self.pool.recycle_memory_mib.is_some()
                || self.server.status_listen.is_some()
                || self.store.is_some()
            {
                return Err("pool.amphp does not support recycling, status_listen or store".into());
            }
            if self.php.ini_file.is_some()
                || self
                    .php
                    .ini
                    .to_ascii_lowercase()
                    .contains("disable_functions")
            {
                return Err("pool.amphp manages disabled PHP functions and cannot use ini_file or disable_functions".into());
            }
        }
        if let Some(path) = &self.php.ini_file {
            let error = |e| format!("cannot read php.ini_file '{}': {e}", path.display());
            if !path.metadata().map_err(error)?.is_file() {
                return Err(format!(
                    "php.ini_file '{}' must be a regular file",
                    path.display()
                ));
            }
            std::fs::File::open(path).map_err(error)?;
        }
        if let Some(store) = &self.store {
            store
                .validate(self.pool.in_process)
                .map_err(|e| e.to_string())?;
        }
        match (&self.php.docroot, &self.php.handler) {
            (None, None) => return Err("set either php.docroot or php.handler".to_owned()),
            (Some(_), Some(_)) => {
                return Err("set php.docroot or php.handler, not both".to_owned());
            }
            _ => {}
        }
        if self.pool.children == 0 || self.pool.route.iter().any(|route| route.children == 0) {
            return Err("pool and route children must be positive".into());
        }
        if let Some(mib) = self.pool.recycle_memory_mib
            && (self.pool.mode != Isolation::Worker || mib == 0 || mib > isize::MAX as usize >> 20)
        {
            return Err("pool.recycle_memory_mib requires worker mode and a positive size that fits the address space".into());
        }
        if self.server.request_timeout == 0 {
            return Err("request_timeout must be positive".into());
        }
        if self.pool.request_format == RequestFormat::Native
            && (self.pool.mode != Isolation::Worker || self.php.worker.is_none())
        {
            return Err(
                "pool.request_format = \"native\" requires worker mode and php.worker".into(),
            );
        }
        if self
            .pool
            .route
            .iter()
            .any(|route| route.request_format.is_some())
            && (self.pool.mode != Isolation::Worker || self.pool.direct)
        {
            return Err(
                "pool.route.request_format requires worker mode with master dispatch".into(),
            );
        }
        if self.pool.in_process {
            if self.pool.mode != Isolation::Worker || self.php.worker.is_none() {
                return Err("in-process mode requires --mode worker and --worker".into());
            }
            if self.pool.direct || self.pool.preboot || self.php.boot.is_some() {
                return Err("in-process mode cannot use direct, preboot or a boot script".into());
            }
            if self.pool.fallback_children != 0 || !self.pool.route.is_empty() {
                return Err("in-process mode supports one worker pool. Remove pool.route and fallback_children".into());
            }
        }
        let mut prefixes = std::collections::HashSet::new();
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
            // Equal prefixes shadow a whole worker pool and duplicate its
            // Prometheus labels. A trailing slash changes routing semantics.
            if !prefixes.insert(&route.prefix) {
                return Err(format!("duplicate pool.route prefix {:?}", route.prefix));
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
    fn amphp_requires_explicit_opt_in_and_supported_settings() {
        let base = "[server]\nlisten='127.0.0.1:8080'\n[php]\nhandler='worker.php'\nworker='worker.php'\n[pool]\nmode='worker'\nin_process=true\nchildren=1\nrequest_format='native'\n";
        assert!(!Config::parse(base).unwrap().pool.amphp);
        assert!(Config::parse(&format!("{base}amphp=false\n")).is_ok());
        let off = Config::parse(&format!("{base}amphp=false\namphp_concurrency=20")).unwrap();
        assert!(!off.pool.amphp);
        assert_eq!(off.pool.amphp_concurrency, Some(20));
        assert!(
            !Config::parse(&format!("{base}amphp_concurrency=4"))
                .unwrap()
                .pool
                .amphp
        );
        assert!(Config::parse(&format!("{base}amphp_concurrency=0")).is_err());
        assert!(Config::parse(&format!("{base}amphp='true'")).is_err());
        let on = format!("{base}amphp=true\n");
        if !cfg!(feature = "amphp") {
            assert!(Config::parse(&on).unwrap_err().contains("--features amphp"));
            return;
        }
        assert!(Config::parse(&on).unwrap().pool.amphp);
        for children in [2, 4] {
            let config = on.replace("children=1", &format!("children={children}"));
            assert!(Config::parse(&format!("{config}amphp_concurrency=5")).is_ok());
        }
        let huge = on.replace("children=1", "children=9223372036854775807");
        assert!(Config::parse(&format!("{huge}amphp_concurrency=32")).is_err());
        for n in [1, 4, 20, 32] {
            let pool = Config::parse(&format!("{on}amphp_concurrency={n}"))
                .unwrap()
                .pool;
            assert_eq!(pool.amphp_concurrency, Some(n));
        }
        for extra in [
            "amphp_concurrency=0",
            "amphp_concurrency=33",
            "requests_per_child=10",
            "recycle_memory_mib=1",
            "direct=true",
            "preboot=true",
            "fallback_children=1",
        ] {
            assert!(Config::parse(&format!("{on}{extra}")).is_err(), "{extra}");
        }
        for (from, to) in [
            ("127.0.0.1", "0.0.0.0"),
            ("children=1", "children=0"),
            ("in_process=true", "in_process=false"),
            ("'native'", "'cgi'"),
            ("[php]", "status_listen='127.0.0.1:8081'\n[php]"),
            ("[php]", "[php]\nini='disable_functions=exec'"),
        ] {
            assert!(Config::parse(&on.replace(from, to)).is_err(), "{to}");
        }
    }

    #[test]
    fn worker_request_format() {
        let base = "[php]\nhandler='index.php'\nworker='worker.php'\n[pool]\n";
        let native = "request_format='native'\n";
        assert_eq!(
            Config::parse(base).unwrap().pool.request_format,
            RequestFormat::Cgi
        );
        assert!(Config::parse(&format!("{base}{native}")).is_err());
        let worker = format!("{base}mode='worker'\n");
        assert!(Config::parse(&format!("{worker}request_format='unknown'")).is_err());
        let config = Config::parse(&format!("{worker}{native}[[pool.route]]\nprefix='/legacy'\nworker='legacy.php'\nrequest_format='cgi'")).unwrap();
        assert_eq!(config.pool.request_format, RequestFormat::Native);
        assert_eq!(
            config.pool.route[0].request_format,
            Some(RequestFormat::Cgi)
        );
    }

    #[test]
    fn in_process_requires_a_single_worker_pool() {
        let base = "[php]\nhandler='index.php'\nworker='worker.php'\n[pool]\nin_process=true\n";
        assert!(Config::parse(base).is_err());
        let worker = format!("{base}mode='worker'\n");
        assert!(Config::parse(&worker).unwrap().pool.in_process);
        assert!(!Config::default().pool.in_process);
        for conflict in [
            "direct=true",
            "preboot=true",
            "fallback_children=1",
            "[[pool.route]]\nprefix='/more'\nworker='other.php'",
        ] {
            assert!(Config::parse(&format!("{worker}{conflict}")).is_err());
        }
    }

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
        assert_eq!(
            worker.pool.requests_per_child(),
            0,
            "workers must not recycle by default"
        );

        let forking =
            Config::parse("[php]\ndocroot = \"/a\"\n\n[pool]\nmode = \"fork-per-request\"\n")
                .expect("parses");
        assert_eq!(forking.pool.mode, Isolation::ForkPerRequest);
        assert_eq!(
            forking.pool.requests_per_child(),
            1,
            "a forked child serves one request"
        );

        let pinned = Config::parse("[php]\ndocroot = \"/a\"\n\n[pool]\nrequests_per_child = 500\n")
            .expect("parses");
        assert_eq!(
            pinned.pool.requests_per_child(),
            500,
            "an explicit value wins"
        );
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
        assert_eq!(
            config.php.boot.as_deref(),
            Some(Path::new("/srv/app/warm.php"))
        );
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
        assert!(
            error.contains("cache"),
            "the error must name the section: {error}"
        );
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
        assert!(
            error.contains("rest/"),
            "the error must name the prefix: {error}"
        );
    }

    #[test]
    fn route_prefixes_must_be_unique_but_may_overlap() {
        let config = r#"
            [php]
            docroot = "/app"
            worker = "/app/worker.php"
            [pool]
            mode = "worker"
            [[pool.route]]
            prefix = "/api"
            worker = "/app/api.php"
            [[pool.route]]
            prefix = "/api/"
            worker = "/app/other.php"
            [[pool.route]]
            prefix = "/api/orders"
            worker = "/app/orders.php"
        "#;
        Config::parse(config).expect("distinct prefixes are valid");
        let error = Config::parse(&config.replace("/api/orders", "/api"))
            .expect_err("the last route would shadow the first");
        assert!(
            error.contains("duplicate pool.route prefix \"/api\""),
            "{error}"
        );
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
            disarmed
                .iter()
                .any(|d| d.contains("pool.fallback_children")),
            "{disarmed:?}"
        );
        assert!(
            disarmed.iter().any(|d| d.contains("pool.route")),
            "{disarmed:?}"
        );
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
    fn typed_directives_follow_raw_ini_in_stable_order() {
        let config = Config::parse(
            r#"
            [php]
            docroot = "/app"
            ini = "memory_limit=64M\n; no trailing newline"
            [php.directives]
            "session.gc_maxlifetime" = 7200
            memory_limit = "512M"
            "opcache.enable" = true
            display_errors = false
            precision = -1
            "test.float" = 0.125
            "#,
        )
        .unwrap();
        assert_eq!(
            config.php.ini,
            concat!(
                "memory_limit=64M\n; no trailing newline\n",
                "display_errors=0\nmemory_limit=\"512M\"\nopcache.enable=1\n",
                "precision=-1\nsession.gc_maxlifetime=7200\ntest.float=0.125\n",
            )
        );
        assert!(suspect_ini_lines(&config.php.ini).is_empty());
    }

    #[test]
    fn directive_strings_round_trip_as_literals() {
        let config = Config::parse(
            r#"
            [php]
            docroot = "/app"
            [php.directives]
            user_agent = 'a "quote"; $HOME = C:\path\'
            "user_ini.filename" = ""
            "#,
        )
        .unwrap();
        assert_eq!(
            config.php.ini,
            concat!(
                "user_agent=\"a \\\"quote\\\"; \\$HOME = C:\\\\path\\\\\"\n",
                "user_ini.filename=\"\"\n",
            )
        );
    }

    #[test]
    fn invalid_directives_explain_which_key_to_fix() {
        for (pair, hint) in [
            ("opcache.enable=true", "Quote dotted keys"),
            ("'bad key'=true", "bad key"),
            ("'bad=name'=true", "bad=name"),
            ("'item[]'=1", "item[]"),
            ("'OFF'=1", "OFF"),
            ("''=1", "directive name"),
            ("a=['b']", "finite float"),
            ("b=2026-01-01", "finite float"),
            ("c=inf", "finite float"),
            ("d=nan", "finite float"),
            ("user_agent=\"first\\nsecond\"", "single-line"),
            ("user_agent=\"first\\rsecond\"", "single-line"),
            ("user_agent=\"first\\u0000second\"", "NUL"),
        ] {
            let input = format!("[php]\ndocroot='/app'\n[php.directives]\n{pair}");
            let error = Config::parse(&input).unwrap_err();
            assert!(
                error.contains("php.directives") && error.contains(hint),
                "{pair}: {error}"
            );
        }
    }

    #[test]
    fn raw_ini_remains_byte_for_byte_compatible() {
        let config =
            Config::parse("[php]\nhandler='index.php'\nini='error_reporting=E_ALL & ~E_NOTICE'")
                .unwrap();
        assert_eq!(config.php.ini, "error_reporting=E_ALL & ~E_NOTICE");
        assert!(config.php.ini_file.is_none());
        let err = Config::parse("[php]\nhandler='index.php'\nini=\"bad\\u0000value\"").unwrap_err();
        assert!(err.contains("NUL"));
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
        assert!(
            suspect_ini_lines(ini).is_empty(),
            "{:?}",
            suspect_ini_lines(ini)
        );
    }

    #[test]
    fn a_line_that_is_not_a_directive_at_all_is_reported() {
        assert_eq!(
            suspect_ini_lines("just some words\n"),
            vec!["just some words".to_owned()]
        );
    }
}
