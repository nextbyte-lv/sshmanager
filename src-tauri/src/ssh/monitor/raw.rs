// The raw sample: what the collector printed, parsed into typed counters and
// nothing more. Every figure here is still a lifetime counter; `snapshot.rs`
// turns two of them into rates.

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
    // htop's decomposition. `user` in /proc/stat already includes `guest`, and
    // `nice` already includes `guest_nice`, so summing all ten fields raw inflates
    // the denominator on any host running KVM guests.
    pub(super) fn total(&self) -> u64 {
        let usertime = self.user.saturating_sub(self.guest);
        let nicetime = self.nice.saturating_sub(self.guest_nice);
        usertime
            + nicetime
            + self.system
            + self.irq
            + self.softirq
            + self.idle
            + self.iowait
            + self.steal
            + self.guest
            + self.guest_nice
    }

    // Time nothing was waiting on the CPU. iowait counts as idle here, which is
    // what people mean by "busy"; it is also reported separately.
    pub(super) fn idle_all(&self) -> u64 {
        self.idle + self.iowait
    }

    // `None` on any counter going backwards -- a reboot, a 32-bit wrap, or our own
    // reconnect. Discarding beats clamping: a clamp reports a saturated link as
    // 0 B/s, which reads as "nothing is happening".
    pub(super) fn delta(&self, earlier: &Self) -> Option<Self> {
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

/// One socket as `ss` reports it. `inode` is the key its byte counters are diffed
/// by across polls — pids and ports both get reused, inodes do not.
#[derive(Debug, Clone)]
pub struct RawSocket {
    pub protocol: String,
    pub state: String,
    pub local: String,
    pub peer: String,
    pub inode: u64,
    pub uid: Option<u32>,
    /// `None` unless the socket belongs to the login user or the lookup ran as root.
    pub pid: Option<u32>,
    pub process: Option<String>,
    /// From tcp_info, so TCP only: UDP sockets have no equivalent and report 0.
    pub bytes_sent: u64,
    pub bytes_received: u64,
}

/// What a process is really running, from `/proc/<pid>/exe` — the kernel's own
/// record, unlike argv, which the process chooses for itself.
#[derive(Debug, Clone)]
pub struct ExeInfo {
    pub path: String,
    /// The binary has been unlinked since the process started. One of the
    /// strongest single indicators that something does not want to be found.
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
    /// `(interface, rx_bytes, tx_bytes)`
    pub net: Vec<(String, u64, u64)>,
    /// `(device, sectors_read, sectors_written)`
    pub disks: Vec<(String, u64, u64)>,
    pub procs: Vec<RawProc>,
    /// pid -> `(user, full command line)`
    pub ps: HashMap<u32, (String, String)>,
    /// Raw /proc/meminfo, values in kB.
    pub mem: HashMap<String, u64>,
    pub load: [f64; 3],
    pub cpu_model: Option<String>,
    pub pressure: Vec<(String, f32)>,
    pub filesystems: Vec<RawFs>,
    /// `(mount point, fs type, options)`
    pub mounts: Vec<(String, String, String)>,
    pub cgroup: HashMap<String, String>,
    pub block_devices: Vec<String>,
    pub sockets: Vec<RawSocket>,
    pub exes: HashMap<u32, ExeInfo>,
}

/// Reads `<tag><digits>` out of a line. `ss` prints a bag of `name:value` and
/// `name=value` tokens whose order and presence vary by kernel and by socket type,
/// so they are looked up by name rather than by position.
fn tagged_number(line: &str, tag: &str) -> Option<u64> {
    let start = line.find(tag)? + tag.len();
    let digits: String = line[start..].chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

/// `ss -H -tunaep -i` emits two lines per socket: the socket itself, then a
/// tab-indented continuation carrying the tcp_info counters. The continuation is
/// folded into the socket above it.
pub(super) fn parse_sockets(text: &str) -> Vec<RawSocket> {
    let mut sockets: Vec<RawSocket> = Vec::new();

    for line in text.lines() {
        if line.starts_with([' ', '\t']) {
            // tcp_info for the socket just parsed. Absent for UDP, and for a TCP
            // socket on a kernel too old to report it, in which case the rates
            // stay at zero rather than becoming wrong.
            if let Some(socket) = sockets.last_mut() {
                socket.bytes_sent = tagged_number(line, " bytes_sent:").unwrap_or(0);
                socket.bytes_received = tagged_number(line, " bytes_received:").unwrap_or(0);
            }
            continue;
        }

        // Only the first six fields are positional. Everything after them is
        // name-tagged, which matters because a process name can contain spaces.
        let f: Vec<&str> = line.split_whitespace().take(6).collect();
        if f.len() < 6 {
            continue;
        }
        let Some(inode) = tagged_number(line, " ino:") else { continue };

        // `users:(("name",pid=N,fd=M),...)` — the first entry is enough; a socket
        // shared by several processes is rare and the owner is the one that matters.
        let process = line.split_once("users:((\"").and_then(|(_, rest)| rest.split_once('"')).map(|(name, _)| name.to_string());

        sockets.push(RawSocket {
            protocol: f[0].to_string(),
            state: f[1].to_string(),
            local: f[4].to_string(),
            peer: f[5].to_string(),
            inode,
            uid: tagged_number(line, " uid:").map(|uid| uid as u32),
            pid: tagged_number(line, "pid=").map(|pid| pid as u32),
            process,
            bytes_sent: 0,
            bytes_received: 0,
        });
    }
    sockets
}

/// Parses `ls -l /proc/[0-9]*/exe`:
/// `lrwxrwxrwx 1 root root 0 Sep  5 16:45 /proc/1028/exe -> /tmp/dropper (deleted)`
///
/// A line with no ` -> ` is a link whose target could not be read — which is
/// precisely what an unprivileged run gets for every process it does not own, so it
/// is skipped rather than treated as an error.
pub(super) fn parse_exes(text: &str) -> HashMap<u32, ExeInfo> {
    text.lines()
        .filter_map(|line| {
            let (head, target) = line.split_once(" -> ")?;
            let link = head.rsplit(' ').next()?;
            let pid = link.strip_prefix("/proc/")?.strip_suffix("/exe")?.parse().ok()?;
            // Linux appends this to the target once the file is unlinked.
            let deleted = target.ends_with(" (deleted)");
            let path = target.strip_suffix(" (deleted)").unwrap_or(target);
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
    // Keyed by label, never by position: /proc/stat lists only *online* CPUs, so a
    // core going offline would otherwise shift every later core's history by one.
    let mut cores = Vec::new();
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
            cores.push((label.to_string(), times));
        }
    }
    (total, cores, btime)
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

// Split on the first ':' rather than on whitespace: a counter wide enough to touch
// the colon (`eth0:1234567890123`) leaves no space between them, and whitespace
// splitting then shifts every field by one, so rates read as zero or as garbage.
pub(super) fn parse_netdev(text: &str) -> Vec<(String, u64, u64)> {
    text.lines()
        .filter_map(|line| {
            let (name, rest) = line.split_once(':')?;
            let v: Vec<u64> = rest.split_whitespace().map(|f| f.parse().unwrap_or(0)).collect();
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
                // The collector substitutes '_' for whitespace in comm so the row
                // stays one token per field; a name that genuinely contained '_'
                // is indistinguishable, which costs nothing worth fixing.
                comm: f[8].to_string(),
            })
        })
        .collect()
}

// `ps` prints argv raw, and argv may contain a newline -- which would otherwise
// shift every following row, silently pairing one process with another's command
// line. A line is only a row if it starts with a pid.
pub(super) fn parse_ps(text: &str) -> HashMap<u32, (String, String)> {
    let mut rows: HashMap<u32, (String, String)> = HashMap::new();
    let mut last: Option<u32> = None;

    for line in text.lines() {
        // Columns are padded to a fixed width, so the gap between two of them is
        // any run of spaces -- splitting on single whitespace characters would
        // hand back empty fields.
        let trimmed = line.trim_start();
        let head = trimmed.split_whitespace().next().unwrap_or("");
        let is_row = !head.is_empty() && head.bytes().all(|b| b.is_ascii_digit());

        if !is_row {
            // A continuation of the previous row's command line.
            if let Some(row) = last.and_then(|pid| rows.get_mut(&pid)) {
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

// `df -P` guarantees one line per filesystem, so the only ambiguity left is a
// mount point containing spaces -- which is why the tail is rejoined, not indexed.
pub(super) fn parse_df(text: &str) -> Vec<RawFs> {
    text.lines()
        .skip(1)
        .filter_map(|line| {
            let f: Vec<&str> = line.split_whitespace().collect();
            if f.len() < 6 {
                return None;
            }
            Some(RawFs {
                device: f[0].to_string(),
                total_kb: f[1].parse().ok()?,
                used_kb: f[2].parse().ok()?,
                avail_kb: f[3].parse().ok()?,
                mount: f[5..].join(" "),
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

/// `starttime` (field 22) out of a raw `/proc/<pid>/stat` line, splitting on the
/// last `)` for the same reason the collector's awk does.
///
/// This is what lets a kill prove the pid still refers to the process the user
/// clicked: pids get recycled, and between rendering a row and clicking it the
/// number can belong to something else entirely.
pub fn starttime_of(stat_line: &str) -> Option<u64> {
    let tail = stat_line.rfind(')')?;
    stat_line.get(tail + 1..)?.split_whitespace().nth(19)?.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::monitor::fixtures::PROCS;

    #[test]
    fn projected_process_rows_survive_a_comm_containing_a_paren() {
        let procs = parse_procs(PROCS);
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
        // A counter wide enough to touch the colon is the classic silent shift.
        let text = "Inter-|   Receive\n face |bytes\n\
                    eth0:1234567890123 1 2 3 4 5 6 7 999 8\n  lo: 10 1 2 3 4 5 6 7 20 8\n";
        let net = parse_netdev(text);
        assert_eq!(net.iter().find(|(n, _, _)| n == "eth0").map(|(_, rx, tx)| (*rx, *tx)), Some((1234567890123, 999)));
        assert_eq!(net.iter().find(|(n, _, _)| n == "lo").map(|(_, rx, tx)| (*rx, *tx)), Some((10, 20)));
    }

    #[test]
    fn ps_rows_absorb_a_newline_inside_a_command_line() {
        let text = "1 root /sbin/init\n42 arturs.vitolins /usr/bin/thing --flag=line one\ncontinued here\n7 www-data nginx\n";
        let rows = parse_ps(text);
        // The stray line joins the row it belongs to instead of shifting the rest.
        assert_eq!(rows[&42].1, "/usr/bin/thing --flag=line one continued here");
        // A username longer than ps's default 8-character field stays intact.
        assert_eq!(rows[&42].0, "arturs.vitolins");
        assert_eq!(rows[&7].1, "nginx");
    }

    #[test]
    fn cpu_total_does_not_double_count_guest_time() {
        // On a KVM host `user` already contains `guest`; summing all ten fields raw
        // would inflate the denominator and understate every percentage.
        let times = CpuTimes { user: 100, nice: 20, guest: 40, guest_nice: 5, idle: 100, ..Default::default() };
        assert_eq!(times.total(), (100 - 40) + (20 - 5) + 100 + 40 + 5);
    }

    #[test]
    fn sockets_fold_their_tab_indented_counter_line_in() {
        // Verbatim from `ss -H -tunaep -i state connected` on a live host.
        let text = "tcp ESTAB 0      0      127.0.0.1:57640 127.0.0.1:19999 \
                    users:((\"perl\",pid=1152,fd=3)) uid:1000 ino:207030 sk:2006 cgroup:/init.scope <->\n\
                    \t ts sack cubic wscale:10,10 rto:204 rtt:0.065/0.008 mss:65483 cwnd:10 \
                    bytes_sent:2162688 bytes_acked:2162689 segs_out:99\n\
                    udp ESTAB 0      0        10.0.0.5:41234    1.1.1.1:53 uid:1000 ino:207031 sk:2008 <->\n";
        let sockets = parse_sockets(text);
        assert_eq!(sockets.len(), 2);

        assert_eq!(sockets[0].inode, 207030);
        assert_eq!(sockets[0].pid, Some(1152));
        assert_eq!(sockets[0].process.as_deref(), Some("perl"));
        assert_eq!(sockets[0].uid, Some(1000));
        assert_eq!(sockets[0].local, "127.0.0.1:57640");
        assert_eq!(sockets[0].peer, "127.0.0.1:19999");
        assert_eq!(sockets[0].bytes_sent, 2_162_688);
        // `bytes_acked` must not be mistaken for it, and an absent counter is zero.
        assert_eq!(sockets[0].bytes_received, 0);

        // UDP has no tcp_info line at all, and this one has no `users:` either --
        // an unattributed socket, which is what an unprivileged run sees for
        // anything it does not own.
        assert_eq!(sockets[1].inode, 207031);
        assert_eq!(sockets[1].protocol, "udp");
        assert_eq!(sockets[1].pid, None);
        assert_eq!(sockets[1].process, None);
        assert_eq!(sockets[1].bytes_sent, 0);
    }

    #[test]
    fn exe_links_carry_the_deleted_marker_and_skip_unreadable_ones() {
        let text = "lrwxrwxrwx 1 root root 0 Sep  5 16:53 /proc/1/exe\n\
                    lrwxrwxrwx 1 me me 0 Sep  5 16:53 /proc/1146/exe -> /tmp/pretend-dropper (deleted)\n\
                    lrwxrwxrwx 1 me me 0 Sep  5 16:53 /proc/1149/exe -> /usr/bin/yes\n";
        let exes = parse_exes(text);
        // pid 1 has no ` -> `: its target was EACCES, not missing.
        assert_eq!(exes.len(), 2);
        assert_eq!(exes[&1146].path, "/tmp/pretend-dropper");
        assert!(exes[&1146].deleted);
        assert_eq!(exes[&1149].path, "/usr/bin/yes");
        assert!(!exes[&1149].deleted);
    }

    #[test]
    fn starttime_comes_out_of_a_raw_stat_line_past_the_last_paren() {
        // Field 22 is starttime. comm holds a space and a ')' again, because the
        // kill guard reads the unprojected file straight off the host.
        let mut line = String::from("42 (evil ) name) ");
        for field in 3..=52 {
            line.push_str(&format!("{field} "));
        }
        assert_eq!(starttime_of(&line), Some(22));
        assert_eq!(starttime_of("not a stat line"), None);
        assert_eq!(starttime_of(""), None);
    }
}
