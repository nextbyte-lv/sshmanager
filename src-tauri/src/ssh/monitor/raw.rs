use std::collections::HashMap;


#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct CpuTimes {
    pub user: u64,
    pub nice: u64,
    pub system: u64,
    pub idle: u64,
    pub iowait: u64,
    pub irq: u64,
    pub softirq: u64,
    pub steal: u64,
    pub guest: u64,
    pub guest_nice: u64,
}

impl CpuTimes {
    pub(super) fn total(&self) -> u64 {
        let user_without_guest = self.user.saturating_sub(self.guest);
        let nice_without_guest_nice = self.nice.saturating_sub(self.guest_nice);
        user_without_guest
            + nice_without_guest_nice
            + self.system
            + self.irq
            + self.softirq
            + self.idle
            + self.iowait
            + self.steal
            + self.guest
            + self.guest_nice
    }

    pub(super) fn idle_including_iowait(&self) -> u64 {
        self.idle + self.iowait
    }

    pub(super) fn checked_delta(&self, earlier: &Self) -> Option<Self> {
        Some(Self {
            user: self.user.checked_sub(earlier.user)?,
            nice: self.nice.checked_sub(earlier.nice)?,
            system: self.system.checked_sub(earlier.system)?,
            idle: self.idle.checked_sub(earlier.idle)?,
            iowait: self.iowait.checked_sub(earlier.iowait)?,
            irq: self.irq.checked_sub(earlier.irq)?,
            softirq: self.softirq.checked_sub(earlier.softirq)?,
            steal: self.steal.checked_sub(earlier.steal)?,
            guest: self.guest.checked_sub(earlier.guest)?,
            guest_nice: self.guest_nice.checked_sub(earlier.guest_nice)?,
        })
    }
}

#[derive(Debug, Clone)]
pub struct RawProc {
    pub pid: u32,
    pub state: String,
    pub ppid: u32,
    pub utime: u64,
    pub stime: u64,
    pub threads: u32,
    pub starttime: u64,
    pub rss_pages: u64,
    pub comm: String,
}

impl RawProc {
    pub(super) fn cpu_ticks(&self) -> u64 {
        self.utime + self.stime
    }
}

#[derive(Debug, Clone)]
pub struct RawSocket {
    pub protocol: String,
    pub state: String,
    pub local: String,
    pub peer: String,
    pub inode: u64,
    pub uid: Option<u32>,
    pub pid: Option<u32>,
    pub process: Option<String>,
    pub bytes_sent: u64,
    pub bytes_received: u64,
}

#[derive(Debug, Clone)]
pub struct ExeInfo {
    pub path: String,
    pub deleted: bool,
}

#[derive(Debug, Clone)]
pub struct RawFs {
    pub device: String,
    pub total_kb: u64,
    pub used_kb: u64,
    pub avail_kb: u64,
    pub mount: String,
}

#[derive(Debug, Clone, Default)]
pub struct RawSample {
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub clk_tck: u64,
    pub pagesize: u64,
    pub remote_now: i64,
    pub cpu_total: CpuTimes,
    pub cpus: Vec<(String, CpuTimes)>,
    pub btime: Option<i64>,
    pub uptime: f64,
    pub net_rx_tx_bytes: Vec<(String, u64, u64)>,
    pub disk_sectors_read_written: Vec<(String, u64, u64)>,
    pub procs: Vec<RawProc>,
    pub ps_user_and_command: HashMap<u32, (String, String)>,
    pub meminfo_kb: HashMap<String, u64>,
    pub load: [f64; 3],
    pub cpu_model: Option<String>,
    pub pressure: Vec<(String, f32)>,
    pub filesystems: Vec<RawFs>,
    pub mounts: Vec<(String, String, String)>,
    pub cgroup: HashMap<String, String>,
    pub block_devices: Vec<String>,
    pub sockets: Vec<RawSocket>,
    pub exes: HashMap<u32, ExeInfo>,
}

const UNLINKED_EXE_SUFFIX: &str = " (deleted)";

const STARTTIME_INDEX_AFTER_COMM: usize = 19;

fn tagged_number(line: &str, tag: &str) -> Option<u64> {
    let start = line.find(tag)? + tag.len();
    let digits: String = line[start..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

pub(super) fn parse_sockets(text: &str) -> Vec<RawSocket> {
    let mut sockets: Vec<RawSocket> = Vec::new();

    for line in text.lines() {
        let is_tcp_info_of_the_socket_above = line.starts_with([' ', '\t']);
        if is_tcp_info_of_the_socket_above {
            if let Some(socket) = sockets.last_mut() {
                socket.bytes_sent = tagged_number(line, " bytes_sent:").unwrap_or(0);
                socket.bytes_received = tagged_number(line, " bytes_received:").unwrap_or(0);
            }
            continue;
        }

        let positional: Vec<&str> = line.split_whitespace().take(6).collect();
        if positional.len() < 6 {
            continue;
        }
        let Some(inode) = tagged_number(line, " ino:") else { continue };

        let first_owner_name = line.split_once("users:((\"").and_then(|(_, rest)| rest.split_once('"')).map(|(name, _)| name.to_string());

        sockets.push(RawSocket {
            protocol: positional[0].to_string(),
            state: positional[1].to_string(),
            local: positional[4].to_string(),
            peer: positional[5].to_string(),
            inode,
            uid: tagged_number(line, " uid:").map(|uid| uid as u32),
            pid: tagged_number(line, "pid=").map(|pid| pid as u32),
            process: first_owner_name,
            bytes_sent: 0,
            bytes_received: 0,
        });
    }
    sockets
}

pub(super) fn parse_exes(text: &str) -> HashMap<u32, ExeInfo> {
    text.lines()
        .filter_map(|line| {
            let (head, target) = line.split_once(" -> ")?;
            let link = head.rsplit(' ').next()?;
            let pid = link.strip_prefix("/proc/")?.strip_suffix("/exe")?.parse().ok()?;
            let deleted = target.ends_with(UNLINKED_EXE_SUFFIX);
            let path = target.strip_suffix(UNLINKED_EXE_SUFFIX).unwrap_or(target);
            Some((pid, ExeInfo { path: path.to_string(), deleted }))
        })
        .collect()
}

pub(super) fn parse_key_values(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once(' ')?;
            Some((key.to_string(), value.trim().to_string()))
        })
        .collect()
}

pub(super) fn parse_stat(text: &str) -> (CpuTimes, Vec<(String, CpuTimes)>, Option<i64>) {
    let mut total = CpuTimes::default();
    let mut cores_by_label = Vec::new();
    let mut btime = None;

    for line in text.lines() {
        let mut fields = line.split_whitespace();
        let Some(label) = fields.next() else { continue };
        if label == "btime" {
            btime = fields.next().and_then(|v| v.parse().ok());
            continue;
        }
        if !label.starts_with("cpu") {
            continue;
        }
        let v: Vec<u64> = fields.map(|f| f.parse().unwrap_or(0)).collect();
        let at = |i: usize| v.get(i).copied().unwrap_or(0);
        let times = CpuTimes {
            user: at(0),
            nice: at(1),
            system: at(2),
            idle: at(3),
            iowait: at(4),
            irq: at(5),
            softirq: at(6),
            steal: at(7),
            guest: at(8),
            guest_nice: at(9),
        };
        if label == "cpu" {
            total = times;
        } else {
            cores_by_label.push((label.to_string(), times));
        }
    }
    (total, cores_by_label, btime)
}

pub(super) fn parse_meminfo(text: &str) -> HashMap<String, u64> {
    text.lines()
        .filter_map(|line| {
            let (key, rest) = line.split_once(':')?;
            let value = rest.split_whitespace().next()?.parse().ok()?;
            Some((key.to_string(), value))
        })
        .collect()
}

pub(super) fn parse_loadavg(text: &str) -> [f64; 3] {
    let mut load = [0.0; 3];
    for (slot, field) in load.iter_mut().zip(text.split_whitespace()) {
        *slot = field.parse().unwrap_or(0.0);
    }
    load
}

pub(super) fn parse_netdev(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .filter_map(|line| {
            let (name, counters_possibly_touching_the_colon) = line.split_once(':')?;
            let v: Vec<u64> = counters_possibly_touching_the_colon.split_whitespace().map(|f| f.parse().unwrap_or(0)).collect();
            Some((name.trim().to_string(), *v.first()?, *v.get(8)?))
        })
        .collect()
}

pub(super) fn parse_diskstats(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            Some((f.get(2)?.to_string(), f.get(5)?.parse().ok()?, f.get(9)?.parse().ok()?))
        })
        .collect()
}

pub(super) fn parse_procs(text: &str) -> Vec<RawProc> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 9 {
                return None;
            }
            Some(RawProc {
                pid: f[0].parse().ok()?,
                state: f[1].to_string(),
                ppid: f[2].parse().unwrap_or(0),
                utime: f[3].parse().unwrap_or(0),
                stime: f[4].parse().unwrap_or(0),
                threads: f[5].parse().unwrap_or(1),
                starttime: f[6].parse().unwrap_or(0),
                rss_pages: f[7].parse().unwrap_or(0),
                comm: f[8].to_string(),
            })
        })
        .collect()
}

pub(super) fn parse_ps(text: &str) -> HashMap<u32, (String, String)> {
    let mut rows: HashMap<u32, (String, String)> = HashMap::new();
    let mut last: Option<u32> = None;

    for line in text.lines() {
        let trimmed = line.trim_start();
        let head = trimmed.split_whitespace().next().unwrap_or("");
        let starts_with_a_pid = !head.is_empty() && head.bytes().all(|b| b.is_ascii_digit());

        if !starts_with_a_pid {
            let newline_inside_previous_args = last.and_then(|pid| rows.get_mut(&pid));
            if let Some(row) = newline_inside_previous_args {
                row.1.push(' ');
                row.1.push_str(line.trim());
            }
            continue;
        }

        let Ok(pid) = head.parse::<u32>() else { continue };
        let after_pid = trimmed[head.len()..].trim_start();
        let user = after_pid.split_whitespace().next().unwrap_or("").to_string();
        let args = after_pid[user.len()..].trim().to_string();
        rows.insert(pid, (user, args));
        last = Some(pid);
    }
    rows
}

pub(super) fn parse_pressure(text: &str) -> Vec<(String, f32)> {
    text.lines()
        .filter_map(|line| {
            let (resource, value) = line.trim().split_once(' ')?;
            let avg = value.split_once('=')?.1.parse().ok()?;
            Some((resource.to_string(), avg))
        })
        .collect()
}

pub(super) fn parse_df(text: &str) -> Vec<RawFs> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 {
                return None;
            }
            let mount_point_with_spaces_rejoined = f[5..].join(" ");
            Some(RawFs {
                device: f[0].to_string(),
                total_kb: f[1].parse().ok()?,
                used_kb: f[2].parse().ok()?,
                avail_kb: f[3].parse().ok()?,
                mount: mount_point_with_spaces_rejoined,
            })
        })
        .collect()
}

pub(super) fn parse_mounts(text: &str) -> Vec<(String, String, String)> {
    text.lines()
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            Some((
                f.first()?.to_string(),
                f.get(1)?.to_string(),
                f.get(2).copied().unwrap_or("").to_string(),
            ))
        })
        .collect()
}

pub fn starttime_of(stat_line: &str) -> Option<u64> {
    let end_of_comm = stat_line.rfind(')')?;
    stat_line.get(end_of_comm + 1..)?.split_whitespace().nth(STARTTIME_INDEX_AFTER_COMM)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::monitor::fixtures::PROCS_WITH_A_PAREN_AND_A_SPACE_IN_COMM;

    #[test]
    fn projected_process_rows_survive_a_comm_containing_a_paren() {
        let procs = parse_procs(PROCS_WITH_A_PAREN_AND_A_SPACE_IN_COMM);
        assert_eq!(procs.len(), 2);
        assert_eq!(procs[1].pid, 42);
        assert_eq!(procs[1].ppid, 1);
        assert_eq!(procs[1].utime, 200);
        assert_eq!(procs[1].stime, 100);
        assert_eq!(procs[1].threads, 4);
        assert_eq!(procs[1].starttime, 900);
        assert_eq!(procs[1].rss_pages, 2000);
        assert_eq!(procs[1].comm, "my_)_app");
    }

    #[test]
    fn net_counters_parse_when_no_space_follows_the_colon() {
        let text = "Inter-|   Receive\n face |bytes\n\
                    eth0:1234567890123 1 2 3 4 5 6 7 999 8\n  lo: 10 1 2 3 4 5 6 7 20 8\n";
        let net = parse_netdev(text);
        assert_eq!(net.iter().find(|(n, _, _)| n == "eth0").map(|(_, rx, tx)| (*rx, *tx)), Some((1234567890123, 999)));
        assert_eq!(net.iter().find(|(n, _, _)| n == "lo").map(|(_, rx, tx)| (*rx, *tx)), Some((10, 20)));
    }

    #[test]
    fn ps_rows_absorb_a_newline_inside_a_command_line_and_keep_long_usernames() {
        let text = "1 root /sbin/init\n42 arturs.vitolins /usr/bin/thing --flag=line one\ncontinued here\n7 www-data nginx\n";
        let rows = parse_ps(text);
        assert_eq!(rows[&42].1, "/usr/bin/thing --flag=line one continued here");
        assert_eq!(rows[&42].0, "arturs.vitolins");
        assert_eq!(rows[&7].1, "nginx");
    }

    #[test]
    fn cpu_total_does_not_double_count_guest_time() {
        let times = CpuTimes { user: 100, nice: 20, guest: 40, guest_nice: 5, idle: 100, ..Default::default() };
        assert_eq!(times.total(), (100 - 40) + (20 - 5) + 100 + 40 + 5);
    }

    #[test]
    fn sockets_fold_their_tab_indented_counter_line_in() {
        let captured_from_a_live_host = "tcp ESTAB 0      0      127.0.0.1:57640 127.0.0.1:19999 \
                    users:((\"perl\",pid=1152,fd=3)) uid:1000 ino:207030 sk:2006 cgroup:/init.scope <->\n\
                    \t ts sack cubic wscale:10,10 rto:204 rtt:0.065/0.008 mss:65483 cwnd:10 \
                    bytes_sent:2162688 bytes_acked:2162689 segs_out:99\n\
                    udp ESTAB 0      0        10.0.0.5:41234    1.1.1.1:53 uid:1000 ino:207031 sk:2008 <->\n";
        let sockets = parse_sockets(captured_from_a_live_host);
        assert_eq!(sockets.len(), 2);

        assert_eq!(sockets[0].inode, 207030);
        assert_eq!(sockets[0].pid, Some(1152));
        assert_eq!(sockets[0].process.as_deref(), Some("perl"));
        assert_eq!(sockets[0].uid, Some(1000));
        assert_eq!(sockets[0].local, "127.0.0.1:57640");
        assert_eq!(sockets[0].peer, "127.0.0.1:19999");
        assert_eq!(sockets[0].bytes_sent, 2_162_688);
        assert_eq!(sockets[0].bytes_received, 0);

        let unattributed_udp = &sockets[1];
        assert_eq!(unattributed_udp.inode, 207031);
        assert_eq!(unattributed_udp.protocol, "udp");
        assert_eq!(unattributed_udp.pid, None);
        assert_eq!(unattributed_udp.process, None);
        assert_eq!(unattributed_udp.bytes_sent, 0);
    }

    #[test]
    fn exe_links_carry_the_deleted_marker_and_skip_unreadable_ones() {
        let text = "lrwxrwxrwx 1 root root 0 Sep  5 16:53 /proc/1/exe\n\
                    lrwxrwxrwx 1 me me 0 Sep  5 16:53 /proc/1146/exe -> /tmp/pretend-dropper (deleted)\n\
                    lrwxrwxrwx 1 me me 0 Sep  5 16:53 /proc/1149/exe -> /usr/bin/yes\n";
        let exes = parse_exes(text);
        assert_eq!(exes.len(), 2);
        assert_eq!(exes[&1146].path, "/tmp/pretend-dropper");
        assert!(exes[&1146].deleted);
        assert_eq!(exes[&1149].path, "/usr/bin/yes");
        assert!(!exes[&1149].deleted);
    }

    #[test]
    fn starttime_comes_out_of_a_raw_stat_line_past_the_last_paren() {
        let mut line = String::from("42 (evil ) name) ");
        for field in 3..=52 {
            line.push_str(&format!("{field} "));
        }
        let starttime_field_number = 22;
        assert_eq!(starttime_of(&line), Some(starttime_field_number));
        assert_eq!(starttime_of("not a stat line"), None);
        assert_eq!(starttime_of(""), None);
    }
}
