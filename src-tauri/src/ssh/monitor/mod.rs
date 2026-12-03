// Remote host monitoring: one exec round trip per poll, deltas computed here.
//
// Everything that matters in a task manager -- CPU%, network and disk throughput
// -- is a *counter delta*, unreadable from a single sample. (`ps pcpu` is a
// process-lifetime average, not current load.) So `collect` takes a raw sample
// and `diff` turns two consecutive ones into the `Snapshot` the panel renders.
//
// The parsers here carry the whole risk of the feature: nearly every way to get
// /proc wrong yields a plausible number rather than an error, which is why they
// are pure functions with tests rather than something eyeballed in the UI.
//
// Layout: `raw.rs` holds the sample types and their /proc parsers, `snapshot.rs`
// the rendered types and `diff`, `ports.rs` the on-demand listening-socket view.
// This file is the collection itself and the privileged overlay.

mod ports;
mod raw;
mod snapshot;

// Only what the rest of the crate names; the other public types are reachable as
// fields of these.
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

// See `ssh/collector.rs` for how it is sent and why its exit status is ignored.
const COLLECT_SCRIPT: &str = include_str!("../monitor.sh");

// ---------------------------------------------------------------- collection

pub async fn collect(ssh: &SshHandle) -> Result<RawSample, SshError> {
    // Not checking the exit status, as with every collector: `cat /proc/[0-9]*/stat`
    // exits nonzero whenever any process ended mid-read, which is most polls on a
    // busy host. Same reasoning as `sftp_dir_sizes` keying on stdout, not status.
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
        // USER_HZ is 100 on every mainstream architecture regardless of CONFIG_HZ.
        clk_tck: conf.get("clk_tck").and_then(|v| v.parse().ok()).unwrap_or(100),
        // 65536 on 64K-page arm64 and ppc64le, so hardcoding 4096 would be a
        // silent 16x error on RSS for those hosts.
        pagesize: conf.get("pagesize").and_then(|v| v.parse().ok()).unwrap_or(4096),
        remote_now: conf.get("now").and_then(|v| v.parse().ok()).unwrap_or(0),
        cpu_total,
        cpus,
        btime,
        uptime: sections.get("uptime")
            .split_whitespace()
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0.0),
        net: parse_netdev(sections.get("netdev")),
        disks: parse_diskstats(sections.get("diskstats")),
        procs: parse_procs(sections.get("procs")),
        ps: parse_ps(sections.get("ps")),
        mem: parse_meminfo(sections.get("meminfo")),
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

/// The two lookups that need root for anything the login user does not own, as one
/// command line.
///
/// Deliberately free of backslashes, `!` and newlines: it reaches the remote host
/// as a single-quoted word on a `sudo sh -c` command line, and single quotes hold
/// under fish and csh only for content like this. (The unprivileged sample avoids
/// the whole question by going in on stdin, but stdin is spoken for here — it
/// carries the sudo password.)
/// Each lookup discards its own stderr, matching `monitor.sh`: `ls` reports every
/// link it cannot read, which even under sudo is normal noise on some hosts, and it
/// would otherwise be the "reason" reported for a run that actually succeeded.
pub const PRIVILEGED_COMMAND: &str =
    "echo @@sockets; ss -H -tunaep -i state connected 2>/dev/null; \
     echo @@exe; ls -l /proc/[0-9]*/exe 2>/dev/null; echo @@end";

/// Overlays an elevated re-run of the privileged lookups onto an unprivileged
/// sample. Returns false if the output was cut short, in which case the caller keeps
/// the unprivileged data rather than showing a half-populated connection list.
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

// Shared by the tests of every file in this module.
#[cfg(test)]
mod fixtures {
    use super::raw::{parse_procs, CpuTimes, RawSample};

    // One stat line per real /proc/pid/stat shape, including the trap: comm holds
    // both a space (substituted by the collector) and a closing paren.
    pub(super) const PROCS: &str = "1 S 0 100 50 1 500 1000 systemd\n\
                         42 R 1 200 100 4 900 2000 my_)_app\n";

    fn core_times(stat_user: u64) -> CpuTimes {
        CpuTimes { user: stat_user / 2, idle: 500 + stat_user / 2, ..Default::default() }
    }

    pub(super) fn sample(stat_user: u64, uptime: f64, proc_ticks: u64) -> RawSample {
        RawSample {
            os: "Linux".into(),
            clk_tck: 100,
            pagesize: 4096,
            uptime,
            btime: Some(1_700_000_000),
            // Idle advances in step with busy time, so `stat_user` ticks of work
            // between two samples means `2 * stat_user` aggregate ticks passed --
            // i.e. the machine was half busy, across two cores.
            cpu_total: CpuTimes { user: stat_user, idle: 1000 + stat_user, ..Default::default() },
            cpus: vec![
                ("cpu0".into(), core_times(stat_user)),
                ("cpu1".into(), core_times(stat_user)),
            ],
            procs: {
                let mut procs = parse_procs(PROCS);
                procs[1].utime = proc_ticks;
                procs
            },
            mem: [("MemTotal".to_string(), 1024 * 1024), ("MemAvailable".to_string(), 512 * 1024)]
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
        // A sample cut short mid-flight must be refused, not half-parsed: the exit
        // status cannot be trusted, so the sentinel is the only completeness proof.
        assert!(parse("@@uname\nLinux 6.1.0 x86_64\n@@stat\ncpu 1 0 0 1\n").is_err());
        assert!(parse("").is_err());
    }

    #[test]
    fn refuses_a_non_linux_host_rather_than_guessing() {
        let error = parse("@@uname\nDarwin 23.0.0 arm64\n@@end\n").unwrap_err();
        assert!(error.contains("Darwin"), "{error}");
    }

    // Two consecutive real samples, collected by monitor.sh itself against a live
    // Linux kernel with `yes > /dev/null` running throughout, then trimmed to
    // fifteen processes. The synthetic tests above prove the arithmetic; this one
    // proves the arithmetic is being fed what the kernel actually prints -- which
    // is where every silent wrong number in this file would come from.
    #[test]
    fn a_real_pair_of_samples_reproduces_what_the_host_was_doing() {
        let first = parse(include_str!("../testdata/sample1.txt")).expect("sample 1 parses");
        let second = parse(include_str!("../testdata/sample2.txt")).expect("sample 2 parses");

        assert_eq!(first.clk_tck, 100);
        assert_eq!(first.pagesize, 4096);
        assert!(first.cpu_model.as_deref().unwrap_or("").contains("Intel"), "{:?}", first.cpu_model);

        let snapshot = diff(Some(&first), &second);
        assert!(!snapshot.measuring);
        assert_eq!(snapshot.host.cores, 24);

        // One core of twenty-four pinned, so the machine reads a little over 1/24.
        let cpu = snapshot.cpu.expect("two samples give a real percentage");
        assert_eq!(cpu.per_core.len(), 24);
        assert!((4.0..12.0).contains(&cpu.busy), "machine busy was {}", cpu.busy);

        // `yes` burned 201 ticks across the 2.02s between samples. On htop's
        // per-core scale that is one saturated core, and it must land on 100 --
        // not 4 (divided by cores) and not 10000 (ticks mistaken for percent).
        let busy = snapshot.processes.iter().find(|p| p.name == "yes").expect("the load process");
        let percent = busy.cpu_percent.expect("a diffed process has a percentage");
        assert!((95.0..105.0).contains(&percent), "yes read {percent}%");
        // The fixture records 465 *pages* of RSS. Reading that as kB would give
        // 476 KB instead of 1.9 MB, and both look plausible on screen.
        assert_eq!(busy.memory_bytes, 465 * 4096);
        // The `ps` join supplied the owner and the command line.
        assert!(!busy.user.is_empty());
        assert_eq!(busy.command, "yes");
        assert!(busy.started_at.is_some());

        // The host mounts twenty tmpfs filesystems and a pile of loop devices;
        // none of them belongs on a disk-usage list.
        assert!(!snapshot.filesystems.is_empty());
        assert!(snapshot.filesystems.iter().all(|fs| fs.fs_type != "tmpfs"), "{:?}", snapshot.filesystems);
        assert!(snapshot.disks.iter().all(|disk| !disk.device.starts_with("loop")));

        assert!(snapshot.memory.total_bytes > 0 && !snapshot.memory.estimated);
        assert!(snapshot.memory.used_bytes < snapshot.memory.total_bytes);
        // Nothing about this host is degraded, so nothing should be claimed.
        assert!(snapshot.warnings.is_empty(), "{:?}", snapshot.warnings);
    }

    // The same real pair also carried a throttled TCP transfer and a process
    // running from a binary it had deleted -- the two things the network view
    // exists to find.
    #[test]
    fn the_real_pair_attributes_a_known_transfer_rate_to_the_right_process() {
        let first = parse(include_str!("../testdata/sample1.txt")).expect("sample 1 parses");
        let second = parse(include_str!("../testdata/sample2.txt")).expect("sample 2 parses");
        let snapshot = diff(Some(&first), &second);

        // The sender was throttled to 64 KiB every 62.5 ms, i.e. 1.024 MB/s, and
        // that figure was predicted before the capture rather than read off it.
        // Anything near 1 MB/s here means the socket inodes matched across the two
        // samples, the tcp_info counters were read from the right tokens, and the
        // per-socket deltas were summed onto the right pid.
        let sender = snapshot
            .processes
            .iter()
            .find(|p| p.net_tx_bytes_per_sec.is_some_and(|tx| tx > 1000.0))
            .expect("the transferring process");
        let tx = sender.net_tx_bytes_per_sec.unwrap();
        assert!((900_000.0..1_200_000.0).contains(&tx), "sender read {tx} B/s");
        assert_eq!(sender.name, "perl");

        // Its counterpart saw the same bytes arrive.
        let receiver = snapshot
            .processes
            .iter()
            .find(|p| p.net_rx_bytes_per_sec.is_some_and(|rx| rx > 1000.0))
            .expect("the receiving process");
        assert!(receiver.pid != sender.pid);

        // Both ends of a loopback transfer, so nothing here should look outbound.
        assert_eq!(snapshot.connections.len(), 2);
        assert!(snapshot.connections.iter().all(|c| c.peer_scope == PeerScope::Loopback));
        assert!(snapshot.connections.iter().all(|c| c.process.as_deref() == Some("perl")));
        assert_eq!(snapshot.unattributed_connections, 0);

        // A process whose binary was unlinked out from under it, in /tmp.
        let dropper = snapshot
            .processes
            .iter()
            .find(|p| p.name == "pretend-dropper")
            .expect("the self-deleting process");
        assert_eq!(dropper.exe_path.as_deref(), Some("/tmp/pretend-dropper"));
        assert!(dropper.exe_deleted, "an unlinked binary must be flagged");
        assert!(dropper.exe_suspicious, "/tmp is world-writable");

        // And an ordinary one is flagged as neither.
        let ordinary = snapshot.processes.iter().find(|p| p.name == "yes").expect("the load process");
        assert!(!ordinary.exe_deleted && !ordinary.exe_suspicious, "{:?}", ordinary.exe_path);
    }

    #[test]
    fn an_elevated_rerun_replaces_the_unprivileged_lookups() {
        let mut sample = sample(0, 0.0, 0);
        sample.sockets = parse_sockets(
            "tcp ESTAB 0 0 10.0.0.5:22 10.0.0.9:51000 uid:0 ino:11 sk:1 <->\n",
        );
        sample.exes = HashMap::new();
        assert_eq!(sample.sockets[0].process, None);

        // What sudo returns: the same socket, now with an owner, plus exe links.
        let elevated = "@@sockets\n\
                        tcp ESTAB 0 0 10.0.0.5:22 10.0.0.9:51000 users:((\"sshd\",pid=800,fd=4)) uid:0 ino:11 sk:1 <->\n\
                        @@exe\n\
                        lrwxrwxrwx 1 root root 0 Sep  5 16:53 /proc/800/exe -> /usr/sbin/sshd\n\
                        @@end\n";
        assert!(merge_privileged(&mut sample, elevated));
        assert_eq!(sample.sockets[0].process.as_deref(), Some("sshd"));
        assert_eq!(sample.sockets[0].pid, Some(800));
        assert_eq!(sample.exes[&800].path, "/usr/sbin/sshd");

        // Output cut short is refused, so a half-populated connection list never
        // replaces a complete unprivileged one.
        let mut untouched = sample.clone();
        assert!(!merge_privileged(&mut untouched, "@@sockets\ntcp ESTAB 0 0 x y ino:99 <->\n"));
        assert_eq!(untouched.sockets[0].inode, 11);
    }

    // The privileged fragment travels as a command line under the account's login
    // shell, where single quotes do not protect these three (see lessons.md).
    #[test]
    fn the_privileged_fragment_survives_fish_and_csh() {
        assert_login_shell_safe(PRIVILEGED_COMMAND);
    }
}
