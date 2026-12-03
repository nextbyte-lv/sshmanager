use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ListeningSocket {
    pub protocol: String,
    pub address: String,
    pub port: String,
    pub process: Option<String>,
}

pub(super) fn split_address(endpoint: &str) -> (String, String) {
    match endpoint.rfind(':') {
        Some(last_colon) => (endpoint[..last_colon].to_string(), endpoint[last_colon + 1..].to_string()),
        None => (endpoint.to_string(), String::new()),
    }
}

pub fn parse_ss(text: &str) -> Vec<ListeningSocket> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let local_address = f.get(4)?;
            let (address, port) = split_address(local_address);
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

pub fn parse_netstat(text: &str) -> Vec<ListeningSocket> {
    text.lines()
        .filter(|line| line.starts_with("tcp") || line.starts_with("udp"))
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            let local_address = f.get(3)?;
            let (address, port) = split_address(local_address);
            let pid_and_program = f.last().filter(|last| last.contains('/'));
            let process = pid_and_program.and_then(|last| {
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
        let ipv6_split_at_last_colon = &parsed[1];
        assert_eq!((ipv6_split_at_last_colon.address.as_str(), ipv6_split_at_last_colon.port.as_str()), ("[::]", "443"));
        let unprivileged_row_without_users = &parsed[2];
        assert_eq!(unprivileged_row_without_users.process, None);
        let wildcard_bind = &parsed[3];
        assert_eq!((wildcard_bind.address.as_str(), wildcard_bind.port.as_str()), ("*", "3306"));

        let netstat = "Active Internet connections (only servers)\n\
                       Proto Recv-Q Send-Q Local Address Foreign Address State PID/Program name\n\
                       tcp        0      0 0.0.0.0:22    0.0.0.0:*   LISTEN      800/sshd\n\
                       tcp6       0      0 :::443        :::*        LISTEN      -\n\
                       udp        0      0 0.0.0.0:68    0.0.0.0:*               700/dhclient\n";
        let parsed = parse_netstat(netstat);
        assert_eq!(parsed.len(), 3);
        assert_eq!(parsed[0].process.as_deref(), Some("sshd (800)"));
        let dash_meaning_not_root = &parsed[1];
        assert_eq!(dash_meaning_not_root.process, None);
        assert_eq!((parsed[2].protocol.as_str(), parsed[2].port.as_str()), ("udp", "68"));
        assert_eq!(parsed[2].process.as_deref(), Some("dhclient (700)"));
    }
}
