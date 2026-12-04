//! self-update from the containr release feed or github releases
//!
//! releases publish one binary per platform (`containr-linux-amd64`,
//! `containr-linux-arm64`) next to a `.sha256` file and, once release
//! signing is configured, an ML-DSA-65 `.sig` file. installing downloads
//! the binary beside the running one, verifies it, swaps it in with a
//! rename and re-execs the process with the same arguments. docker
//! containers keep running across the restart.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::{
    extract::{Query, State},
    http::HeaderMap,
    http::StatusCode,
    Json,
};
use semver::Version;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::io::AsyncWriteExt;
use tokio::time::MissedTickBehavior;
use tracing::{error, info, warn};
use utoipa::{IntoParams, ToSchema};

use crate::handlers::auth::{require_admin_user, ErrorResponse};
use crate::state::AppState;
use containr_common::config::{UpdateChannel, UpdatesConfig};
use containr_runtime::worker;

type ApiError = (StatusCode, Json<ErrorResponse>);

const GITHUB_API: &str = "https://api.github.com";
const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);
/// how long an install waits for a running deployment to finish
const DEPLOYMENT_WAIT: Duration = Duration::from_secs(120);
/// time for the install response to reach the browser before re-exec
const RESTART_DELAY: Duration = Duration::from_secs(1);

static INSTALLING: AtomicBool = AtomicBool::new(false);

/// result of checking for a newer release
#[derive(Clone, Serialize, ToSchema)]
pub struct UpdateCheckResponse {
    pub current_version: String,
    /// newest release version in the configured channel, without `v`
    pub latest_version: Option<String>,
    pub update_available: bool,
    pub release_name: Option<String>,
    pub release_url: Option<String>,
    /// release notes (markdown)
    pub release_notes: Option<String>,
    pub published_at: Option<String>,
    /// release source used for this check: `feed` or `github`
    pub source: String,
    /// configured update channel: `stable` or `prerelease`
    pub channel: String,
    /// rfc 3339 time when the server last contacted the release source
    pub checked_at: String,
    /// whether this response came from the server's cached periodic check
    pub from_cache: bool,
    /// whether this server can install the update itself
    pub can_install: bool,
    /// why installing isn't possible, when `can_install` is false
    pub install_blocker: Option<String>,
}

/// update check query parameters
#[derive(Debug, Deserialize, IntoParams)]
pub struct CheckUpdateQuery {
    /// contact the release source instead of returning the cached result
    #[serde(default)]
    pub force: bool,
}

/// install request
#[derive(Deserialize, ToSchema)]
pub struct InstallUpdateRequest {
    /// release version to install, as returned by the check
    pub version: String,
}

/// install response
#[derive(Serialize, ToSchema)]
pub struct InstallUpdateResponse {
    pub version: String,
    /// containr restarts right after responding
    pub restarting: bool,
}

#[derive(Clone, Copy, Debug)]
enum ReleaseSource {
    Feed,
    Github,
}

impl ReleaseSource {
    fn as_str(self) -> &'static str {
        match self {
            Self::Feed => "feed",
            Self::Github => "github",
        }
    }
}

/// normalized release shape shared by the website feed and github fallback
#[derive(Clone, Debug)]
struct ReleaseInfo {
    version: String,
    prerelease: bool,
    name: Option<String>,
    notes: Option<String>,
    published_at: Option<String>,
    html_url: String,
    assets: HashMap<String, ReleaseAsset>,
}

#[derive(Clone, Debug)]
struct ReleaseAsset {
    url: String,
    sha256_url: Option<String>,
    signature_url: Option<String>,
}

#[derive(Deserialize)]
struct FeedResponse {
    #[serde(default)]
    releases: Vec<FeedRelease>,
}

#[derive(Deserialize)]
struct FeedRelease {
    version: String,
    #[serde(default)]
    prerelease: bool,
    name: Option<String>,
    notes: Option<String>,
    published_at: Option<String>,
    html_url: String,
    #[serde(default)]
    assets: HashMap<String, FeedAsset>,
}

#[derive(Deserialize)]
struct FeedAsset {
    url: String,
    sha256_url: Option<String>,
    signature_url: Option<String>,
}

#[derive(Deserialize)]
struct GithubRelease {
    tag_name: String,
    name: Option<String>,
    html_url: String,
    body: Option<String>,
    published_at: Option<String>,
    draft: bool,
    prerelease: bool,
    assets: Vec<GithubAsset>,
}

#[derive(Deserialize)]
struct GithubAsset {
    name: String,
    browser_download_url: String,
}

/// check for a newer containr release (admin)
#[utoipa::path(
    get,
    path = "/api/system/update",
    tag = "system",
    params(CheckUpdateQuery),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "update status", body = UpdateCheckResponse),
        (status = 401, description = "unauthorized", body = ErrorResponse),
        (status = 403, description = "admin access required", body = ErrorResponse),
        (status = 502, description = "release source error", body = ErrorResponse)
    )
)]
pub async fn check_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Query(query): Query<CheckUpdateQuery>,
) -> Result<Json<UpdateCheckResponse>, ApiError> {
    let _admin = require_admin_user(&state, &headers).await?;

    if !query.force {
        if let Some(cached) = state.update_check.read().await.clone() {
            let mut response = cached;
            response.from_cache = true;
            return Ok(Json(response));
        }
    }

    refresh_update_check(&state).await.map(Json)
}

/// downloads and caches the current update status. the last successful
/// result is kept when a later periodic check fails
pub async fn refresh_update_check(
    state: &AppState,
) -> Result<UpdateCheckResponse, ApiError> {
    let response = build_update_check(state).await?;
    *state.update_check.write().await = Some(response.clone());
    Ok(response)
}

async fn build_update_check(
    state: &AppState,
) -> Result<UpdateCheckResponse, ApiError> {
    let updates = state.config.read().await.updates.clone();
    let current = current_version()?;
    let (releases, source) = fetch_release_catalog(&updates).await?;
    let latest = newest_release(&releases, &current, updates.channel);
    let install_blocker = install_blocker();
    let checked_at = chrono::Utc::now().to_rfc3339();

    let base = |update_available: bool, install_blocker: Option<String>| {
        UpdateCheckResponse {
            current_version: current.to_string(),
            latest_version: None,
            update_available,
            release_name: None,
            release_url: None,
            release_notes: None,
            published_at: None,
            source: source.as_str().to_string(),
            channel: updates.channel.as_str().to_string(),
            checked_at,
            from_cache: false,
            can_install: install_blocker.is_none(),
            install_blocker,
        }
    };

    let response = match latest {
        Some((version, release)) => {
            let update_available = version > current;
            let missing_asset = update_available
                && platform_key()
                    .is_some_and(|key| !release.assets.contains_key(key));
            let install_blocker = install_blocker.or_else(|| {
                missing_asset.then(|| {
                    "this release has no binary for this platform".to_string()
                })
            });
            let mut response = base(update_available, install_blocker);
            response.latest_version = Some(version.to_string());
            response.release_name = release.name.clone();
            response.release_url = Some(release.html_url.clone());
            response.release_notes = release.notes.clone();
            response.published_at = release.published_at.clone();
            response
        }
        None => base(false, install_blocker),
    };

    Ok(response)
}

/// starts the periodic update checker. `check_interval_hours = 0` disables
/// it; manual checks from the server page still work
pub fn spawn_update_checker(state: AppState) {
    tokio::spawn(async move {
        let (interval_hours, auto_install) = {
            let config = state.config.read().await;
            (
                config.updates.check_interval_hours,
                config.updates.auto_install,
            )
        };
        if interval_hours == 0 {
            info!("periodic containr update checks are disabled");
            return;
        }

        let seconds = interval_hours.saturating_mul(60 * 60);
        let mut interval = tokio::time::interval(Duration::from_secs(seconds));
        interval.set_missed_tick_behavior(MissedTickBehavior::Delay);

        loop {
            // tokio intervals complete their first tick immediately, so a
            // restart refreshes the sidebar state without a manual check
            interval.tick().await;
            match refresh_update_check(&state).await {
                Ok(status) => {
                    if auto_install {
                        maybe_auto_install(&state, &status).await;
                    }
                }
                Err((status, body)) => {
                    warn!(
                        %status,
                        error = %body.0.error,
                        "periodic containr update check failed"
                    );
                }
            }
        }
    });
}

async fn maybe_auto_install(state: &AppState, status: &UpdateCheckResponse) {
    if !status.update_available {
        return;
    }
    let Some(version) = status.latest_version.as_deref() else {
        return;
    };
    if !status.can_install {
        info!(
            version,
            blocker = status.install_blocker.as_deref().unwrap_or("unknown"),
            "automatic containr update skipped"
        );
        return;
    }
    if worker::deployment_running() {
        info!(
            version,
            "automatic containr update deferred: a deployment is running"
        );
        return;
    }
    let Some(target) = parse_version(version) else {
        warn!(version, "automatic containr update has an invalid version");
        return;
    };
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return;
    }

    info!(version, "automatic containr update started");
    worker::pause_deployments();
    match install(state, &target).await {
        Ok(exe) => {
            info!(version, "automatic containr update installed; restarting");
            tokio::spawn(async move {
                tokio::time::sleep(RESTART_DELAY).await;
                restart(&exe);
            });
        }
        Err((status, body)) => {
            worker::resume_deployments();
            INSTALLING.store(false, Ordering::SeqCst);
            error!(
                %status,
                error = %body.0.error,
                version,
                "automatic containr update failed"
            );
        }
    }
}

/// download and install a containr release, then restart (admin)
#[utoipa::path(
    post,
    path = "/api/system/update",
    tag = "system",
    security(("bearer" = [])),
    request_body = InstallUpdateRequest,
    responses(
        (status = 202, description = "update installed, restarting", body = InstallUpdateResponse),
        (status = 400, description = "invalid version", body = ErrorResponse),
        (status = 401, description = "unauthorized", body = ErrorResponse),
        (status = 403, description = "admin access required", body = ErrorResponse),
        (status = 409, description = "install not possible right now", body = ErrorResponse),
        (status = 502, description = "release source or download error", body = ErrorResponse)
    )
)]
pub async fn install_update(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(request): Json<InstallUpdateRequest>,
) -> Result<(StatusCode, Json<InstallUpdateResponse>), ApiError> {
    let admin = require_admin_user(&state, &headers).await?;
    if let Some(blocker) = install_blocker() {
        return Err(error(StatusCode::CONFLICT, blocker));
    }
    let target = parse_version(&request.version).ok_or_else(|| {
        error(StatusCode::BAD_REQUEST, "invalid version".to_string())
    })?;
    if INSTALLING.swap(true, Ordering::SeqCst) {
        return Err(error(
            StatusCode::CONFLICT,
            "an update is already being installed".to_string(),
        ));
    }

    // queued deployments wait (and are replayed after the restart) so the
    // re-exec can't cut one off halfway
    worker::pause_deployments();
    let exe = match install(&state, &target).await {
        Ok(exe) => exe,
        Err(install_error) => {
            worker::resume_deployments();
            INSTALLING.store(false, Ordering::SeqCst);
            return Err(install_error);
        }
    };

    info!(
        version = %target,
        user = %admin.email,
        "installed containr update, restarting"
    );
    tokio::spawn(async move {
        tokio::time::sleep(RESTART_DELAY).await;
        restart(&exe);
    });

    Ok((
        StatusCode::ACCEPTED,
        Json(InstallUpdateResponse {
            version: target.to_string(),
            restarting: true,
        }),
    ))
}

/// downloads, verifies and swaps in the release binary. returns the path
/// of the (now replaced) executable to re-exec.
async fn install(
    state: &AppState,
    target: &Version,
) -> Result<PathBuf, ApiError> {
    let current = current_version()?;
    if *target <= current {
        return Err(error(
            StatusCode::BAD_REQUEST,
            format!("containr is already at {}", current),
        ));
    }
    let platform = platform_key().ok_or_else(|| {
        error(
            StatusCode::CONFLICT,
            "self-update isn't supported on this platform".to_string(),
        )
    })?;

    let updates = state.config.read().await.updates.clone();
    let (releases, source) = fetch_release_catalog(&updates).await?;
    let release = releases
        .iter()
        .find(|release| {
            parse_version(&release.version).as_ref() == Some(target)
        })
        .ok_or_else(|| {
            error(
                StatusCode::BAD_REQUEST,
                format!("release {} not found", target),
            )
        })?;
    let asset = release.assets.get(platform).ok_or_else(|| {
        error(
            StatusCode::BAD_GATEWAY,
            format!("release {} has no {} asset", target, platform),
        )
    })?;
    let checksum_url = asset.sha256_url.clone().ok_or_else(|| {
        error(
            StatusCode::BAD_GATEWAY,
            format!("release {} has no sha256 checksum asset", target),
        )
    })?;

    let exe = std::env::current_exe().map_err(internal)?;
    let exe_dir = exe.parent().ok_or_else(|| {
        internal(format!("{} has no parent directory", exe.display()))
    })?;
    let staged = exe_dir.join(format!(".containr-update-{}", target));

    let client = http_client(DOWNLOAD_TIMEOUT)?;
    let expected = fetch_checksum(&client, &checksum_url).await?;
    let staged_result = async {
        let actual = download(&client, &asset.url, &staged).await?;
        if actual != expected {
            return Err(error(
                StatusCode::BAD_GATEWAY,
                "downloaded binary doesn't match its sha256 checksum"
                    .to_string(),
            ));
        }
        verify_release_signature(
            &client,
            &staged,
            asset.signature_url.as_deref(),
            &updates,
        )
        .await?;
        set_executable(&staged).await?;
        verify_binary_version(&staged, target).await
    }
    .await;
    if let Err(staged_error) = staged_result {
        let _ = tokio::fs::remove_file(&staged).await;
        return Err(staged_error);
    }
    info!(source = source.as_str(), version = %target, "update verified");

    // a deployment that started before the pause gets to finish
    if let Err(busy) = wait_for_running_deployment().await {
        let _ = tokio::fs::remove_file(&staged).await;
        return Err(busy);
    }

    // keep the previous binary for a manual rollback
    let backup = exe.with_file_name(format!(
        "{}.previous",
        exe.file_name()
            .map(|name| name.to_string_lossy().to_string())
            .unwrap_or_else(|| "containr".to_string())
    ));
    if let Err(copy_error) = tokio::fs::copy(&exe, &backup).await {
        let _ = tokio::fs::remove_file(&staged).await;
        return Err(internal(format!(
            "failed to back up {}: {}",
            exe.display(),
            copy_error
        )));
    }
    // a rename on the same filesystem atomically replaces the running binary
    if let Err(rename_error) = tokio::fs::rename(&staged, &exe).await {
        let _ = tokio::fs::remove_file(&staged).await;
        return Err(internal(format!(
            "failed to replace {}: {}",
            exe.display(),
            rename_error
        )));
    }

    Ok(exe)
}

async fn verify_release_signature(
    client: &reqwest::Client,
    binary: &Path,
    signature_url: Option<&str>,
    updates: &UpdatesConfig,
) -> Result<(), ApiError> {
    if updates.allow_unsigned {
        warn!(
            "updates.allow_unsigned is true: skipping ML-DSA release \
             signature verification"
        );
        return Ok(());
    }

    let trusted = containr_crypto::release_signing::trusted_verifying_key()
        .map_err(|key_error| {
            internal(format!(
                "the embedded release signing public key is invalid: {}",
                key_error
            ))
        })?;
    let Some(trusted) = trusted else {
        warn!(
            "no release signing public key is embedded; skipping ML-DSA \
             signature verification"
        );
        return Ok(());
    };

    let signature_url = signature_url.ok_or_else(|| {
        error(
            StatusCode::BAD_GATEWAY,
            "release binary has no ML-DSA signature asset".to_string(),
        )
    })?;
    let signature = client
        .get(signature_url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|fetch_error| bad_gateway("download signature", fetch_error))?
        .text()
        .await
        .map_err(|fetch_error| {
            bad_gateway("download signature", fetch_error)
        })?;
    let binary_bytes = tokio::fs::read(binary).await.map_err(internal)?;

    containr_crypto::release_signing::verify_bytes(
        &trusted,
        &binary_bytes,
        &signature,
    )
    .map_err(|verify_error| {
        error(
            StatusCode::BAD_GATEWAY,
            format!(
                "release binary failed ML-DSA signature verification: {}",
                verify_error
            ),
        )
    })?;
    info!("release binary passed ML-DSA-65 signature verification");
    Ok(())
}

/// replaces this process with the new binary, keeping pid and arguments so
/// systemd and other supervisors don't notice
fn restart(exe: &Path) {
    use std::os::unix::process::CommandExt;

    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    let exec_error = std::process::Command::new(exe).args(&args).exec();
    // exec only returns on failure. exiting lets a supervisor (systemd)
    // start the new binary instead.
    error!(error = %exec_error, "failed to restart containr after update");
    std::process::exit(1);
}

/// reason this install can't update itself, if any
fn install_blocker() -> Option<String> {
    if platform_key().is_none() {
        return Some(format!(
            "self-update isn't supported on {}/{}",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
    }
    let exe = match std::env::current_exe() {
        Ok(exe) => exe,
        Err(exe_error) => {
            return Some(format!(
                "can't locate the containr binary: {}",
                exe_error
            ))
        }
    };
    if is_cargo_build(&exe) {
        return Some(
            "containr runs from a source build. update it with git pull \
             and rebuild"
                .to_string(),
        );
    }
    if !dir_is_writable(exe.parent()) {
        return Some(format!(
            "containr can't write to {}",
            exe.parent().unwrap_or(&exe).display()
        ));
    }
    None
}

fn dir_is_writable(dir: Option<&Path>) -> bool {
    let Some(dir) = dir else {
        return false;
    };
    let probe =
        dir.join(format!(".containr-write-test-{}", std::process::id()));
    match std::fs::File::create(&probe) {
        Ok(_) => {
            let _ = std::fs::remove_file(&probe);
            true
        }
        Err(_) => false,
    }
}

/// binaries under a cargo `target/{profile}` dir come from a source checkout,
/// which its own build step (e.g. the repo's systemd unit) would overwrite
fn is_cargo_build(exe: &Path) -> bool {
    let mut parts = exe.components().rev().skip(1);
    let profile = parts.next();
    let target = parts.next();
    matches!(
        (profile, target),
        (Some(profile), Some(target))
            if target.as_os_str() == "target"
                && matches!(
                    profile.as_os_str().to_str(),
                    Some("release" | "debug")
                )
    )
}

/// normalized release asset key for this platform
fn platform_key() -> Option<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("linux", "x86_64") => Some("linux-amd64"),
        ("linux", "aarch64") => Some("linux-arm64"),
        _ => None,
    }
}

fn current_version() -> Result<Version, ApiError> {
    Version::parse(env!("CARGO_PKG_VERSION")).map_err(internal)
}

/// parses `v1.2.3` or `1.2.3`
fn parse_version(tag: &str) -> Option<Version> {
    Version::parse(tag.trim().trim_start_matches('v')).ok()
}

/// newest published release in the configured channel. for compatibility,
/// stable installs that currently run a prerelease keep seeing prereleases
/// until they reach a stable release; after that stable means stable-only
fn newest_release<'a>(
    releases: &'a [ReleaseInfo],
    current: &Version,
    channel: UpdateChannel,
) -> Option<(Version, &'a ReleaseInfo)> {
    releases
        .iter()
        .filter_map(|release| {
            let version = parse_version(&release.version)?;
            let allowed = match channel {
                UpdateChannel::Prerelease => true,
                UpdateChannel::Stable => {
                    (!release.prerelease && version.pre.is_empty())
                        || !current.pre.is_empty()
                }
            };
            allowed.then_some((version, release))
        })
        .max_by(|(left, _), (right, _)| left.cmp(right))
}

async fn wait_for_running_deployment() -> Result<(), ApiError> {
    let deadline = tokio::time::Instant::now() + DEPLOYMENT_WAIT;
    while worker::deployment_running() {
        if tokio::time::Instant::now() >= deadline {
            return Err(error(
                StatusCode::CONFLICT,
                "a deployment is still running. try again once it finishes"
                    .to_string(),
            ));
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    Ok(())
}

fn http_client(timeout: Duration) -> Result<reqwest::Client, ApiError> {
    reqwest::Client::builder()
        .user_agent(concat!("containr/", env!("CARGO_PKG_VERSION")))
        .timeout(timeout)
        .build()
        .map_err(internal)
}

async fn fetch_release_catalog(
    updates: &UpdatesConfig,
) -> Result<(Vec<ReleaseInfo>, ReleaseSource), ApiError> {
    let feed_url = updates.feed_url.trim();
    if !feed_url.is_empty() {
        match fetch_feed_releases(feed_url).await {
            Ok(releases) => return Ok((releases, ReleaseSource::Feed)),
            Err((status, body)) => {
                warn!(
                    %status,
                    error = %body.0.error,
                    feed_url,
                    "release feed failed; falling back to github"
                );
            }
        }
    }

    fetch_github_releases(&updates.repo)
        .await
        .map(|releases| (releases, ReleaseSource::Github))
}

async fn fetch_feed_releases(
    feed_url: &str,
) -> Result<Vec<ReleaseInfo>, ApiError> {
    let response = http_client(REQUEST_TIMEOUT)?
        .get(feed_url)
        .header("Accept", "application/json")
        .send()
        .await
        .map_err(|send_error| {
            bad_gateway("reach the release feed", send_error)
        })?;
    let status = response.status();
    if !status.is_success() {
        return Err(error(
            StatusCode::BAD_GATEWAY,
            format!("release feed returned {}", status),
        ));
    }
    let feed =
        response
            .json::<FeedResponse>()
            .await
            .map_err(|parse_error| {
                bad_gateway("read the release feed", parse_error)
            })?;
    Ok(feed
        .releases
        .into_iter()
        .filter_map(normalize_feed_release)
        .collect())
}

fn normalize_feed_release(release: FeedRelease) -> Option<ReleaseInfo> {
    let version = parse_version(&release.version)?;
    if release.html_url.trim().is_empty() {
        return None;
    }
    Some(ReleaseInfo {
        version: version.to_string(),
        prerelease: release.prerelease || !version.pre.is_empty(),
        name: release.name,
        notes: release.notes,
        published_at: release.published_at,
        html_url: release.html_url,
        assets: release
            .assets
            .into_iter()
            .map(|(platform, asset)| {
                (
                    platform,
                    ReleaseAsset {
                        url: asset.url,
                        sha256_url: asset.sha256_url,
                        signature_url: asset.signature_url,
                    },
                )
            })
            .collect(),
    })
}

async fn fetch_github_releases(
    repo: &str,
) -> Result<Vec<ReleaseInfo>, ApiError> {
    let repo = repo.trim();
    let valid_repo = repo.split_once('/').is_some_and(|(owner, name)| {
        let valid = |part: &str| {
            !part.is_empty()
                && part.chars().all(|c| {
                    c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')
                })
        };
        valid(owner) && valid(name)
    });
    if !valid_repo {
        return Err(error(
            StatusCode::BAD_REQUEST,
            format!("updates.repo must be owner/repo, got {:?}", repo),
        ));
    }

    let url = format!("{}/repos/{}/releases?per_page=30", GITHUB_API, repo);
    let response = http_client(REQUEST_TIMEOUT)?
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|send_error| bad_gateway("reach github", send_error))?;
    let status = response.status();
    if !status.is_success() {
        warn!(%status, %repo, "github release lookup failed");
        let message = if status == StatusCode::FORBIDDEN
            || status == StatusCode::TOO_MANY_REQUESTS
        {
            "github rate limit reached. try again later".to_string()
        } else {
            format!("github returned {} for {}", status, repo)
        };
        return Err(error(StatusCode::BAD_GATEWAY, message));
    }
    let releases =
        response
            .json::<Vec<GithubRelease>>()
            .await
            .map_err(|parse_error| {
                bad_gateway("read github releases", parse_error)
            })?;
    Ok(releases
        .into_iter()
        .filter_map(normalize_github_release)
        .collect())
}

fn normalize_github_release(release: GithubRelease) -> Option<ReleaseInfo> {
    if release.draft {
        return None;
    }
    let version = parse_version(&release.tag_name)?;
    let mut assets = HashMap::new();
    for platform in ["linux-amd64", "linux-arm64"] {
        let artifact = format!("containr-{}", platform);
        let asset_url = |suffix: &str| {
            release
                .assets
                .iter()
                .find(|asset| asset.name == format!("{}{}", artifact, suffix))
                .map(|asset| asset.browser_download_url.clone())
        };
        let Some(url) = asset_url("") else {
            continue;
        };
        assets.insert(
            platform.to_string(),
            ReleaseAsset {
                url,
                sha256_url: asset_url(".sha256"),
                signature_url: asset_url(".sig"),
            },
        );
    }

    Some(ReleaseInfo {
        version: version.to_string(),
        prerelease: release.prerelease || !version.pre.is_empty(),
        name: release.name,
        notes: release.body,
        published_at: release.published_at,
        html_url: release.html_url,
        assets,
    })
}

/// reads `<hex>` or `<hex>  <file>` from a `.sha256` asset
async fn fetch_checksum(
    client: &reqwest::Client,
    url: &str,
) -> Result<String, ApiError> {
    let text = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|fetch_error| bad_gateway("download checksum", fetch_error))?
        .text()
        .await
        .map_err(|fetch_error| bad_gateway("download checksum", fetch_error))?;
    parse_checksum(&text).ok_or_else(|| {
        error(
            StatusCode::BAD_GATEWAY,
            "release checksum file is malformed".to_string(),
        )
    })
}

fn parse_checksum(text: &str) -> Option<String> {
    let hash = text.split_whitespace().next()?.to_ascii_lowercase();
    (hash.len() == 64 && hash.chars().all(|c| c.is_ascii_hexdigit()))
        .then_some(hash)
}

/// streams `url` into `path` and returns the sha256 of what was written
async fn download(
    client: &reqwest::Client,
    url: &str,
    path: &Path,
) -> Result<String, ApiError> {
    let mut response = client
        .get(url)
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|fetch_error| bad_gateway("download update", fetch_error))?;
    let mut file = tokio::fs::File::create(path).await.map_err(internal)?;
    let mut hasher = Sha256::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|fetch_error| bad_gateway("download update", fetch_error))?
    {
        hasher.update(&chunk);
        file.write_all(&chunk).await.map_err(internal)?;
    }
    file.sync_all().await.map_err(internal)?;
    Ok(hex::encode(hasher.finalize()))
}

async fn set_executable(path: &Path) -> Result<(), ApiError> {
    use std::os::unix::fs::PermissionsExt;

    tokio::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
        .await
        .map_err(internal)
}

/// runs `<binary> --version` so a broken or wrong download never replaces
/// the running binary
async fn verify_binary_version(
    path: &Path,
    target: &Version,
) -> Result<(), ApiError> {
    let output = tokio::time::timeout(
        REQUEST_TIMEOUT,
        tokio::process::Command::new(path).arg("--version").output(),
    )
    .await
    .map_err(|_| {
        error(
            StatusCode::BAD_GATEWAY,
            "the downloaded binary didn't respond to --version".to_string(),
        )
    })?
    .map_err(|run_error| {
        error(
            StatusCode::BAD_GATEWAY,
            format!("the downloaded binary doesn't run here: {}", run_error),
        )
    })?;
    let stdout = String::from_utf8_lossy(&output.stdout);
    let reported = stdout.split_whitespace().last().and_then(parse_version);
    if !output.status.success() || reported.as_ref() != Some(target) {
        return Err(error(
            StatusCode::BAD_GATEWAY,
            format!(
                "the downloaded binary reports {:?}, expected {}",
                stdout.trim(),
                target
            ),
        ));
    }
    Ok(())
}

fn error(status: StatusCode, message: String) -> ApiError {
    (status, Json(ErrorResponse { error: message }))
}

fn bad_gateway(action: &str, source: impl std::fmt::Display) -> ApiError {
    warn!(error = %source, "failed to {}", action);
    error(
        StatusCode::BAD_GATEWAY,
        format!("failed to {}: {}", action, source),
    )
}

fn internal(source: impl std::fmt::Display) -> ApiError {
    error(StatusCode::INTERNAL_SERVER_ERROR, source.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, prerelease: bool) -> ReleaseInfo {
        ReleaseInfo {
            version: parse_version(tag).expect("version").to_string(),
            prerelease,
            name: None,
            notes: None,
            published_at: None,
            html_url: "https://example.com/release".to_string(),
            assets: HashMap::new(),
        }
    }

    fn version(value: &str) -> Version {
        Version::parse(value).expect("version")
    }

    #[test]
    fn stable_installs_ignore_prereleases() {
        let releases =
            vec![release("v0.2.0", false), release("v0.3.0-alpha", true)];
        let (latest, _) =
            newest_release(&releases, &version("0.1.0"), UpdateChannel::Stable)
                .expect("latest");
        assert_eq!(latest, version("0.2.0"));
    }

    #[test]
    fn prerelease_installs_on_stable_channel_still_see_prereleases() {
        let releases = vec![
            release("v0.1.15-alpha", true),
            release("v0.1.16-alpha", true),
            release("v0.1.16", false),
        ];
        let (latest, _) = newest_release(
            &releases,
            &version("0.1.15-alpha"),
            UpdateChannel::Stable,
        )
        .expect("latest");
        assert_eq!(latest, version("0.1.16"));
        assert!(version("0.1.16-alpha") > version("0.1.15-alpha"));
    }

    #[test]
    fn prerelease_channel_sees_prereleases_from_stable_installs() {
        let releases =
            vec![release("v0.2.0", false), release("v0.3.0-alpha", true)];
        let (latest, _) = newest_release(
            &releases,
            &version("0.1.0"),
            UpdateChannel::Prerelease,
        )
        .expect("latest");
        assert_eq!(latest, version("0.3.0-alpha"));
    }

    #[test]
    fn github_assets_are_normalized_with_signature_companions() {
        let github = GithubRelease {
            tag_name: "v0.2.0".to_string(),
            name: None,
            html_url: "https://example.com".to_string(),
            body: None,
            published_at: None,
            draft: false,
            prerelease: false,
            assets: vec![
                GithubAsset {
                    name: "containr-linux-amd64".to_string(),
                    browser_download_url: "https://example.com/bin".to_string(),
                },
                GithubAsset {
                    name: "containr-linux-amd64.sha256".to_string(),
                    browser_download_url: "https://example.com/sha".to_string(),
                },
                GithubAsset {
                    name: "containr-linux-amd64.sig".to_string(),
                    browser_download_url: "https://example.com/sig".to_string(),
                },
            ],
        };

        let normalized = normalize_github_release(github).expect("release");
        let asset = normalized.assets.get("linux-amd64").expect("asset");
        assert_eq!(asset.url, "https://example.com/bin");
        assert_eq!(
            asset.sha256_url.as_deref(),
            Some("https://example.com/sha")
        );
        assert_eq!(
            asset.signature_url.as_deref(),
            Some("https://example.com/sig")
        );
    }

    #[test]
    fn checksum_files_parse_with_or_without_file_name() {
        let hash = "a".repeat(64);
        assert_eq!(parse_checksum(&hash), Some(hash.clone()));
        assert_eq!(
            parse_checksum(&format!("{}  containr-linux-amd64\n", hash)),
            Some(hash)
        );
        assert_eq!(parse_checksum("not-a-hash"), None);
    }

    #[test]
    fn cargo_builds_are_detected() {
        assert!(is_cargo_build(Path::new(
            "/root/containr/target/release/containr"
        )));
        assert!(is_cargo_build(Path::new("/src/target/debug/containr")));
        assert!(!is_cargo_build(Path::new("/usr/local/bin/containr")));
        assert!(!is_cargo_build(Path::new("/opt/release/containr")));
    }
}
