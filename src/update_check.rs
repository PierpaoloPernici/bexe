//! Release update notifications.
//!
//! A default-on check against `https://github.com/PierpaoloPernici/bexe/releases/latest`
//! with a 24h positive-and-negative cache. The request carries no identifiers
//! or secrets, failures are silent, and every background filesystem and
//! network operation happens inside a detached worker thread so startup never
//! waits and stdout/OSC output stays untouched.

use crate::config::UpdateCheckMode;
#[cfg(feature = "update-check")]
use crate::platform;
use std::ffi::OsStr;
#[cfg(feature = "update-check")]
use std::sync::Once;
use std::sync::mpsc;
#[cfg(feature = "update-check")]
use std::thread;
#[cfg(feature = "update-check")]
use std::time::Duration;

/// Version this binary was built from.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Endpoint checked by the update flow; the redirect is never followed.
#[cfg(feature = "update-check")]
const LATEST_URL: &str = "https://github.com/PierpaoloPernici/bexe/releases/latest";

/// Cache lifetime for positive and negative results.
#[cfg(feature = "update-check")]
const CACHE_TTL: Duration = Duration::from_secs(24 * 60 * 60);

/// On-disk cache file name inside the platform cache directory; derived in
/// exactly one place so readers and writers can never disagree.
#[cfg(feature = "update-check")]
const CACHE_FILE_NAME: &str = "update-check.toml";

/// Stable cross-process lock file inside the cache directory. The file
/// itself is never removed: workers take a nonblocking exclusive OS file
/// lock (flock on Unix, `LockFileEx` on Windows) on it for the whole
/// check, so the lock is released automatically when a holding process
/// exits, however it exits.
#[cfg(feature = "update-check")]
const LOCK_FILE_NAME: &str = "update-check.lock";

/// Version of the on-disk cache format.
#[cfg(feature = "update-check")]
const CACHE_VERSION: u8 = 1;

/// Whole-client timeout for the update request.
#[cfg(feature = "update-check")]
const REQUEST_TIMEOUT: Duration = Duration::from_secs(2);

/// Shared rustls crypto provider installation.
///
/// The shared `reqwest` dependency uses `rustls-no-provider`, which makes
/// every `ClientBuilder::build()` panic unless a crypto provider was
/// installed first; this must therefore run before *any* reqwest client
/// build in the process, including tests.
///
/// `ring` is chosen because it keeps the binary small for what is at most
/// one request per day. rustls 0.23.48+ deprecates `ring::default_provider()`
/// because it lacks post-quantum key agreement; revisit if that becomes a
/// requirement or if ring is retired.
#[cfg(feature = "update-check")]
pub fn ensure_crypto_provider() {
    static PROVIDER: Once = Once::new();
    PROVIDER.call_once(|| {
        #[allow(
            deprecated,
            reason = "ring keeps the TLS stack small for a once-daily check; rustls deprecates it only for missing post-quantum support, which is not needed here."
        )]
        let _ = rustls::crypto::ring::default_provider().install_default();
    });
}

/// Builder for the local Basalt clients (`Controller`, `Monitor` and tests).
///
/// These clients talk plain HTTP to the configured listener only: they never
/// honor host proxies (a host proxy could redirect local traffic), and under
/// the `update-check` feature they pin an empty TLS root store so building
/// them never probes the OS certificate store they cannot use anyway.
pub fn local_client_builder() -> reqwest::blocking::ClientBuilder {
    #[cfg(feature = "update-check")]
    ensure_crypto_provider();
    let builder = reqwest::blocking::Client::builder().no_proxy();
    #[cfg(feature = "update-check")]
    let builder = builder.tls_certs_only(Vec::<reqwest::Certificate>::new());
    builder
}

/// Ready local Basalt client without a redirect-following policy override.
pub fn local_client() -> reqwest::Result<reqwest::blocking::Client> {
    local_client_builder()
        .redirect(reqwest::redirect::Policy::none())
        .build()
}

/// Background update-check handle. Poll [`UpdateCheck::poll`] from the TUI
/// loop; the worker thread is detached and never waited on at exit.
///
/// The worker fails closed for fetching: it creates and validates the
/// absolute app cache directory (symlinks and non-directories are
/// rejected) and holds a stable, nonblocking exclusive OS file lock for
/// the whole check, persisting a negative reservation before touching
/// the network, so concurrent launches fetch once and an interrupted
/// fetch still suppresses requests for the full window. Manual
/// `bexe check-update` attempts its check regardless.
///
/// The first received version is cached inside the handle, so polling keeps
/// returning it: a notice found on one surface (picker or dashboard) stays
/// visible on every surface that shares the handle.
pub struct UpdateCheck {
    receiver: mpsc::Receiver<String>,
    latest: Option<String>,
}

impl UpdateCheck {
    /// Returns the latest known update version, if one has been reported.
    pub fn poll(&mut self) -> Option<String> {
        if let Ok(latest) = self.receiver.try_recv() {
            self.latest = Some(latest);
        }
        self.latest.clone()
    }
}

/// Spawns the background startup check when enabled and on an interactive
/// terminal. All filesystem and network I/O happens inside the worker.
pub fn spawn(mode: UpdateCheckMode, flag_off: bool) -> Option<UpdateCheck> {
    spawn_gated(mode, flag_off, || {
        #[cfg(feature = "update-check")]
        {
            use std::io::IsTerminal;
            std::io::stdin().is_terminal() && std::io::stdout().is_terminal()
        }
        #[cfg(not(feature = "update-check"))]
        false
    })
}

/// Feature-off builds keep the API but never spawn or check.
#[cfg(not(feature = "update-check"))]
fn spawn_gated(
    _mode: UpdateCheckMode,
    _flag_off: bool,
    _interactive: impl FnOnce() -> bool,
) -> Option<UpdateCheck> {
    None
}

#[cfg(feature = "update-check")]
fn spawn_gated(
    mode: UpdateCheckMode,
    flag_off: bool,
    interactive: impl FnOnce() -> bool,
) -> Option<UpdateCheck> {
    spawn_with(
        mode,
        flag_off,
        std::env::var_os("BEXE_NO_UPDATE_CHECK").as_deref(),
        interactive,
        |sender, cache_dir| {
            // Fallible spawn: a thread that cannot start simply means no
            // background check; the failure is never surfaced.
            thread::Builder::new()
                .spawn(move || worker(sender, cache_dir.as_deref()))
                .is_ok()
        },
    )
}

/// Shared gating path: takes the raw `BEXE_NO_UPDATE_CHECK` value and starts
/// the worker through an injected starter that reports whether it started,
/// so tests exercise the gate and the failed-spawn path without spawning
/// threads, touching the network or the real cache directory.
#[cfg(feature = "update-check")]
fn spawn_with(
    mode: UpdateCheckMode,
    flag_off: bool,
    env_value: Option<&OsStr>,
    interactive: impl FnOnce() -> bool,
    start: impl FnOnce(mpsc::SyncSender<String>, Option<std::path::PathBuf>) -> bool,
) -> Option<UpdateCheck> {
    if !gate_allows(mode, flag_off, env_value, interactive()) {
        return None;
    }
    let (sender, receiver) = mpsc::sync_channel(1);
    // A failed spawn silently yields no handle: the startup check is
    // display-only and never blocks or fails the launcher.
    if !start(sender, platform::user_cache_dir()) {
        return None;
    }
    // Only the cache DIRECTORY crosses into the worker; every filesystem and
    // network operation happens inside it.
    Some(UpdateCheck {
        receiver,
        latest: None,
    })
}

/// Pure disable-wins precedence across config, environment and CLI flag,
/// plus the interactive-terminal gate.
pub fn gate_allows(
    mode: UpdateCheckMode,
    flag_off: bool,
    env_value: Option<&OsStr>,
    interactive: bool,
) -> bool {
    mode != UpdateCheckMode::Off && !flag_off && env_value != Some(OsStr::new("1")) && interactive
}

/// Manual `bexe check-update` report. Bypasses the cache read and refreshes
/// the cache; works even when the background check is opted out.
#[derive(Debug, serde::Serialize)]
pub struct Report {
    pub current: String,
    pub latest: String,
    pub update_available: bool,
}

/// Check failure with an optional server-requested retry delay.
#[derive(Debug, thiserror::Error)]
#[error("{message}")]
pub struct UpdateError {
    message: String,
    retry_after: Option<u64>,
}

impl UpdateError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            retry_after: None,
        }
    }
}

/// Runs a manual update check: no cache read, cache refreshed best-effort.
pub fn check_now() -> Result<Report, UpdateError> {
    #[cfg(not(feature = "update-check"))]
    {
        Err(UpdateError::new(
            "update check is not compiled into this build (built without the update-check feature)",
        ))
    }
    #[cfg(feature = "update-check")]
    {
        let outcome = update_client().and_then(|client| fetch_latest(&client));
        let entry = match &outcome {
            Ok(latest) => CacheFile {
                v: CACHE_VERSION,
                checked_at: unix_now(),
                latest: Some(latest.clone()),
                retry_after: None,
            },
            // A manual check refreshes the negative cache too, including any
            // server-requested retry delay; write errors stay invisible.
            Err(error) => CacheFile {
                v: CACHE_VERSION,
                checked_at: unix_now(),
                latest: None,
                retry_after: error.retry_after,
            },
        };
        // Best-effort cache refresh through the same validated anchored
        // handle; the manual network check above runs even when the cache
        // directory is unusable.
        if let Some(cache_dir) = platform::user_cache_dir()
            .as_deref()
            .filter(|dir| dir.is_absolute())
            .and_then(|dir| open_cache_dir(dir).ok())
        {
            cache_dir.write_cache(&entry);
        }
        let latest = outcome?;
        Ok(Report {
            current: CURRENT_VERSION.to_owned(),
            update_available: is_newer(&latest),
            latest,
        })
    }
}

// ---------------------------------------------------------------------------
// Feature-gated internals
// ---------------------------------------------------------------------------

#[cfg(feature = "update-check")]
fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|elapsed| elapsed.as_secs())
        .unwrap_or_default()
}

/// True when `latest` is strictly newer than the running version, compared
/// by SemVer precedence only: build metadata never decides, so a build-tagged
/// release equal to the running version is not an update. Always
/// re-evaluated against the current binary so an upgrade clears stale
/// notices immediately.
#[cfg(feature = "update-check")]
fn is_newer(latest: &str) -> bool {
    let Ok(latest) = semver::Version::parse(latest) else {
        return false;
    };
    match semver::Version::parse(CURRENT_VERSION) {
        Ok(current) => latest.cmp_precedence(&current) == std::cmp::Ordering::Greater,
        Err(_) => false,
    }
}

/// Builds the update client inside the caller (worker or manual command):
/// system proxy honored, bundled webpki DER roots merged with a
/// `tls_certs_only(roots)` fallback for CA-less environments.
#[cfg(feature = "update-check")]
fn update_client() -> Result<reqwest::blocking::Client, UpdateError> {
    ensure_crypto_provider();
    let roots: Vec<reqwest::Certificate> = webpki_root_certs::TLS_SERVER_ROOT_CERTS
        .iter()
        .filter_map(|der| reqwest::Certificate::from_der(der.as_ref()).ok())
        .collect();
    let builder = || {
        reqwest::blocking::Client::builder()
            .timeout(REQUEST_TIMEOUT)
            .user_agent("bexe")
            .redirect(reqwest::redirect::Policy::none())
    };
    if let Ok(client) = builder().tls_certs_merge(roots.iter().cloned()).build() {
        return Ok(client);
    }
    builder()
        .tls_certs_only(roots)
        .build()
        .map_err(|error| UpdateError::new(format!("update client: {error}")))
}

/// GETs the latest-release endpoint without following redirects and parses
/// the strict `Location` redirect into a version string.
#[cfg(feature = "update-check")]
fn fetch_latest(client: &reqwest::blocking::Client) -> Result<String, UpdateError> {
    let response = client
        .get(LATEST_URL)
        .send()
        .map_err(|error| UpdateError::new(format!("update request: {error}")))?;
    let status = response.status().as_u16();
    let location = response
        .headers()
        .get(reqwest::header::LOCATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let retry_after = response
        .headers()
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|value| value.to_str().ok())
        .and_then(parse_retry_after);
    match parse_latest_tag(status, location.as_deref()) {
        Some(latest) => Ok(latest),
        None => Err(UpdateError {
            message: format!("unexpected GitHub response (HTTP {status})"),
            retry_after,
        }),
    }
}

/// Strict `Location` validation: only a 302 (tolerating 301) counts, and the
/// redirect must point at `github.com`, the exact tag path prefix, a single
/// path segment, percent-decoded, with one leading `v` stripped and valid
/// semver. GitHub's `/releases/latest` redirect is undocumented web-UI
/// behavior, so anything unexpected is treated as a failed check rather than
/// trusted input.
#[cfg(feature = "update-check")]
fn parse_latest_tag(status: u16, location: Option<&str>) -> Option<String> {
    if status != 302 && status != 301 {
        return None;
    }
    let location = location?;
    // URL parsing normalizes default ports away, so an explicit port must be
    // rejected from the raw authority before parsing.
    if let Some(authority) = location.find("//").map(|start| {
        let rest = &location[start + 2..];
        &rest[..rest.find('/').unwrap_or(rest.len())]
    }) && authority.contains(':')
    {
        return None;
    }
    let url = reqwest::Url::parse(location).ok()?;
    // Only https counts: any other scheme is a failed check, never trusted.
    if url.scheme() != "https" || url.host_str()? != "github.com" {
        return None;
    }
    // Only the plain origin and path are acceptable: no query string,
    // fragment or userinfo.
    if url.query().is_some()
        || url.fragment().is_some()
        || !url.username().is_empty()
        || url.password().is_some()
        || url.port().is_some()
    {
        return None;
    }
    let segment = url
        .path()
        .strip_prefix("/PierpaoloPernici/bexe/releases/tag/")?;
    if segment.is_empty() || segment.contains('/') {
        return None;
    }
    let decoded = percent_decode(segment)?;
    let version = decoded.strip_prefix('v').unwrap_or(&decoded);
    semver::Version::parse(version).ok()?;
    Some(version.to_owned())
}

#[cfg(feature = "update-check")]
fn percent_decode(input: &str) -> Option<String> {
    let bytes = input.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' {
            if index + 2 >= bytes.len() {
                return None;
            }
            let hex = std::str::from_utf8(&bytes[index + 1..index + 3]).ok()?;
            decoded.push(u8::from_str_radix(hex, 16).ok()?);
            index += 3;
        } else {
            decoded.push(bytes[index]);
            index += 1;
        }
    }
    String::from_utf8(decoded).ok()
}

/// Parses a delta-seconds `Retry-After` value; HTTP-date forms are ignored.
#[cfg(feature = "update-check")]
fn parse_retry_after(value: &str) -> Option<u64> {
    value.trim().parse().ok()
}

#[cfg(feature = "update-check")]
fn worker(sender: mpsc::SyncSender<String>, cache_dir: Option<&std::path::Path>) {
    worker_with(sender, cache_dir, unix_now, || {
        update_client().and_then(|client| fetch_latest(&client))
    })
}

/// The complete background-check flow with the fetch and the current time
/// injected. Fetching fails closed: the app cache directory is created and
/// validated first (an absolute, real directory or nothing happens), then
/// the whole check runs under a nonblocking exclusive OS file lock — one
/// background check per cache directory, released automatically if the
/// process exits — re-checking cache freshness under the lock and
/// reserving a negative entry before the request, so an interrupted fetch
/// still suppresses requests for the full window. Manual `bexe
/// check-update` still attempts its check without any of this. All cache,
/// lock and network I/O stays inside this worker path and is best-effort.
///
/// The clock is injected and sampled twice: once before the first cache
/// check and again after the lock is held. Every locked decision — the
/// freshness re-check, the reservation timestamp and the final writes —
/// uses the locked sample, so a pause between the checks cannot make a
/// cache that is fresh under the locked clock look stale (or vice versa).
#[cfg(feature = "update-check")]
fn worker_with(
    sender: mpsc::SyncSender<String>,
    cache_dir: Option<&std::path::Path>,
    clock: impl Fn() -> u64,
    fetch: impl Fn() -> Result<String, UpdateError>,
) {
    // Fail closed: without an absolute cache directory no persistent
    // reservation is possible, so a background fetch must not happen.
    let Some(path) = cache_dir.filter(|dir| dir.is_absolute()) else {
        return;
    };
    // Create and validate the anchored cache directory before any read,
    // lock or reservation; anything unexpected skips the fetch silently.
    let Ok(cache) = open_cache_dir(path) else {
        return;
    };
    // Fail closed on an unreadable cache entry: neither fetch nor
    // overwrite happens, the notice is simply skipped.
    let now = clock();
    match fresh_entry(&cache, now) {
        Ok(Some(entry)) => {
            deliver_notice(&sender, entry);
            return;
        }
        Ok(None) => {}
        Err(()) => return,
    }
    // One background fetch at a time across processes: a held lock means
    // another check is already in progress. The lock file is stable and
    // never removed; only the OS lock is released.
    let Some(_lock) = cache.try_lock() else {
        return;
    };
    // Re-sample the clock under the lock: the locked sample governs the
    // freshness double-check, the reservation and every later write.
    let now = clock();
    // Double-check under the lock: the winner of an earlier concurrent
    // attempt may have refreshed the cache while this one was locking.
    match fresh_entry(&cache, now) {
        Ok(Some(entry)) => {
            deliver_notice(&sender, entry);
            return;
        }
        Ok(None) => {}
        Err(()) => return,
    }
    // Persist a negative reservation BEFORE fetching so an interrupted or
    // killed fetch still suppresses background requests for the full
    // window. A failed reservation skips the fetch entirely.
    if !cache.write_cache(&CacheFile {
        v: CACHE_VERSION,
        checked_at: now,
        latest: None,
        retry_after: None,
    }) {
        return;
    }
    match fetch() {
        Ok(latest) => {
            cache.write_cache(&CacheFile {
                v: CACHE_VERSION,
                checked_at: now,
                latest: Some(latest.clone()),
                retry_after: None,
            });
            if is_newer(&latest) {
                let _ = sender.try_send(latest);
            }
        }
        Err(error) => {
            // Negative results are cached too, extended by Retry-After.
            cache.write_cache(&CacheFile {
                v: CACHE_VERSION,
                checked_at: now,
                latest: None,
                retry_after: error.retry_after,
            });
        }
    }
}

/// Returns the fresh cache entry, if any: a missing or stale entry leads
/// to a fetch while any fresh entry (positive or negative) suppresses it.
/// An entry that cannot be read at all is an error — callers fail closed
/// instead of fetching over an unusable cache entry.
#[cfg(feature = "update-check")]
fn fresh_entry(cache: &CacheDir, now: u64) -> Result<Option<CacheFile>, ()> {
    Ok(cache.read_cache()?.filter(|entry| is_fresh(entry, now)))
}

/// Reports the entry's notice, when it carries a version newer than the
/// running one.
#[cfg(feature = "update-check")]
fn deliver_notice(sender: &mpsc::SyncSender<String>, entry: CacheFile) {
    if let Some(latest) = entry.latest.filter(|latest| is_newer(latest)) {
        let _ = sender.try_send(latest);
    }
}

// ---------------------------------------------------------------------------
// Anchored cache directory (validated handle; symlinks never redirect I/O)
// ---------------------------------------------------------------------------
//
// Only the app cache directory itself and the entries inside it are
// validated and rejected on surprises. Ancestor components of the path
// are honored as the user configured them (for example a legitimately
// symlinked home or cache location): the cache is display-only and
// user-owned, so ancestors are environment configuration rather than
// untrusted input and are never walked or second-guessed here.

/// Maximum cache-file size read from disk. Anything larger is rejected
/// instead of parsed: the cache is written by this crate alone and is
/// tiny, so a large entry signals corruption or a hostile replacement.
#[cfg(feature = "update-check")]
const MAX_CACHE_BYTES: usize = 64 * 1024;

/// Opens (creating when missing) and validates the app cache directory
/// before any cache read, lock or reservation; failures fail closed.
///
/// Relative paths are rejected. On Unix the final component is opened
/// with `O_NOFOLLOW|O_DIRECTORY`, so a symlink or non-directory is
/// rejected instead of followed, and every cache, lock and temp operation
/// runs through `openat`/`renameat`/`unlinkat` on the held handle. On
/// Windows symlink and reparse-point entries are rejected before and
/// after creation and before each entry is used.
#[cfg(all(feature = "update-check", unix))]
struct CacheDir {
    dir: std::os::fd::OwnedFd,
}

/// The exclusive OS file lock guard: released on drop (and automatically
/// when the process exits); the stable lock file itself is never removed.
#[cfg(all(feature = "update-check", unix))]
type CheckLock = nix::fcntl::Flock<std::os::fd::OwnedFd>;

#[cfg(all(feature = "update-check", unix))]
fn open_cache_dir(path: &std::path::Path) -> std::io::Result<CacheDir> {
    use nix::fcntl::OFlag;
    use nix::sys::stat::Mode;
    if !path.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cache directory must be absolute",
        ));
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let dir = match nix::fcntl::open(path, flags, Mode::empty()) {
        Ok(dir) => dir,
        // Create the missing directory and reopen it: a racing symlink or
        // a non-directory in between still fails closed on the reopen.
        Err(nix::errno::Errno::ENOENT) => {
            std::fs::create_dir(path)?;
            nix::fcntl::open(path, flags, Mode::empty())?
        }
        Err(errno) => return Err(std::io::Error::from(errno)),
    };
    Ok(CacheDir { dir })
}

#[cfg(all(feature = "update-check", unix))]
impl CacheDir {
    /// Reads the cache through the anchored handle.
    ///
    /// `Ok(None)` means there is nothing usable to read: the entry is
    /// missing, corrupt or carries a foreign format version. `Err(())`
    /// means the entry exists but cannot be trusted as a regular cache
    /// file — a permission or I/O error, a symlink, a non-regular file
    /// (directory or FIFO) or an oversized file. The open uses
    /// `O_NONBLOCK` so opening a FIFO cannot stall, and the read is
    /// capped so an oversized file is rejected instead of consumed.
    fn read_cache(&self) -> Result<Option<CacheFile>, ()> {
        use nix::fcntl::OFlag;
        use nix::sys::stat::{Mode, SFlag, fstat};
        let file = match nix::fcntl::openat(
            &self.dir,
            CACHE_FILE_NAME,
            OFlag::O_RDONLY | OFlag::O_NONBLOCK | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
            Mode::empty(),
        ) {
            Ok(file) => file,
            // A missing entry simply means no cache yet.
            Err(nix::errno::Errno::ENOENT) => return Ok(None),
            // ELOOP is the symlink rejection; everything else is I/O we
            // cannot trust the entry through.
            Err(_) => return Err(()),
        };
        // Only a regular file is ever parsed: directories and FIFOs
        // (which O_NONBLOCK kept the open from stalling on) are refused.
        let stat = fstat(&file).map_err(|_| ())?;
        let file_type = SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT;
        if file_type != SFlag::S_IFREG {
            return Err(());
        }
        let mut bytes = Vec::new();
        let mut buffer = [0u8; 4096];
        loop {
            match nix::unistd::read(&file, &mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    bytes.extend_from_slice(&buffer[..count]);
                    if bytes.len() > MAX_CACHE_BYTES {
                        return Err(());
                    }
                }
                Err(nix::errno::Errno::EINTR) => continue,
                Err(_) => return Err(()),
            }
        }
        Ok(parse_cache(&bytes))
    }

    /// One nonblocking exclusive claim attempt on the stable lock file.
    /// `None` means another background check holds the lock or the entry
    /// is unusable (symlink, non-regular, oversized); the fetch is skipped.
    fn try_lock(&self) -> Option<CheckLock> {
        use nix::fcntl::{Flock, FlockArg, OFlag};
        use nix::sys::stat::{Mode, SFlag, fstat};
        let file = nix::fcntl::openat(
            &self.dir,
            LOCK_FILE_NAME,
            OFlag::O_RDWR
                | OFlag::O_CREAT
                | OFlag::O_NONBLOCK
                | OFlag::O_NOFOLLOW
                | OFlag::O_CLOEXEC,
            Mode::S_IRUSR | Mode::S_IWUSR,
        )
        .ok()?;
        // Only a regular, small lock file is usable: a FIFO (kept
        // nonblocking above) or an oversized replacement skips the fetch.
        let stat = fstat(&file).ok()?;
        let file_type = SFlag::from_bits_truncate(stat.st_mode) & SFlag::S_IFMT;
        if file_type != SFlag::S_IFREG || stat.st_size > MAX_CACHE_BYTES as i64 {
            return None;
        }
        Flock::lock(file, FlockArg::LockExclusiveNonblock).ok()
    }

    /// Atomic best-effort write through a dedicated temp file created with
    /// `O_EXCL|O_NOFOLLOW` and mode 0600, renamed with `renameat`. Only a
    /// temp file this call created is ever removed.
    fn write_cache(&self, cache: &CacheFile) -> bool {
        use nix::fcntl::OFlag;
        use nix::sys::stat::Mode;
        use nix::unistd::UnlinkatFlags::NoRemoveDir;
        let Some(text) = toml::to_string(cache).ok() else {
            return false;
        };
        for candidate in 0..32 {
            let temp = format!("update-check.{}.{}.tmp", std::process::id(), candidate);
            let file = match nix::fcntl::openat(
                &self.dir,
                std::path::Path::new(&temp),
                OFlag::O_WRONLY
                    | OFlag::O_CREAT
                    | OFlag::O_EXCL
                    | OFlag::O_NOFOLLOW
                    | OFlag::O_CLOEXEC,
                Mode::S_IRUSR | Mode::S_IWUSR,
            ) {
                Ok(file) => file,
                // Someone else's file, symlink or debris holds this name:
                // never touch it, try the next candidate instead.
                Err(nix::errno::Errno::EEXIST | nix::errno::Errno::ELOOP) => continue,
                Err(_) => return false,
            };
            let written = write_fully(&file, text.as_bytes());
            if written
                && nix::fcntl::renameat(
                    &self.dir,
                    std::path::Path::new(&temp),
                    &self.dir,
                    CACHE_FILE_NAME,
                )
                .is_ok()
            {
                return true;
            }
            // Failure: clean up only the temp file this call created.
            let _ = nix::unistd::unlinkat(&self.dir, std::path::Path::new(&temp), NoRemoveDir);
            return false;
        }
        false
    }
}

/// Writes the whole buffer through a file descriptor.
#[cfg(all(feature = "update-check", unix))]
fn write_fully(fd: &std::os::fd::OwnedFd, bytes: &[u8]) -> bool {
    let mut offset = 0;
    while offset < bytes.len() {
        match nix::unistd::write(fd, &bytes[offset..]) {
            Ok(0) => return false,
            Ok(count) => offset += count,
            Err(nix::errno::Errno::EINTR) => continue,
            Err(_) => return false,
        }
    }
    true
}

/// The exclusive OS file lock guard holding the locked file handle: the
/// lock is released on drop (and automatically when the process exits);
/// the stable lock file itself is never removed.
#[cfg(all(feature = "update-check", windows))]
struct CheckLock {
    file: std::fs::File,
}

#[cfg(all(feature = "update-check", windows))]
impl Drop for CheckLock {
    fn drop(&mut self) {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::UnlockFileEx;
        use windows_sys::Win32::System::IO::OVERLAPPED;
        // The byte-range lock lives as long as the handle stays open;
        // unlocking releases it explicitly before the handle closes.
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        unsafe {
            UnlockFileEx(self.file.as_raw_handle(), 0, 1, 0, &mut overlapped);
        }
    }
}

/// True for symlink and reparse-point entries, which are never followed.
#[cfg(all(feature = "update-check", windows))]
fn is_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT;
    metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(all(feature = "update-check", windows))]
struct CacheDir {
    path: std::path::PathBuf,
}

#[cfg(all(feature = "update-check", windows))]
fn open_cache_dir(path: &std::path::Path) -> std::io::Result<CacheDir> {
    if !path.is_absolute() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cache directory must be absolute",
        ));
    }
    // A pre-existing entry at the app cache directory that is a symlink or
    // reparse point is rejected before anything is created through it.
    if let Ok(metadata) = std::fs::symlink_metadata(path)
        && (is_reparse_point(&metadata) || !metadata.is_dir())
    {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cache directory is not a real directory",
        ));
    }
    std::fs::create_dir_all(path)?;
    // Re-validate after creation so a racing reparse point cannot pass.
    let metadata = std::fs::symlink_metadata(path)?;
    if is_reparse_point(&metadata) || !metadata.is_dir() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "cache directory is not a real directory",
        ));
    }
    Ok(CacheDir {
        path: path.to_path_buf(),
    })
}

#[cfg(all(feature = "update-check", windows))]
impl CacheDir {
    /// Reads the cache through a verified entry.
    ///
    /// `Ok(None)` means there is nothing usable to read: the entry is
    /// missing, corrupt or carries a foreign format version. `Err(())`
    /// means the entry exists but cannot be trusted as a regular cache
    /// file — a permission or I/O error, a symlink or reparse point, a
    /// non-regular file or an oversized file. The handle comes from a
    /// non-reparse metadata check, and the read is capped.
    fn read_cache(&self) -> Result<Option<CacheFile>, ()> {
        use std::io::Read;
        let path = self.path.join(CACHE_FILE_NAME);
        let metadata = match std::fs::symlink_metadata(&path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(_) => return Err(()),
        };
        if !metadata.is_file() || is_reparse_point(&metadata) {
            return Err(());
        }
        if metadata.len() > MAX_CACHE_BYTES as u64 {
            return Err(());
        }
        let mut file = std::fs::File::open(&path).map_err(|_| ())?;
        let mut bytes = Vec::new();
        file.by_ref()
            .take(MAX_CACHE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .map_err(|_| ())?;
        if bytes.len() > MAX_CACHE_BYTES {
            return Err(());
        }
        Ok(parse_cache(&bytes))
    }

    /// One nonblocking exclusive claim attempt on the stable lock file via
    /// `LockFileEx`; `None` means another background check holds the lock
    /// or the entry is unusable (symlink/reparse point).
    fn try_lock(&self) -> Option<CheckLock> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::Storage::FileSystem::{
            LOCKFILE_EXCLUSIVE_LOCK, LOCKFILE_FAIL_IMMEDIATELY, LockFileEx,
        };
        use windows_sys::Win32::System::IO::OVERLAPPED;
        let path = self.path.join(LOCK_FILE_NAME);
        if let Ok(metadata) = std::fs::symlink_metadata(&path)
            && is_reparse_point(&metadata)
        {
            return None;
        }
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .open(&path)
            .ok()?;
        let metadata = file.metadata().ok()?;
        if !metadata.is_file()
            || is_reparse_point(&metadata)
            || metadata.len() > MAX_CACHE_BYTES as u64
        {
            return None;
        }
        let mut overlapped: OVERLAPPED = unsafe { std::mem::zeroed() };
        let locked = unsafe {
            LockFileEx(
                file.as_raw_handle(),
                LOCKFILE_EXCLUSIVE_LOCK | LOCKFILE_FAIL_IMMEDIATELY,
                0,
                1,
                0,
                &mut overlapped,
            )
        };
        (locked != 0).then(|| CheckLock { file })
    }

    /// Atomic best-effort write through a dedicated temp file created with
    /// `create_new` (never following or replacing an existing entry) and
    /// renamed into place. A symlinked or reparsed cache entry is never
    /// replaced; only a temp file this call created is ever removed.
    fn write_cache(&self, cache: &CacheFile) -> bool {
        use std::io::Write;
        let Some(text) = toml::to_string(cache).ok() else {
            return false;
        };
        let cache_path = self.path.join(CACHE_FILE_NAME);
        for candidate in 0..32 {
            let temp = self.path.join(format!(
                "update-check.{}.{}.tmp",
                std::process::id(),
                candidate
            ));
            let mut file = match std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&temp)
            {
                Ok(file) => file,
                // Someone else's file, symlink or debris holds this name:
                // never touch it, try the next candidate instead.
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(_) => return false,
            };
            let written = file.write_all(text.as_bytes()).and_then(|_| file.flush());
            drop(file);
            if std::fs::symlink_metadata(&cache_path)
                .is_ok_and(|metadata| is_reparse_point(&metadata))
            {
                let _ = std::fs::remove_file(&temp);
                return false;
            }
            if written.is_ok() && std::fs::rename(&temp, &cache_path).is_ok() {
                return true;
            }
            // Failure: clean up only the temp file this call created.
            let _ = std::fs::remove_file(&temp);
            return false;
        }
        false
    }
}

// ---------------------------------------------------------------------------
// Cache (versioned TOML, 24h TTL, atomic best-effort writes)
// ---------------------------------------------------------------------------

#[cfg(feature = "update-check")]
#[derive(Debug, Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
struct CacheFile {
    v: u8,
    checked_at: u64,
    #[serde(default)]
    latest: Option<String>,
    #[serde(default)]
    retry_after: Option<u64>,
}

/// Parses the on-disk cache format, ignoring corrupt or foreign-version
/// bytes.
#[cfg(feature = "update-check")]
fn parse_cache(bytes: &[u8]) -> Option<CacheFile> {
    let cache: CacheFile = toml::from_slice(bytes).ok()?;
    (cache.v == CACHE_VERSION).then_some(cache)
}

/// Maximum a server `Retry-After` may extend the 24h window: a wildly large
/// value can never suppress checks indefinitely.
#[cfg(feature = "update-check")]
const MAX_RETRY_AFTER: u64 = 7 * 24 * 60 * 60;

/// Tolerance for small clock skew: a `checked_at` slightly ahead of the
/// local clock ages as fresh, but a wildly future timestamp is stale so a
/// corrupted or hostile cache cannot keep the check silent forever.
#[cfg(feature = "update-check")]
const CLOCK_SKEW_TOLERANCE: u64 = 5 * 60;

/// Freshness: a capped `Retry-After` can extend, but never shorten, the
/// 24h window; small clock skew is tolerated and far-future timestamps are
/// treated as stale.
#[cfg(feature = "update-check")]
fn is_fresh(cache: &CacheFile, now: u64) -> bool {
    if cache.checked_at > now {
        return cache.checked_at - now <= CLOCK_SKEW_TOLERANCE;
    }
    let retry_after = cache.retry_after.unwrap_or_default().min(MAX_RETRY_AFTER);
    let ttl = CACHE_TTL.as_secs().max(retry_after);
    now - cache.checked_at < ttl
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Convenience for tests: the validated anchored handle for a path.
    #[cfg(feature = "update-check")]
    fn handle(dir: &std::path::Path) -> CacheDir {
        open_cache_dir(dir).unwrap()
    }

    #[cfg(feature = "update-check")]
    fn tag(status: u16, location: &str) -> Option<String> {
        parse_latest_tag(status, Some(location))
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn parses_strict_location_redirects() {
        for (location, expected) in [
            (
                "https://github.com/PierpaoloPernici/bexe/releases/tag/v0.3.0",
                "0.3.0",
            ),
            (
                "https://github.com/PierpaoloPernici/bexe/releases/tag/0.3.0",
                "0.3.0",
            ),
            (
                "https://github.com/PierpaoloPernici/bexe/releases/tag/v0.3%2E0",
                "0.3.0",
            ),
            (
                "https://github.com/PierpaoloPernici/bexe/releases/tag/v1.0.0-rc.1",
                "1.0.0-rc.1",
            ),
        ] {
            assert_eq!(tag(302, location).as_deref(), Some(expected), "{location}");
        }
        // 301 is tolerated like 302.
        assert_eq!(
            parse_latest_tag(
                301,
                Some("https://github.com/PierpaoloPernici/bexe/releases/tag/v0.3.0")
            ),
            Some("0.3.0".to_owned())
        );
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn rejects_non_redirect_statuses_and_malformed_locations() {
        const VALID: &str = "https://github.com/PierpaoloPernici/bexe/releases/tag/v0.3.0";
        for status in [200, 300, 303, 307, 308, 404, 429, 500] {
            assert_eq!(
                parse_latest_tag(status, Some(VALID)),
                None,
                "status {status}"
            );
        }
        for location in [
            "",
            "not a url",
            "http://github.com/PierpaoloPernici/bexe/releases/tag/v0.3.0",
            "https://example.com/PierpaoloPernici/bexe/releases/tag/v0.3.0",
            "https://github.com/other/repo/releases/tag/v0.3.0",
            "https://github.com/PierpaoloPernici/bexe/releases",
            "https://github.com/PierpaoloPernici/bexe/releases/tag/",
            "https://github.com/PierpaoloPernici/bexe/releases/tag/v0.3.0/extra",
            "https://github.com/PierpaoloPernici/bexe/releases/latest",
            "https://github.com/PierpaoloPernici/bexe/releases/tag/zzz",
            "https://github.com/PierpaoloPernici/bexe/releases/tag/1.2",
            "https://github.com/PierpaoloPernici/bexe/releases/tag/vv1.0.0",
            "https://github.com/PierpaoloPernici/bexe/releases/tag/v%zz0",
            "https://github.com/PierpaoloPernici/bexe/releases/tag/v0.3%",
        ] {
            assert_eq!(parse_latest_tag(302, Some(location)), None, "{location}");
        }
        assert_eq!(parse_latest_tag(302, None), None);
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn percent_decoding_and_v_prefix_are_exact() {
        // Percent-decoding happens before the single leading `v` is stripped.
        assert_eq!(
            parse_latest_tag(
                302,
                Some("https://github.com/PierpaoloPernici/bexe/releases/tag/v1.2%2E3")
            ),
            Some("1.2.3".to_owned())
        );
        assert_eq!(
            parse_latest_tag(
                302,
                Some("https://github.com/PierpaoloPernici/bexe/releases/tag/%760.3.0")
            ),
            Some("0.3.0".to_owned())
        );
        // Only one `v` is stripped.
        assert_eq!(
            parse_latest_tag(
                302,
                Some("https://github.com/PierpaoloPernici/bexe/releases/tag/vvv1.0.0")
            ),
            None
        );
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn rejects_url_components_beyond_origin_and_path() {
        const PREFIX: &str = "https://github.com/PierpaoloPernici/bexe/releases/tag/";
        for location in [
            format!("{PREFIX}v0.3.0?redirect=true"),
            format!("{PREFIX}v0.3.0#frag"),
            "https://user@github.com/PierpaoloPernici/bexe/releases/tag/v0.3.0".to_string(),
            "https://user:pass@github.com/PierpaoloPernici/bexe/releases/tag/v0.3.0".to_string(),
            "https://github.com:443/PierpaoloPernici/bexe/releases/tag/v0.3.0".to_string(),
            "https://github.com:8443/PierpaoloPernici/bexe/releases/tag/v0.3.0".to_string(),
        ] {
            assert_eq!(parse_latest_tag(302, Some(&location)), None, "{location}");
        }
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn retry_after_accepts_delta_seconds_only() {
        assert_eq!(parse_retry_after("120"), Some(120));
        assert_eq!(parse_retry_after(" 60 "), Some(60));
        assert_eq!(parse_retry_after("Wed, 21 Oct 2026 07:28:00 GMT"), None);
        assert_eq!(parse_retry_after("-5"), None);
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn cache_roundtrip_corruption_and_version() {
        let temp = tempfile::tempdir().unwrap();
        let dir = handle(temp.path());
        let cache = CacheFile {
            v: CACHE_VERSION,
            checked_at: 1_000,
            latest: Some("0.3.0".to_owned()),
            retry_after: None,
        };
        assert!(dir.write_cache(&cache));
        assert_eq!(dir.read_cache().unwrap().as_ref(), Some(&cache));

        // Corrupt and foreign-version files are ignored as missing.
        std::fs::write(temp.path().join(CACHE_FILE_NAME), "v = 2\nchecked_at = 1\n").unwrap();
        assert_eq!(dir.read_cache().unwrap(), None);
        std::fs::write(temp.path().join(CACHE_FILE_NAME), "not toml [[[").unwrap();
        assert_eq!(dir.read_cache().unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    #[cfg(feature = "update-check")]
    fn unreadable_cache_entry_is_an_error_not_a_silent_miss() {
        // A permission-denied cache entry must surface as Err so the
        // worker fails closed instead of overwriting it. Root bypasses
        // the permission bits, so the assertion is skipped for root.
        if nix::unistd::geteuid().is_root() {
            return;
        }
        let temp = tempfile::tempdir().unwrap();
        let dir = handle(temp.path());
        let entry = temp.path().join(CACHE_FILE_NAME);
        std::fs::write(
            &entry,
            format!(
                "v = {}\nchecked_at = 5\nlatest = \"9.9.9\"\n",
                CACHE_VERSION
            ),
        )
        .unwrap();
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&entry, std::fs::Permissions::from_mode(0o000)).unwrap();
        assert!(matches!(dir.read_cache(), Err(())));
        // The worker refuses to fetch or overwrite an unreadable entry.
        let calls = std::cell::Cell::new(0);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(temp.path()),
            || 1_000_000,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        drop(receiver);
        assert_eq!(calls.get(), 0);
    }

    #[cfg(unix)]
    #[test]
    #[cfg(feature = "update-check")]
    fn fifo_and_oversized_cache_entries_are_errors_not_a_silent_miss() {
        // A FIFO at the cache name cannot stall the open (O_NONBLOCK)
        // and is refused as a non-regular file; a huge file is refused
        // as oversized; neither ever triggers a fetch.
        let temp = tempfile::tempdir().unwrap();
        let dir = handle(temp.path());
        nix::unistd::mkfifo(
            &temp.path().join(CACHE_FILE_NAME),
            nix::sys::stat::Mode::S_IRUSR | nix::sys::stat::Mode::S_IWUSR,
        )
        .unwrap();
        assert!(matches!(dir.read_cache(), Err(())));
        let calls = std::cell::Cell::new(0);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(temp.path()),
            || 1_000_000,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        drop(receiver);
        assert_eq!(calls.get(), 0);

        // An oversized regular file is likewise refused, and a small
        // corrupt file remains a benign miss.
        let temp = tempfile::tempdir().unwrap();
        let dir = handle(temp.path());
        let oversized = vec![b'x'; MAX_CACHE_BYTES + 1];
        std::fs::write(temp.path().join(CACHE_FILE_NAME), &oversized).unwrap();
        assert!(matches!(dir.read_cache(), Err(())));
        let calls = std::cell::Cell::new(0);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(temp.path()),
            || 1_000_000,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        drop(receiver);
        assert_eq!(calls.get(), 0);

        // A directory at the cache name is refused, not silently skipped.
        let temp = tempfile::tempdir().unwrap();
        let dir = handle(temp.path());
        std::fs::create_dir(temp.path().join(CACHE_FILE_NAME)).unwrap();
        assert!(matches!(dir.read_cache(), Err(())));

        // Small corrupt files stay Ok(None): corruption alone is not an
        // error, the fetch proceeds normally.
        std::fs::remove_dir(temp.path().join(CACHE_FILE_NAME)).unwrap();
        std::fs::write(temp.path().join(CACHE_FILE_NAME), b"not toml [[[").unwrap();
        assert_eq!(dir.read_cache().unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    #[cfg(feature = "update-check")]
    fn symlinked_cache_entry_is_never_followed() {
        let temp = tempfile::tempdir().unwrap();
        let dir = handle(temp.path());
        // A symlink at the cache entry name is rejected instead of read
        // through: the target content never becomes the cache.
        let target = temp.path().join("target.toml");
        std::fs::write(
            &target,
            format!(
                "v = {}\nchecked_at = 5\nlatest = \"9.9.9\"\n",
                CACHE_VERSION
            ),
        )
        .unwrap();
        std::os::unix::fs::symlink(&target, temp.path().join(CACHE_FILE_NAME)).unwrap();
        assert!(matches!(dir.read_cache(), Err(())));
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn cache_ttl_negative_results_skew_and_upgrade_sensitivity() {
        let now = 1_000_000;
        let day = CACHE_TTL.as_secs();
        let positive = |latest: &str| CacheFile {
            v: CACHE_VERSION,
            checked_at: now,
            latest: Some(latest.to_owned()),
            retry_after: None,
        };
        // Fresh entries suppress the network in both directions.
        assert!(is_fresh(&positive("99.0.0"), now + day - 1));
        assert!(!is_fresh(&positive("99.0.0"), now + day));
        // Small clock skew ages as fresh, wildly future timestamps are stale.
        let skewed = CacheFile {
            checked_at: now + CLOCK_SKEW_TOLERANCE,
            ..positive("0.1.0")
        };
        assert!(is_fresh(&skewed, now));
        let far_future = CacheFile {
            checked_at: now + 24 * 60 * 60,
            ..positive("0.1.0")
        };
        assert!(!is_fresh(&far_future, now));
        // Retry-After extends the window but never shortens it.
        let throttled = CacheFile {
            retry_after: Some(2 * day),
            ..positive("0.1.0")
        };
        assert!(is_fresh(&throttled, now + day));
        let short = CacheFile {
            retry_after: Some(60),
            ..positive("0.1.0")
        };
        assert!(is_fresh(&short, now + day - 1));
        // Negative results cache like positive ones.
        let failed = CacheFile {
            v: CACHE_VERSION,
            checked_at: now,
            latest: None,
            retry_after: None,
        };
        assert!(is_fresh(&failed, now + day - 1));
        // Upgrade sensitivity: the notice is re-evaluated against the binary.
        assert!(!is_newer(CURRENT_VERSION));
        assert!(is_newer("999.0.0"));
        assert!(!is_newer("0.0.1"));
        assert!(!is_newer("nonsense"));
        // Build metadata never decides: a differently tagged build of the
        // running version is not an update, and a newer version still is.
        assert!(!is_newer(&format!("{CURRENT_VERSION}+build.1")));
        assert!(!is_newer(&format!("{CURRENT_VERSION}+build.2")));
        assert!(is_newer("999.0.0+build.1"));
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn retry_after_extension_is_capped_at_seven_days() {
        let now = 1_000_000;
        let week = 7 * 24 * 60 * 60;
        // A server `Retry-After` can only extend up to the 7-day cap.
        let capped = CacheFile {
            v: CACHE_VERSION,
            checked_at: now,
            latest: None,
            retry_after: Some(u64::MAX),
        };
        assert!(is_fresh(&capped, now + week - 1));
        assert!(!is_fresh(&capped, now + week));
        // A sane Retry-After below the cap is honored as-is.
        let honored = CacheFile {
            v: CACHE_VERSION,
            checked_at: now,
            latest: None,
            retry_after: Some(2 * CACHE_TTL.as_secs()),
        };
        assert!(is_fresh(&honored, now + 2 * CACHE_TTL.as_secs() - 1));
        assert!(!is_fresh(&honored, now + 2 * CACHE_TTL.as_secs()));
        // The default 24h positive/negative TTL is unchanged.
        let plain = CacheFile {
            v: CACHE_VERSION,
            checked_at: now,
            latest: None,
            retry_after: None,
        };
        assert!(is_fresh(&plain, now + CACHE_TTL.as_secs() - 1));
        assert!(!is_fresh(&plain, now + CACHE_TTL.as_secs()));
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn worker_writes_a_regular_cache_file_and_honors_both_caches() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let now = 1_000_000;

        // Missing cache: the fetch runs, a newer version is delivered and
        // stored as a regular file (never a directory named after it).
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(sender, Some(&dir), || now, || Ok("0.9.0".to_owned()));
        assert!(
            std::fs::metadata(dir.join(CACHE_FILE_NAME))
                .unwrap()
                .is_file()
        );
        assert_eq!(
            handle(&dir)
                .read_cache()
                .unwrap()
                .unwrap()
                .latest
                .as_deref(),
            Some("0.9.0")
        );
        assert_eq!(receiver.try_recv(), Ok("0.9.0".to_owned()));
        // The stable lock file remains after the worker but is unlocked.
        assert!(dir.join(LOCK_FILE_NAME).exists());
        assert!(handle(&dir).try_lock().is_some());

        // A fresh positive cache delivers the notice without fetching.
        handle(&dir).write_cache(&CacheFile {
            v: CACHE_VERSION,
            checked_at: now,
            latest: Some("9.9.9".to_owned()),
            retry_after: None,
        });
        let calls = std::cell::Cell::new(0);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("8.8.8".to_owned())
            },
        );
        assert_eq!(receiver.try_recv(), Ok("9.9.9".to_owned()));
        assert_eq!(calls.get(), 0);

        // A fresh negative cache suppresses a second fetch too.
        handle(&dir).write_cache(&CacheFile {
            v: CACHE_VERSION,
            checked_at: now,
            latest: None,
            retry_after: None,
        });
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("8.8.8".to_owned())
            },
        );
        // No notice is delivered; the worker simply returned. An empty
        // channel with the worker's sender dropped reports Disconnected.
        assert!(matches!(
            receiver.try_recv(),
            Err(mpsc::TryRecvError::Empty | mpsc::TryRecvError::Disconnected)
        ));
        assert_eq!(calls.get(), 0);
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn worker_resamples_the_clock_under_the_lock() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        // A fresh entry written at checked_at = 1360 is stale against an
        // earlier reading of 1000, but fresh under the locked 1360: the
        // worker must deliver the cached notice without fetching, and
        // must not rewrite the reservation with the stale timestamp.
        let entry = CacheFile {
            v: CACHE_VERSION,
            checked_at: 1360,
            latest: Some("9.9.9".to_owned()),
            retry_after: None,
        };
        handle(&dir).write_cache(&entry);
        let times = [1000u64, 1360];
        let calls = std::cell::Cell::new(0usize);
        let clock_calls = std::cell::Cell::new(0usize);
        let clock = || {
            let index = clock_calls.get().min(times.len() - 1);
            clock_calls.set(clock_calls.get() + 1);
            times[index]
        };
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(sender, Some(&dir), clock, || {
            calls.set(calls.get() + 1);
            Ok("0.9.0".to_owned())
        });
        assert_eq!(receiver.try_recv(), Ok("9.9.9".to_owned()));
        assert_eq!(calls.get(), 0);
        // The cache is untouched: no reservation replaced the fresh entry.
        assert_eq!(handle(&dir).read_cache().unwrap(), Some(entry));
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn fresh_install_creates_the_cache_directory_and_fetches_once() {
        let root = tempfile::tempdir().unwrap();
        // Fresh writable root whose app cache child does not exist yet.
        let dir = root.path().join("bexe");
        assert!(!dir.exists());
        let now = 1_000_000;
        let calls = std::cell::Cell::new(0);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        // The worker created the directory, fetched once and wrote the
        // cache into it.
        assert!(dir.is_dir());
        assert_eq!(calls.get(), 1);
        assert_eq!(receiver.try_recv(), Ok("0.9.0".to_owned()));
        // A second launch within the window reads the fresh cache and
        // fetches zero times.
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        assert_eq!(calls.get(), 1);
        drop(receiver);
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn cache_write_is_atomic_and_best_effort() {
        let temp = tempfile::tempdir().unwrap();
        let cache = CacheFile {
            v: CACHE_VERSION,
            checked_at: 7,
            latest: None,
            retry_after: None,
        };
        let dir = handle(temp.path());
        assert!(dir.write_cache(&cache));
        // No temp file is left behind and the final file parses.
        let entries: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(entries, vec![std::ffi::OsString::from("update-check.toml")]);
        // A cache path under a regular file can never be anchored: the
        // validation fails, nothing is written and the file in its way is
        // neither replaced nor damaged.
        let blocker = temp.path().join("blocker");
        std::fs::write(&blocker, b"not a directory").unwrap();
        assert!(open_cache_dir(&blocker.join("nested")).is_err());
        assert!(std::fs::metadata(&blocker).unwrap().is_file());
        let mut entries: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        entries.sort();
        assert_eq!(
            entries,
            [
                std::ffi::OsString::from("blocker"),
                std::ffi::OsString::from("update-check.toml"),
            ]
        );
        // Relative and missing-cache-directory inputs never anchor.
        assert!(open_cache_dir(std::path::Path::new("relative/dir")).is_err());
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn write_cache_never_touches_a_foreign_file_at_a_candidate_name() {
        let temp = tempfile::tempdir().unwrap();
        let cache = CacheFile {
            v: CACHE_VERSION,
            checked_at: 5,
            latest: None,
            retry_after: None,
        };
        // The first candidate name is occupied by a regular file: it must
        // stay untouched and the write must succeed through a later one.
        let first = temp
            .path()
            .join(format!("update-check.{}.0.tmp", std::process::id()));
        std::fs::write(&first, b"foreign").unwrap();
        let dir = handle(temp.path());
        assert!(dir.write_cache(&cache));
        assert_eq!(std::fs::read_to_string(&first).unwrap(), "foreign");
        assert_eq!(dir.read_cache().unwrap().as_ref(), Some(&cache));
        // No temp leak: only the foreign file and the final cache remain.
        let mut entries: Vec<_> = std::fs::read_dir(temp.path())
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        entries.sort();
        assert_eq!(
            entries,
            [
                first.file_name().unwrap().to_owned(),
                std::ffi::OsString::from("update-check.toml"),
            ]
        );
    }

    #[cfg(unix)]
    #[test]
    #[cfg(feature = "update-check")]
    fn write_cache_does_not_follow_a_symlink_candidate() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let cache = CacheFile {
            v: CACHE_VERSION,
            checked_at: 5,
            latest: None,
            retry_after: None,
        };
        let anchored = handle(dir);
        // A symlink at the first candidate name is never followed: the
        // target stays unchanged and the cache lands via a later name.
        let target = dir.join("target");
        std::fs::write(&target, b"keep").unwrap();
        let first = dir.join(format!("update-check.{}.0.tmp", std::process::id()));
        std::os::unix::fs::symlink(&target, &first).unwrap();
        assert!(anchored.write_cache(&cache));
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "keep");
        assert!(first.is_symlink());
        assert_eq!(anchored.read_cache().unwrap().as_ref(), Some(&cache));
    }

    #[cfg(unix)]
    #[test]
    #[cfg(feature = "update-check")]
    fn symlinked_cache_directory_is_rejected_and_never_written_through() {
        let temp = tempfile::tempdir().unwrap();
        let target = temp.path().join("target");
        std::fs::create_dir(&target).unwrap();
        // Sentinels inside the redirect target must never be touched.
        let sentinel_cache = target.join(CACHE_FILE_NAME);
        std::fs::write(&sentinel_cache, b"sentinel cache").unwrap();
        let sentinel_lock = target.join(LOCK_FILE_NAME);
        std::fs::write(&sentinel_lock, b"sentinel lock").unwrap();
        let link = temp.path().join("bexe");
        std::os::unix::fs::symlink(&target, &link).unwrap();

        // The background worker rejects the symlinked cache directory and
        // never fetches; a manual-style anchored open fails the same way.
        let calls = std::cell::Cell::new(0);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&link),
            || 1_000_000,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        drop(receiver);
        assert_eq!(calls.get(), 0);
        assert!(open_cache_dir(&link).is_err());
        // Sentinels are unchanged and no new or temp files appeared.
        assert_eq!(
            std::fs::read_to_string(&sentinel_cache).unwrap(),
            "sentinel cache"
        );
        assert_eq!(
            std::fs::read_to_string(&sentinel_lock).unwrap(),
            "sentinel lock"
        );
        let mut entries: Vec<_> = std::fs::read_dir(&target)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        entries.sort();
        assert_eq!(
            entries,
            [
                std::ffi::OsString::from("update-check.lock"),
                std::ffi::OsString::from("update-check.toml"),
            ]
        );
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn concurrent_workers_fetch_once_and_leave_a_positive_cache() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let now = 1_000_000;
        let calls = std::sync::atomic::AtomicUsize::new(0);
        // The first worker's fetch synchronously runs a second worker on the
        // same cache directory while the lock and reservation are held: the
        // second worker must not fetch.
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let (inner_sender, inner_receiver) = mpsc::sync_channel(1);
                worker_with(
                    inner_sender,
                    Some(&dir),
                    || now,
                    || {
                        calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        Ok("8.8.8".to_owned())
                    },
                );
                drop(inner_receiver);
                Ok("0.9.0".to_owned())
            },
        );
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        assert_eq!(receiver.try_recv(), Ok("0.9.0".to_owned()));
        // The final cache is the positive result; the stable lock file
        // remains but every claim has been released.
        let cache = handle(&dir);
        assert_eq!(
            cache.read_cache().unwrap().unwrap().latest.as_deref(),
            Some("0.9.0")
        );
        assert!(dir.join(LOCK_FILE_NAME).exists());
        assert!(cache.try_lock().is_some());
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn simultaneous_workers_fetch_exactly_once() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let now = 1_000_000;
        let calls = &std::sync::atomic::AtomicUsize::new(0);
        // Two workers start simultaneously on a missing cache: either may
        // win the exclusive OS lock, but the total is exactly one fetch.
        let barrier = &std::sync::Barrier::new(2);
        std::thread::scope(|scope| {
            for _ in 0..2 {
                let dir = dir.clone();
                scope.spawn(move || {
                    barrier.wait();
                    let (sender, receiver) = mpsc::sync_channel(1);
                    worker_with(
                        sender,
                        Some(&dir),
                        || now,
                        || {
                            calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                            Ok("0.9.0".to_owned())
                        },
                    );
                    drop(receiver);
                });
            }
        });
        assert_eq!(calls.load(std::sync::atomic::Ordering::SeqCst), 1);
        // One positive cache and one usable (unlocked) stable lock file.
        let cache = handle(&dir);
        assert_eq!(
            cache.read_cache().unwrap().unwrap().latest.as_deref(),
            Some("0.9.0")
        );
        assert!(dir.join(LOCK_FILE_NAME).exists());
        assert!(cache.try_lock().is_some());
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn lock_guard_is_exclusive_and_released_on_drop() {
        let temp = tempfile::tempdir().unwrap();
        let dir = handle(temp.path());
        // While one guard is held, a second nonblocking claim fails.
        let first = dir.try_lock().expect("first claim");
        assert!(dir.try_lock().is_none());
        // After the guard drops, the lock is immediately reclaimable and
        // the stable lock file was never removed.
        drop(first);
        assert!(temp.path().join(LOCK_FILE_NAME).exists());
        assert!(dir.try_lock().is_some());
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn held_lock_skips_the_worker_fetch() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let now = 1_000_000;
        // A held lock means another background check is in progress: the
        // worker skips the fetch and the foreign claim is untouched.
        let anchored = handle(&dir);
        let held = anchored.try_lock().expect("held claim");
        let calls = std::cell::Cell::new(0);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        drop(receiver);
        assert_eq!(calls.get(), 0);
        // Releasing the claim makes the next worker fetch normally.
        drop(held);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        assert_eq!(calls.get(), 1);
        drop(receiver);
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn oversized_lock_entry_skips_the_worker_fetch() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let now = 1_000_000;
        let calls = std::cell::Cell::new(0);
        // A lock name occupied by an oversized regular file is unusable:
        // fail closed without fetching or writing a reservation.
        std::fs::write(dir.join(LOCK_FILE_NAME), vec![b'x'; MAX_CACHE_BYTES + 1]).unwrap();
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        drop(receiver);
        assert_eq!(calls.get(), 0);
        assert!(!dir.join(CACHE_FILE_NAME).exists());
    }

    #[cfg(unix)]
    #[test]
    #[cfg(feature = "update-check")]
    fn fifo_lock_entry_skips_the_worker_fetch() {
        use nix::sys::stat::Mode;
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let now = 1_000_000;
        let calls = std::cell::Cell::new(0);
        // A FIFO at the lock name must neither stall the open nor allow a
        // fetch: fail closed without writing a reservation.
        nix::unistd::mkfifo(&dir.join(LOCK_FILE_NAME), Mode::S_IRUSR | Mode::S_IWUSR).unwrap();
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        drop(receiver);
        assert_eq!(calls.get(), 0);
        assert!(!dir.join(CACHE_FILE_NAME).exists());
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn interrupted_fetch_leaves_a_fresh_reservation_that_blocks_retries() {
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path().to_path_buf();
        let now = 1_000_000;
        // A failed fetch (as an interrupted or killed one would leave its
        // reservation) keeps the pre-fetch negative cache entry; a second
        // worker inside the window must not fetch again.
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || Err(UpdateError::new("connection reset")),
        );
        drop(receiver);
        let cached = handle(&dir).read_cache().unwrap().expect("negative cache");
        assert_eq!(cached.checked_at, now);
        assert_eq!(cached.latest, None);
        // The stable lock file remains after the worker but is unlocked.
        assert!(dir.join(LOCK_FILE_NAME).exists());
        assert!(handle(&dir).try_lock().is_some());
        let (sender, receiver) = mpsc::sync_channel(1);
        let calls = std::cell::Cell::new(0);
        worker_with(
            sender,
            Some(&dir),
            || now,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        assert_eq!(calls.get(), 0);
        drop(receiver);
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn missing_or_relative_cache_storage_never_fetches() {
        // No cache directory, or one that is not absolute: the background
        // worker skips the network entirely (manual checks are unaffected).
        let calls = std::cell::Cell::new(0);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            None,
            || 1_000_000,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        drop(receiver);
        let (sender, receiver) = mpsc::sync_channel(1);
        worker_with(
            sender,
            Some(std::path::Path::new("relative/cache")),
            || 1_000_000,
            || {
                calls.set(calls.get() + 1);
                Ok("0.9.0".to_owned())
            },
        );
        assert_eq!(calls.get(), 0);
        drop(receiver);
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn update_client_builds_with_bundled_roots() {
        // Constructing exercises the webpki root conversion and merge; no
        // request is sent and no certificate store is probed.
        assert!(update_client().is_ok());
    }

    #[test]
    fn gate_precedence_is_disable_wins_and_tty_gated() {
        assert!(gate_allows(UpdateCheckMode::Auto, false, None, true));
        // Any single opt-out disables the background check.
        assert!(!gate_allows(UpdateCheckMode::Off, false, None, true));
        assert!(!gate_allows(UpdateCheckMode::Auto, true, None, true));
        assert!(!gate_allows(
            UpdateCheckMode::Auto,
            false,
            Some(OsStr::new("1")),
            true
        ));
        // Non-interactive surfaces never spawn.
        assert!(!gate_allows(UpdateCheckMode::Auto, false, None, false));
        // Other env values do not disable.
        assert!(gate_allows(
            UpdateCheckMode::Auto,
            false,
            Some(OsStr::new("0")),
            true
        ));
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn poll_reports_the_latest_update_repeatedly() {
        // The handle caches the received version so a notice found on one
        // surface keeps showing on every surface sharing the handle.
        let (sender, receiver) = mpsc::sync_channel(1);
        let mut check = UpdateCheck {
            receiver,
            latest: None,
        };
        assert_eq!(check.poll(), None);
        sender.try_send("9.9.9".to_owned()).unwrap();
        for _ in 0..3 {
            assert_eq!(check.poll().as_deref(), Some("9.9.9"));
        }
        // A second report replaces the cached version.
        drop(sender);
        let (sender, receiver) = mpsc::sync_channel(1);
        check.receiver = receiver;
        sender.try_send("9.9.10".to_owned()).unwrap();
        assert_eq!(check.poll().as_deref(), Some("9.9.10"));
        assert_eq!(check.poll().as_deref(), Some("9.9.10"));
        drop(sender);
        // Once the worker is gone the cached version persists unchanged.
        assert_eq!(check.poll().as_deref(), Some("9.9.10"));
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn spawn_is_gated_on_the_interactive_terminal() {
        // Non-interactive surfaces (list, non-TTY picker, plain run) spawn
        // zero workers even when the check is enabled.
        assert!(spawn_gated(UpdateCheckMode::Auto, false, || false).is_none());
        // Explicit opt-outs also spawn nothing.
        assert!(spawn_gated(UpdateCheckMode::Off, false, || true).is_none());
        assert!(spawn_gated(UpdateCheckMode::Auto, true, || true).is_none());
        // BEXE_NO_UPDATE_CHECK=1 blocks the spawn through the same gating
        // path, without mutating process environment.
        assert!(
            spawn_with(
                UpdateCheckMode::Auto,
                false,
                Some(OsStr::new("1")),
                || true,
                |sender, cache_dir| {
                    drop((sender, cache_dir));
                    true
                }
            )
            .is_none()
        );
        // Enabled background spawning fires only when the interactive
        // predicate passes; the injected starter keeps this network- and
        // cache-free while proving the cache directory crosses the gate.
        let started = std::cell::Cell::new(false);
        let handle = spawn_with(
            UpdateCheckMode::Auto,
            false,
            None,
            || true,
            |sender, cache_dir| {
                drop((sender, cache_dir));
                started.set(true);
                true
            },
        );
        assert!(handle.is_some());
        assert!(started.get());
        let started = std::cell::Cell::new(false);
        assert!(
            spawn_with(
                UpdateCheckMode::Auto,
                false,
                None,
                || false,
                |sender, cache_dir| {
                    drop((sender, cache_dir));
                    started.set(true);
                    true
                }
            )
            .is_none()
        );
        assert!(!started.get());
    }

    #[test]
    #[cfg(feature = "update-check")]
    fn failed_worker_spawn_returns_no_handle_silently() {
        // A worker thread that cannot start yields no handle without any
        // panic or surfaced error: the startup check is display-only.
        let started = std::cell::Cell::new(false);
        let handle = spawn_with(
            UpdateCheckMode::Auto,
            false,
            None,
            || true,
            |sender, cache_dir| {
                drop((sender, cache_dir));
                started.set(true);
                false
            },
        );
        assert!(handle.is_none());
        assert!(started.get());
    }

    #[test]
    fn manual_check_is_config_free_and_reports_both_states() {
        // The manual command handler never consults configuration (its CLI
        // variant carries no config path); both build states are covered
        // without network.
        #[cfg(not(feature = "update-check"))]
        {
            // With the feature compiled out the check fails cleanly with an
            // explanatory message instead of checking.
            let error = check_now().unwrap_err().to_string();
            assert!(error.contains("not compiled into this build"), "{error}");
        }
        #[cfg(feature = "update-check")]
        {
            // `bexe check-update --json` prints exactly the Report fields.
            let report = Report {
                current: CURRENT_VERSION.to_owned(),
                latest: "9.9.9".to_owned(),
                update_available: true,
            };
            let json: serde_json::Value =
                serde_json::from_str(&serde_json::to_string(&report).unwrap()).unwrap();
            assert_eq!(json["current"], CURRENT_VERSION);
            assert_eq!(json["latest"], "9.9.9");
            assert_eq!(json["update_available"], true);
            // Exit-state semantics: update_available is exactly "latest is
            // newer than the running version".
            assert_eq!(report.update_available, is_newer(&report.latest));
        }
    }
}
