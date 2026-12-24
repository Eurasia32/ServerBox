//! Backups of what containers keep: a container's (or its whole compose
//! project's) volumes and bound folders, each archived to
//! `<database dir>/container-backups/<id>/m<N>.tar.gz` from inside a
//! throwaway container (`sbm_parser::container_backup`), with a `meta.json`
//! saying what came from where. Restoring writes each archive back into the
//! same volume or folder, its containers stopped meanwhile.
//!
//! - Containers are stopped while archived when asked (a database copied
//!   while it writes may not open), and started again whatever happens, but
//!   for a restore that was cut short: half of their data is gone.
//! - System folders of the host bound into a container (`/etc`, `/`) are
//!   never archived nor written back; a bound file is not a folder and is
//!   left out too; nor is the folder web apps share (`stacks::Stacks::shared`,
//!   downloads and media libraries of every app, none's data alone). All
//!   are listed in the backup as skipped.
//! - One backup or restore at a time; a [`Job`], as a web app's deploy is.
//! - The directory is the agent's own state (`fs_roots::Protected`): it
//!   holds databases.

use crate::utils::lock::{LockExt, RwLockExt};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, RwLock};
use std::time::Duration;

use sbm_parser::container::ContainerType;
use sbm_parser::container_backup::{self as cb, Inspected, Mount};
use serde::{Deserialize, Serialize};

use crate::api::server::AppState;
use crate::api::ws::audit::{Action, Event, Kind, Outcome};
use crate::stacks::Refusal;
use crate::stacks::job::{Job, JobKind, JobState};

const META: &str = "meta.json";
const MAX_META_BYTES: u64 = 4 << 20;
const MAX_UNDERWAY_BYTES: u64 = 1 << 20;

/// Maximum time a container's start, or the end of a helper, may take when
/// running outside the job's cancel token.
const LIFECYCLE_TIMEOUT: Duration = Duration::from_secs(120);

/// The same for a stop, which waits for as long as the containers are given to
/// end (`stop_grace_period`: minutes, for a database).
const STOP_TIMEOUT: Duration = Duration::from_secs(15 * 60);

fn valid_container_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id.as_bytes()[0].is_ascii_alphanumeric()
        && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b))
}

/// Atomically writes [bytes] to [path] via a sibling `.part` file, syncing the
/// file before renaming. Refuses pre-existing symlinks on the temp file.
fn write_atomic_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("tmp");
    let part = parent.join(format!(".{file_name}.{}.part", rand_suffix()));
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
        opts.custom_flags(libc::O_NOFOLLOW);
    }
    let write_res = (|| -> std::io::Result<()> {
        let mut f = opts.open(&part)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        Ok(())
    })();
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&part, path) {
        let _ = std::fs::remove_file(&part);
        return Err(e);
    }
    Ok(())
}

fn read_regular_file(path: &Path, max_bytes: u64) -> std::io::Result<Vec<u8>> {
    let mut opts = std::fs::OpenOptions::new();
    opts.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = opts.open(path)?;
    if !file.metadata()?.is_file() {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a regular file"));
    }
    let mut bytes = Vec::new();
    file.take(max_bytes + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > max_bytes {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "file exceeds size limit"));
    }
    Ok(bytes)
}

fn read_meta_file(dir: &Path) -> Option<Meta> {
    let bytes = read_regular_file(&dir.join(META), MAX_META_BYTES).ok()?;
    serde_json::from_slice(&bytes).ok()
}

/// A backup's directory name: `<date>-<time>-<label>`.
pub fn valid_id(id: &str) -> bool {
    let b = id.as_bytes();
    (17..=64).contains(&b.len())
        && b[..8].iter().all(u8::is_ascii_digit)
        && b[8] == b'-'
        && b[9..15].iter().all(u8::is_ascii_digit)
        && b[15] == b'-'
        && b[16..].iter().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'-')
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Meta {
    pub id: String,
    /// The project's name, or the container's.
    pub label: String,
    pub created_at: String,
    /// Whether the containers were stopped while archived.
    pub stopped: bool,
    pub containers: Vec<Saved>,
    pub archives: Vec<Archive>,
    pub skipped: Vec<Skipped>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Saved {
    pub name: String,
    pub image: String,
    pub project: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Archive {
    pub file: String,
    /// The container it was found in (the first, when several share it).
    pub container: String,
    pub mount: Mount,
    pub bytes: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Skipped {
    pub container: String,
    pub mount: Mount,
    /// `system` (a system folder of the host) | `notFolder` (a bound file) |
    /// `shared` (in the folder web apps share).
    pub why: String,
}

#[derive(Default)]
struct Activity {
    job: Option<Arc<Job>>,
    exclusive: bool,
}

impl Activity {
    fn busy(&self) -> bool {
        self.exclusive || self.job.as_ref().is_some_and(|j| j.running())
    }
}

/// Ensures a claimed [`Job`] never stays `Running` if the request future is
/// dropped before `tokio::spawn` or if the spawned task panics.
struct FinishOnDrop(Arc<Job>);

impl Drop for FinishOnDrop {
    fn drop(&mut self) {
        if self.0.running() {
            self.0.finish(JobState::Failed, Some("aborted".into()));
        }
    }
}

/// Held during recovery, unfinished-backup cleanup, or backup deletion so no
/// backup or restore job can run concurrently.
struct ExclusiveGuard<'a> {
    backups: &'a ContainerBackups,
}

impl Drop for ExclusiveGuard<'_> {
    fn drop(&mut self) {
        self.backups.activity.locked().exclusive = false;
    }
}

pub struct ContainerBackups {
    /// Beside the database: where backups go unless a destination is set.
    default_root: PathBuf,
    /// Where backups go now: [default_root] or `<destination>/BACKUP_DIR`.
    root: RwLock<PathBuf>,
    /// Removed with this value: the directory made for an in-memory database.
    owned: bool,
    activity: Mutex<Activity>,
    /// Held while [`UNDERWAY`] is rewritten; how starting each container left
    /// stopped goes, since it was last stopped.
    attempts: Mutex<HashMap<String, Attempts>>,
    /// What the agent before this one left.
    left: Underway,
}

impl Drop for ContainerBackups {
    fn drop(&mut self) {
        if self.owned {
            let _ = std::fs::remove_dir_all(&self.default_root);
        }
    }
}

/// Beside the database: [`Underway`], for the agent that finds it at its start.
const UNDERWAY: &str = ".underway.json";

/// What a job has changed and will put right when it ends. Kept on disk while it
/// runs: it may end with the agent.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
struct Underway {
    /// The containers it stopped, by id, until they run again.
    stopped: Vec<String>,
    /// The folder of a backup without its `meta.json` yet.
    unfinished: Vec<PathBuf>,
}

impl Underway {
    fn is_empty(&self) -> bool {
        self.stopped.is_empty() && self.unfinished.is_empty()
    }

    /// What [file] keeps, nothing without one. An error leaves the file as it
    /// is: what it keeps is not known, and not to be written over. One that says
    /// nothing readable is set aside.
    fn read(file: &Path) -> std::io::Result<Self> {
        let raw = match read_regular_file(file, MAX_UNDERWAY_BYTES) {
            Ok(raw) => raw,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(e),
        };
        let mut underway: Self = match serde_json::from_slice(&raw) {
            Ok(underway) => underway,
            Err(e) => {
                let aside = file.with_extension("json.bad");
                std::fs::rename(file, &aside)?;
                tracing::warn!("container backups: {UNDERWAY} does not parse, kept as {}: {e}", aside.display());
                Self::default()
            }
        };
        underway.stopped.retain(|id| valid_container_id(id));
        Ok(underway)
    }
}

/// How often containers left stopped are started again, a minute apart, before
/// they are given up: the runtime may start after the agent does.
const RESTART_TRIES: u32 = 10;

/// How often one is found running, a minute apart, before it is left alone: the
/// runtime may still be stopping it, for a job that ended first.
const RUNNING_LOOKS: u32 = 5;

/// How starting a container left stopped goes.
#[derive(Debug, Default)]
struct Attempts {
    failed: u32,
    running: u32,
    started: bool,
}

/// What was found, or done, at one look at a container left stopped.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Look {
    Running,
    Started,
    Failed,
}

/// What became of a container left stopped.
#[derive(Debug, PartialEq, Eq)]
enum After {
    LookAgain,
    /// It runs, or had to be started twice: whoever stops it now means to.
    Done,
    GiveUp,
}

impl Attempts {
    fn after(&mut self, look: Look) -> After {
        match look {
            Look::Running => {
                self.running += 1;
                if self.running >= RUNNING_LOOKS { After::Done } else { After::LookAgain }
            }
            Look::Started if std::mem::replace(&mut self.started, true) => After::Done,
            Look::Started => After::LookAgain,
            Look::Failed => {
                self.failed += 1;
                if self.failed >= RESTART_TRIES { After::GiveUp } else { After::LookAgain }
            }
        }
    }
}

/// The folder a destination gets for this agent's backups.
const BACKUP_DIR: &str = "serverbox-container-backups";

/// Whether [dir] holds nothing but archive files (`m<N>.tar.gz`) and any
/// interrupted temporary metadata write (`.meta.json.<hex>.part`).
fn only_archives(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| {
        entries.all(|e| {
            e.is_ok_and(|e| {
                if !e.file_type().is_ok_and(|t| t.is_file()) {
                    return false;
                }
                let name = e.file_name();
                let Some(n) = name.to_str() else { return false };
                let is_archive = n
                    .strip_prefix('m')
                    .and_then(|s| s.strip_suffix(".tar.gz"))
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_digit()));
                let is_meta_part = n
                    .strip_prefix(".meta.json.")
                    .and_then(|s| s.strip_suffix(".part"))
                    .is_some_and(|s| !s.is_empty() && s.bytes().all(|b| b.is_ascii_hexdigit()));
                is_archive || is_meta_part
            })
        })
    })
}

/// Containers a job has down while its steps run.
struct Down {
    ids: Vec<String>,
    stop: String,
    /// One start command per container so a single failure never blocks or
    /// taints the remaining containers.
    starts: Vec<(String, String)>,
}

impl Down {
    /// [ids], none when there are none to stop.
    fn of(runtime: ContainerType, ids: Vec<String>) -> Option<Self> {
        (!ids.is_empty()).then(|| Self {
            stop: cb::lifecycle_command(runtime, &ids, false),
            starts: ids
                .iter()
                .map(|id| (id.clone(), cb::lifecycle_command(runtime, std::slice::from_ref(id), true)))
                .collect(),
            ids,
        })
    }
}

/// What is done while the containers are down.
#[derive(Clone, Copy)]
enum Steps<'a> {
    /// Reads their data.
    Archive(&'a [String]),
    /// Replaces it, once what it is replaced with was found to be whole.
    Restore { verify: &'a [String], replace: &'a [String] },
}

/// Runs [steps] of [job] while [down] is stopped, and starts it again however
/// they end: they failed, the job was cancelled, or the agent ended, which
/// [`start_left`] makes up for.
///
/// A restore that did not replace everything leaves them stopped: they would
/// start on part of their data.
async fn run_while_down(
    backups: &Arc<ContainerBackups>,
    job: &Job,
    runtime: ContainerType,
    down: Option<Down>,
    steps: Steps<'_>,
) -> Result<(), String> {
    if job.is_cancelled() {
        return Err("cancelled".into());
    }
    let (reading, replacing) = match steps {
        Steps::Archive(steps) => (steps, None),
        Steps::Restore { verify, replace } => (verify, Some(replace)),
    };
    let Some(down) = down else {
        run_with_helper(job, runtime, reading).await?;
        return run_with_helper(job, runtime, replacing.unwrap_or_default()).await;
    };
    let (b, ids) = (backups.clone(), down.ids.clone());
    kept(blocking(move || b.note_stopped(&ids)).await)?;
    // Complete the stop without cancellation so a killed `docker stop` CLI
    // cannot race with an immediate `docker start` while the daemon is still
    // shutting the container down.
    let stopped = job.run_after_step(&down.stop, STOP_TIMEOUT).await;
    let mut result = match &stopped {
        Ok(()) => run_with_helper(job, runtime, reading).await,
        Err(e) => Err(format!("stopping containers failed: {e}")),
    };
    if let (Ok(()), Some(replace)) = (&result, replacing) {
        // First: an agent that ends now leaves them stopped as well.
        match forget_stopped(backups, down.ids.clone()).await {
            Err(e) => result = Err(e),
            Ok(()) => {
                result = run_with_helper(job, runtime, replace).await;
                if result.is_err() {
                    job.push(format!("not started again, their data is incomplete: {}", down.ids.join(" ")));
                    return result;
                }
            }
        }
    }
    let mut start_errors = Vec::new();
    for (id, cmd) in down.starts {
        match job.run_after_step(&cmd, LIFECYCLE_TIMEOUT).await {
            // After a stop that timed out the runtime may go on stopping it, and
            // takes a start for done: [`start_left`] looks again.
            Ok(()) if stopped.is_err() => {}
            Ok(()) => {
                if let Err(e) = forget_stopped(backups, vec![id]).await {
                    tracing::warn!("container backups: {e}");
                }
            }
            Err(e) => start_errors.push(format!("{id}: {e}")),
        }
    }
    let started = if start_errors.is_empty() { Ok(()) } else { Err(start_errors.join("; ")) };
    match (result, started) {
        (Ok(()), Ok(())) => Ok(()),
        (Ok(()), Err(start_err)) => Err(format!("restarting containers failed: {start_err}")),
        (Err(err), Ok(())) => Err(err),
        (Err(err), Err(start_err)) => Err(format!("{err}; restarting containers failed: {start_err}")),
    }
}

/// How writing [`UNDERWAY`] on another thread went.
fn kept(written: Option<std::io::Result<()>>) -> Result<(), String> {
    written.ok_or_else(|| "keeping what is stopped: internal".to_string())?.map_err(|e| format!("keeping what is stopped: {e}"))
}

async fn forget_stopped(backups: &Arc<ContainerBackups>, ids: Vec<String>) -> Result<(), String> {
    let b = backups.clone();
    kept(blocking(move || b.forget_stopped(&ids)).await)
}

/// Runs [steps], and ends the helper of one that was cut off: the runtime's
/// container goes on without the command that started it.
async fn run_with_helper(job: &Job, runtime: ContainerType, steps: &[String]) -> Result<(), String> {
    let result = job.run_steps(steps).await;
    if result.is_err() {
        let _ = job.run_after_step(&cb::end_helper_command(runtime), LIFECYCLE_TIMEOUT).await;
    }
    result
}

fn refusal(status: u16, error: &'static str) -> Refusal {
    Refusal { status, error, field: None }
}

impl ContainerBackups {
    pub fn new(db_file: Option<&Path>) -> Self {
        match db_file {
            Some(f) => {
                let dir = Self::dir_beside(f);
                let dir = std::path::absolute(&dir).unwrap_or(dir);
                Self {
                    left: Underway::read(&dir.join(UNDERWAY)).unwrap_or_else(|e| {
                        tracing::warn!("container backups: reading {UNDERWAY}: {e}");
                        Underway::default()
                    }),
                    root: RwLock::new(dir.clone()),
                    default_root: dir,
                    owned: false,
                    activity: Mutex::default(),
                    attempts: Mutex::default(),
                }
            }
            None => {
                let dir = std::env::temp_dir().join(format!("sbm-container-backups-{}-{}", std::process::id(), rand_suffix()));
                Self {
                    root: RwLock::new(dir.clone()),
                    default_root: dir,
                    owned: true,
                    activity: Mutex::default(),
                    attempts: Mutex::default(),
                    left: Underway::default(),
                }
            }
        }
    }

    pub fn dir_beside(db: &Path) -> PathBuf {
        db.parent().unwrap_or_else(|| Path::new(".")).join("container-backups")
    }

    pub fn job(&self) -> Option<Arc<Job>> {
        self.activity.locked().job.clone()
    }

    pub fn busy(&self) -> bool {
        self.activity.locked().busy()
    }

    fn begin(&self, kind: JobKind) -> Result<Arc<Job>, Refusal> {
        let mut activity = self.activity.locked();
        if activity.busy() {
            return Err(refusal(409, "busy"));
        }
        let next = Arc::new(Job::new(kind));
        activity.job = Some(next.clone());
        Ok(next)
    }

    fn try_begin_exclusive(&self) -> Option<ExclusiveGuard<'_>> {
        let mut activity = self.activity.locked();
        if activity.busy() {
            return None;
        }
        activity.exclusive = true;
        Some(ExclusiveGuard { backups: self })
    }

    /// Where backups go now.
    pub fn root(&self) -> PathBuf {
        self.root.read_locked().clone()
    }

    pub fn default_root(&self) -> &Path {
        &self.default_root
    }

    /// Backups go to [destination] (a folder made in it), or beside the
    /// database for `None`. The folder is the agent's state from now on.
    fn use_destination(&self, destination: Option<&Path>) {
        let next = destination.map(|d| d.join(BACKUP_DIR)).unwrap_or_else(|| self.default_root.clone());
        let previous = std::mem::replace(&mut *self.root.write_locked(), next.clone());
        if previous != next && previous != self.default_root {
            crate::core::fs_roots::protect_at_runtime(&next, Some(&previous));
        } else {
            crate::core::fs_roots::protect_at_runtime(&next, None);
        }
    }

    fn dir(&self, id: &str) -> PathBuf {
        self.root().join(id)
    }

    /// Keeps [ids] as stopped by a job, resetting any prior recovery retry
    /// budget so each stop episode starts fresh.
    fn note_stopped(&self, ids: &[String]) -> std::io::Result<()> {
        self.change_underway(|underway, attempts| {
            for id in ids {
                attempts.remove(id);
            }
            underway.stopped.extend(ids.iter().cloned());
        })
    }

    /// Forgets [ids]: they run again, or are not to be started.
    fn forget_stopped(&self, ids: &[String]) -> std::io::Result<()> {
        self.change_underway(|underway, attempts| {
            for id in ids {
                attempts.remove(id);
            }
            underway.stopped.retain(|id| !ids.contains(id));
        })
    }

    /// Counts what was seen of containers left stopped, and forgets those that
    /// need no other look, returning the ones given up.
    fn note_looks(&self, looks: &[(String, Look)]) -> Vec<String> {
        let mut give_up = Vec::new();
        let res = self.change_underway(|underway, attempts| {
            for (id, look) in looks {
                if !underway.stopped.contains(id) {
                    continue;
                }
                match attempts.entry(id.clone()).or_default().after(*look) {
                    After::LookAgain => continue,
                    After::Done => {}
                    After::GiveUp => give_up.push(id.clone()),
                }
                underway.stopped.retain(|kept| kept != id);
            }
            attempts.retain(|id, _| underway.stopped.contains(id));
        });
        if let Err(e) = res {
            tracing::warn!("container backups: {UNDERWAY}: {e}");
        }
        give_up
    }

    /// Keeps [dir] as a backup being made.
    fn note_unfinished(&self, dir: &Path) -> std::io::Result<()> {
        self.change_underway(|underway, _| underway.unfinished.push(dir.to_path_buf()))
    }

    /// Forgets [dir]: the backup is finished, or gone.
    fn forget_unfinished(&self, dir: &Path) {
        if let Err(e) = self.change_underway(|underway, _| underway.unfinished.retain(|d| d != dir)) {
            tracing::warn!("container backups: {UNDERWAY}: {e}");
        }
    }

    fn change_underway(&self, change: impl FnOnce(&mut Underway, &mut HashMap<String, Attempts>)) -> std::io::Result<()> {
        let mut attempts = self.attempts.locked();
        let file = self.default_root.join(UNDERWAY);
        let mut underway = Underway::read(&file)?;
        change(&mut underway, &mut attempts);
        underway.stopped.retain(|id| valid_container_id(id));
        underway.stopped.sort();
        underway.stopped.dedup();
        if underway.is_empty() {
            return match std::fs::remove_file(file) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
                _ => Ok(()),
            };
        }
        std::fs::create_dir_all(&self.default_root)?;
        set_private(&self.default_root);
        write_atomic_private(&file, &serde_json::to_vec(&underway)?)
    }

    /// The containers a job stopped and nobody has started again.
    fn left_stopped(&self) -> std::io::Result<Vec<String>> {
        let _held = self.attempts.locked();
        Ok(Underway::read(&self.default_root.join(UNDERWAY))?.stopped)
    }

    /// Removes the backups beside the database that were never finished: a
    /// folder named as one, of archives alone, without its `meta.json`. Nothing
    /// else lists or prunes those. Asked for while no job runs.
    fn remove_unfinished(&self) {
        for entry in std::fs::read_dir(&self.default_root).into_iter().flatten().flatten() {
            remove_if_unfinished(&entry.path());
        }
    }

    /// Removes the ones the agent before this one began at a destination, which
    /// other agents may use too: of theirs, one may be being made.
    fn remove_left(&self) {
        for dir in &self.left.unfinished {
            if remove_if_unfinished(dir) {
                self.forget_unfinished(dir);
            }
        }
    }

    /// Every finished backup, newest first.
    pub fn list(&self) -> Vec<Meta> {
        let mut out: Vec<Meta> = std::fs::read_dir(self.root())
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                // Reject symlinks and non-directories without following links.
                let ft = e.file_type().ok()?;
                if !ft.is_dir() {
                    return None;
                }
                let dir_name = e.file_name().to_str()?.to_owned();
                if !valid_id(&dir_name) {
                    return None;
                }
                let meta = read_meta_file(&e.path())?;
                if meta.id != dir_name {
                    tracing::warn!(
                        "container backup: ignoring meta.json in {dir_name} with mismatched id {}",
                        meta.id
                    );
                    return None;
                }
                Some(meta)
            })
            .collect();
        out.sort_by(|a: &Meta, b: &Meta| b.id.cmp(&a.id));
        out
    }

    fn meta(&self, id: &str) -> Option<Meta> {
        if !valid_id(id) {
            return None;
        }
        let dir = self.dir(id);
        let dir_meta = std::fs::symlink_metadata(&dir).ok()?;
        if !dir_meta.file_type().is_dir() {
            return None;
        }
        let meta = read_meta_file(&dir)?;
        (meta.id == id).then_some(meta)
    }

    pub fn remove(&self, id: &str) -> Result<(), Refusal> {
        let Some(_guard) = self.try_begin_exclusive() else {
            return Err(refusal(409, "busy"));
        };
        self.meta(id).ok_or_else(|| refusal(404, "notFound"))?;
        std::fs::remove_dir_all(self.dir(id)).map_err(|e| {
            tracing::error!("container backup {id}: {e}");
            refusal(500, "internal")
        })
    }
}

/// Removes the backup in [dir] if it was never finished; `false` when it is
/// still there because it could not be.
fn remove_if_unfinished(dir: &Path) -> bool {
    let named = dir.file_name().and_then(|n| n.to_str()).is_some_and(valid_id);
    if !named || !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) || !only_archives(dir) {
        return true;
    }
    match std::fs::remove_dir_all(dir) {
        Ok(()) => tracing::info!("container backup {}: removed, it was never finished", dir.display()),
        Err(e) => {
            tracing::warn!("container backup {}: removing what was not finished: {e}", dir.display());
            return false;
        }
    }
    true
}

fn rand_suffix() -> String {
    crate::utils::secrets::random_hex(4).unwrap_or_default()
}

async fn runtime(state: &AppState) -> Result<ContainerType, Refusal> {
    crate::api::containers::detect_runtime(&state.remote_access.exec).await.ok_or_else(|| refusal(409, "noRuntime"))
}

async fn run(state: &AppState, cmd: &str) -> Result<String, Refusal> {
    let limits = crate::api::machine::at_least(&state.remote_access.exec, 4 << 20);
    match crate::api::exec::run(cmd, None, None, &limits).await {
        Ok(out) if out.exit_code == Some(0) => Ok(out.stdout),
        Ok(out) => {
            tracing::warn!("container backup: {cmd}: exit {:?}: {}", out.exit_code, out.stderr.trim());
            Err(refusal(502, "runtimeFailed"))
        }
        Err(e) => {
            tracing::warn!("container backup: {cmd}: {e}");
            Err(refusal(502, "runtimeFailed"))
        }
    }
}

async fn inspect(state: &AppState, runtime: ContainerType, ids: &[String]) -> Result<Vec<Inspected>, Refusal> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    Ok(cb::parse_inspect(&run(state, &cb::inspect_command(runtime, ids)).await?))
}

fn ids_of(stdout: &str) -> Vec<String> {
    stdout.lines().map(str::trim).filter(|l| !l.is_empty()).map(String::from).collect()
}

fn slug(label: &str) -> String {
    let s: String = label
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect::<String>()
        .split('-')
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>()
        .join("-");
    let s: String = s.chars().take(40).collect();
    if s.is_empty() { "backup".into() } else { s.trim_end_matches('-').to_string() }
}

async fn audit(state: &AppState, outcome: Outcome, detail: String) {
    Event::new(Kind::Machine, Action::Write, outcome).detail(detail).record(&state.db).await;
}

/// A mount to archive.
struct Planned {
    container: String,
    /// As the container names it, which is what a backup records: a link moved
    /// to another disk since is followed there by a restore.
    mount: Mount,
    /// Where that was found to be, which is what is read: the link may change
    /// after it was checked.
    from: Mount,
}

/// Backs up [ids] (with [whole_project], every container of their compose
/// project), stopping them meanwhile when [stop].
/// [keep]: backups of this label kept (the oldest past it removed once this
/// one is made); `None` for the settings'.
pub async fn back_up(
    state: &Arc<AppState>,
    ids: &[String],
    whole_project: bool,
    stop: bool,
    keep: Option<u32>,
) -> Result<Arc<Job>, Refusal> {
    // A container's id or name: what the runtimes allow in one.
    if !ids.iter().all(|id| valid_container_id(id)) {
        return Err(refusal(400, "invalidContainer"));
    }
    let runtime = runtime(state).await?;
    let mut containers = inspect(state, runtime, ids).await?;
    if containers.is_empty() {
        return Err(refusal(404, "notFound"));
    }
    let project = containers[0].project.clone();
    if whole_project && let Some(project) = &project {
        let all = ids_of(&run(state, &cb::project_command(runtime, project)).await?);
        containers = inspect(state, runtime, &all).await?;
    }
    let label = match (&project, whole_project) {
        (Some(p), true) => p.clone(),
        _ => containers[0].name.clone(),
    };

    // What it would take, against what is free where backups go: archives
    // are compressed, so this errs on the safe side.
    // A backup disk unmounted since: never written into the folder under it.
    let root = state.container_backups.root();
    if root != state.container_backups.default_root() && !root.is_dir() {
        return Err(refusal(409, "destinationMissing"));
    }
    // Deduplicate and classify mounts once on the blocking pool so the space
    // estimate and archive steps agree on exactly which mounts are restorable.
    let shared_root = state.stacks.shared().to_path_buf();
    let containers_for_plan = containers.clone();
    let state_for_plan = state.clone();
    let (planned_archives, skipped) = blocking(move || {
        let mut planned_archives: Vec<Planned> = Vec::new();
        let mut skipped = Vec::new();
        let mut seen = std::collections::HashSet::new();
        for c in &containers_for_plan {
            for m in &c.mounts {
                if !seen.insert(m.source().to_string()) {
                    continue;
                }
                match archivable(m, &shared_root, &state_for_plan.remote_access.fs.roots) {
                    Err(why) => skipped.push(Skipped { container: c.name.clone(), mount: m.clone(), why: why.into() }),
                    Ok(from) => planned_archives.push(Planned { container: c.name.clone(), mount: m.clone(), from }),
                }
            }
        }
        (planned_archives, skipped)
    })
    .await
    .ok_or_else(|| refusal(500, "internal"))?;
    let mounts: Vec<&Mount> = planned_archives.iter().map(|p| &p.from).collect();
    if let (Some(need), Some(free)) = (estimate(state, runtime, &mounts).await, free_bytes(state).await)
        && need > free
    {
        tracing::warn!("container backup of {label}: {need} bytes to archive, {free} free");
        return Err(refusal(507, "notEnoughSpace"));
    }
    let keep = match keep {
        Some(k) => k,
        None => settings(&state.db).await.keep,
    };

    let backups = &state.container_backups;
    let job = backups.begin(JobKind::Backup)?;
    let job_guard = FinishOnDrop(job.clone());
    // Refresh running state after claiming the job so a concurrent recovery
    // pass cannot leave a newly restarted container out of `down`.
    let running = if stop {
        let target_ids: Vec<String> = containers.iter().map(|c| c.id.clone()).collect();
        match inspect(state, runtime, &target_ids).await {
            Ok(fresh) => fresh.into_iter().filter(|c| c.running).map(|c| c.id).collect(),
            Err(r) => {
                job.finish(JobState::Failed, Some(r.error.into()));
                return Err(r);
            }
        }
    } else {
        Vec::new()
    };
    let id = format!("{}-{}", chrono::Local::now().format("%Y%m%d-%H%M%S"), slug(&label));
    let dir = backups.dir(&id);
    let (noted, make_dir) = (backups.clone(), dir.clone());
    let default_root = (root == backups.default_root()).then(|| backups.default_root().to_path_buf());
    let made = blocking(move || {
        if let Some(parent) = default_root {
            std::fs::create_dir_all(&parent)?;
            set_private(&parent);
        }
        noted.note_unfinished(&make_dir)?;
        if let Err(e) = std::fs::create_dir(&make_dir) {
            noted.forget_unfinished(&make_dir);
            return Err(e);
        }
        set_private(&make_dir);
        Ok::<(), std::io::Error>(())
    })
    .await;
    match made {
        Some(Ok(())) => {}
        Some(Err(e)) => {
            tracing::error!("container backup {id}: {e}");
            job.finish(JobState::Failed, Some("writeFailed".into()));
            return Err(refusal(500, "writeFailed"));
        }
        None => {
            job.finish(JobState::Failed, Some("internal".into()));
            return Err(refusal(500, "internal"));
        }
    }
    let (archives, sources): (Vec<Archive>, Vec<Mount>) = planned_archives
        .into_iter()
        .enumerate()
        .map(|(i, Planned { container, mount, from })| (Archive { file: format!("m{}.tar.gz", i + 1), container, mount, bytes: 0 }, from))
        .unzip();
    let dir_text = dir.to_string_lossy().into_owned();
    let steps: Vec<String> =
        archives.iter().zip(&sources).map(|(a, from)| cb::archive_command(runtime, from, &dir_text, &a.file)).collect();
    let down = if stop { Down::of(runtime, running) } else { None };
    let mut meta = Meta {
        id: id.clone(),
        label: label.clone(),
        created_at: chrono::Utc::now().to_rfc3339(),
        stopped: down.is_some(),
        containers: containers.iter().map(|c| Saved { name: c.name.clone(), image: c.image.clone(), project: c.project.clone() }).collect(),
        archives,
        skipped,
    };
    audit(state, Outcome::Ok, format!("container backup {id} started")).await;
    let (state, job2) = (state.clone(), job.clone());
    tokio::spawn(async move {
        let _job_guard = job_guard;
        let mut result = run_while_down(&state.container_backups, &job2, runtime, down, Steps::Archive(&steps)).await;
        if result.is_ok() {
            let meta_dir = dir.clone();
            let written = blocking(move || {
                for a in &mut meta.archives {
                    a.bytes = std::fs::metadata(meta_dir.join(&a.file)).map(|m| m.len()).unwrap_or(0);
                }
                let bytes = serde_json::to_vec_pretty(&meta).map_err(|e| e.to_string())?;
                if bytes.len() as u64 > MAX_META_BYTES {
                    return Err(format!("{META} size {} exceeds limit {MAX_META_BYTES}", bytes.len()));
                }
                write_atomic_private(&meta_dir.join(META), &bytes).map_err(|e| e.to_string())?;
                Ok::<_, String>(meta.label)
            })
            .await;
            match written {
                Some(Ok(label)) => {
                    let cleanup = state.clone();
                    let _ = blocking(move || prune(&cleanup.container_backups, &label, keep)).await;
                }
                Some(Err(e)) => {
                    result = Err(format!("writing {META}: {e}"));
                }
                None => {
                    result = Err(format!("writing {META}: internal"));
                }
            }
        }
        let (made, failed) = (state.clone(), result.is_err());
        blocking(move || {
            // One that could not be removed stays noted, for the next start.
            if !failed || std::fs::remove_dir_all(&dir).is_ok() {
                made.container_backups.forget_unfinished(&dir);
            }
        })
        .await;
        finish(&state, &job2, &format!("container backup {id}"), result).await;
    });
    Ok(job)
}

/// Writes backup [id] back into the volumes and folders it came from, its
/// containers (those still there, by name) stopped meanwhile and started
/// again if they ran.
pub async fn restore(state: &Arc<AppState>, id: &str) -> Result<Arc<Job>, Refusal> {
    let backups = &state.container_backups;
    let meta = backups.meta(id).ok_or_else(|| refusal(404, "notFound"))?;
    let runtime = runtime(state).await?;
    let names: Vec<String> = meta.containers.iter().map(|c| c.name.clone()).collect();
    let meta_archives: Vec<(Mount, String)> = meta
        .archives
        .iter()
        .filter(|a| !a.mount.is_system())
        .map(|a| (a.mount.clone(), a.file.clone()))
        .collect();
    let state_for_check = state.clone();
    let restore_archives = blocking(move || {
        let mut out = Vec::with_capacity(meta_archives.len());
        for (mount, file) in meta_archives {
            if !valid_archive_file(&file) {
                return Err(refusal(400, "invalidBackupMetadata"));
            }
            let Some(resolved_mount) = resolve_restore_mount(&mount, &state_for_check.remote_access.fs.roots) else {
                return Err(refusal(400, "invalidBackupMetadata"));
            };
            out.push((resolved_mount, file));
        }
        Ok(out)
    })
    .await
    .ok_or_else(|| refusal(500, "internal"))??;
    let job = backups.begin(JobKind::Restore)?;
    let job_guard = FinishOnDrop(job.clone());
    // Inspect running containers after claiming the job so recovery cannot
    // start a container between inspection and the restore steps.
    let present = match run(state, &cb::named_command(runtime, &names)).await {
        Ok(out) => match inspect(state, runtime, &ids_of(&out)).await {
            Ok(present) => present,
            Err(r) => {
                job.finish(JobState::Failed, Some(r.error.into()));
                return Err(r);
            }
        },
        Err(r) => {
            job.finish(JobState::Failed, Some(r.error.into()));
            return Err(r);
        }
    };
    // Only containers this backup named: a filter by name matches a prefix
    // in some runtimes.
    let present: Vec<Inspected> = present.into_iter().filter(|c| names.contains(&c.name)).collect();
    let running: Vec<String> = present.into_iter().filter(|c| c.running).map(|c| c.id).collect();
    let dir = backups.dir(id).to_string_lossy().into_owned();
    let files: Vec<&str> = restore_archives.iter().map(|(_, file)| file.as_str()).collect();
    let verify: Vec<String> = cb::verify_command(runtime, &dir, &files).into_iter().collect();
    let replace: Vec<String> =
        restore_archives.iter().map(|(mount, file)| cb::restore_command(runtime, mount, &dir, file)).collect();
    let down = Down::of(runtime, running);
    audit(state, Outcome::Ok, format!("container backup {id} restore started")).await;
    let (state, job2, id) = (state.clone(), job.clone(), id.to_string());
    tokio::spawn(async move {
        let _job_guard = job_guard;
        let steps = Steps::Restore { verify: &verify, replace: &replace };
        let result = run_while_down(&state.container_backups, &job2, runtime, down, steps).await;
        finish(&state, &job2, &format!("container backup {id} restore"), result).await;
    });
    Ok(job)
}

async fn finish(state: &AppState, job: &Job, what: &str, result: Result<(), String>) {
    match result {
        Ok(()) => {
            job.finish(JobState::Succeeded, None);
            audit(state, Outcome::Ok, format!("{what} done")).await;
        }
        Err(e) => {
            let cancelled = e == "cancelled";
            job.push(format!("✕ {e}"));
            job.finish(if cancelled { JobState::Cancelled } else { JobState::Failed }, Some(e.clone()));
            audit(state, Outcome::Error, format!("{what} failed: {e}")).await;
        }
    }
}

fn set_private(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = dir;
}

// -----------------------------------------------------------------------------
// Where they go, how many are kept, when they are made
// -----------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Settings {
    /// A folder backups go to (a backup disk's mount); `None` beside the
    /// database.
    pub destination: Option<String>,
    /// Backups of one label kept, the oldest removed past it; 0 keeps all.
    pub keep: u32,
}

#[derive(Debug, Clone, Serialize)]
pub struct Schedule {
    pub id: String,
    pub label: String,
    /// Container names: ids change when a project is recreated.
    pub containers: Vec<String>,
    pub project: bool,
    pub stop: bool,
    /// `daily` | `weekly`.
    pub every: String,
    /// `HH:MM`, the machine's time.
    pub at: String,
    /// Weekly: 0 Monday … 6 Sunday.
    pub weekday: Option<u8>,
    /// Overrides [`Settings::keep`] for this label.
    pub keep: Option<u32>,
    pub last_run: Option<String>,
    pub last_error: Option<String>,
    #[serde(skip)]
    created_at: String,
}

pub async fn settings(db: &sqlx::SqlitePool) -> Settings {
    let row: Option<(Option<String>, i64)> =
        sqlx::query_as("SELECT destination, keep FROM container_backup_settings WHERE id = 1").fetch_optional(db).await.ok().flatten();
    match row {
        Some((destination, keep)) => Settings { destination, keep: keep.max(0) as u32 },
        None => Settings { destination: None, keep: 7 },
    }
}

fn valid_archive_file(name: &str) -> bool {
    !name.is_empty()
        && name != "."
        && name != ".."
        && !name.contains('/')
        && !name.contains('\\')
        && !name.bytes().any(|b| b < 0x20 || b == 0x7f)
}

fn valid_volume_name(name: &str) -> bool {
    let bytes = name.as_bytes();
    (1..=255).contains(&bytes.len())
        && bytes[0].is_ascii_alphanumeric()
        && bytes.iter().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'.' | b'-'))
}

/// Whether [source] leads through a link to nothing: what it would be written
/// into cannot be told, so [`FsRoots::resolve_new`] cannot vouch for it.
fn is_dangling(source: &Path) -> bool {
    // Rebuilt from its components: `lstat` follows a link with a `/` after it.
    let source: PathBuf = source.components().collect();
    source
        .ancestors()
        .find(|p| std::fs::symlink_metadata(p).is_ok())
        .is_some_and(|p| std::fs::canonicalize(p).is_err())
}

/// [mount] as it may be written into: a bind by where it really is, links
/// followed as the runtime follows them, and `None` where that is a system
/// folder, the agent's own state or outside the roots.
fn resolve_restore_mount(mount: &Mount, fs_roots: &crate::core::fs_roots::FsRoots) -> Option<Mount> {
    match mount {
        Mount::Volume { name, destination } => {
            valid_volume_name(name).then(|| Mount::Volume {
                name: name.clone(),
                destination: destination.clone(),
            })
        }
        Mount::Bind { source, destination } => {
            if source.is_empty()
                || source.contains(':')
                || source.contains('\\')
                || source.bytes().any(|b| b < 0x20 || b == 0x7f)
                || source.split('/').any(|s| s == ".." || s == ".")
            {
                return None;
            }
            let p = Path::new(source);
            if !p.is_absolute() {
                return None;
            }
            if is_dangling(p) {
                return None;
            }
            let resolved = fs_roots.resolve_new(source).ok()?;
            fs_roots.check_mutable(&resolved).ok()?;
            let resolved_str = resolved.to_str()?;
            if resolved_str.contains(':')
                || resolved_str.contains('\\')
                || resolved_str.bytes().any(|b| b < 0x20 || b == 0x7f)
            {
                return None;
            }
            let canonical_mount = Mount::Bind {
                source: resolved_str.to_owned(),
                destination: destination.clone(),
            };
            if canonical_mount.is_system() {
                return None;
            }
            Some(canonical_mount)
        }
    }
}

/// A folder backups may go to: absolute, there, and one this agent can write
/// in (a disk mounted for it, `api::storage`'s Mount with its owner).
fn destination_ok(
    path: &str,
    fs_roots: &crate::core::fs_roots::FsRoots,
    active_destination: Option<&Path>,
) -> Result<PathBuf, Refusal> {
    let p = Path::new(path);
    if !p.is_absolute()
        || path.contains(':')
        || path.contains('\\')
        || path.bytes().any(|b| b < 0x20 || b == 0x7f)
        || path.split('/').any(|s| s == "..")
    {
        return Err(refusal(400, "invalidDestination"));
    }
    if !p.is_dir() {
        return Err(refusal(400, "destinationMissing"));
    }
    let canonical = fs_roots.resolve_existing(path).map_err(|_| refusal(400, "invalidDestination"))?;
    if !canonical.is_dir() {
        return Err(refusal(400, "destinationMissing"));
    }
    let dir_path = canonical.join(BACKUP_DIR);
    // Refuse a symlinked backup folder on both initial selection and subsequent
    // saves so first-save acceptance and retention updates stay consistent.
    if std::fs::symlink_metadata(&dir_path).is_ok_and(|m| m.file_type().is_symlink()) {
        return Err(refusal(400, "invalidDestination"));
    }
    let is_active = active_destination.is_some_and(|active| active == canonical);
    let dir = if is_active {
        // The active destination already has `canonical/BACKUP_DIR` protected
        // at runtime by `use_destination`, so `check_mutable` / `resolve_new`
        // would reject updates (such as changing `keep`) solely because of our
        // own protection.
        dir_path
    } else {
        if fs_roots.check_mutable(&canonical).is_err() {
            return Err(refusal(400, "invalidDestination"));
        }
        let dir_text = dir_path.to_str().ok_or_else(|| refusal(400, "invalidDestination"))?;
        let dir = fs_roots.resolve_new(dir_text).map_err(|_| refusal(400, "invalidDestination"))?;
        if fs_roots.check_mutable(&dir).is_err() {
            return Err(refusal(400, "invalidDestination"));
        }
        dir
    };
    std::fs::create_dir_all(&dir).map_err(|_| refusal(400, "destinationNotWritable"))?;
    set_private(&dir);
    let probe = dir.join(".sbm-write-test");
    std::fs::write(&probe, b"").map_err(|_| refusal(400, "destinationNotWritable"))?;
    let _ = std::fs::remove_file(probe);
    Ok(canonical)
}

pub async fn set_settings(state: &Arc<AppState>, next: Settings) -> Result<Settings, Refusal> {
    let requested = next.destination.as_deref().map(str::trim).filter(|d| !d.is_empty()).map(str::to_owned);
    let destination = match requested {
        Some(d) => {
            let state_for_check = state.clone();
            let resolved = blocking(move || {
                let active_root = state_for_check.container_backups.root();
                let active_destination = (active_root != state_for_check.container_backups.default_root())
                    .then(|| active_root.parent().and_then(|p| std::fs::canonicalize(p).ok()))
                    .flatten();
                destination_ok(&d, &state_for_check.remote_access.fs.roots, active_destination.as_deref())
            })
            .await
            .ok_or_else(|| refusal(500, "internal"))??;
            Some(resolved)
        }
        None => None,
    };
    sqlx::query(
        "INSERT INTO container_backup_settings (id, destination, keep) VALUES (1, ?, ?) \
         ON CONFLICT(id) DO UPDATE SET destination = excluded.destination, keep = excluded.keep",
    )
    .bind(destination.as_ref().map(|d| d.to_string_lossy().into_owned()))
    .bind(i64::from(next.keep))
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("container backups: {e}");
        refusal(500, "internal")
    })?;
    state.container_backups.use_destination(destination.as_deref());
    Ok(settings(&state.db).await)
}

/// Free bytes where backups go now.
/// Free space where backups go, asked off the async workers: the folder may
/// be on a USB or network disk.
pub async fn free_bytes(state: &AppState) -> Option<u64> {
    let root = state.container_backups.root();
    blocking(move || {
        let probe = root.ancestors().find(|p| p.exists())?.to_path_buf();
        sbm_fs::available_space(&probe).ok()
    })
    .await
    .flatten()
}

/// Every finished backup, newest first: [ContainerBackups::list] off the
/// async workers, which reads a file per backup.
pub async fn list(state: &Arc<AppState>) -> Vec<Meta> {
    let state = state.clone();
    blocking(move || state.container_backups.list()).await.unwrap_or_default()
}

/// [ContainerBackups::remove] off the async workers: a backup can be
/// gigabytes of files.
pub async fn remove(state: &Arc<AppState>, id: &str) -> Result<(), Refusal> {
    let (state, id) = (state.clone(), id.to_string());
    blocking(move || state.container_backups.remove(&id)).await.unwrap_or_else(|| Err(refusal(500, "internal")))
}

/// [f] on tokio's blocking pool; `None` if it panicked.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    tokio::task::spawn_blocking(f).await.map_err(|e| tracing::error!("container backups: {e}")).ok()
}

pub async fn schedules(db: &sqlx::SqlitePool) -> Vec<Schedule> {
    type Row = (String, String, String, bool, bool, String, String, Option<i64>, Option<i64>, Option<String>, Option<String>, String);
    let rows: Vec<Row> = sqlx::query_as(
        "SELECT id, label, containers, project, stop, every, at, weekday, keep, last_run, last_error, created_at FROM container_backup_schedule ORDER BY created_at",
    )
    .fetch_all(db)
    .await
    .unwrap_or_default();
    rows.into_iter()
        .map(|(id, label, containers, project, stop, every, at, weekday, keep, last_run, last_error, created_at)| Schedule {
            id,
            label,
            containers: serde_json::from_str(&containers).unwrap_or_default(),
            project,
            stop,
            every,
            at,
            weekday: weekday.map(|w| w as u8),
            keep: keep.map(|k| k.max(0) as u32),
            last_run,
            last_error,
            created_at,
        })
        .collect()
}

#[derive(Debug, Clone, Deserialize)]
pub struct NewSchedule {
    pub containers: Vec<String>,
    #[serde(default)]
    pub project: bool,
    #[serde(default = "yes")]
    pub stop: bool,
    pub every: String,
    pub at: String,
    pub weekday: Option<u8>,
    pub keep: Option<u32>,
}

fn yes() -> bool {
    true
}

pub(crate) fn time_ok(at: &str) -> bool {
    at.split_once(':').is_some_and(|(h, m)| {
        h.len() == 2 && m.len() == 2 && h.parse::<u8>().is_ok_and(|h| h < 24) && m.parse::<u8>().is_ok_and(|m| m < 60)
    })
}

pub async fn add_schedule(state: &AppState, new: NewSchedule) -> Result<Schedule, Refusal> {
    let named = |id: &str| (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.-".contains(&b));
    if new.containers.is_empty() || new.containers.len() > 64 || !new.containers.iter().all(|c| named(c)) {
        return Err(refusal(400, "invalidContainer"));
    }
    let weekly = match new.every.as_str() {
        "daily" => false,
        "weekly" => true,
        _ => return Err(refusal(400, "invalidSchedule")),
    };
    if !time_ok(&new.at) || weekly != new.weekday.is_some() || new.weekday.is_some_and(|w| w > 6) {
        return Err(refusal(400, "invalidSchedule"));
    }
    let id = crate::utils::secrets::random_hex(8).map_err(|_| refusal(500, "internal"))?;
    let label = new.containers[0].clone();
    sqlx::query(
        "INSERT INTO container_backup_schedule (id, label, containers, project, stop, every, at, weekday, keep, created_at) \
         VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
    )
    .bind(&id)
    .bind(&label)
    .bind(serde_json::to_string(&new.containers).unwrap_or_default())
    .bind(new.project)
    .bind(new.stop)
    .bind(&new.every)
    .bind(&new.at)
    .bind(new.weekday.map(i64::from))
    .bind(new.keep.map(i64::from))
    .bind(chrono::Utc::now().to_rfc3339())
    .execute(&state.db)
    .await
    .map_err(|e| {
        tracing::error!("container backups: {e}");
        refusal(500, "internal")
    })?;
    schedules(&state.db).await.into_iter().find(|s| s.id == id).ok_or_else(|| refusal(500, "internal"))
}

pub async fn remove_schedule(state: &AppState, id: &str) -> Result<(), Refusal> {
    let done = sqlx::query("DELETE FROM container_backup_schedule WHERE id = ?").bind(id).execute(&state.db).await.map_err(|_| refusal(500, "internal"))?;
    if done.rows_affected() == 0 { Err(refusal(404, "notFound")) } else { Ok(()) }
}

/// The time slot [s] last fell due at, before or at [now] (local).
fn due_since(s: &Schedule, now: chrono::DateTime<chrono::Local>) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::{Datelike, Duration as D, NaiveTime, TimeZone};
    let time = NaiveTime::parse_from_str(&s.at, "%H:%M").ok()?;
    let mut day = now.date_naive();
    for _ in 0..8 {
        let weekday_ok = s.weekday.is_none_or(|w| day.weekday().num_days_from_monday() == u32::from(w));
        if weekday_ok
            && let Some(at) = chrono::Local.from_local_datetime(&day.and_time(time)).earliest()
            && at <= now
        {
            return Some(at);
        }
        day -= D::days(1);
    }
    None
}

/// Whether [s] has a slot to make up for at [now]: one since it last ran, or
/// since it was made, so that a new one waits for its time.
fn is_due(s: &Schedule, now: chrono::DateTime<chrono::Local>) -> bool {
    let since = chrono::DateTime::parse_from_rfc3339(s.last_run.as_ref().unwrap_or(&s.created_at)).ok();
    due_since(s, now).is_some_and(|slot| since.is_none_or(|since| since < slot))
}

/// Removes the oldest backups of [label] past [keep] (0 keeps all).
fn prune(backups: &ContainerBackups, label: &str, keep: u32) {
    if keep == 0 {
        return;
    }
    let mut of: Vec<Meta> = backups.list().into_iter().filter(|m| m.label == label).collect();
    // Newest first already.
    for old in of.drain(..).skip(keep as usize) {
        if !valid_id(&old.id) {
            tracing::warn!("container backup: refusing to prune invalid id {}", old.id);
            continue;
        }
        if let Err(e) = std::fs::remove_dir_all(backups.dir(&old.id)) {
            tracing::warn!("container backup {}: removing past what is kept: {e}", old.id);
        }
    }
}

/// At start: the destination set, what a job cut short left behind put right,
/// and the schedule watched until the agent stops.
pub async fn start(state: Arc<AppState>) {
    let s = settings(&state.db).await;
    state.container_backups.use_destination(s.destination.as_deref().map(Path::new));
    clean_up(&state).await;
    let mut tick = tokio::time::interval(Duration::from_secs(60));
    // Delay instead of Burst so a long scheduled backup never triggers rapid-fire
    // back-to-back ticks that burn through RESTART_TRIES in milliseconds.
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
    loop {
        tick.tick().await;
        if start_left(&state).await {
            run_due(&state).await;
        }
    }
}

/// Ends what the agent before this one left of a job, and removes the backups it
/// did not finish.
async fn clean_up(state: &Arc<AppState>) {
    // A job begun already has ended the helper itself.
    if let Some(_guard) = state.container_backups.try_begin_exclusive() {
        if !state.container_backups.left.is_empty()
            && let Ok(runtime) = runtime(state).await
        {
            let _ = run(state, &cb::end_helper_command(runtime)).await;
        }
        let state = state.clone();
        blocking(move || state.container_backups.remove_unfinished()).await;
    }
    // Not waited for: a destination may take long to answer, or not at all.
    let state = state.clone();
    tokio::spawn(blocking(move || state.container_backups.remove_left()));
}

/// Starts the containers again that a job stopped and did not start: it ended
/// with the agent, or starting them failed. Returns `false` when the runtime is
/// unavailable so [`run_due`] does not burn a missed schedule slot at boot.
async fn start_left(state: &AppState) -> bool {
    let backups = &state.container_backups;
    let Some(_guard) = backups.try_begin_exclusive() else {
        return false;
    };
    let b = backups.clone();
    let left = match blocking(move || b.left_stopped()).await {
        Some(Ok(left)) => left,
        Some(Err(e)) => {
            tracing::warn!("container backups: reading {UNDERWAY}: {e}");
            Vec::new()
        }
        None => Vec::new(),
    };
    if left.is_empty() {
        return true;
    }
    let Ok(runtime) = runtime(state).await else {
        // Runtime unavailable (e.g. still starting at boot): do not consume
        // retry budgets before an actual start command can be attempted.
        return false;
    };
    // One by one: one removed since fails, and keeps no other from starting.
    let mut looks = Vec::new();
    for id in left {
        let ids = std::slice::from_ref(&id);
        let look = if inspect(state, runtime, ids).await.is_ok_and(|found| found.iter().any(|c| c.running)) {
            Look::Running
        } else if run(state, &cb::lifecycle_command(runtime, ids, true)).await.is_ok() {
            tracing::info!("container {id} started again after a backup was cut short");
            Look::Started
        } else {
            Look::Failed
        };
        looks.push((id, look));
    }
    let b = backups.clone();
    let give_up = blocking(move || b.note_looks(&looks)).await.unwrap_or_default();
    if !give_up.is_empty() {
        tracing::error!("containers stopped for a backup do not start again: {}", give_up.join(" "));
    }
    true
}

async fn run_due(state: &Arc<AppState>) {
    let now = chrono::Local::now();
    for s in schedules(&state.db).await {
        if !is_due(&s, now) {
            continue;
        }
        if state.container_backups.busy() {
            return;
        }
        let result = scheduled(state, &s).await;
        // Do not consume a schedule slot when the runtime is still starting up
        // or another backup/restore claimed the lock concurrently.
        if matches!(&result, Err(e) if e == "busy" || e == "noRuntime") {
            return;
        }
        let _ = sqlx::query("UPDATE container_backup_schedule SET last_run = ?, last_error = ? WHERE id = ?")
            .bind(now.to_rfc3339())
            .bind(result.err())
            .bind(&s.id)
            .execute(&state.db)
            .await;
    }
}

/// Runs schedule [s] now and waits for it.
async fn scheduled(state: &Arc<AppState>, s: &Schedule) -> Result<(), String> {
    let runtime = runtime(state).await.map_err(|r| r.error.to_string())?;
    let ids = ids_of(&run(state, &cb::named_command(runtime, &s.containers)).await.map_err(|r| r.error.to_string())?);
    if ids.is_empty() {
        return Err("notFound".into());
    }
    let job = back_up(state, &ids, s.project, s.stop, s.keep).await.map_err(|r| r.error.to_string())?;
    match job.done().await {
        JobState::Succeeded => Ok(()),
        _ => Err(job.view(u64::MAX).error.unwrap_or_else(|| "failed".into())),
    }
}

/// Whether [source] is in the folder the web apps share, by name or by where
/// a link leads.
fn is_shared(source: &Path, shared_root: &Path) -> bool {
    source.starts_with(shared_root)
        || match (std::fs::canonicalize(source), std::fs::canonicalize(shared_root)) {
            (Ok(source), Ok(root)) => source.starts_with(root),
            _ => false,
        }
}

/// [mount] as it is to be read ([`resolve_restore_mount`]), or why it is left
/// out.
fn archivable(
    mount: &Mount,
    shared_root: &Path,
    fs_roots: &crate::core::fs_roots::FsRoots,
) -> Result<Mount, &'static str> {
    if mount.is_system() {
        return Err("system");
    }
    if let Mount::Bind { source, .. } = mount {
        let source = Path::new(source);
        if !source.is_dir() {
            return Err("notFolder");
        }
        if is_shared(source, shared_root) {
            return Err("shared");
        }
    }
    resolve_restore_mount(mount, fs_roots).ok_or("system")
}

/// Parses `du -sb` stdout (apparent bytes) into bytes.
fn parse_du_sb_bytes(stdout: &str) -> Option<u64> {
    stdout.split_whitespace().next()?.parse::<u64>().ok()
}

/// What [mounts] hold, in bytes, as `du -sb` sees them from a throwaway
/// container; `None` when it cannot be told.
async fn estimate(state: &AppState, runtime: ContainerType, mounts: &[&Mount]) -> Option<u64> {
    let mut total: u64 = 0;
    for m in mounts {
        let out = run(state, &cb::size_command(runtime, m)).await.ok()?;
        total = total.saturating_add(parse_du_sb_bytes(&out)?);
    }
    Some(total)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    use sbm_parser::script::shell_quote_unix;

    #[test]
    fn a_schedule_falls_due_at_its_slot() {
        use chrono::TimeZone;
        let at = |y, mo, d, h, mi| chrono::Local.with_ymd_and_hms(y, mo, d, h, mi, 0).unwrap();
        let mut s = Schedule {
            id: "x".into(),
            label: "x".into(),
            containers: vec!["web".into()],
            project: false,
            stop: true,
            every: "daily".into(),
            at: "03:30".into(),
            weekday: None,
            keep: None,
            last_run: None,
            last_error: None,
            created_at: at(2026, 10, 1, 0, 0).to_rfc3339(),
        };
        // 2026-10-11 is a Sunday.
        assert_eq!(due_since(&s, at(2026, 10, 11, 9, 0)), Some(at(2026, 10, 11, 3, 30)));
        assert_eq!(due_since(&s, at(2026, 10, 11, 3, 0)), Some(at(2026, 10, 10, 3, 30)));
        s.weekday = Some(6);
        assert_eq!(due_since(&s, at(2026, 10, 14, 12, 0)), Some(at(2026, 10, 11, 3, 30)));
        s.weekday = Some(0);
        assert_eq!(due_since(&s, at(2026, 10, 14, 12, 0)), Some(at(2026, 10, 12, 3, 30)));
        assert!(time_ok("00:00") && time_ok("23:59") && !time_ok("24:00") && !time_ok("3:30"));
    }

    #[test]
    fn a_new_schedule_waits_for_its_time() {
        use chrono::TimeZone;
        let at = |d, h, mi| chrono::Local.with_ymd_and_hms(2026, 10, d, h, mi, 0).unwrap();
        let mut s = Schedule {
            id: "x".into(),
            label: "x".into(),
            containers: vec!["web".into()],
            project: false,
            stop: true,
            every: "daily".into(),
            at: "03:30".into(),
            weekday: None,
            keep: None,
            last_run: None,
            last_error: None,
            created_at: at(11, 14, 0).to_rfc3339(),
        };
        assert!(!is_due(&s, at(11, 14, 1)), "today's slot was before it was made");
        assert!(!is_due(&s, at(12, 3, 29)));
        assert!(is_due(&s, at(12, 3, 30)));
        // One missed while the agent was off is made up for.
        s.last_run = Some(at(12, 3, 30).to_rfc3339());
        assert!(!is_due(&s, at(12, 9, 0)));
        assert!(is_due(&s, at(14, 9, 0)));
    }

    /// A job over containers that are a file saying what was done to them.
    #[cfg(unix)]
    struct Played {
        _tmp: tempfile::TempDir,
        backups: Arc<ContainerBackups>,
        job: Arc<Job>,
        said: PathBuf,
    }

    #[cfg(unix)]
    impl Played {
        fn new() -> Self {
            let tmp = tempfile::tempdir().unwrap();
            let backups = Arc::new(ContainerBackups::new(Some(&tmp.path().join("sbm.db"))));
            let job = backups.begin(JobKind::Backup).unwrap();
            Self { said: tmp.path().join("said"), _tmp: tmp, backups, job }
        }

        fn say(&self, word: &str) -> String {
            format!("echo {word} >> {}", shell_quote_unix(&self.said.to_string_lossy()))
        }

        fn said(&self) -> String {
            std::fs::read_to_string(&self.said).unwrap_or_default()
        }

        /// `web`, stopped with [stop].
        fn web(&self, stop: String) -> Down {
            Down { ids: vec!["web".into()], stop, starts: vec![("web".into(), self.say("start"))] }
        }

        async fn run(&self, down: Down, steps: Steps<'_>) -> Result<(), String> {
            run_while_down(&self.backups, &self.job, ContainerType::Docker, Some(down), steps).await
        }

        /// [Played::run], cancelled once [at] was said.
        async fn cancelled_at(&self, at: &str, down: Down, steps: Steps<'_>) -> Result<(), String> {
            let cancel = async {
                while !self.said().ends_with(&format!("{at}\n")) {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                self.job.cancel();
            };
            let both = async { tokio::join!(self.run(down, steps), cancel).0 };
            tokio::time::timeout(Duration::from_secs(20), both).await.unwrap()
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn containers_are_started_again_when_the_job_is_cancelled() {
        let p = Played::new();
        let steps = [format!("{}; sleep 30", p.say("archive"))];
        let result = p.cancelled_at("archive", p.web(p.say("stop")), Steps::Archive(&steps)).await;
        assert_eq!(result.unwrap_err(), "cancelled");
        assert_eq!(p.said(), "stop\narchive\nstart\n");
        assert!(p.backups.left_stopped().unwrap().is_empty());
    }

    /// A start sent before the stop is over would be of containers still running.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_cancel_while_containers_are_stopped_waits_for_that() {
        let p = Played::new();
        let stop = format!("{}; sleep 0.3; {}", p.say("stopping"), p.say("stopped"));
        let steps = [p.say("archive")];
        let result = p.cancelled_at("stopping", p.web(stop), Steps::Archive(&steps)).await;
        assert_eq!(result.unwrap_err(), "cancelled");
        assert_eq!(p.said(), "stopping\nstopped\nstart\n");
        assert!(p.backups.left_stopped().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn precancelled_job_does_not_stop_or_record_containers() {
        let p = Played::new();
        p.job.cancel();
        let err = p.run(p.web(p.say("stop")), Steps::Archive(&["echo step".into()])).await.unwrap_err();
        assert_eq!(err, "cancelled");
        assert_eq!(p.said(), "");
        assert!(p.backups.left_stopped().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn containers_whose_stop_did_not_end_are_looked_at_again() {
        let p = Played::new();
        let err = p.run(p.web("exit 1".into()), Steps::Archive(&[p.say("archive")])).await.unwrap_err();
        assert!(err.starts_with("stopping containers failed:"), "{err}");
        assert_eq!(p.said(), "start\n");
        assert_eq!(p.backups.left_stopped().unwrap(), ["web"], "the runtime may still stop it");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn half_a_restore_starts_nothing() {
        for cancel in [true, false] {
            let p = Played::new();
            let verify = [p.say("verify")];
            let replace = [format!("{}; {}", p.say("wipe"), if cancel { "sleep 30" } else { "exit 1" })];
            let steps = Steps::Restore { verify: &verify, replace: &replace };
            let down = p.web(p.say("stop"));
            let result = if cancel { p.cancelled_at("wipe", down, steps).await } else { p.run(down, steps).await };
            assert!(result.is_err());
            assert_eq!(p.said(), "stop\nverify\nwipe\n");
            assert!(p.backups.left_stopped().unwrap().is_empty(), "nor does an agent started later");
        }
    }

    /// An agent started later would start them on half their data.
    #[cfg(unix)]
    #[tokio::test]
    async fn nothing_is_replaced_while_the_containers_are_still_to_be_started() {
        let p = Played::new();
        let file = shell_quote_unix(&p.backups.default_root.join(UNDERWAY).to_string_lossy());
        let steps = Steps::Restore { verify: &[format!("rm {file} && mkdir {file}")], replace: &[p.say("wipe")] };
        let err = p.run(p.web(p.say("stop")), steps).await.unwrap_err();
        assert!(err.starts_with("keeping what is stopped:"), "{err}");
        assert_eq!(p.said(), "stop\nstart\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_restore_of_a_broken_archive_changes_nothing() {
        let p = Played::new();
        let replace = [p.say("wipe")];
        let steps = Steps::Restore { verify: &["exit 1".into()], replace: &replace };
        assert!(p.run(p.web(p.say("stop")), steps).await.is_err());
        assert_eq!(p.said(), "stop\nstart\n");
        assert!(p.backups.left_stopped().unwrap().is_empty());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restart_failure_is_reported_and_only_failed_containers_stay_recorded() {
        let p = Played::new();
        let down = Down {
            ids: vec!["broken".into(), "healthy".into()],
            stop: p.say("stop"),
            starts: vec![("broken".into(), "exit 1".into()), ("healthy".into(), p.say("start-healthy"))],
        };
        let err = p.run(down, Steps::Archive(&["exit 3".into()])).await.unwrap_err();
        assert!(err.contains("exited with 3"), "{err}");
        assert!(err.contains("restarting containers failed: broken"), "{err}");
        assert_eq!(p.said(), "stop\nstart-healthy\n");
        assert_eq!(p.backups.left_stopped().unwrap(), ["broken"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn restart_failure_after_successful_steps_describes_restart_failure() {
        let p = Played::new();
        let down = Down { ids: vec!["web".into()], stop: "true".into(), starts: vec![("web".into(), "exit 1".into())] };
        let err = p.run(down, Steps::Archive(&["true".into()])).await.unwrap_err();
        assert!(err.starts_with("restarting containers failed:"), "{err}");
        assert!(err.contains("web"), "{err}");
        assert_eq!(p.backups.left_stopped().unwrap(), ["web"]);
    }

    #[test]
    fn recovery_and_jobs_are_mutually_exclusive() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = ContainerBackups::new(Some(&tmp.path().join("sbm.db")));
        let guard = backups.try_begin_exclusive().expect("idle allows exclusive");
        assert!(backups.begin(JobKind::Backup).is_err(), "job blocked during exclusive");
        assert!(backups.try_begin_exclusive().is_none(), "second exclusive blocked");
        drop(guard);

        let job = backups.begin(JobKind::Backup).unwrap();
        assert!(backups.try_begin_exclusive().is_none(), "exclusive blocked while job runs");
        job.finish(JobState::Succeeded, None);
        assert!(backups.try_begin_exclusive().is_some(), "finished job allows exclusive");
    }

    #[test]
    fn restart_failures_are_counted_per_container_and_reset_on_new_episode() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = ContainerBackups::new(Some(&tmp.path().join("sbm.db")));
        let fail = |ids: &[&str]| backups.note_looks(&ids.iter().map(|id| (id.to_string(), Look::Failed)).collect::<Vec<_>>());
        backups.note_stopped(&["old".into()]).unwrap();
        for _ in 0..(RESTART_TRIES - 1) {
            assert!(fail(&["old"]).is_empty());
        }
        // A fresh stop episode for `reset` gets a full retry budget even if it
        // previously failed nearly to the limit.
        backups.note_stopped(&["reset".into()]).unwrap();
        for _ in 0..(RESTART_TRIES - 1) {
            assert!(fail(&["reset"]).is_empty());
        }
        backups.forget_stopped(&["reset".into()]).unwrap();
        backups.note_stopped(&["reset".into(), "fresh".into()]).unwrap();

        assert_eq!(fail(&["old", "reset", "fresh"]), ["old"]);
        assert_eq!(backups.left_stopped().unwrap(), ["fresh", "reset"]);
    }

    #[test]
    fn a_container_left_stopped_is_watched_for_a_while() {
        // Found running while the runtime was still stopping it.
        let mut a = Attempts::default();
        assert_eq!(a.after(Look::Running), After::LookAgain);
        assert_eq!(a.after(Look::Started), After::LookAgain);
        for _ in 2..RUNNING_LOOKS {
            assert_eq!(a.after(Look::Running), After::LookAgain);
        }
        assert_eq!(a.after(Look::Running), After::Done);
        // Stopped by somebody since it was started.
        let mut a = Attempts::default();
        assert_eq!(a.after(Look::Started), After::LookAgain);
        assert_eq!(a.after(Look::Started), After::Done);
    }

    #[test]
    fn only_a_backup_that_was_never_finished_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = ContainerBackups::new(Some(&tmp.path().join("sbm.db")));
        let make = |id: &str, files: &[&str]| made(&backups.default_root, id, files);
        let cut_short = [
            make("20261011-013000-web", &["m1.tar.gz", "m12.tar.gz"]),
            make("20261015-013000-web", &[]),
            make("20261016-013000-web", &["m1.tar.gz", ".meta.json.deadbeef.part"]),
        ];
        let nested_dir = backups.default_root.join("20261014-013000-web");
        std::fs::create_dir_all(nested_dir.join("m1.tar.gz")).unwrap();
        let kept = [
            make("20261012-013000-web", &["m1.tar.gz", META]),
            make("20261013-013000-web", &["m1.tar.gz", "notes.txt"]),
            make("photos", &["m1.tar.gz"]),
            nested_dir,
        ];
        backups.remove_unfinished();
        assert!(cut_short.iter().all(|dir| !dir.exists()));
        assert!(kept.iter().all(|dir| dir.exists()));
    }

    #[test]
    fn at_a_destination_only_what_this_agent_began_is_removed() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("sbm.db");
        let shared = tmp.path().join("shared").join(BACKUP_DIR);
        let own = made(&shared, "20261011-013000-web", &["m1.tar.gz"]);
        let finished = made(&shared, "20261012-013000-web", &["m1.tar.gz", META]);
        let anothers = made(&shared, "20261013-013000-web", &["m1.tar.gz"]);
        let backups = ContainerBackups::new(Some(&db));
        backups.note_unfinished(&own).unwrap();
        backups.note_unfinished(&finished).unwrap();
        backups.note_stopped(&["web".into(), "db".into(), "web".into()]).unwrap();
        drop(backups);

        let next = ContainerBackups::new(Some(&db));
        assert_eq!(next.left.stopped, ["db", "web"]);
        next.use_destination(Some(&tmp.path().join("shared")));
        next.remove_unfinished();
        next.remove_left();
        assert!(!own.exists() && finished.exists() && anothers.exists());
        next.forget_stopped(&["web".into(), "db".into()]).unwrap();
        assert!(!next.default_root.join(UNDERWAY).exists());
    }

    #[test]
    fn what_is_kept_of_stopped_containers_is_not_written_over_unread() {
        let tmp = tempfile::tempdir().unwrap();
        let backups = ContainerBackups::new(Some(&tmp.path().join("sbm.db")));
        backups.note_stopped(&["web".into()]).unwrap();
        let file = backups.default_root.join(UNDERWAY);

        // More than is read of one.
        let mut long = std::fs::read(&file).unwrap();
        long.resize(MAX_UNDERWAY_BYTES as usize + 1, b' ');
        std::fs::write(&file, &long).unwrap();
        assert!(backups.left_stopped().is_err());
        assert!(backups.note_stopped(&["db".into()]).is_err());
        assert!(backups.forget_stopped(&["web".into()]).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), long);

        // One that does not parse is out of the way, and there to be read.
        std::fs::write(&file, "{").unwrap();
        backups.note_stopped(&["db".into()]).unwrap();
        assert_eq!(backups.left_stopped().unwrap(), ["db"]);
        assert_eq!(std::fs::read(file.with_extension("json.bad")).unwrap(), b"{");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn containers_that_cannot_be_kept_track_of_are_not_stopped() {
        let p = Played::new();
        std::fs::create_dir_all(p.backups.default_root.join(UNDERWAY)).unwrap();
        let err = p.run(p.web(p.say("stop")), Steps::Archive(&[p.say("archive")])).await.unwrap_err();
        assert!(err.starts_with("keeping what is stopped:"), "{err}");
        assert_eq!(p.said(), "");
    }

    /// A backup's folder in [root], of [files].
    fn made(root: &Path, id: &str, files: &[&str]) -> PathBuf {
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        for file in files {
            std::fs::write(dir.join(file), b"x").unwrap();
        }
        dir
    }

    #[test]
    fn ids_are_dated_slugs() {
        assert!(valid_id("20261011-013000-sbm-futo-immich"));
        for bad in ["../x", "20261011-013000-", "2026101-013000-x", "20261011-013000-A", "20261011-013000-x/y"] {
            assert!(!valid_id(bad), "{bad}");
        }
        assert_eq!(slug("sbm-futo-immich"), "sbm-futo-immich");
        assert_eq!(slug("My_App.v2"), "my-app-v2");
        assert_eq!(slug("..."), "backup");
    }

    #[test]
    fn du_sb_bytes_are_parsed() {
        assert_eq!(parse_du_sb_bytes("42000\t/sbm-src\n"), Some(42000));
        assert_eq!(parse_du_sb_bytes("0\t/sbm-src\n"), Some(0));
        assert_eq!(parse_du_sb_bytes(""), None);
        assert_eq!(parse_du_sb_bytes("du: bad"), None);
    }

    #[test]
    fn list_and_meta_reject_mismatched_ids_and_invalid_archive_or_destination() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("sbm.db");
        let backups = ContainerBackups::new(Some(&db));
        let valid = "20261011-013000-web";
        let dir = backups.dir(valid);
        std::fs::create_dir_all(&dir).unwrap();
        let poisoned = Meta {
            id: "../outside".into(),
            label: "web".into(),
            created_at: "2026-10-11T01:30:00Z".into(),
            stopped: false,
            containers: vec![],
            archives: vec![],
            skipped: vec![],
        };
        std::fs::write(dir.join(META), serde_json::to_vec(&poisoned).unwrap()).unwrap();
        assert!(backups.list().is_empty());
        assert!(backups.meta(valid).is_none());

        assert!(valid_archive_file("m1.tar.gz"));
        for bad in ["", ".", "..", "../m1.tar.gz", "a/b.tar.gz", r"a\b.tar.gz", "m1\n.tar.gz"] {
            assert!(!valid_archive_file(bad), "{bad}");
        }

        let canon = std::fs::canonicalize(tmp.path()).unwrap();
        let mut protected = crate::core::fs_roots::Protected::default();
        protected.tree(&canon.join("secret"));
        let roots = crate::core::fs_roots::FsRoots::from_canonical(vec![canon.clone()]).protecting(protected);

        // Volume names like `.`, `..`, `~`, or `-x` must be rejected.
        for bad_vol in [".", "..", "~", "-bad", "a/b", "a:b", ""] {
            assert!(
                resolve_restore_mount(
                    &Mount::Volume { name: bad_vol.into(), destination: "/data".into() },
                    &roots,
                )
                .is_none(),
                "volume {bad_vol} must be rejected"
            );
        }
        assert!(
            resolve_restore_mount(
                &Mount::Volume { name: "app_data-1.vol".into(), destination: "/data".into() },
                &roots,
            )
            .is_some()
        );
    }

    #[cfg(unix)]
    #[test]
    fn unix_destination_and_system_bind_checks() {
        let tmp = tempfile::tempdir().unwrap();
        let db = tmp.path().join("sbm.db");
        let backups = ContainerBackups::new(Some(&db));
        let canon = std::fs::canonicalize(tmp.path()).unwrap();
        let mut protected = crate::core::fs_roots::Protected::default();
        protected.tree(&canon.join("secret"));
        let roots = crate::core::fs_roots::FsRoots::from_canonical(vec![canon.clone()]).protecting(protected);
        std::fs::create_dir_all(canon.join("secret")).unwrap();
        assert!(destination_ok(canon.join("secret").to_str().unwrap(), &roots, None).is_err());
        assert!(destination_ok("/tmp/bad:dir", &roots, None).is_err());
        assert!(destination_ok(r"/tmp/bad\dir", &roots, None).is_err());

        // Saving settings again for the already-active destination must still
        // succeed (e.g. changing retention `keep`), while selecting its clean
        // parent remains rejected solely by runtime protection.
        let mnt = canon.join("mnt");
        let disk = mnt.join("disk");
        std::fs::create_dir_all(&disk).unwrap();
        let saved = destination_ok(disk.to_str().unwrap(), &roots, None).unwrap();
        backups.use_destination(Some(&saved));
        assert!(destination_ok(disk.to_str().unwrap(), &roots, Some(&saved)).is_ok());
        assert!(destination_ok(mnt.to_str().unwrap(), &roots, Some(&saved)).is_err());
        backups.use_destination(None);

        // A symlinked `serverbox-container-backups` folder must be rejected on
        // first save as well as subsequent updates.
        let sym_disk = mnt.join("sym_disk");
        let target_dir = mnt.join("target_dir");
        std::fs::create_dir_all(&sym_disk).unwrap();
        std::fs::create_dir_all(&target_dir).unwrap();
        std::os::unix::fs::symlink(&target_dir, sym_disk.join(BACKUP_DIR)).unwrap();
        assert!(destination_ok(sym_disk.to_str().unwrap(), &roots, None).is_err());
        assert!(destination_ok(sym_disk.to_str().unwrap(), &roots, Some(&sym_disk)).is_err());

        // A bind through a link is backed up, and restored where it leads.
        let sym_bind = mnt.join("sym_bind");
        std::os::unix::fs::symlink(&target_dir, &sym_bind).unwrap();
        let bind = |source: String| Mount::Bind { source, destination: "/data".into() };
        for source in [sym_bind.to_str().unwrap().to_owned(), format!("{}/", sym_bind.display())] {
            let real = bind(target_dir.to_str().unwrap().into());
            assert_eq!(archivable(&bind(source.clone()), &mnt.join("shared"), &roots), Ok(real.clone()));
            assert_eq!(resolve_restore_mount(&bind(source), &roots), Some(real));
        }
        let shared = mnt.join("shared");
        std::fs::create_dir(&shared).unwrap();
        std::os::unix::fs::symlink(&shared, mnt.join("to_shared")).unwrap();
        assert_eq!(archivable(&bind(mnt.join("to_shared").to_str().unwrap().into()), &shared, &roots), Err("shared"));
        // Not one that leads to the agent's state, to a system folder, or nowhere.
        for (name, to) in [("to_secret", canon.join("secret")), ("to_etc", "/etc".into()), ("dangling", mnt.join("gone"))] {
            let link = mnt.join(name);
            std::os::unix::fs::symlink(to, &link).unwrap();
            for source in [link.display().to_string(), format!("{}/", link.display()), format!("{}/below", link.display())] {
                let source = bind(source);
                assert_eq!(resolve_restore_mount(&source, &roots), None, "{source:?}");
            }
            let whole = crate::core::fs_roots::FsRoots::whole_filesystem();
            if name != "to_secret" {
                assert_eq!(resolve_restore_mount(&bind(link.to_str().unwrap().into()), &whole), None, "{name}");
            }
        }
        assert_eq!(
            archivable(&bind(target_dir.to_str().unwrap().into()), &mnt.join("shared"), &roots),
            Ok(bind(target_dir.to_str().unwrap().into())),
        );

        // Non-canonical system paths like `//etc` and `/./etc` must be rejected.
        let whole_roots = crate::core::fs_roots::FsRoots::whole_filesystem();
        for bad_bind in ["//etc", "/./etc", "/etc"] {
            assert!(
                resolve_restore_mount(
                    &Mount::Bind { source: bad_bind.into(), destination: "/data".into() },
                    &whole_roots,
                )
                .is_none(),
                "bind {bad_bind} must be rejected"
            );
        }
    }
}