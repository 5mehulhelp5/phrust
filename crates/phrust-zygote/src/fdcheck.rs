//! Detects sockets left open by a boot script.
//!
//! Children inherit every descriptor the zygote holds. A socket opened during
//! bootstrap — a database connection, a cache client — is therefore *one*
//! connection shared by every child, and they will interleave writes into a
//! single protocol stream. The resulting corruption looks like a database bug
//! rather than a server bug, which is why this fails at startup instead.

use std::collections::BTreeMap;

/// The open descriptors of this process, as fd number to link target.
///
/// Sockets appear as `socket:[12345]`, where the number is the inode.
pub(crate) fn open_descriptors() -> BTreeMap<i32, String> {
    let mut descriptors = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir("/proc/self/fd") else {
        return descriptors;
    };
    for entry in entries.flatten() {
        let Ok(fd) = entry.file_name().to_string_lossy().parse::<i32>() else {
            continue;
        };
        if let Ok(target) = std::fs::read_link(entry.path()) {
            descriptors.insert(fd, target.to_string_lossy().into_owned());
        }
    }
    descriptors
}

/// Describes the sockets a script opened, or `None` if it opened none.
///
/// `role` names the script in the report, because the same hazard now arises in
/// two places: a boot script under `fork-per-request`, and a pre-booted worker
/// script under `worker`. An operator reading "the boot script left sockets
/// open" while looking at a worker script has been told the wrong thing.
pub(crate) fn sockets_opened_between(
    role: &str,
    before: &BTreeMap<i32, String>,
    after: &BTreeMap<i32, String>,
) -> Option<String> {
    let opened: Vec<(i32, &String)> = after
        .iter()
        .filter(|(fd, target)| target.starts_with("socket:") && before.get(fd) != Some(*target))
        .map(|(fd, target)| (*fd, target))
        .collect();

    if opened.is_empty() {
        return None;
    }

    let mut report =
        format!("the {role} left sockets open, which every forked child would share:\n");
    for (fd, target) in opened {
        let inode = target.trim_start_matches("socket:[").trim_end_matches(']');
        match describe(inode) {
            Some(peer) => report.push_str(&format!("  fd {fd}: {target} - {peer}\n")),
            None => report.push_str(&format!("  fd {fd}: {target}\n")),
        }
    }
    report.push_str(
        "Open connections after forking, not while the application is being \
         built: children sharing one socket interleave their writes and corrupt \
         the protocol.",
    );
    Some(report)
}

/// Names what a socket inode is connected to, when the kernel will say.
fn describe(inode: &str) -> Option<String> {
    for (path, protocol) in [("/proc/net/tcp", "TCP"), ("/proc/net/tcp6", "TCP6")] {
        if let Some(description) = find_in_tcp(path, protocol, inode) {
            return Some(description);
        }
    }
    find_in_unix(inode)
}

fn find_in_tcp(path: &str, protocol: &str, inode: &str) -> Option<String> {
    let table = std::fs::read_to_string(path).ok()?;
    for line in table.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        // sl local_address rem_address st tx:rx tr:when retrnsmt uid timeout inode
        if fields.len() > 9 && fields[9] == inode {
            let remote = hex_address(fields[2]).unwrap_or_else(|| fields[2].to_owned());
            return Some(format!("{protocol} connection to {remote}"));
        }
    }
    None
}

fn find_in_unix(inode: &str) -> Option<String> {
    let table = std::fs::read_to_string("/proc/net/unix").ok()?;
    for line in table.lines().skip(1) {
        let fields: Vec<&str> = line.split_whitespace().collect();
        // Num RefCount Protocol Flags Type St Inode [Path]
        if fields.len() > 6 && fields[6] == inode {
            return Some(match fields.get(7) {
                Some(path) => format!("unix socket {path}"),
                None => "unix socket (unnamed, e.g. a socket pair)".to_owned(),
            });
        }
    }
    None
}

/// Decodes a `/proc/net` hex address such as `0100007F:0CEA` into `127.0.0.1:3306`.
fn hex_address(field: &str) -> Option<String> {
    let (address, port) = field.split_once(':')?;
    let port = u16::from_str_radix(port, 16).ok()?;
    if address.len() == 8 {
        let raw = u32::from_str_radix(address, 16).ok()?;
        // /proc stores the address little-endian.
        let octets = raw.to_le_bytes();
        return Some(format!(
            "{}.{}.{}.{}:{port}",
            octets[0], octets[1], octets[2], octets[3]
        ));
    }
    Some(format!("[{address}]:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_a_loopback_address() {
        assert_eq!(
            hex_address("0100007F:0CEA").as_deref(),
            Some("127.0.0.1:3306")
        );
    }

    #[test]
    fn reports_only_sockets_that_appeared() {
        let before = BTreeMap::from([(3, "/etc/hosts".to_owned())]);
        let after = BTreeMap::from([
            (3, "/etc/hosts".to_owned()),
            (4, "/var/log/app.log".to_owned()),
            (5, "socket:[999999]".to_owned()),
        ]);
        let report =
            sockets_opened_between("boot script", &before, &after).expect("a socket was opened");
        assert!(report.contains("fd 5"), "{report}");
        assert!(
            !report.contains("fd 4"),
            "files are not the hazard: {report}"
        );
    }

    #[test]
    fn a_boot_that_opens_no_sockets_reports_nothing() {
        let before = BTreeMap::from([(3, "socket:[1]".to_owned())]);
        let after = BTreeMap::from([
            (3, "socket:[1]".to_owned()),
            (4, "/var/log/app.log".to_owned()),
        ]);
        assert!(sockets_opened_between("boot script", &before, &after).is_none());
    }
}
