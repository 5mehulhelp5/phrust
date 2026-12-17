//! The zygote process: boots PHP once and forks children that inherit it.
#![warn(missing_docs)]

mod child;
mod direct;
mod fdcheck;
mod isolation;
mod preboot;

/// Exit code for a zygote that refused to start because the configuration is
/// wrong, rather than because something went wrong.
///
/// `EX_CONFIG` from sysexits(3). The distinction matters to the supervisor: a
/// crash is worth restarting and a refusal is not, because it will refuse again
/// and the server would spin, logging the same message forever.
pub const EXIT_REFUSED: i32 = 78;
mod process;
mod zygote;

pub use child::worker_request;
pub use isolation::Isolation;
pub use process::{spawn_zygote, terminate_process_group};
pub use zygote::{ZygoteConfig, ZygoteError, run, run_with_ini_file};
