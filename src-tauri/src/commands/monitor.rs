use std::future::Future;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tauri::State;

use crate::ssh::client::SshHandle;
use crate::ssh::dimms::{self, MemoryInventory};
use crate::ssh::monitor::{self, ListeningSocket, RawSample, Snapshot};
use crate::ssh;
use crate::state::{AppState, MonitorState};

use super::remote::{last_error_line, run_with_sudo, run_with_sudo_output, shell_quote};
use super::{CommandError, CommandResult};

// `exec::run` waits on the channel until it ends, with no deadline of its own, so
// a `df` blocked on a dead NFS mount would leave the poll pending forever and the
// panel would simply stop updating with nothing on screen to say why.
const SAMPLE_TIMEOUT: Duration = Duration::from_secs(20);

// Two polls landing together (a manual refresh on top of the timer) share one
// answer rather than each paying a round trip.
const CACHE_WINDOW: Duration = Duration::from_millis(500);

// Past this, the stored counters are useless as a baseline: the panel was paused,
// or sat in a hidden tab, and subtracting across the whole gap would report a
// smooth average of the last few minutes as though it were "now".
const STALE_BASELINE: Duration = Duration::from_secs(15);

// Gap between the two collections taken when the stored baseline was too old to
// use. Long enough for a busy process to accumulate tens of clock ticks, short
// enough not to be felt as a stall.
const PRIME_GAP: Duration = Duration::from_millis(300);

// For the one-shot commands (kill, ports, memory modules): each is a single short
// command, so the sample's allowance is generous here too.
const COMMAND_TIMEOUT: Duration = SAMPLE_TIMEOUT;
const LATE: &str = "the host did not answer in time";

async fn exec(ssh: &SshHandle, command: &str) -> CommandResult<ssh::exec::ExecOutput> {
    Ok(ssh::exec::run(ssh, command, None).await?)
}

// `exec::run` has no deadline of its own, so every remote call in this file goes
// through here. Several run while the session's monitor mutex is held, where a hung
// command would queue every later poll behind it forever.
async fn within<T, E: From<String>>(
    limit: Duration,
    late: &str,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    tokio::time::timeout(limit, work).await.map_err(|_| E::from(late.to_string()))?
}

// Every collection goes through here, so the timeout cannot be forgotten on one of
// the paths.
async fn collect(ssh: &SshHandle) -> Result<RawSample, String> {
    within(SAMPLE_TIMEOUT, "the host did not answer in time — a hung network mount will do this", async {
        monitor::collect(ssh).await.map_err(|e| e.to_string())
    })
    .await
}

/// Runs a collector's privileged fragment under `sudo sh -c` and hands its stdout
/// to `merge`. Ok when `merge` accepted it; otherwise the reason, for the caller to
/// wrap in its own words.
///
/// The fragment travels as a *command line*, because stdin carries the sudo
/// password — hence each `PRIVILEGED_COMMAND` stays login-shell safe. Success is
/// judged on the output, not the status: `ss` exits nonzero on a host where it
/// cannot name every process, having still listed every socket.
async fn escalate_fragment(
    state: &AppState,
    session_id: &str,
    fragment: &str,
    merge: impl FnOnce(&str) -> bool,
) -> Result<(), String> {
    let args = format!("sh -c {}", shell_quote(fragment));
    let output = within(
        SAMPLE_TIMEOUT,
        "sudo did not answer in time",
        run_with_sudo_output(state, session_id, &args),
    )
    .await?;
    if merge(&output.stdout) {
        return Ok(());
    }
    Err(last_error_line(&output.stderr).unwrap_or("sudo produced no output").to_string())
}

/// One sample, optionally with the privileged lookups overlaid.
///
/// Socket-to-process attribution and reading `/proc/<pid>/exe` both need root for
/// anything the login user does not own — which is exactly the process someone
/// hunting a rogue program cares about. So when asked, the two lookups are re-run
/// under sudo and merged over the unprivileged sample: one extra command per poll,
/// and only while the user has the toggle on.
///
/// A refused escalation is not fatal. The unprivileged sample is still useful — it
/// just cannot name other users' processes — so the failure is reported alongside
/// the data rather than instead of it.
async fn collect_sample(
    state: &AppState,
    session_id: &str,
    ssh: &SshHandle,
    elevated: bool,
) -> (Result<RawSample, String>, Option<String>) {
    let mut sample = match collect(ssh).await {
        Ok(sample) => sample,
        Err(error) => return (Err(error), None),
    };
    if !elevated {
        return (Ok(sample), None);
    }

    let escalation = escalate_fragment(state, session_id, monitor::PRIVILEGED_COMMAND, |stdout| {
        monitor::merge_privileged(&mut sample, stdout)
    })
    .await;
    match escalation {
        Ok(()) => (Ok(sample), None),
        Err(reason) => (Ok(sample), Some(format!("could not read other users' processes: {reason}"))),
    }
}

#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KillSignal {
    Term,
    Kill,
    Int,
    Hup,
}

impl KillSignal {
    // An enum rather than a string so nothing free-form ever reaches a command
    // line, however the frontend is changed later.
    fn name(self) -> &'static str {
        match self {
            Self::Term => "TERM",
            Self::Kill => "KILL",
            Self::Int => "INT",
            Self::Hup => "HUP",
        }
    }
}

fn monitor_slot(state: &AppState, session_id: &str) -> Arc<tokio::sync::Mutex<MonitorState>> {
    // The std mutex is released by the end of this function, before any await --
    // the same shape `get_sftp` uses to hand an Arc out of a blocking lock.
    let mut sessions = state.monitor.lock().unwrap();
    sessions.entry(session_id.to_string()).or_default().clone()
}

#[tauri::command]
pub async fn monitor_sample(
    state: State<'_, AppState>,
    session_id: String,
    elevated: bool,
) -> CommandResult<Snapshot> {
    let (ssh, _) = state.session_ssh(&session_id)?;
    let slot = monitor_slot(&state, &session_id);

    // Held across the collection, so overlapping polls queue instead of both
    // diffing against each other's sample and halving the measured interval.
    let mut monitor = slot.lock().await;

    if let Some((taken, snapshot)) = &monitor.recent {
        // The cached answer is only good for the same privilege level: switching the
        // toggle on must not hand back the unprivileged snapshot it was meant to
        // replace.
        if taken.elapsed() < CACHE_WINDOW && monitor.recent_elevated == elevated {
            return Ok(snapshot.clone());
        }
    }

    // What the new sample gets subtracted from:
    //
    // - a fresh stored sample: the ordinary case, no extra cost.
    // - a *stale* one: the panel was paused, or sat in a hidden tab. Subtracting
    //   across that gap would report a smooth average of the last few minutes as
    //   though it were "now", so it is thrown away and replaced by a primer taken
    //   a moment ago. That costs one extra round trip, but it means a single
    //   refresh after a pause still shows real numbers instead of dashes the user
    //   has to refresh again to clear.
    // - nothing at all: the panel just opened. Here the dash is the right answer —
    //   priming would double the time to first paint on every open, and the next
    //   tick is a couple of seconds away.
    let baseline = match monitor.previous.take() {
        Some((taken, sample)) if taken.elapsed() < STALE_BASELINE => Some(sample),
        Some(_) => {
            // The primer is taken at the same privilege level as the sample it will
            // be subtracted from: a baseline that could only see the login user's
            // sockets would leave every newly visible one without a rate.
            let (primer, _) = collect_sample(&state, &session_id, &ssh, elevated).await;
            tokio::time::sleep(PRIME_GAP).await;
            Some(primer?)
        }
        None => None,
    };

    let (sample, escalation_failure) = collect_sample(&state, &session_id, &ssh, elevated).await;
    let sample = sample?;
    let mut snapshot = monitor::diff(baseline.as_ref(), &sample);
    snapshot.warnings.extend(escalation_failure);

    monitor.previous = Some((Instant::now(), sample));
    monitor.recent = Some((Instant::now(), snapshot.clone()));
    monitor.recent_elevated = elevated;
    Ok(snapshot)
}

/// Signals one process. `start_ticks` is the `starttime` the panel displayed, and
/// it must still match: pids are recycled, so between rendering a row and clicking
/// it the number can belong to something else entirely, and killing *that* is
/// exactly the accident this command exists to prevent.
#[tauri::command]
pub async fn monitor_kill(
    state: State<'_, AppState>,
    session_id: String,
    pid: u32,
    start_ticks: u64,
    signal: KillSignal,
) -> CommandResult<()> {
    if pid <= 1 {
        return Err("pid 1 is the init system — signalling it would take the host down".into());
    }
    let (ssh, _) = state.session_ssh(&session_id)?;

    // `pid` is a u32, so it renders as digits and nothing here needs quoting.
    let stat = within(COMMAND_TIMEOUT, LATE, exec(&ssh, &format!("cat /proc/{pid}/stat"))).await?;
    let live = monitor::starttime_of(&stat.stdout)
        .ok_or_else(|| format!("process {pid} is no longer running"))?;
    if live != start_ticks {
        return Err(format!(
            "pid {pid} now belongs to a different process than the one listed — refresh and try again"
        )
        .into());
    }

    let command = format!("kill -{} {}", signal.name(), pid);
    let attempt = within(COMMAND_TIMEOUT, LATE, exec(&ssh, &command)).await?;
    if attempt.status == 0 {
        return Ok(());
    }
    let refusal = last_error_line(&attempt.stderr).unwrap_or("the host refused the signal").to_string();

    // Someone else's process: the same escalation the SFTP write path uses, which
    // already declines to offer a key passphrase to sudo.
    within(COMMAND_TIMEOUT, "sudo did not answer in time", run_with_sudo(&state, &session_id, &command))
        .await
        .map_err(|reason| format!("could not signal {pid} ({refusal}), and sudo could not either: {reason}"))?;
    Ok(())
}

/// Listening TCP/UDP sockets. Naming the process behind one needs root, so this
/// runs unprivileged and reports the names it can see — escalating every couple of
/// seconds for a column that is nice to have would be the wrong trade.
#[tauri::command]
pub async fn monitor_ports(
    state: State<'_, AppState>,
    session_id: String,
) -> CommandResult<Vec<ListeningSocket>> {
    let (ssh, _) = state.session_ssh(&session_id)?;

    // Probe-and-fall-back on stdout rather than exit status, the shape
    // `sftp_dir_sizes` uses for `du -b` vs `du -k`: `ss` exits nonzero on a host
    // where it cannot name every process, yet still prints every socket.
    let ss = within(COMMAND_TIMEOUT, LATE, exec(&ssh, "ss -H -tulpn")).await?;
    if !ss.stdout.trim().is_empty() {
        return Ok(monitor::parse_ss(&ss.stdout));
    }

    let netstat = within(COMMAND_TIMEOUT, LATE, exec(&ssh, "netstat -tulpn")).await?;
    if !netstat.stdout.trim().is_empty() {
        return Ok(monitor::parse_netstat(&netstat.stdout));
    }

    Err(last_error_line(&netstat.stderr)
        .or_else(|| last_error_line(&ss.stderr))
        .unwrap_or("neither ss nor netstat is available on this host")
        .into())
}

/// The physical memory modules — DDR generation, size, speed and part number per
/// slot. Static hardware, so this is a one-shot on demand rather than part of the
/// poll: the frontend asks once and keeps the answer.
///
/// Two sources, cheapest first. The collector reads EDAC's sysfs (unprivileged,
/// but only present on ECC-capable hardware) and attempts the SMBIOS table in the
/// same round trip — the latter is mode 0400, so it only succeeds when the login
/// user is root. Escalation happens *only* when both came back empty, so a host
/// that answered without it never triggers a sudo entry for a panel someone
/// merely opened.
#[tauri::command]
pub async fn monitor_memory_modules(
    state: State<'_, AppState>,
    session_id: String,
) -> CommandResult<MemoryInventory> {
    let (ssh, _) = state.session_ssh(&session_id)?;
    let mut raw = within(COMMAND_TIMEOUT, LATE, async { Ok::<_, CommandError>(dimms::collect(&ssh).await?) }).await?;

    let mut escalation_failure = None;
    if raw.is_empty() {
        // What matters is whether a table came back, not sudo's exit status.
        escalation_failure = escalate_fragment(&state, &session_id, dimms::PRIVILEGED_COMMAND, |stdout| {
            dimms::merge_privileged(&mut raw, stdout)
        })
        .await
        .err();
    }

    let mut inventory = dimms::inventory(&raw);
    if inventory.source.is_none() {
        // Nothing to show, and the reason matters: a refused sudo is fixable, a
        // hypervisor that publishes no memory table is not.
        return Err(match escalation_failure {
            Some(reason) => format!(
                "the memory module table is root-only and sudo could not read it: {reason}"
            ),
            None => "this host publishes no memory module table — virtual machines \
                     usually don't, and EDAC is only present on ECC hardware"
                .to_string(),
        }
        .into());
    }
    if inventory.source == Some("edac") {
        inventory.warnings.push(
            "read from EDAC, which reports type and size only; manufacturer, speed and part \
             number need the root-only SMBIOS table"
                .into(),
        );
    }
    Ok(inventory)
}
