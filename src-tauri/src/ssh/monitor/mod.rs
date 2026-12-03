mod ports;
mod raw;
mod snapshot;

pub use ports::{parse_netstat, parse_ss, ListeningSocket};
pub use raw::{starttime_of, RawSample};
pub use snapshot::{diff, Snapshot};

use raw::{
    parse_df, parse_diskstats, parse_exes, parse_key_values, parse_loadavg, parse_meminfo, parse_mounts,
    parse_netdev, parse_procs, parse_ps, parse_pressure, parse_sockets, parse_stat,
};

use super::client::SshHandle;
use super::collector::{self, Incomplete, Sections};
use super::SshError;

const COLLECT_SCRIPT: &str = include_str!("../monitor.sh");

const FALLBACK_USER_HZ: u64 = 100;
// Only a fallback: on 64K-page arm64 and ppc64le hosts it would read RSS 16x low.
const FALLBACK_PAGE_SIZE: u64 = 4096;

pub async fn collect(ssh: &SshHandle) -> Result<RawSample, SshError> {
    let stdout = collector::run_script(ssh, COLLECT_SCRIPT).await?;
    parse(&stdout).map_err(SshError::Collector)
}

fn parse(stdout: &str) -> Result<RawSample, String> {
    let sections = Sections::parse(stdout);
    sections.complete().map_err(|incomplete| match incomplete {
        Incomplete::Empty => {
            "the host produced no monitor output; its login shell may run a forced command".to_string()
        }
        Incomplete::Truncated => "the monitor sample was cut short before it finished".to_string(),
    })?;

    let uname: Vec<&str> = sections.get("uname").split_whitespace().collect();
    let os = uname.first().copied().unwrap_or_default().to_string();
    if !os.eq_ignore_ascii_case("Linux") {
        return Err(format!(
            "the process monitor reads Linux /proc, and this host reports {}",
            if os.is_empty() { "an unknown system" } else { os.as_str() }
        ));
    }

    let conf = parse_key_values(sections.get("conf"));
    let (cpu_total, cpus, btime) = parse_stat(sections.get("stat"));

    Ok(RawSample {
        os,
        kernel: uname.get(1).copied().unwrap_or_default().to_string(),
        arch: uname.get(2).copied().unwrap_or_default().to_string(),
        clk_tck: conf.get("clk_tck").and_then(|v| v.parse().ok()).unwrap_or(FALLBACK_USER_HZ),
        pagesize: conf.get("pagesize").and_then(|v| v.parse().ok()).unwrap_or(FALLBACK_PAGE_SIZE),
        remote_now: conf.get("now").and_then(|v| v.parse().ok()).unwrap_or(0),
        cpu_total,
        cpus,
        btime,
        uptime: sections.get("uptime")
            .split_whitespace()
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0),
        net_rx_tx_bytes: parse_netdev(sections.get("netdev")),
        disk_sectors_read_written: parse_diskstats(sections.get("diskstats")),
        procs: parse_procs(sections.get("procs")),
        ps_user_and_command: parse_ps(sections.get("ps")),
        meminfo_kb: parse_meminfo(sections.get("meminfo")),
        load: parse_loadavg(sections.get("loadavg")),
        cpu_model: sections.get("cpuinfo")
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(str::to_string),
        pressure: parse_pressure(sections.get("pressure")),
        filesystems: parse_df(sections.get("df")),
        mounts: parse_mounts(sections.get("mounts")),
        cgroup: parse_key_values(sections.get("cgroup")),
        block_devices: sections.get("blockdevs").split_whitespace().map(str::to_string).collect(),
        sockets: parse_sockets(sections.get("sockets")),
        exes: parse_exes(sections.get("exe")),
    })
}

pub const PRIVILEGED_COMMAND: &str =
    "echo @@sockets; ss -H -tunaep -i state connected 2>/dev/null; \
     echo @@exe; ls -l /proc/[0-9]*/exe 2>/dev/null; echo @@end";

pub fn merge_privileged(sample: &mut RawSample, stdout: &str) -> bool {
    let sections = Sections::parse(stdout);
    if sections.complete().is_err() {
        return false;
    }
    if let Some(text) = sections.opt("sockets") {
        sample.sockets = parse_sockets(text);
    }
    if let Some(text) = sections.opt("exe") {
        sample.exes = parse_exes(text);
    }
    true
}

#[cfg(test)]
mod fixtures {
    use super::raw::{parse_procs, CpuTimes, RawSample};

    pub(super) const PROCS_WITH_A_PAREN_AND_A_SPACE_IN_COMM: &str = "1 S 0 100 50 1 500 1000 systemd\n\
                         42 R 1 200 100 4 900 2000 my_)_app\n";

    fn half_busy_core_times(busy_ticks: u64) -> CpuTimes {
        CpuTimes { user: busy_ticks / 2, idle: 500 + busy_ticks / 2, ..Default::default() }
    }

    pub(super) fn sample(busy_ticks: u64, uptime: f64, proc_ticks: u64) -> RawSample {
        let idle_advancing_with_busy = 1000 + busy_ticks;
        RawSample {
            os: "Linux".into(),
            clk_tck: 100,
            pagesize: 4096,
            uptime,
            btime: Some(1_700_000_000),
            cpu_total: CpuTimes { user: busy_ticks, idle: idle_advancing_with_busy, ..Default::default() },
            cpus: vec![
                ("cpu0".into(), half_busy_core_times(busy_ticks)),
                ("cpu1".into(), half_busy_core_times(busy_ticks)),
            ],
            procs: {
                let mut procs = parse_procs(PROCS_WITH_A_PAREN_AND_A_SPACE_IN_COMM);
                procs[1].utime = proc_ticks;
                procs
            },
            meminfo_kb: [("MemTotal".to_string(), 1024 * 1024), ("MemAvailable".to_string(), 512 * 1024)]
                .into_iter()
                .collect(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::fixtures::sample;
    use super::snapshot::PeerScope;
    use super::*;
    use crate::ssh::collector::assert_login_shell_safe;

    #[test]
    fn a_sample_without_the_sentinel_is_refused() {
        assert!(parse("@@uname\nLinux 6.1.0 x86_64\n@@stat\ncpu 1 0 0 1\n").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn refuses_a_non_linux_host_rather_than_guessing() {
        let error = parse("@@uname\nDarwin 23.0.0 arm64\n@@end\n").unwrap_err();
        assert!(error.contains("Darwin"), "{error}");
    }

    #[test]
    fn a_real_pair_of_samples_with_yes_running_reproduces_what_the_host_was_doing() {
        let first = parse(include_str!("../testdata/sample1.txt")).expect("sample 1 parses");
        let second = parse(include_str!("../testdata/sample2.txt")).expect("sample 2 parses");

        assert_eq!(first.clk_tck, 100);
        assert_eq!(first.pagesize, 4096);
        assert!(first.cpu_model.as_deref().unwrap_or("").contains("Intel"), "{:?}", first.cpu_model);

        let snapshot = diff(Some(&first), &second);
        assert!(!snapshot.measuring);
        assert_eq!(snapshot.host.cores, 24);

        let cpu = snapshot.cpu.expect("two samples give a real percentage");
        assert_eq!(cpu.per_core.len(), 24);
        let one_of_24_cores_pinned = 4.0..12.0;
        assert!(one_of_24_cores_pinned.contains(&cpu.busy), "machine busy was {}", cpu.busy);

        let busy = snapshot.processes.iter().find(|p| p.name == "yes").expect("the load process");
        let percent = busy.cpu_percent.expect("a diffed process has a percentage");
        let one_saturated_core = 95.0..105.0;
        assert!(one_saturated_core.contains(&percent), "yes read {percent}%");
        let rss_pages_recorded_for_yes = 465;
        assert_eq!(busy.memory_bytes, rss_pages_recorded_for_yes * 4096);
        assert!(!busy.user.is_empty());
        assert_eq!(busy.command, "yes");
        assert!(busy.started_at.is_some());

        assert!(!snapshot.filesystems.is_empty());
        assert!(snapshot.filesystems.iter().all(|fs| fs.fs_type != "tmpfs"), "{:?}", snapshot.filesystems);
        assert!(snapshot.disks.iter().all(|disk| !disk.device.starts_with("loop")));

        assert!(snapshot.memory.total_bytes > 0 && !snapshot.memory.estimated);
        assert!(snapshot.memory.used_bytes < snapshot.memory.total_bytes);
        assert!(snapshot.warnings.is_empty(), "{:?}", snapshot.warnings);
    }

    #[test]
    fn the_real_pair_attributes_its_throttled_transfer_and_flags_its_deleted_binary() {
        let first = parse(include_str!("../testdata/sample1.txt")).expect("sample 1 parses");
        let second = parse(include_str!("../testdata/sample2.txt")).expect("sample 2 parses");
        let snapshot = diff(Some(&first), &second);

        // Throttled to 64 KiB per 62.5 ms (1.024 MB/s), predicted before the capture.
        let throttled_rate = 900_000.0..1_200_000.0;
        let sender = snapshot
            .processes
            .iter()
            .find(|p| p.net_tx_bytes_per_sec.is_some_and(|tx| tx > 1000.0))
            .expect("the transferring process");
        let tx = sender.net_tx_bytes_per_sec.unwrap();
        assert!(throttled_rate.contains(&tx), "sender read {tx} B/s");
        assert_eq!(sender.name, "perl");

        let receiver = snapshot
            .processes
            .iter()
            .find(|p| p.net_rx_bytes_per_sec.is_some_and(|rx| rx > 1000.0))
            .expect("the receiving process");
        assert!(receiver.pid != sender.pid);

        assert_eq!(snapshot.connections.len(), 2);
        assert!(snapshot.connections.iter().all(|c| c.peer_scope == PeerScope::Loopback));
        assert!(snapshot.connections.iter().all(|c| c.process.as_deref() == Some("perl")));
        assert_eq!(snapshot.unattributed_connections, 0);

        let dropper = snapshot
            .processes
            .iter()
            .find(|p| p.name == "pretend-dropper")
            .expect("the self-deleting process");
        assert_eq!(dropper.exe_path.as_deref(), Some("/tmp/pretend-dropper"));
        assert!(dropper.exe_deleted, "an unlinked binary must be flagged");
        assert!(dropper.exe_suspicious, "/tmp is world-writable");

        let ordinary = snapshot.processes.iter().find(|p| p.name == "yes").expect("the load process");
        assert!(!ordinary.exe_deleted && !ordinary.exe_suspicious, "{:?}", ordinary.exe_path);
    }

    #[test]
    fn an_elevated_rerun_replaces_the_unprivileged_lookups_unless_cut_short() {
        let mut sample = sample(0, 0.0, 0);
        sample.sockets = parse_sockets(
            "tcp ESTAB 0 0 10.0.0.5:22 10.0.0.9:51000 uid:0 ino:11 sk:1 <->\n",
        );
        sample.exes = HashMap::new();
        assert_eq!(sample.sockets[0].process, None);

        let elevated_with_owner_and_exe_links = "@@sockets\n\
                        tcp ESTAB 0 0 10.0.0.5:22 10.0.0.9:51000 users:((\"sshd\",pid=800,fd=4)) uid:0 ino:11 sk:1 <->\n\
                        @@exe\n\
                        lrwxrwxrwx 1 root root 0 Sep  5 16:53 /proc/800/exe -> /usr/sbin/sshd\n\
                        @@end\n";
        assert!(merge_privileged(&mut sample, elevated_with_owner_and_exe_links));
        assert_eq!(sample.sockets[0].process.as_deref(), Some("sshd"));
        assert_eq!(sample.sockets[0].pid, Some(800));
        assert_eq!(sample.exes[&800].path, "/usr/sbin/sshd");

        let mut untouched = sample.clone();
        let cut_short = "@@sockets\ntcp ESTAB 0 0 x y ino:99 <->\n";
        assert!(!merge_privileged(&mut untouched, cut_short));
        assert_eq!(untouched.sockets[0].inode, 11);
    }

    #[test]
    fn the_privileged_fragment_survives_fish_and_csh() {
        assert_login_shell_safe(PRIVILEGED_COMMAND);
    }
}
