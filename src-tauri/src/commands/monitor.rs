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

const SAMPLE_TIMEOUT: Duration = Duration::from_secs(20);
const OVERLAPPING_POLLS_SHARE_ANSWER_WITHIN: Duration = Duration::from_millis(500);
const BASELINE_STALE_AFTER: Duration = Duration::from_secs(15);
// Long enough for a busy process to accumulate tens of clock ticks, short enough
// not to be felt as a stall.
const PRIMER_TO_SAMPLE_GAP: Duration = Duration::from_millis(300);
const ONE_SHOT_COMMAND_TIMEOUT: Duration = SAMPLE_TIMEOUT;
const HOST_DID_NOT_ANSWER: &str = "the host did not answer in time";

async fn exec(ssh: &SshHandle, command: &str) -> CommandResult<ssh::exec::ExecOutput> {
    Ok(ssh::exec::run(ssh, command, None).await?)
}

async fn with_deadline<T, E: From<String>>(
    limit: Duration,
    late: &str,
    work: impl Future<Output = Result<T, E>>,
) -> Result<T, E> {
    tokio::time::timeout(limit, work).await.map_err(|_| E::from(late.to_string()))?
}

async fn collect_with_deadline(ssh: &SshHandle) -> Result<RawSample, String> {
    with_deadline(SAMPLE_TIMEOUT, "the host did not answer in time — a hung network mount will do this", async {
        monitor::collect(ssh).await.map_err(|e| e.to_string())
    })
    .await
}

async fn run_privileged_fragment(
    state: &AppState,
    session_id: &str,
    fragment: &str,
    merge_output: impl FnOnce(&str) -> bool,
) -> Result<(), String> {
    let args = format!("sh -c {}", shell_quote(fragment));
    let output = with_deadline(
        SAMPLE_TIMEOUT,
        "sudo did not answer in time",
        run_with_sudo_output(state, session_id, &args),
    )
    .await?;
    // Judged on the output, not sudo's status: `ss` exits nonzero yet lists every socket.
    if merge_output(&output.stdout) {
        return Ok(());
    }
    Err(last_error_line(&output.stderr).unwrap_or("sudo produced no output").to_string())
}

async fn collect_sample(
    state: &AppState,
    session_id: &str,
    ssh: &SshHandle,
    elevated: bool,
) -> (Result<RawSample, String>, Option<String>) {
    let mut sample = match collect_with_deadline(ssh).await {
        Ok(sample) => sample,
        Err(error) => return (Err(error), None),
    };
    if !elevated {
        return (Ok(sample), None);
    }

    let escalation = run_privileged_fragment(state, session_id, monitor::PRIVILEGED_COMMAND, |stdout| {
        monitor::merge_privileged(&mut sample, stdout)
    })
    .await;
    match escalation {
        Ok(()) => (Ok(sample), None),
        Err(reason) => (Ok(sample), Some(format!("could not read other users' processes: {reason}"))),
    }
}

// An enum rather than a string so nothing free-form ever reaches the kill command line.
#[derive(Debug, Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum KillSignal {
    Term,
    Kill,
    Int,
    Hup,
}

impl KillSignal {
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
    let mut monitor = slot.lock().await;

    if let Some((taken, snapshot)) = &monitor.recent {
        let overlaps_previous_poll = taken.elapsed() < OVERLAPPING_POLLS_SHARE_ANSWER_WITHIN;
        let same_privilege_level = monitor.recent_elevated == elevated;
        if overlaps_previous_poll && same_privilege_level {
            return Ok(snapshot.clone());
        }
    }

    // A stale baseline (paused or hidden panel) would report minutes of average as
    // "now", so it is replaced by a primer. With no baseline at all the dashes are
    // right: priming would double the time to first paint on every open.
    let baseline = match monitor.previous.take() {
        Some((taken, sample)) if taken.elapsed() < BASELINE_STALE_AFTER => Some(sample),
        Some(_) => {
            // Same privilege level as the sample, or every socket only root can see
            // would be left without a rate.
            let (primer, _) = collect_sample(&state, &session_id, &ssh, elevated).await;
            tokio::time::sleep(PRIMER_TO_SAMPLE_GAP).await;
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

    let stat_command = format!("cat /proc/{pid}/stat");
    let stat = with_deadline(ONE_SHOT_COMMAND_TIMEOUT, HOST_DID_NOT_ANSWER, exec(&ssh, &stat_command)).await?;
    let current_start_ticks = monitor::starttime_of(&stat.stdout)
        .ok_or_else(|| format!("process {pid} is no longer running"))?;
    if current_start_ticks != start_ticks {
        return Err(format!(
            "pid {pid} now belongs to a different process than the one listed — refresh and try again"
        )
        .into());
    }

    let command = format!("kill -{} {}", signal.name(), pid);
    let unprivileged_attempt =
        with_deadline(ONE_SHOT_COMMAND_TIMEOUT, HOST_DID_NOT_ANSWER, exec(&ssh, &command)).await?;
    if unprivileged_attempt.status == 0 {
        return Ok(());
    }
    let refusal =
        last_error_line(&unprivileged_attempt.stderr).unwrap_or("the host refused the signal").to_string();

    let privileged_attempt = run_with_sudo(&state, &session_id, &command);
    with_deadline(ONE_SHOT_COMMAND_TIMEOUT, "sudo did not answer in time", privileged_attempt)
        .await
        .map_err(|reason| format!("could not signal {pid} ({refusal}), and sudo could not either: {reason}"))?;
    Ok(())
}

// Unprivileged on purpose: escalating for a nice-to-have process-name column is the wrong trade.
#[tauri::command]
pub async fn monitor_ports(
    state: State<'_, AppState>,
    session_id: String,
) -> CommandResult<Vec<ListeningSocket>> {
    let (ssh, _) = state.session_ssh(&session_id)?;

    // Fall back on empty stdout, not exit status: `ss` exits nonzero yet still prints every socket.
    let ss = with_deadline(ONE_SHOT_COMMAND_TIMEOUT, HOST_DID_NOT_ANSWER, exec(&ssh, "ss -H -tulpn")).await?;
    if !ss.stdout.trim().is_empty() {
        return Ok(monitor::parse_ss(&ss.stdout));
    }

    let netstat =
        with_deadline(ONE_SHOT_COMMAND_TIMEOUT, HOST_DID_NOT_ANSWER, exec(&ssh, "netstat -tulpn")).await?;
    if !netstat.stdout.trim().is_empty() {
        return Ok(monitor::parse_netstat(&netstat.stdout));
    }

    Err(last_error_line(&netstat.stderr)
        .or_else(|| last_error_line(&ss.stderr))
        .unwrap_or("neither ss nor netstat is available on this host")
        .into())
}

#[tauri::command]
pub async fn monitor_memory_modules(
    state: State<'_, AppState>,
    session_id: String,
) -> CommandResult<MemoryInventory> {
    let (ssh, _) = state.session_ssh(&session_id)?;
    let unprivileged_collection = async { Ok::<_, CommandError>(dimms::collect(&ssh).await?) };
    let mut raw = with_deadline(ONE_SHOT_COMMAND_TIMEOUT, HOST_DID_NOT_ANSWER, unprivileged_collection).await?;

    let mut escalation_failure = None;
    let unprivileged_sources_found_nothing = raw.is_empty();
    if unprivileged_sources_found_nothing {
        escalation_failure = run_privileged_fragment(&state, &session_id, dimms::PRIVILEGED_COMMAND, |stdout| {
            dimms::merge_privileged(&mut raw, stdout)
        })
        .await
        .err();
    }

    let mut inventory = dimms::inventory(&raw);
    if inventory.source.is_none() {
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
