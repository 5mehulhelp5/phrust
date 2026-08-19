//! The zygote process: boots PHP once and forks children that inherit it.
#![warn(missing_docs)]

mod child;
mod zygote;

pub use zygote::{ZygoteConfig, ZygoteError, run};
