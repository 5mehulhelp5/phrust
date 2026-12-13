//! How one request is isolated from the next.
//!
//! This is the decision that shapes everything else about a phrust pool: what
//! the zygote prepares, whether children survive a request, and what an
//! application has to tolerate. The three models are genuine alternatives, not
//! layers — each buys its isolation by paying a different cost.

/// The isolation model a pool runs under.
///
/// The three differ in *what is torn down between requests*, and that single
/// choice determines whether the application is rebuilt each time.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Isolation {
    /// Nothing is torn down: the application boots once and then serves.
    ///
    /// The PHP script owns the loop and calls `phrust_handle_request()`, which
    /// blocks for the next request, installs its superglobals, runs the
    /// handler, and sends the response. Between requests only SAPI state is
    /// cycled — headers, superglobals, the POST buffer — so the container,
    /// routes and configuration built at boot are never rebuilt.
    ///
    /// This is the model that makes a PHP application behave like a service,
    /// and the only one that can beat php-fpm rather than match it: on Magento
    /// a second request in a warm process costs ~1 ms against ~10 ms for a
    /// fresh one.
    ///
    /// Requires a worker script, and requires the application to tolerate its
    /// own state surviving — which is where per-request reset becomes the
    /// application's problem rather than the server's.
    Worker,

    /// The *request* is torn down; the process survives.
    ///
    /// Every request runs `php_request_startup`, the script, then
    /// `php_request_shutdown`. The shutdown destroys everything userland
    /// created, so an application that assumes one request per process runs
    /// unchanged — at the cost of rebuilding it every time.
    ///
    /// This is exactly php-fpm's architecture, and it performs exactly like
    /// php-fpm. It is the default because it works with anything.
    ///
    /// Pays: the application's bootstrap, on every request.
    /// Avoids: `fork()`, and any need for the application to co-operate.
    #[default]
    RequestCycle,

    /// A child forked per request from a zygote holding a booted application.
    ///
    /// The child inherits a warm heap and runs only the handler, so the
    /// bootstrap is never repeated. Nothing survives the request because the
    /// process does not.
    ///
    /// Pays: `fork()` and its copy-on-write faults — about 1 ms per request on
    /// a 100 MB heap.
    /// Avoids: the application's bootstrap.
    ///
    /// Requires an entry script that tolerates being the only thing the process
    /// ever runs, which rules out Symfony's and Magento's front controllers.
    ForkPerRequest,
}

impl Isolation {
    /// Whether the zygote should boot the application before forking.
    ///
    /// Only meaningful for [`Isolation::ForkPerRequest`]: under
    /// [`Isolation::Worker`], PHP's request shutdown would free anything the
    /// boot script built, so booting would be wasted work.
    pub fn keeps_warm_heap(self) -> bool {
        matches!(self, Self::ForkPerRequest)
    }

    /// Whether the application drives the request loop from PHP.
    ///
    /// Only [`Isolation::Worker`] does, and it therefore needs a worker script.
    pub fn needs_worker_script(self) -> bool {
        matches!(self, Self::Worker)
    }

    /// How many requests a child serves before exiting, when not configured.
    ///
    /// `0` means never recycle, matching php-fpm's `pm.max_requests = 0`.
    /// Fork-per-request defaults to one because serving exactly one request is
    /// the model — a child that served two would re-execute the entry script
    /// with the previous request's declarations still in place.
    pub fn default_requests_per_child(self) -> u32 {
        match self {
            // Recycling a worker throws away the booted application, which is
            // the only thing the model is for. A finite value still bounds
            // leaks, as php-fpm's pm.max_requests does — but it must be chosen.
            Self::Worker | Self::RequestCycle => 0,
            Self::ForkPerRequest => 1,
        }
    }

    /// A short name for logs and error messages.
    pub fn name(self) -> &'static str {
        match self {
            Self::Worker => "worker",
            Self::RequestCycle => "request-cycle",
            Self::ForkPerRequest => "fork-per-request",
        }
    }
}

impl std::str::FromStr for Isolation {
    type Err = String;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value {
            "worker" => Ok(Self::Worker),
            "request-cycle" => Ok(Self::RequestCycle),
            "fork-per-request" => Ok(Self::ForkPerRequest),
            other => Err(format!(
                "unknown isolation model {other:?}: use \"worker\", \
                 \"request-cycle\" or \"fork-per-request\""
            )),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn request_cycle_is_the_default() {
        // It is the model that works with an unmodified application; worker
        // mode needs the application to co-operate.
        assert_eq!(Isolation::default(), Isolation::RequestCycle);
    }

    #[test]
    fn only_worker_mode_drives_the_loop_from_php() {
        assert!(Isolation::Worker.needs_worker_script());
        assert!(!Isolation::RequestCycle.needs_worker_script());
        assert!(!Isolation::ForkPerRequest.needs_worker_script());
    }

    #[test]
    fn only_fork_per_request_keeps_a_warm_heap() {
        assert!(Isolation::ForkPerRequest.keeps_warm_heap());
        assert!(!Isolation::Worker.keeps_warm_heap());
    }

    #[test]
    fn recycling_defaults_suit_each_model() {
        // A worker that recycled after every request would fork per request
        // anyway, losing the only thing the model is for.
        assert_eq!(Isolation::Worker.default_requests_per_child(), 0);
        assert_eq!(Isolation::RequestCycle.default_requests_per_child(), 0);
        // Serving exactly one request IS the fork-per-request model.
        assert_eq!(Isolation::ForkPerRequest.default_requests_per_child(), 1);
    }

    #[test]
    fn parses_from_configuration_and_rejects_typos() {
        assert_eq!("worker".parse(), Ok(Isolation::Worker));
        assert_eq!("request-cycle".parse(), Ok(Isolation::RequestCycle));
        assert_eq!("fork-per-request".parse(), Ok(Isolation::ForkPerRequest));
        let error = "forkperrequest"
            .parse::<Isolation>()
            .expect_err("must be refused");
        assert!(
            error.contains("forkperrequest"),
            "the error must name the typo: {error}"
        );
    }
}
