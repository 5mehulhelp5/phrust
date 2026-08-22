//! The zygote process: boots PHP once and forks children that inherit it.
#![warn(missing_docs)]

mod child;
mod direct;
mod fdcheck;
mod isolation;
mod preboot;
mod process;
mod zygote;

pub use isolation::Isolation;
pub use process::{spawn_zygote, terminate_process_group};
pub use zygote::{ZygoteConfig, ZygoteError, run};

