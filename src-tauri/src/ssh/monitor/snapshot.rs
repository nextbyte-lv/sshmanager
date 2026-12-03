use std::collections::HashMap;

use serde::Serialize;

use super::ports::split_address;
use super::raw::{CpuTimes, RawSample};

// Fixed by the kernel, whatever the device's real logical or physical block size.
const DISKSTATS_SECTOR_BYTES: u64 = 512;

const FS_TYPES_WITHOUT_A_USAGE_BAR: &[&str] = &[
    "autofs", "binfmt_misc", "bpf", "cgroup", "cgroup2", "configfs", "debugfs", "devpts",
    "devtmpfs", "efivarfs", "fusectl", "hugetlbfs", "mqueue", "nsfs", "overlay", "proc",
    "pstore", "ramfs", "rootfs", "securityfs", "selinuxfs", "squashfs", "sysfs", "tmpfs",
    "tracefs",
];

#[derive(Debug, Clone, Serialize)]
pub struct HostInfo {
    pub os: String,
    pub kernel: String,
    pub arch: String,
    pub cpu_model: String,
    pub cores: usize,
    pub boot_time: Option<i64>,
    pub uptime_seconds: f64,
}

#[derive(Debug, Clone, Serialize)]
pub struct CpuUsage {
    pub busy: f32,
    pub user: f32,
    pub system: f32,
    pub iowait: f32,
    pub steal: f32,
    pub per_core: Vec<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct MemoryUsage {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub buffers_bytes: u64,
    pub cache_bytes: u64,
    pub estimated: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SwapUsage {
    pub total_bytes: u64,
    pub used_bytes: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct Filesystem {
    pub device: String,
    pub mount: String,
    pub fs_type: String,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub used_percent: f32,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetInterface {
    pub name: String,
    pub rx_bytes_per_sec: f64,
    pub tx_bytes_per_sec: f64,
    pub rx_total: u64,
    pub tx_total: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DiskIo {
    pub device: String,
    pub read_bytes_per_sec: f64,
    pub write_bytes_per_sec: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum PeerScope {
    Loopback,
    Private,
    Public,
    Unspecified,
}

#[derive(Debug, Clone, Serialize)]
pub struct Connection {
    pub protocol: String,
    pub state: String,
    pub local: String,
    pub peer: String,
    pub peer_scope: PeerScope,
    pub pid: Option<u32>,
    pub process: Option<String>,
    pub uid: Option<u32>,
    pub rx_bytes_per_sec: Option<f64>,
    pub tx_bytes_per_sec: Option<f64>,
}

const WORLD_WRITABLE_DIRS: &[&str] = &["/tmp/", "/var/tmp/", "/dev/shm/", "/run/shm/"];

#[derive(Debug, Clone, Serialize)]
pub struct Process {
    pub pid: u32,
    pub ppid: u32,
    pub user: String,
    pub name: String,
    pub command: String,
    pub state: String,
    pub threads: u32,
    pub cpu_percent: Option<f32>,
    pub memory_bytes: u64,
    pub memory_percent: f32,
    pub started_at: Option<i64>,
    pub start_ticks: u64,
    pub net_rx_bytes_per_sec: Option<f64>,
    pub net_tx_bytes_per_sec: Option<f64>,
    pub exe_path: Option<String>,
    pub exe_deleted: bool,
    pub exe_suspicious: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct Snapshot {
    pub host: HostInfo,
    pub cpu: Option<CpuUsage>,
    pub memory: MemoryUsage,
    pub swap: Option<SwapUsage>,
    pub load: [f64; 3],
    pub pressure: Vec<(String, f32)>,
    pub filesystems: Vec<Filesystem>,
    pub network: Vec<NetInterface>,
    pub disks: Vec<DiskIo>,
    pub processes: Vec<Process>,
    pub connections: Vec<Connection>,
    pub unattributed_connections: usize,
    pub warnings: Vec<String>,
    pub measuring: bool,
    pub sampled_at: i64,
    pub process_count: usize,
}

pub fn diff(previous: Option<&RawSample>, current: &RawSample) -> Snapshot {
    let elapsed_on_remote_clock = previous
        .map(|prev| current.uptime - prev.uptime)
        .filter(|seconds| *seconds > 0.0);

    let cpu = previous.and_then(|prev| cpu_usage(prev, current));
    let measuring = cpu.is_none();

    let socket_rates = socket_rates(previous, current, elapsed_on_remote_clock);
    let connections = connections(current, &socket_rates);
    let unattributed_connections = connections.iter().filter(|c| c.process.is_none()).count();

    let mut warnings = Vec::new();
    let memory = memory_usage(current, &mut warnings);
    collect_warnings(current, &mut warnings);

    Snapshot {
        host: host_info(current),
        cpu,
        memory,
        swap: swap_usage(current),
        load: current.load,
        pressure: current.pressure.clone(),
        filesystems: filesystems(current),
        network: network(previous, current, elapsed_on_remote_clock),
        disks: disk_io(previous, current, elapsed_on_remote_clock),
        processes: processes(
            previous,
            current,
            memory_total_bytes(current),
            &per_process_network(current, &socket_rates),
        ),
        connections,
        unattributed_connections,
        warnings,
        measuring,
        sampled_at: current.remote_now,
        process_count: current.procs.len(),
    }
}

fn host_info(sample: &RawSample) -> HostInfo {
    HostInfo {
        os: sample.os.clone(),
        kernel: sample.kernel.clone(),
        arch: sample.arch.clone(),
        cpu_model: sample
            .cpu_model
            .clone()
            .filter(|model| !model.is_empty())
            .unwrap_or_else(|| sample.arch.clone()),
        cores: sample.cpus.len(),
        boot_time: sample.btime,
        uptime_seconds: sample.uptime,
    }
}

fn cpu_usage(previous: &RawSample, current: &RawSample) -> Option<CpuUsage> {
    let delta = current.cpu_total.checked_delta(&previous.cpu_total)?;
    let total = delta.total();
    if total == 0 {
        return None;
    }
    let earlier: HashMap<&str, &CpuTimes> =
        previous.cpus.iter().map(|(label, times)| (label.as_str(), times)).collect();
    let per_core = current
        .cpus
        .iter()
        .map(|(label, times)| {
            earlier
                .get(label.as_str())
                .and_then(|was| times.checked_delta(was))
                .map(|d| percent(d.total() - d.idle_including_iowait(), d.total()))
                .unwrap_or(0.0)
        })
        .collect();

    Some(CpuUsage {
        busy: percent(total - delta.idle_including_iowait(), total),
        user: percent(
            delta.user.saturating_sub(delta.guest) + delta.nice.saturating_sub(delta.guest_nice),
            total,
        ),
        system: percent(delta.system + delta.irq + delta.softirq, total),
        iowait: percent(delta.iowait, total),
        steal: percent(delta.steal, total),
        per_core,
    })
}

fn percent(part: u64, whole: u64) -> f32 {
    if whole == 0 {
        0.0
    } else {
        (part as f64 / whole as f64 * 100.0) as f32
    }
}

fn rate(now: u64, before: Option<u64>, elapsed: Option<f64>, scale: u64) -> f64 {
    match (before, elapsed) {
        (Some(was), Some(seconds)) => {
            now.checked_sub(was).map(|d| (d * scale) as f64 / seconds).unwrap_or(0.0)
        }
        _ => 0.0,
    }
}

fn memory_total_bytes(sample: &RawSample) -> u64 {
    meminfo_bytes(sample, "MemTotal")
}

fn meminfo_bytes(sample: &RawSample, key: &str) -> u64 {
    sample.meminfo_kb.get(key).copied().unwrap_or(0) * 1024
}

fn memory_usage(sample: &RawSample, warnings: &mut Vec<String>) -> MemoryUsage {
    let total = meminfo_bytes(sample, "MemTotal");
    let buffers = meminfo_bytes(sample, "Buffers");
    let shmem = meminfo_bytes(sample, "Shmem");
    let cache = meminfo_bytes(sample, "Cached") + meminfo_bytes(sample, "SReclaimable");
    let cache = cache.saturating_sub(shmem);

    // Deliberately `free --available`'s "used", not classic `free`'s: it is the one that predicts an OOM.
    let (available, estimated) = match sample.meminfo_kb.get("MemAvailable") {
        Some(value) => (value * 1024, false),
        None => {
            warnings.push(
                "this kernel does not report MemAvailable, so memory used is an estimate".into(),
            );
            (meminfo_bytes(sample, "MemFree") + buffers + cache, true)
        }
    };

    MemoryUsage {
        total_bytes: total,
        used_bytes: total.saturating_sub(available),
        available_bytes: available,
        buffers_bytes: buffers,
        cache_bytes: cache,
        estimated,
    }
}

fn swap_usage(sample: &RawSample) -> Option<SwapUsage> {
    let total = meminfo_bytes(sample, "SwapTotal");
    if total == 0 {
        return None;
    }
    let free = meminfo_bytes(sample, "SwapFree");
    let cached = meminfo_bytes(sample, "SwapCached");
    Some(SwapUsage { total_bytes: total, used_bytes: total.saturating_sub(free + cached) })
}

fn filesystems(sample: &RawSample) -> Vec<Filesystem> {
    let types: HashMap<&str, &str> =
        sample.mounts.iter().map(|(mount, fs, _)| (mount.as_str(), fs.as_str())).collect();

    let mut seen_volumes = Vec::new();
    let mut out = Vec::new();
    for fs in &sample.filesystems {
        let fs_type = types.get(fs.mount.as_str()).copied().unwrap_or("");
        if fs.total_kb == 0 || FS_TYPES_WITHOUT_A_USAGE_BAR.contains(&fs_type) {
            continue;
        }
        let bind_mounts_share_this = (fs.device.clone(), fs.total_kb, fs.used_kb);
        if seen_volumes.contains(&bind_mounts_share_this) {
            continue;
        }
        seen_volumes.push(bind_mounts_share_this);

        let used = fs.used_kb * 1024;
        let available = fs.avail_kb * 1024;
        out.push(Filesystem {
            device: fs.device.clone(),
            mount: fs.mount.clone(),
            fs_type: fs_type.to_string(),
            total_bytes: fs.total_kb * 1024,
            used_bytes: used,
            available_bytes: available,
            used_percent: percent(used, used + available),
        });
    }
    out
}

fn network(
    previous: Option<&RawSample>,
    current: &RawSample,
    elapsed: Option<f64>,
) -> Vec<NetInterface> {
    let earlier: HashMap<&str, (u64, u64)> = previous
        .map(|prev| prev.net_rx_tx_bytes.iter().map(|(n, rx, tx)| (n.as_str(), (*rx, *tx))).collect())
        .unwrap_or_default();

    current
        .net_rx_tx_bytes
        .iter()
        .filter(|(name, _, _)| name != "lo")
        .map(|(name, rx, tx)| {
            let before = earlier.get(name.as_str());
            NetInterface {
                name: name.clone(),
                rx_bytes_per_sec: rate(*rx, before.map(|b| b.0), elapsed, 1),
                tx_bytes_per_sec: rate(*tx, before.map(|b| b.1), elapsed, 1),
                rx_total: *rx,
                tx_total: *tx,
            }
        })
        .collect()
}

fn disk_io(previous: Option<&RawSample>, current: &RawSample, elapsed: Option<f64>) -> Vec<DiskIo> {
    let earlier: HashMap<&str, (u64, u64)> = previous
        .map(|prev| prev.disk_sectors_read_written.iter().map(|(n, r, w)| (n.as_str(), (*r, *w))).collect())
        .unwrap_or_default();

    current
        .disk_sectors_read_written
        .iter()
        .filter(|(name, _, _)| current.block_devices.iter().any(|dev| dev == name))
        .filter(|(name, _, _)| !name.starts_with("loop") && !name.starts_with("ram"))
        .map(|(name, reads, writes)| {
            let before = earlier.get(name.as_str());
            DiskIo {
                device: name.clone(),
                read_bytes_per_sec: rate(*reads, before.map(|b| b.0), elapsed, DISKSTATS_SECTOR_BYTES),
                write_bytes_per_sec: rate(*writes, before.map(|b| b.1), elapsed, DISKSTATS_SECTOR_BYTES),
            }
        })
        .collect()
}

fn socket_rates(
    previous: Option<&RawSample>,
    current: &RawSample,
    elapsed: Option<f64>,
) -> HashMap<u64, (f64, f64)> {
    let Some(seconds) = elapsed else { return HashMap::new() };
    let earlier: HashMap<u64, (u64, u64)> = previous
        .map(|prev| {
            prev.sockets.iter().map(|s| (s.inode, (s.bytes_received, s.bytes_sent))).collect()
        })
        .unwrap_or_default();

    current
        .sockets
        .iter()
        .filter_map(|socket| {
            let (was_rx, was_tx) = earlier.get(&socket.inode)?;
            let rx = socket.bytes_received.checked_sub(*was_rx)?;
            let tx = socket.bytes_sent.checked_sub(*was_tx)?;
            Some((socket.inode, (rx as f64 / seconds, tx as f64 / seconds)))
        })
        .collect()
}

fn connections(current: &RawSample, rates: &HashMap<u64, (f64, f64)>) -> Vec<Connection> {
    current
        .sockets
        .iter()
        .map(|socket| {
            let rate = rates.get(&socket.inode);
            Connection {
                protocol: socket.protocol.clone(),
                state: socket.state.clone(),
                local: socket.local.clone(),
                peer: socket.peer.clone(),
                peer_scope: peer_scope(&socket.peer),
                pid: socket.pid,
                process: socket.process.clone(),
                uid: socket.uid,
                rx_bytes_per_sec: rate.map(|(rx, _)| *rx),
                tx_bytes_per_sec: rate.map(|(_, tx)| *tx),
            }
        })
        .collect()
}

fn per_process_network(
    current: &RawSample,
    rates: &HashMap<u64, (f64, f64)>,
) -> HashMap<u32, (f64, f64)> {
    let mut totals: HashMap<u32, (f64, f64)> = HashMap::new();
    for socket in &current.sockets {
        let (Some(pid), Some((rx, tx))) = (socket.pid, rates.get(&socket.inode)) else { continue };
        let entry = totals.entry(pid).or_insert((0.0, 0.0));
        entry.0 += rx;
        entry.1 += tx;
    }
    totals
}

fn peer_scope(endpoint: &str) -> PeerScope {
    let (host, _) = split_address(endpoint);
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if host.is_empty() || host == "*" || host == "0.0.0.0" || host == "::" {
        return PeerScope::Unspecified;
    }
    let ipv4_in_ipv6_notation = host.rsplit_once("::ffff:").map(|(_, v4)| v4);
    let host = ipv4_in_ipv6_notation.unwrap_or(host);

    let octets: Vec<u8> = host.split('.').filter_map(|part| part.parse().ok()).collect();
    if octets.len() == 4 {
        return match (octets[0], octets[1]) {
            (127, _) => PeerScope::Loopback,
            (10, _) | (192, 168) | (169, 254) => PeerScope::Private,
            (172, 16..=31) => PeerScope::Private,
            // Carrier-grade NAT: the far end is still the provider's network.
            (100, 64..=127) => PeerScope::Private,
            _ => PeerScope::Public,
        };
    }

    let host = host.to_ascii_lowercase();
    if host == "::1" {
        return PeerScope::Loopback;
    }
    let first_group = host.split(':').next().unwrap_or("");
    if is_ipv6_unique_local(first_group) || is_ipv6_link_local(first_group) {
        PeerScope::Private
    } else {
        PeerScope::Public
    }
}

fn is_ipv6_unique_local(first_group: &str) -> bool {
    first_group.starts_with("fc") || first_group.starts_with("fd")
}

fn is_ipv6_link_local(first_group: &str) -> bool {
    matches!(u16::from_str_radix(first_group, 16), Ok(group) if (0xfe80..=0xfebf).contains(&group))
}

fn processes(
    previous: Option<&RawSample>,
    current: &RawSample,
    total_memory: u64,
    network: &HashMap<u32, (f64, f64)>,
) -> Vec<Process> {
    let ticks_by_pid_and_starttime: HashMap<(u32, u64), u64> = previous
        .map(|prev| prev.procs.iter().map(|p| ((p.pid, p.starttime), p.cpu_ticks())).collect())
        .unwrap_or_default();

    let aggregate_ticks_across_all_cores = previous
        .and_then(|prev| current.cpu_total.checked_delta(&prev.cpu_total))
        .map(|delta| delta.total())
        .filter(|total| *total > 0);
    let htop_per_core_scale = current.cpus.len().max(1) as f64;

    current
        .procs
        .iter()
        .map(|proc| {
            let ps = current.ps_user_and_command.get(&proc.pid);
            let exe = current.exes.get(&proc.pid);
            let cpu_percent = aggregate_ticks_across_all_cores.and_then(|aggregate_ticks| {
                let was = ticks_by_pid_and_starttime.get(&(proc.pid, proc.starttime))?;
                let ticks = proc.cpu_ticks().checked_sub(*was)?;
                Some((ticks as f64 / aggregate_ticks as f64 * 100.0 * htop_per_core_scale) as f32)
            });
            let memory_bytes = proc.rss_pages * current.pagesize;

            Process {
                pid: proc.pid,
                ppid: proc.ppid,
                user: ps.map(|(user, _)| user.clone()).unwrap_or_default(),
                name: proc.comm.clone(),
                command: ps
                    .map(|(_, args)| args.clone())
                    .filter(|args| !args.is_empty())
                    .unwrap_or_else(|| proc.comm.clone()),
                state: proc.state.clone(),
                threads: proc.threads,
                cpu_percent,
                memory_bytes,
                memory_percent: percent(memory_bytes, total_memory),
                started_at: current
                    .btime
                    .filter(|_| current.clk_tck > 0)
                    .map(|btime| btime + (proc.starttime / current.clk_tck) as i64),
                start_ticks: proc.starttime,
                net_rx_bytes_per_sec: network.get(&proc.pid).map(|(rx, _)| *rx),
                net_tx_bytes_per_sec: network.get(&proc.pid).map(|(_, tx)| *tx),
                exe_path: exe.map(|info| info.path.clone()),
                exe_deleted: exe.is_some_and(|info| info.deleted),
                exe_suspicious: exe
                    .is_some_and(|info| WORLD_WRITABLE_DIRS.iter().any(|dir| info.path.starts_with(dir))),
            }
        })
        .collect()
}

fn collect_warnings(sample: &RawSample, warnings: &mut Vec<String>) {
    if let Some(options) = sample
        .mounts
        .iter()
        .find(|(mount, fs, _)| mount == "/proc" || fs == "proc")
        .map(|(_, _, options)| options)
    {
        if options.contains("hidepid=2") || options.contains("hidepid=invisible") {
            warnings.push(
                "this host hides other users' processes (hidepid), so the list is only yours".into(),
            );
        }
    }

    if sample.ps_user_and_command.is_empty() && !sample.procs.is_empty() {
        warnings
            .push("`ps` is unavailable here, so command lines fall back to process names".into());
    }

    let host_memory = memory_total_bytes(sample);
    let limit = sample
        .cgroup
        .get("mem_max")
        .or_else(|| sample.cgroup.get("mem_limit_v1"))
        .and_then(|value| value.trim().parse::<u64>().ok());
    if let Some(limit) = limit {
        if limit > 0 && host_memory > 0 && limit < host_memory {
            warnings.push(format!(
                "this looks like a container limited to {} MiB; the figures below are the host's",
                limit / 1024 / 1024
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ssh::monitor::fixtures::sample;
    use crate::ssh::monitor::raw::{parse_df, RawFs};

    #[test]
    fn df_percentage_leaves_out_root_reserved_blocks_like_df_itself() {
        let text = "Filesystem 1024-blocks Used Available Capacity Mounted on\n\
                    /dev/sda1 100 40 55 42% /mnt/my disk\n";
        let parsed = parse_df(text);
        assert_eq!(parsed[0].mount, "/mnt/my disk");

        let mut sample = sample(0, 0.0, 0);
        sample.filesystems = parsed;
        sample.mounts = vec![("/mnt/my disk".into(), "ext4".into(), "rw".into())];
        let out = filesystems(&sample);
        assert_eq!(out.len(), 1);
        assert_eq!(out[0].used_percent.round(), 42.0);
    }

    #[test]
    fn pseudo_filesystems_and_bind_mounts_are_dropped() {
        let mut sample = sample(0, 0.0, 0);
        sample.filesystems = vec![
            RawFs { device: "/dev/sda1".into(), total_kb: 100, used_kb: 40, avail_kb: 55, mount: "/".into() },
            RawFs { device: "/dev/sda1".into(), total_kb: 100, used_kb: 40, avail_kb: 55, mount: "/bind".into() },
            RawFs { device: "/dev/loop0".into(), total_kb: 50, used_kb: 50, avail_kb: 0, mount: "/snap/core".into() },
        ];
        sample.mounts = vec![
            ("/".into(), "ext4".into(), "rw".into()),
            ("/bind".into(), "ext4".into(), "rw".into()),
            ("/snap/core".into(), "squashfs".into(), "ro".into()),
        ];
        let out = filesystems(&sample);
        assert_eq!(out.iter().map(|fs| fs.mount.as_str()).collect::<Vec<_>>(), vec!["/"]);
    }

    #[test]
    fn cpu_and_process_percentages_are_measured_against_the_aggregate() {
        let first = sample(0, 100.0, 0);
        let second = sample(100, 102.0, 100);

        let snapshot = diff(Some(&first), &second);
        let cpu = snapshot.cpu.expect("a second sample yields real percentages");
        assert_eq!(cpu.busy.round(), 50.0);
        assert_eq!(cpu.per_core.len(), 2);
        assert!(!snapshot.measuring);

        let busy = snapshot.processes.iter().find(|p| p.pid == 42).unwrap();
        assert_eq!(busy.cpu_percent.map(f32::round), Some(100.0));
        assert_eq!(busy.memory_bytes, 2000 * 4096);
        assert_eq!(busy.started_at, Some(1_700_000_009));
    }

    #[test]
    fn the_first_sample_reports_no_rates_rather_than_zeroes() {
        let snapshot = diff(None, &sample(100, 100.0, 100));
        assert!(snapshot.measuring);
        assert!(snapshot.cpu.is_none());
        assert!(snapshot.processes.iter().all(|p| p.cpu_percent.is_none()));
    }

    #[test]
    fn a_counter_going_backwards_discards_the_rate_instead_of_reporting_zero() {
        let before = sample(500, 900.0, 500);
        let after = sample(10, 20.0, 10);
        let snapshot = diff(Some(&before), &after);
        assert!(snapshot.cpu.is_none(), "a negative delta must not read as 0% busy");
        assert!(snapshot.measuring);
    }

    #[test]
    fn pid_reuse_does_not_produce_a_spike() {
        let before = sample(0, 100.0, 5_000);
        let mut after = sample(100, 102.0, 10);
        after.procs[1].starttime = 999_999;
        let snapshot = diff(Some(&before), &after);
        let recycled = snapshot.processes.iter().find(|p| p.pid == 42).unwrap();
        assert!(recycled.cpu_percent.is_none(), "a reused pid must not diff against the dead one");
    }

    #[test]
    fn a_kernel_without_mem_available_says_so_instead_of_reporting_a_full_host() {
        let mut sample = sample(0, 0.0, 0);
        sample.meminfo_kb = [
            ("MemTotal".to_string(), 1000),
            ("MemFree".to_string(), 400),
            ("Cached".to_string(), 200),
        ]
        .into_iter()
        .collect();

        let snapshot = diff(None, &sample);
        assert!(snapshot.memory.estimated);
        assert_eq!(snapshot.memory.available_bytes, 600 * 1024);
        assert!(snapshot.warnings.iter().any(|w| w.contains("MemAvailable")), "{:?}", snapshot.warnings);
    }

    #[test]
    fn a_cgroup_limit_below_the_host_total_is_flagged() {
        let mut sample = sample(0, 0.0, 0);
        sample.cgroup = [("mem_max".to_string(), (64 * 1024 * 1024).to_string())].into_iter().collect();
        let snapshot = diff(None, &sample);
        assert!(snapshot.warnings.iter().any(|w| w.contains("container")), "{:?}", snapshot.warnings);
    }

    #[test]
    fn hidepid_is_reported_from_the_mount_options_already_collected() {
        let mut sample = sample(0, 0.0, 0);
        sample.mounts = vec![("/proc".into(), "proc".into(), "rw,hidepid=2".into())];
        let snapshot = diff(None, &sample);
        assert!(snapshot.warnings.iter().any(|w| w.contains("hidepid")), "{:?}", snapshot.warnings);
    }

    #[test]
    fn peers_are_sorted_into_loopback_private_and_public() {
        for address in ["127.0.0.1:22", "[::1]:443"] {
            assert_eq!(peer_scope(address), PeerScope::Loopback, "{address}");
        }
        for address in [
            "10.1.2.3:80",
            "192.168.0.5:443",
            "172.16.0.1:22",
            "172.31.255.254:22",
            "169.254.1.1:80",
            "100.64.0.1:443",
            "[fd00::1]:8080",
            "[fe80::1]:80",
        ] {
            assert_eq!(peer_scope(address), PeerScope::Private, "{address}");
        }
        for address in ["8.8.8.8:53", "45.33.32.156:4444", "172.32.0.1:80", "[2606:4700::1111]:443"] {
            assert_eq!(peer_scope(address), PeerScope::Public, "{address}");
        }
        assert_eq!(peer_scope("[::ffff:10.0.0.1]:80"), PeerScope::Private);
        assert_eq!(peer_scope("[::ffff:8.8.8.8]:80"), PeerScope::Public);
        for address in ["*:*", "0.0.0.0:*", "[::]:*"] {
            assert_eq!(peer_scope(address), PeerScope::Unspecified, "{address}");
        }
    }

    #[test]
    fn only_whole_block_devices_get_an_io_row() {
        let mut before = sample(0, 100.0, 0);
        let mut after = sample(0, 102.0, 0);
        for (sample, reads) in [(&mut before, 0u64), (&mut after, 4096u64)] {
            sample.disk_sectors_read_written = vec![
                ("sda".into(), reads, 0),
                ("sda1".into(), reads, 0),
                ("loop0".into(), reads, 0),
            ];
            sample.block_devices = vec!["sda".into(), "loop0".into()];
        }
        let disks = disk_io(Some(&before), &after, Some(2.0));
        assert_eq!(disks.len(), 1);
        assert_eq!(disks[0].device, "sda");
        assert_eq!(disks[0].read_bytes_per_sec, 4096.0 * 512.0 / 2.0);
    }
}
