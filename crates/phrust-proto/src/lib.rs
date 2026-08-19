//! Wire protocol between the phrust master and its PHP children.
//!
//! Both ends are Rust, so this protocol is entirely internal. Nothing here is
//! visible to PHP code, which is what allows applications to run unmodified.
#![forbid(unsafe_code)]
#![warn(missing_docs)]

/// Returns the protocol version this build speaks.
///
/// The master refuses to dispatch to a child reporting a different version,
/// which turns a mid-upgrade mismatch into a clear error instead of a
/// corrupted frame stream.
pub const fn protocol_version() -> u32 {
    1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_version_is_stable() {
        assert_eq!(protocol_version(), 1);
    }
}
