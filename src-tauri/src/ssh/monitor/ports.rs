// Listening TCP/UDP sockets, for the ports view. Read on demand from `ss` or, where
// that is missing, `netstat` — not part of the polled sample.

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ListeningSocket {
    pub protocol: String,
    pub address: String,
    pub port: String,
    /// `None` when the listener belongs to another user -- naming it needs root,
    /// and the panel says so rather than escalating uninvited.
    pub process: Option<String>,
}

// An address is split at its *last* colon, so `[::]:22` and `0.0.0.0:22` both
// come apart correctly.
pub(super) fn split_address(endpoint: &str) -> (String, String) {
    match endpoint.rfind(':') {
        Some(at) => (endpoint[..at].to_string(), endpoint[at + 1..].to_string()),
        None => (endpoint.to_string(), String::new()),
    }
}

/// `ss -H -tulpn`: netid, state, recv-q, send-q, local, peer, then an optional
/// `users:(("name",pid=N,fd=M))`.
pub fn parse_ss(text: &str) -> Vec<ListeningSocket> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (address, port) = split_address(f.get(4)?);
            let process = f.get(6).and_then(|users| {
                let name = users.split('"').nth(1)?;
                match users.split("pid=").nth(1).and_then(|rest| rest.split(',').next()) {
                    Some(pid) => Some(format!("{name} ({pid})")),
                    None => Some(name.to_string()),
                }
            });
            Some(ListeningSocket { protocol: f.first()?.to_string(), address, port, process })
        })
        .collect()
}

/// `netstat -tulpn`: proto, recv-q, send-q, local, foreign, then `LISTEN` for tcp
/// only, then `pid/program` (or `-` without the privilege to see it).
pub fn parse_netstat(text: &str) -> Vec<ListeningSocket> {
    text.lines()
        .filter(|line| line.starts_with("tcp") || line.starts_with("udp"))
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let (address, port) = split_address(f.get(3)?);
            let process = f.last().filter(|last| last.contains('/')).and_then(|last| {
                let (pid, name) = last.split_once('/')?;
                Some(format!("{name} ({pid})"))
            });
            Some(ListeningSocket { protocol: f.first()?.to_string(), address, port, process })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn listening_sockets_parse_from_either_tool() {
        let ss = "tcp   LISTEN 0 4096  0.0.0.0:22  0.0.0.0:*  users:((\"sshd\",pid=800,fd=3))\n\
                  tcp   LISTEN 0 511   [::]:443    [::]:*     users:((\"nginx\",pid=1200,fd=6))\n\
                  udp   UNCONN 0 0     0.0.0.0:68  0.0.0.0:*\n\
                  tcp   LISTEN 0 4096            *:3306      *:*\n";
        let parsed = parse_ss(ss);
        assert_eq!(parsed.len(), 4);
        assert_eq!((parsed[0].address.as_str(), parsed[0].port.as_str()), ("0.0.0.0", "22"));
        assert_eq!(parsed[0].process.as_deref(), Some("sshd (800)"));
        // An IPv6 address must split at its last colon, not its first.
        assert_eq!((parsed[1].address.as_str(), parsed[1].port.as_str()), ("[::]", "443"));
        // No `users:` column at all is a listener we lack the privilege to name --
        // which is what unprivileged `ss` prints for every row.
        assert_eq!(parsed[2].process, None);
        // A wildcard bind has no host part in front of the colon.
        assert_eq!((parsed[3].address.as_str(), parsed[3].port.as_str()), ("*", "3306"));

        let netstat = "Active Internet connections (only servers)\n\
                       Proto Recv-Q Send-Q Local Address Foreign Address State PID/Program name\n\
                       tcp        0      0 0.0.0.0:22    0.0.0.0:*   LISTEN      800/sshd\n\
                       tcp6       0      0 :::443        :::*        LISTEN      -\n\
                       udp        0      0 0.0.0.0:68    0.0.0.0:*               700/dhclient\n";
        let parsed = parse_netstat(netstat);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].process.as_deref(), Some("sshd (800)"));
        // `-` is netstat's "you are not root", not a process named "-".
        assert_eq!(parsed[1].process, None);
        assert_eq!((parsed[2].protocol.as_str(), parsed[2].port.as_str()), ("udp", "68"));
        assert_eq!(parsed[2].process.as_deref(), Some("dhclient (700)"));
    }
}
