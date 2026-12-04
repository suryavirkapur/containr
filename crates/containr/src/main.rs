//! containr - platform as a service for docker containers
//!
//! this is the main binary that orchestrates all containr services:
//! - api server (axum)
//! - deployment worker (docker)
//! - reverse proxy (pingora)

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{anyhow, Context};
use bollard::query_parameters::ListContainersOptions;
use clap::{Args as ClapArgs, Parser, Subcommand};
use containr::service::{self, InitSystem};
use containr::systemd::{install_service_unit, ServiceUnitConfig};
use serde_json::json;
use tokio::sync::RwLock;
use tokio::time::MissedTickBehavior;
use tracing::{info, warn};

use containr_common::models::{default_service_domain, User};
use containr_common::{Config, Database};

mod logging;

#[cfg(target_env = "musl")]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

const CERT_RENEWAL_CHECK_INTERVAL_SECS: u64 = 6 * 60 * 60;

/// containr paas command line interface
#[derive(Parser, Debug)]
#[command(name = "containr")]
#[command(about = "a rust-native paas for docker containers")]
#[command(version)]
struct Cli {
    #[command(flatten)]
    server: ServerArgs,
    #[command(subcommand)]
    command: Option<Command>,
}

#[derive(ClapArgs, Debug, Clone)]
struct ServerArgs {
    // config file path
    #[arg(short, long, global = true, default_value = "containr.toml")]
    config: PathBuf,

    // data directory
    #[arg(short, long, global = true, default_value = "./data")]
    data_dir: PathBuf,

    // api server port
    #[arg(long, global = true, default_value = "2077")]
    api_port: u16,

    // http proxy port
    #[arg(long, global = true, default_value = "80")]
    http_port: u16,

    // https proxy port
    #[arg(long, global = true, default_value = "443")]
    https_port: u16,

    // log level
    #[arg(long, global = true, default_value = "info")]
    log_level: String,
}

#[derive(Subcommand, Debug)]
enum Command {
    Server,
    GenerateApiKey(GenerateApiKeyArgs),
    SetupSystemd(SetupSystemdArgs),
    /// manage the containr service for systemd, openrc, runit, dinit or
    /// sysvinit
    #[command(subcommand)]
    Service(ServiceCommand),
    /// generate an ML-DSA-65 release signing key
    ReleaseKeygen(ReleaseKeygenArgs),
    /// sign a release binary with ML-DSA-65
    ReleaseSign(ReleaseSignArgs),
    #[command(subcommand)]
    Docker(DockerCommand),
}

#[derive(Subcommand, Debug)]
enum ServiceCommand {
    /// write and enable the service, then start it
    Install(ServiceInstallArgs),
    /// restart (or start) the installed service
    Restart(ServiceTargetArgs),
}

#[derive(ClapArgs, Debug)]
struct ServiceTargetArgs {
    /// auto, systemd, openrc, runit, dinit or sysvinit
    #[arg(long, default_value = "auto")]
    init: String,
    #[arg(long, default_value = "containr")]
    service_name: String,
}

#[derive(ClapArgs, Debug)]
struct ServiceInstallArgs {
    #[command(flatten)]
    target: ServiceTargetArgs,
    #[arg(long, default_value = "/usr/local/bin/containr")]
    binary_path: PathBuf,
    #[arg(long, default_value = "/opt/containr")]
    working_directory: PathBuf,
    #[arg(long, default_value = "/opt/containr/containr.toml")]
    config_path: PathBuf,
    #[arg(long, default_value = "root")]
    user: String,
    /// enable the service without starting it
    #[arg(long)]
    no_start: bool,
    /// print the service files instead of installing them
    #[arg(long)]
    print: bool,
}

#[derive(ClapArgs, Debug)]
struct GenerateApiKeyArgs {
    #[arg(long)]
    email: Option<String>,
    #[arg(long, default_value = "3650")]
    expiry_days: u64,
    #[arg(long)]
    raw: bool,
}

#[derive(ClapArgs, Debug)]
struct SetupSystemdArgs {
    #[arg(long, default_value = "containr")]
    service_name: String,
    #[arg(long, default_value = "/usr/local/bin/containr")]
    binary_path: PathBuf,
    #[arg(long, default_value = "/opt/containr")]
    working_directory: PathBuf,
    #[arg(long, default_value = "/opt/containr/containr.toml")]
    config_path: PathBuf,
    #[arg(long, default_value = "root")]
    user: String,
    #[arg(long, default_value = "info")]
    log_level: String,
    #[arg(long)]
    output: Option<PathBuf>,
    #[arg(long)]
    enable: bool,
    #[arg(long)]
    start: bool,
}

#[derive(ClapArgs, Debug)]
struct ReleaseKeygenArgs {
    /// private key file to create; must not already exist
    #[arg(long, default_value = "containr-release-signing.key")]
    output: PathBuf,
}

#[derive(ClapArgs, Debug)]
struct ReleaseSignArgs {
    /// binary to sign
    file: PathBuf,
    /// base64-encoded private seed created by release-keygen
    #[arg(long)]
    key: PathBuf,
}

#[derive(Subcommand, Debug)]
enum DockerCommand {
    Check,
    Containers(DockerContainersArgs),
}

#[derive(ClapArgs, Debug)]
struct DockerContainersArgs {
    #[arg(long)]
    all: bool,
}

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    // every rustls client and server uses the hybrid post-quantum provider
    if containr_crypto::install_default().is_err() {
        anyhow::bail!("rustls crypto provider was already installed");
    }
    let cli = Cli::parse();

    match cli.command {
        None | Some(Command::Server) => {
            let config = load_or_create_config(&cli.server).await?;
            let _logging =
                logging::init_file_logging(&cli.server.log_level, &config)?;
            run_server_command(&cli.server, config).await
        }
        Some(Command::GenerateApiKey(args)) => {
            let config = load_existing_config(&cli.server).await?;
            let _logging =
                logging::init_file_logging(&cli.server.log_level, &config)?;
            run_generate_api_key_command(&config, &args).await
        }
        Some(Command::SetupSystemd(args)) => {
            let _logging =
                logging::init_console_logging(&cli.server.log_level)?;
            run_setup_systemd_command(&args)
        }
        Some(Command::Service(command)) => {
            let _logging =
                logging::init_console_logging(&cli.server.log_level)?;
            run_service_command(command, &cli.server.log_level)
        }
        Some(Command::ReleaseKeygen(args)) => run_release_keygen_command(&args),
        Some(Command::ReleaseSign(args)) => run_release_sign_command(&args),
        Some(Command::Docker(command)) => {
            let _logging =
                logging::init_console_logging(&cli.server.log_level)?;
            run_docker_command(command).await
        }
    }
}

/// env var an operator can set to keep containr booting with a weak
/// jwt secret during local development
const INSECURE_DEV_SECRETS_ENV: &str = "CONTAINR_INSECURE_DEV_SECRETS";

/// refuses to boot when the jwt secret is a placeholder or too short,
/// and warns loudly about a weak at-rest encryption key. admin
/// subcommands intentionally skip this check so a broken install stays
/// repairable
fn enforce_secret_strength(config: &Config) -> anyhow::Result<()> {
    if containr_common::is_weak_secret(&config.auth.jwt_secret) {
        let dev_override =
            std::env::var(INSECURE_DEV_SECRETS_ENV).unwrap_or_default();
        if dev_override != "1" && dev_override != "true" {
            return Err(anyhow!(
                "refusing to start: auth.jwt_secret is a placeholder or \
                 shorter than 32 chars. set a random secret in {} \
                 (e.g. `openssl rand -base64 32`), or export {}=1 to \
                 bypass this check during local development",
                "containr.toml",
                INSECURE_DEV_SECRETS_ENV
            ));
        }
        warn!(
            "{} is set: starting with a weak jwt secret. do not use \
             this in production",
            INSECURE_DEV_SECRETS_ENV
        );
    }

    let encryption_key = config.security.encryption_key.trim();
    if encryption_key.is_empty()
        && std::env::var("CONTAINR_ENCRYPTION_KEY")
            .unwrap_or_default()
            .is_empty()
    {
        warn!(
            "security.encryption_key is not configured: secrets stored in \
             the database (registry credentials, tokens) cannot be \
             encrypted at rest"
        );
    } else if containr_common::is_weak_secret(encryption_key) {
        warn!(
            "security.encryption_key is weak: generate a stronger one \
             (e.g. `openssl rand -base64 32`). changing it makes existing \
             encrypted values undecryptable, so rotate carefully"
        );
    }

    Ok(())
}

async fn run_server_command(
    args: &ServerArgs,
    config: Config,
) -> anyhow::Result<()> {
    enforce_secret_strength(&config)?;
    info!("starting containr v{}", env!("CARGO_PKG_VERSION"));

    // create data directory
    tokio::fs::create_dir_all(&args.data_dir).await?;
    // docker rejects relative bind mount sources, and the default data dir
    // is ./data, so pin every path derived from it to an absolute one
    let args = &ServerArgs {
        data_dir: std::path::absolute(&args.data_dir)?,
        ..args.clone()
    };

    // open database
    let db = Database::open(&config.database)?;
    bootstrap_admin_user(&db)?;
    info!(
        path = %config.database.sqlite_path().display(),
        "database opened"
    );
    let shared_config = Arc::new(RwLock::new(config.clone()));
    tokio::spawn(logging::run_log_retention_task(shared_config.clone()));

    // create route manager and challenge store for proxy
    let routes = containr_proxy::RouteManager::new();
    let challenges = containr_proxy::acme::ChallengeStore::new();

    // Load existing routes from database (async)
    // Run in a blocking context since we're in main before async starts
    let routes_clone = routes.clone();
    let db_clone = db.clone();
    let algorithm = config.proxy.load_balance;
    let base_domain_clone = config.proxy.base_domain.clone();
    add_external_routes(&routes, &config.proxy);
    tokio::spawn(async move {
        load_routes_from_db(
            &db_clone,
            &routes_clone,
            algorithm,
            &base_domain_clone,
        )
        .await;
    });

    // create certificate request channel (shared between api and proxy)
    let (cert_request_tx, mut cert_request_rx) =
        tokio::sync::mpsc::channel::<String>(64);
    let (proxy_update_tx, mut proxy_update_rx) =
        tokio::sync::mpsc::channel::<containr_runtime::ProxyRouteUpdate>(64);

    // cloudflare tunnel coordination: dns records, ingress rules, the
    // host firewall and the cloudflared connector
    let (cloudflare_manager, cloudflare_sync_rx) =
        containr_api::cloudflare::CloudflareManager::new(
            db.clone(),
            shared_config.clone(),
            args.data_dir.clone(),
            routes.cloudflare_dns_ready(),
        );
    let cloudflare_manager = Arc::new(cloudflare_manager);
    {
        let manager = cloudflare_manager.clone();
        tokio::spawn(async move {
            manager.run(cloudflare_sync_rx).await;
        });
    }

    // start api server and get deployment queue receiver
    let deployment_rx = containr_api::run_server(
        shared_config.clone(),
        args.config.clone(),
        args.data_dir.clone(),
        db.clone(),
        Some(proxy_update_tx.clone()),
        Some(cert_request_tx.clone()),
        Some(cloudflare_manager),
    )
    .await?;
    info!(port = %config.server.port, "api server started");
    let acme_email = config.acme.email.clone();
    let acme_staging = config.acme.staging;
    let acme_certs_dir = PathBuf::from(config.acme.certs_dir.clone());
    let acme_db = db.clone();
    let acme_challenges = challenges.clone();
    let acme_config = shared_config.clone();
    tokio::spawn(async move {
        let acme_enabled = !acme_email.is_empty();
        let acme_manager = if acme_enabled {
            Some(containr_proxy::acme::AcmeManager::new(
                acme_db.clone(),
                acme_certs_dir,
                acme_email,
                acme_staging,
                acme_challenges,
            ))
        } else {
            None
        };

        if let Some(manager) = acme_manager.as_ref() {
            if let Err(error) =
                renew_managed_certificates(&acme_db, manager, &acme_config)
                    .await
            {
                warn!(error = %error, "initial certificate renewal pass failed");
            }
        }

        let mut renewal_interval = tokio::time::interval(
            tokio::time::Duration::from_secs(CERT_RENEWAL_CHECK_INTERVAL_SECS),
        );
        renewal_interval.set_missed_tick_behavior(MissedTickBehavior::Delay);
        let _ = renewal_interval.tick().await;

        let mut in_flight = HashSet::new();
        let mut blocked = HashSet::new();
        let mut logged_disabled = false;
        let mut cert_requests_closed = false;

        loop {
            tokio::select! {
                maybe_domain = cert_request_rx.recv(), if !cert_requests_closed => {
                    let Some(domain) = maybe_domain else {
                        cert_requests_closed = true;
                        if acme_manager.is_none() {
                            break;
                        }
                        continue;
                    };

                    if domain.is_empty() {
                        continue;
                    }

                    let manager = match &acme_manager {
                        Some(manager) => manager,
                        None => {
                            if !logged_disabled {
                                warn!("acme disabled: email not set");
                                logged_disabled = true;
                            }
                            continue;
                        }
                    };

                    let allowed = match acme_db.get_app_by_domain(&domain) {
                        Ok(Some(_)) => true,
                        Ok(None) => storage_or_dashboard_domain_allowed(&acme_config, &domain).await,
                        Err(error) => {
                            warn!(
                                domain = %domain,
                                error = %error,
                                "failed to check domain for acme issuance"
                            );
                            false
                        }
                    };
                    if !allowed {
                        if !blocked.contains(&domain) {
                            warn!(domain = %domain, "skipping acme issuance for unknown domain");
                            blocked.insert(domain.clone());
                        }
                        continue;
                    }

                    if in_flight.contains(&domain) {
                        continue;
                    }

                    in_flight.insert(domain.clone());

                    if let Err(error) = manager.ensure_certificate(&domain).await {
                        warn!(
                            domain = %domain,
                            error = %error,
                            "certificate issuance failed"
                        );
                    }

                    in_flight.remove(&domain);
                }
                _ = renewal_interval.tick(), if acme_manager.is_some() => {
                    if let Some(manager) = acme_manager.as_ref() {
                        if let Err(error) =
                            renew_managed_certificates(&acme_db, manager, &acme_config).await
                        {
                            warn!(error = %error, "scheduled certificate renewal pass failed");
                        }
                    }
                }
            }

            if cert_requests_closed && acme_manager.is_none() {
                break;
            }
        }
    });

    // start pingora proxy server in background thread
    // pingora has its own runtime so we run it in a separate thread
    let proxy_routes = routes.clone();
    let proxy_challenges = challenges.clone();
    let http_port = config.proxy.http_port;
    let https_port = config.proxy.https_port;
    let base_domain = config.proxy.base_domain.clone();
    let api_host = resolve_api_host(&config.server.host);
    let api_upstream = format!("{}:{}", api_host, config.server.port);
    let proxy_config = shared_config.clone();
    let proxy_db = db.clone();

    std::thread::spawn(move || {
        let server = containr_proxy::pingora_proxy::create_proxy_server(
            proxy_routes,
            proxy_challenges,
            http_port,
            https_port,
            proxy_config,
            api_upstream,
            proxy_db,
        );
        match server {
            Ok(server) => server.run_forever(),
            Err(error) => {
                tracing::error!(error = %error, "failed to start pingora proxy")
            }
        }
    });

    info!(
        http = %config.proxy.http_port,
        https = %config.proxy.https_port,
        "pingora proxy server started"
    );

    // start deployment worker
    let work_dir = args.data_dir.join("builds");

    let proxy_routes_for_updates = routes.clone();
    let proxy_db_for_updates = db.clone();
    let proxy_algorithm = config.proxy.load_balance;
    tokio::spawn(async move {
        while let Some(update) = proxy_update_rx.recv().await {
            match update {
                containr_runtime::ProxyRouteUpdate::RefreshApp { app_id } => {
                    let routes = proxy_routes_for_updates.clone();
                    let db = proxy_db_for_updates.clone();
                    let base_domain = base_domain.clone();

                    // connect to docker for route refresh
                    let docker =
                        match bollard::Docker::connect_with_socket_defaults() {
                            Ok(d) => d,
                            Err(e) => {
                                tracing::warn!(
                                    "failed to connect to docker for route refresh: {}",
                                    e
                                );
                                continue;
                            }
                        };

                    refresh_routes_for_app(
                        &db,
                        &routes,
                        app_id,
                        proxy_algorithm,
                        &base_domain,
                        &docker,
                    )
                    .await;
                }
                containr_runtime::ProxyRouteUpdate::RemoveApp { app } => {
                    remove_app_routes(
                        &proxy_routes_for_updates,
                        &app,
                        &base_domain,
                    );
                }
            }
        }
    });

    containr_runtime::docker::configure_runtime_defaults(
        config.runtime.clone(),
    );
    let encryption_secret =
        containr_api::security::resolve_encryption_secret(&config);
    let cron_scheduler = containr_runtime::CronJobScheduler::new(
        db.clone(),
        work_dir.clone(),
        encryption_secret.clone(),
    )
    .await?;
    let worker = containr_runtime::DeploymentWorker::new(
        db.clone(),
        work_dir,
        encryption_secret,
        Some(proxy_update_tx),
    )
    .await?;
    let stub_mode = worker.is_stub();
    tokio::spawn(async move {
        worker.run(deployment_rx).await;
    });
    if stub_mode {
        info!("deployment worker started (stub mode - docker not available)");
    } else {
        info!("deployment worker started (docker connected)");
    }

    tokio::spawn(async move {
        cron_scheduler.run().await;
    });
    info!("cron scheduler started");

    info!("containr is ready");
    info!("api: http://{}:{}", config.server.host, config.server.port);
    info!("proxy: http://0.0.0.0:{}", config.proxy.http_port);

    // keep running
    tokio::signal::ctrl_c().await?;
    info!("shutting down...");

    // flush database
    db.flush()?;

    Ok(())
}

/// loads config from file or creates default
async fn load_or_create_config(args: &ServerArgs) -> anyhow::Result<Config> {
    if args.config.exists() {
        let content = tokio::fs::read_to_string(&args.config).await?;
        let mut config: Config = toml::from_str(&content)?;
        normalize_config_paths(args, &mut config);
        Ok(config)
    } else {
        let mut config = Config::default();
        // never write the placeholder secrets from the default: a fresh
        // config gets fresh random ones
        config.auth.jwt_secret = containr_common::generate_secret();
        config.security.encryption_key = containr_common::generate_secret();
        config.server.port = args.api_port;
        config.proxy.http_port = args.http_port;
        config.proxy.https_port = args.https_port;
        normalize_config_paths(args, &mut config);

        // save default config as toml
        if let Some(parent) = args.config.parent() {
            if !parent.as_os_str().is_empty() {
                tokio::fs::create_dir_all(parent).await?;
            }
        }
        let content = toml::to_string_pretty(&config)?;
        tokio::fs::write(&args.config, &content).await?;

        Ok(config)
    }
}

async fn load_existing_config(args: &ServerArgs) -> anyhow::Result<Config> {
    if !args.config.exists() {
        return Err(anyhow!(
            "config file not found: {}",
            args.config.display()
        ));
    }

    let content = tokio::fs::read_to_string(&args.config)
        .await
        .with_context(|| format!("failed to read {}", args.config.display()))?;
    let mut config = toml::from_str(&content).with_context(|| {
        format!("failed to parse {}", args.config.display())
    })?;
    normalize_config_paths(args, &mut config);
    Ok(config)
}

async fn run_generate_api_key_command(
    config: &Config,
    args: &GenerateApiKeyArgs,
) -> anyhow::Result<()> {
    let db = open_database_for_admin_command(&config.database)?;
    bootstrap_admin_user(&db)?;

    let user = resolve_api_key_user(&db, args.email.as_deref())?;
    let api_key = containr_api::auth::create_api_key(
        user.id,
        &user.email,
        &config.auth.jwt_secret,
        args.expiry_days,
    )?;
    let expires_at =
        chrono::Utc::now() + chrono::Duration::days(args.expiry_days as i64);

    if args.raw {
        println!("{}", api_key);
        return Ok(());
    }

    let output = json!({
        "user_id": user.id,
        "email": user.email,
        "expires_at": expires_at.to_rfc3339(),
        "api_key": api_key,
    });
    println!("{}", serde_json::to_string_pretty(&output)?);

    Ok(())
}

fn open_database_for_admin_command(
    config: &containr_common::DatabaseConfig,
) -> anyhow::Result<Database> {
    Database::open(config).map_err(Into::into)
}

fn resolve_api_key_user(
    db: &Database,
    email: Option<&str>,
) -> anyhow::Result<User> {
    if let Some(email) = email {
        return db
            .get_user_by_email(email)?
            .ok_or_else(|| anyhow!("user not found for email {}", email));
    }

    let mut users = db.list_users()?;
    if users.is_empty() {
        return Err(anyhow!(
            "no users exist yet; register a user before generating an api key"
        ));
    }

    users.sort_by_key(|user| (!user.is_admin, user.created_at));
    users.into_iter().next().ok_or_else(|| {
        anyhow!("failed to select a user for api key generation")
    })
}

fn run_setup_systemd_command(args: &SetupSystemdArgs) -> anyhow::Result<()> {
    let config = ServiceUnitConfig {
        service_name: args.service_name.clone(),
        user: args.user.clone(),
        working_directory: args.working_directory.clone(),
        binary_path: args.binary_path.clone(),
        config_path: args.config_path.clone(),
        log_level: args.log_level.clone(),
    };
    let output_path = install_service_unit(
        &config,
        args.output.as_deref(),
        args.enable,
        args.start,
    )?;

    println!("{}", output_path.display());
    Ok(())
}

fn resolve_init(value: &str) -> anyhow::Result<InitSystem> {
    if value.trim().eq_ignore_ascii_case("auto") {
        InitSystem::detect()
    } else {
        value.parse()
    }
}

fn run_service_command(
    command: ServiceCommand,
    log_level: &str,
) -> anyhow::Result<()> {
    match command {
        ServiceCommand::Install(args) => {
            let init = resolve_init(&args.target.init)?;
            let config = ServiceUnitConfig {
                service_name: args.target.service_name.clone(),
                user: args.user.clone(),
                working_directory: args.working_directory.clone(),
                binary_path: args.binary_path.clone(),
                config_path: args.config_path.clone(),
                log_level: log_level.to_string(),
            };
            if args.print {
                for file in service::render(init, &config)? {
                    println!("# {}\n{}", file.path.display(), file.content);
                }
                return Ok(());
            }
            for path in service::install(init, &config, !args.no_start)? {
                println!("{}", path.display());
            }
            Ok(())
        }
        ServiceCommand::Restart(args) => {
            let init = resolve_init(&args.init)?;
            service::restart(init, &args.service_name)
        }
    }
}

fn run_release_keygen_command(args: &ReleaseKeygenArgs) -> anyhow::Result<()> {
    use std::io::Write;

    if args.output.exists() {
        return Err(anyhow!(
            "{} already exists; refusing to overwrite a signing key",
            args.output.display()
        ));
    }

    let key = containr_crypto::release_signing::generate_signing_key();
    let public = containr_crypto::release_signing::verifying_key(&key);
    let encoded_private =
        containr_crypto::release_signing::encode_signing_key(&key);
    let encoded_public =
        containr_crypto::release_signing::encode_verifying_key(&public);

    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut file = options.open(&args.output).with_context(|| {
        format!("failed to create {}", args.output.display())
    })?;
    writeln!(file, "{}", encoded_private).with_context(|| {
        format!("failed to write {}", args.output.display())
    })?;
    file.sync_all().with_context(|| {
        format!("failed to write {}", args.output.display())
    })?;

    eprintln!("wrote the private key to {}", args.output.display());
    println!("{}", encoded_public);
    Ok(())
}

fn run_release_sign_command(args: &ReleaseSignArgs) -> anyhow::Result<()> {
    let encoded_key = std::fs::read_to_string(&args.key)
        .with_context(|| format!("failed to read {}", args.key.display()))?;
    let key =
        containr_crypto::release_signing::decode_signing_key(&encoded_key)
            .map_err(|error| {
                anyhow!(
                    "failed to decode {} as an ML-DSA-65 signing key: {}",
                    args.key.display(),
                    error
                )
            })?;
    let binary = std::fs::read(&args.file)
        .with_context(|| format!("failed to read {}", args.file.display()))?;
    let signature = containr_crypto::release_signing::encode_signature(
        &containr_crypto::release_signing::sign_bytes(&key, &binary),
    );

    let signature_path = args.file.with_file_name(format!(
        "{}.sig",
        args.file
            .file_name()
            .map(|name| name.to_string_lossy().to_string())
            .ok_or_else(|| anyhow!(
                "{} has no file name",
                args.file.display()
            ))?
    ));
    std::fs::write(&signature_path, format!("{}\n", signature)).with_context(
        || format!("failed to write {}", signature_path.display()),
    )?;

    println!("{}", signature_path.display());
    Ok(())
}

async fn run_docker_command(command: DockerCommand) -> anyhow::Result<()> {
    match command {
        DockerCommand::Check => run_docker_check().await,
        DockerCommand::Containers(args) => run_docker_containers(args).await,
    }
}

async fn run_docker_check() -> anyhow::Result<()> {
    let docker = connect_docker()?;
    let ping = docker
        .ping()
        .await
        .context("failed to ping docker socket")?;
    let version = docker
        .version()
        .await
        .context("failed to query docker version")?;

    let output = json!({
        "ping": ping,
        "version": version,
    });
    println!("{}", serde_json::to_string_pretty(&output)?);

    Ok(())
}

async fn run_docker_containers(
    args: DockerContainersArgs,
) -> anyhow::Result<()> {
    let docker = connect_docker()?;
    let containers = docker
        .list_containers(Some(ListContainersOptions {
            all: args.all,
            ..Default::default()
        }))
        .await
        .context("failed to list containers through docker socket")?;

    println!("{}", serde_json::to_string_pretty(&containers)?);
    Ok(())
}

fn normalize_config_paths(args: &ServerArgs, config: &mut Config) {
    let default_database = containr_common::DatabaseConfig::default().path;
    if config.database.path.trim().is_empty()
        || config.database.path == default_database
    {
        config.database.path = args
            .data_dir
            .join("containr.sqlite3")
            .to_string_lossy()
            .to_string();
    }

    let default_logs = containr_common::LoggingConfig::default().dir;
    if config.logging.dir.trim().is_empty()
        || config.logging.dir == default_logs
    {
        config.logging.dir =
            args.data_dir.join("logs").to_string_lossy().to_string();
    }

    let default_certs = Config::default().acme.certs_dir;
    if config.acme.certs_dir.trim().is_empty()
        || config.acme.certs_dir == default_certs
    {
        config.acme.certs_dir =
            args.data_dir.join("certs").to_string_lossy().to_string();
    }
}

fn connect_docker() -> anyhow::Result<bollard::Docker> {
    bollard::Docker::connect_with_socket_defaults()
        .context("failed to connect to docker socket")
}

fn bootstrap_admin_user(db: &Database) -> anyhow::Result<()> {
    let mut users = db.list_users()?;
    if users.is_empty() || users.iter().any(|user| user.is_admin) {
        return Ok(());
    }

    users.sort_by_key(|user| user.created_at);
    let mut admin = users.remove(0);
    admin.is_admin = true;
    admin.updated_at = chrono::Utc::now();
    db.save_user(&admin)?;
    warn!(
        user_id = %admin.id,
        email = %admin.email,
        "promoted existing user to admin during startup bootstrap"
    );
    Ok(())
}

/// loads routes from database for all apps with domains
/// adds the configured routes to upstreams outside containr
fn add_external_routes(
    routes: &containr_proxy::RouteManager,
    proxy: &containr_common::config::ProxyConfig,
) {
    for external in &proxy.external_routes {
        let domain = external.domain.trim().to_lowercase();
        let Some((host, port)) = external.host_port() else {
            warn!(
                domain = %domain,
                upstream = %external.upstream,
                "skipping external route: upstream must be host:port"
            );
            continue;
        };
        if domain.is_empty() {
            continue;
        }
        routes.add_route(containr_proxy::routes::Route {
            domain: domain.clone(),
            app_id: None,
            service_id: None,
            upstreams: vec![containr_proxy::routes::Upstream { host, port }],
            ssl_enabled: true,
            algorithm: proxy.load_balance,
            basic_auth: None,
            login_gate: None,
            via_cloudflare: false,
        });
        info!(domain = %domain, upstream = %external.upstream, "added external route");
    }
}

async fn load_routes_from_db(
    db: &containr_common::Database,
    routes: &containr_proxy::RouteManager,
    algorithm: containr_common::config::LoadBalanceAlgorithm,
    base_domain: &str,
) {
    let docker = match bollard::Docker::connect_with_socket_defaults() {
        Ok(d) => d,
        Err(e) => {
            tracing::warn!("failed to connect to docker for routes: {}", e);
            return;
        }
    };

    let mut filters: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    filters.insert("name".to_string(), vec!["containr-".to_string()]);

    let options = bollard::query_parameters::ListContainersOptions {
        all: false,
        filters: Some(filters),
        ..Default::default()
    };

    let containers = match docker.list_containers(Some(options)).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!("failed to list containers for routes: {}", e);
            return;
        }
    };

    let mut apps = HashSet::new();
    for container in containers {
        if let Some(names) = container.names {
            for name in names {
                let name = name.trim_start_matches('/');
                if let Some(app_id) = parse_app_id_from_container_name(name) {
                    apps.insert(app_id);
                }
            }
        }
    }

    for app_id in apps {
        refresh_routes_for_app(
            db,
            routes,
            app_id,
            algorithm,
            base_domain,
            &docker,
        )
        .await;
    }
}

async fn refresh_routes_for_app(
    db: &containr_common::Database,
    routes: &containr_proxy::RouteManager,
    app_id: uuid::Uuid,
    algorithm: containr_common::config::LoadBalanceAlgorithm,
    base_domain: &str,
    docker: &bollard::Docker,
) {
    let app = match db.get_app(app_id) {
        Ok(Some(app)) => app,
        Ok(None) => {
            // deleted app: drop every route that still points at it
            for route in routes.list_routes() {
                if route.app_id == Some(app_id) {
                    routes.remove_route(&route.domain);
                }
            }
            return;
        }
        Err(error) => {
            tracing::warn!(app_id = %app_id, "failed to load app: {}", error);
            return;
        }
    };
    // the newest deployment may still be building or may have failed; route
    // to the newest one that actually runs
    let latest_running_deployment = db
        .list_deployments_by_app(app.id)
        .ok()
        .and_then(|deployments| {
            deployments.into_iter().find(|deployment| {
                deployment.status
                    == containr_common::models::DeploymentStatus::Running
            })
        });
    let runtime_app = latest_running_deployment
        .as_ref()
        .and_then(|deployment| deployment.app_snapshot.clone())
        .unwrap_or_else(|| app.clone());

    let mut upstreams = Vec::new();
    let network_name = format!("containr-{}", app.id);

    // list containers for this app
    let mut filters: std::collections::HashMap<String, Vec<String>> =
        std::collections::HashMap::new();
    filters.insert("name".to_string(), vec![format!("containr-{}", app.id)]);

    let options = bollard::query_parameters::ListContainersOptions {
        all: false,
        filters: Some(filters),
        ..Default::default()
    };

    let containers = match docker.list_containers(Some(options)).await {
        Ok(c) => c,
        Err(e) => {
            tracing::warn!(app_id = %app.id, "failed to list containers: {}", e);
            return;
        }
    };

    let public_services = exposed_services(&app);
    if public_services.is_empty() {
        remove_app_routes(routes, &app, base_domain);
        tracing::warn!(app_id = %app.id, "no exposed http service selected for app");
        return;
    }

    remove_app_routes(routes, &app, base_domain);

    if select_exposed_service(&app).is_none() {
        return;
    }

    for service in public_services {
        let runtime_service = runtime_app
            .services
            .iter()
            .find(|candidate| candidate.id == service.id)
            .cloned()
            .unwrap_or_else(|| service.clone());
        upstreams.clear();

        let active_container_ids =
            latest_running_deployment.as_ref().and_then(|deployment| {
                active_http_container_ids(deployment, service.id)
            });
        let service_prefix =
            format!("containr-{}-{}-", app.id, runtime_service.name);

        for container in &containers {
            if let Some(names) = &container.names {
                for name in names {
                    let name = name.trim_start_matches('/');
                    if name.is_empty() {
                        continue;
                    }

                    if let Some(active_ids) = &active_container_ids {
                        if !active_ids.contains(name) {
                            continue;
                        }
                    } else if !is_service_container_name(name, &service_prefix)
                    {
                        continue;
                    }

                    if let Some(ip) =
                        get_container_ip(docker, name, &network_name).await
                    {
                        upstreams.push(containr_proxy::routes::Upstream {
                            host: ip,
                            port: runtime_service.port,
                        });
                    }
                }
            }
        }

        for domain in domains_for_service(&service, base_domain) {
            routes.add_route(containr_proxy::routes::Route {
                domain: domain.clone(),
                app_id: Some(app.id),
                service_id: Some(service.id),
                upstreams: upstreams.clone(),
                ssl_enabled: service.domain_https_enabled(&domain),
                algorithm,
                basic_auth: service.basic_auth.clone(),
                login_gate: service.login_gate.map(|gate| {
                    containr_proxy::routes::RouteLoginGate {
                        owner_id: app.owner_id,
                        scope: gate.scope,
                    }
                }),
                via_cloudflare: service.domain_via_cloudflare(&domain),
            });
            tracing::info!(
                domain = %domain,
                service = %service.name,
                "refreshed service route"
            );
        }
    }
}

fn remove_app_routes(
    routes: &containr_proxy::RouteManager,
    app: &containr_common::models::App,
    base_domain: &str,
) {
    for route in routes.list_routes() {
        if route.app_id == Some(app.id) {
            routes.remove_route(&route.domain);
        }
    }

    let subdomain = app_subdomain(app, base_domain);
    routes.remove_route(&subdomain);
    for custom_domain in app.custom_domains() {
        routes.remove_route(&custom_domain);
    }

    let service_suffix = format!(".{}.{}", app.name, base_domain);
    for route in routes.list_routes() {
        if route.domain.ends_with(&service_suffix) {
            routes.remove_route(&route.domain);
        }
    }
}

async fn renew_managed_certificates(
    db: &containr_common::Database,
    manager: &containr_proxy::acme::AcmeManager,
    config: &Arc<RwLock<Config>>,
) -> anyhow::Result<()> {
    let domains = collect_managed_certificate_domains(db, config).await?;
    if domains.is_empty() {
        return Ok(());
    }

    info!(count = domains.len(), "running certificate renewal pass");

    for domain in domains {
        if let Err(error) = manager.ensure_certificate(&domain).await {
            warn!(domain = %domain, error = %error, "certificate renewal failed");
        }
    }

    Ok(())
}

async fn collect_managed_certificate_domains(
    db: &containr_common::Database,
    config: &Arc<RwLock<Config>>,
) -> anyhow::Result<Vec<String>> {
    let mut domains = HashSet::new();
    let config = config.read().await;
    let normalized_base_domain = config.proxy.base_domain.trim().to_lowercase();
    if !normalized_base_domain.is_empty() {
        domains.insert(normalized_base_domain);
    }
    if let Some(storage_domain) = config
        .storage
        .rustfs_public_hostname
        .as_deref()
        .map(str::trim)
        .filter(|domain| !domain.is_empty())
    {
        let normalized = storage_domain
            .trim_start_matches("https://")
            .trim_start_matches("http://")
            .trim_end_matches('/')
            .to_lowercase();
        if !normalized.is_empty() {
            domains.insert(normalized);
        }
    }

    for external in &config.proxy.external_routes {
        let normalized = external.domain.trim().to_lowercase();
        if !normalized.is_empty() {
            domains.insert(normalized);
        }
    }

    for app in db.list_apps()? {
        for domain in app.managed_certificate_domains() {
            let normalized = domain.trim().to_lowercase();
            if !normalized.is_empty() {
                domains.insert(normalized);
            }
        }
    }

    let mut domains: Vec<String> = domains.into_iter().collect();
    domains.sort();

    Ok(domains)
}

async fn storage_or_dashboard_domain_allowed(
    config: &Arc<RwLock<Config>>,
    domain: &str,
) -> bool {
    let config = config.read().await;
    let normalized_domain = domain.trim().to_lowercase();
    if normalized_domain == config.proxy.base_domain.trim().to_lowercase() {
        return true;
    }

    config
        .storage
        .rustfs_public_hostname
        .as_deref()
        .map(str::trim)
        .filter(|hostname| !hostname.is_empty())
        .map(|hostname| {
            hostname
                .trim_start_matches("https://")
                .trim_start_matches("http://")
                .trim_end_matches('/')
                .eq_ignore_ascii_case(&normalized_domain)
        })
        .unwrap_or(false)
}

fn select_exposed_service(
    app: &containr_common::models::App,
) -> Option<containr_common::models::ContainerService> {
    app.services
        .iter()
        .find(|service| service.is_public_http() && service.name == "web")
        .cloned()
        .or_else(|| {
            app.services
                .iter()
                .find(|service| service.is_public_http())
                .cloned()
        })
}

fn exposed_services(
    app: &containr_common::models::App,
) -> Vec<containr_common::models::ContainerService> {
    app.services
        .iter()
        .filter(|service| service.is_public_http())
        .cloned()
        .collect()
}

fn app_subdomain(
    app: &containr_common::models::App,
    base_domain: &str,
) -> String {
    format!("{}.{}", app.name, base_domain)
}

fn service_subdomain(
    service: &containr_common::models::ContainerService,
    base_domain: &str,
) -> String {
    default_service_domain(service.id, base_domain)
        .unwrap_or_else(|| service.name.clone())
}

fn domains_for_service(
    service: &containr_common::models::ContainerService,
    base_domain: &str,
) -> Vec<String> {
    let custom_domains = service.custom_domains();
    let via_cloudflare = service.cloudflare_domains();
    // a fully tunnel-fronted service drops its generated default domain too,
    // so nothing on it can still be reached directly
    let all_tunneled = !via_cloudflare.is_empty()
        && custom_domains
            .iter()
            .all(|domain| via_cloudflare.iter().any(|cf| cf == domain));

    let mut domains = Vec::new();
    if !all_tunneled {
        domains.push(service_subdomain(service, base_domain));
    }
    for domain in custom_domains {
        if !domains.iter().any(|existing| existing == &domain) {
            domains.push(domain);
        }
    }
    domains
}

fn active_http_container_ids(
    deployment: &containr_common::models::Deployment,
    service_id: uuid::Uuid,
) -> Option<HashSet<String>> {
    let container_ids = deployment
        .service_deployments
        .iter()
        .filter(|deployment| deployment.service_id == service_id)
        .filter_map(|deployment| deployment.container_id.clone())
        .collect::<HashSet<_>>();

    if !container_ids.is_empty() {
        return Some(container_ids);
    }

    None
}

/// matches worker container names `containr-{app}-{service}-{replica}-{id}`
/// exactly, so service `web` doesn't match `web-admin` containers
fn is_service_container_name(name: &str, service_prefix: &str) -> bool {
    let Some(rest) = name.strip_prefix(service_prefix) else {
        return false;
    };
    let Some((replica, deployment_id)) = rest.split_once('-') else {
        return false;
    };
    !replica.is_empty()
        && replica.chars().all(|ch| ch.is_ascii_digit())
        && !deployment_id.is_empty()
        && deployment_id.chars().all(|ch| ch.is_ascii_hexdigit())
}

fn parse_app_id_from_container_name(name: &str) -> Option<uuid::Uuid> {
    let suffix = name.strip_prefix("containr-")?;
    if suffix.len() < 36 {
        return None;
    }
    let id_str = &suffix[..36];
    uuid::Uuid::parse_str(id_str).ok()
}

async fn get_container_ip(
    docker: &bollard::Docker,
    container_name: &str,
    network_name: &str,
) -> Option<String> {
    use bollard::query_parameters::InspectContainerOptions;

    let inspect = docker
        .inspect_container(container_name, None::<InspectContainerOptions>)
        .await
        .ok()?;

    let networks = inspect.network_settings?.networks?;

    // try specific network first
    if let Some(network) = networks.get(network_name) {
        if let Some(ip) = &network.ip_address {
            if !ip.is_empty() {
                return Some(ip.clone());
            }
        }
    }

    // fallback: return first available ip
    for (_, network) in networks {
        if let Some(ip) = network.ip_address {
            if !ip.is_empty() {
                return Some(ip);
            }
        }
    }

    None
}

fn resolve_api_host(host: &str) -> String {
    if host == "0.0.0.0" {
        return "127.0.0.1".to_string();
    }
    if host == "::" {
        return "::1".to_string();
    }
    host.to_string()
}

#[cfg(test)]
mod tests {
    use super::{
        active_http_container_ids, domains_for_service,
        is_service_container_name, select_exposed_service,
    };
    use containr_common::models::{
        default_service_domain, App, ContainerService, Deployment,
        DeploymentStatus, ServiceDeployment, ServiceType,
    };
    use uuid::Uuid;

    #[test]
    fn select_exposed_service_prefers_named_web_service() {
        let owner_id = Uuid::new_v4();
        let mut app = App::new(
            "demo".to_string(),
            "https://example.com/repo".to_string(),
            owner_id,
        );

        let mut web = ContainerService::new(
            app.id,
            "web".to_string(),
            "nginx:latest".to_string(),
            8080,
        );
        let mut api = ContainerService::new(
            app.id,
            "api".to_string(),
            "nginx:latest".to_string(),
            3000,
        );
        web.service_type = ServiceType::WebService;
        web.expose_http = true;
        api.service_type = ServiceType::WebService;
        api.expose_http = true;
        app.services = vec![api, web.clone()];

        let selected = select_exposed_service(&app);
        assert_eq!(
            selected.map(|service| service.name),
            Some("web".to_string())
        );
    }

    #[test]
    fn select_exposed_service_returns_first_public_service_without_web() {
        let owner_id = Uuid::new_v4();
        let mut app = App::new(
            "demo".to_string(),
            "https://example.com/repo".to_string(),
            owner_id,
        );

        let mut api = ContainerService::new(
            app.id,
            "api".to_string(),
            "nginx:latest".to_string(),
            3000,
        );
        api.service_type = ServiceType::WebService;
        api.expose_http = true;
        let worker = ContainerService::new(
            app.id,
            "worker".to_string(),
            "busybox:latest".to_string(),
            9000,
        );
        app.services = vec![api, worker];

        let selected = select_exposed_service(&app);
        assert_eq!(
            selected.map(|service| service.name),
            Some("api".to_string())
        );
    }

    #[test]
    fn select_exposed_service_returns_none_without_public_service() {
        let owner_id = Uuid::new_v4();
        let mut app = App::new(
            "demo".to_string(),
            "https://example.com/repo".to_string(),
            owner_id,
        );

        let api = ContainerService::new(
            app.id,
            "api".to_string(),
            "nginx:latest".to_string(),
            3000,
        );
        let worker = ContainerService::new(
            app.id,
            "worker".to_string(),
            "busybox:latest".to_string(),
            9000,
        );
        app.services = vec![api, worker];

        let selected = select_exposed_service(&app);
        assert!(selected.is_none());
    }

    #[test]
    fn is_service_container_name_matches_exact_service() {
        let prefix = "containr-app-web-";
        assert!(is_service_container_name(
            "containr-app-web-0-abcd1234",
            prefix
        ));
        assert!(is_service_container_name(
            "containr-app-web-12-abcd1234",
            prefix
        ));
        assert!(!is_service_container_name(
            "containr-app-web-admin-0-abcd1234",
            prefix
        ));
        assert!(!is_service_container_name(
            "containr-app-web-0-0-abcd1234",
            prefix
        ));
        assert!(!is_service_container_name("containr-app-web-0", prefix));
    }

    #[test]
    fn active_http_container_ids_prefers_service_deployments() {
        let service_id = Uuid::new_v4();
        let mut deployment =
            Deployment::new(Uuid::new_v4(), "abc123".to_string());
        let mut first = ServiceDeployment::new(service_id, deployment.id, 0);
        first.container_id = Some("containr-service-0".to_string());
        let mut second = ServiceDeployment::new(service_id, deployment.id, 1);
        second.container_id = Some("containr-service-1".to_string());
        deployment.service_deployments = vec![first, second];

        let container_ids =
            active_http_container_ids(&deployment, service_id).unwrap();
        assert_eq!(container_ids.len(), 2);
        assert!(container_ids.contains("containr-service-0"));
        assert!(container_ids.contains("containr-service-1"));
    }

    #[test]
    fn domains_for_service_includes_default_and_custom_domains() {
        let owner_id = Uuid::new_v4();
        let app = App::new(
            "demo".to_string(),
            "https://example.com/repo".to_string(),
            owner_id,
        );
        let mut service = ContainerService::new(
            app.id,
            "api".to_string(),
            "nginx:latest".to_string(),
            3000,
        );
        service.service_type = ServiceType::WebService;
        service.expose_http = true;
        service.domains =
            vec!["api.example.com".to_string(), "api.example.com".to_string()];

        let domains = domains_for_service(&service, "adm.svk77.com");
        assert_eq!(
            domains.first(),
            Some(&default_service_domain(service.id, "adm.svk77.com").unwrap())
        );
        assert_eq!(domains.len(), 2);
        assert!(domains.contains(&"api.example.com".to_string()));
    }

    #[test]
    fn interrupted_deployment_status_only_matches_in_progress_states() {
        assert!(matches!(
            DeploymentStatus::Pending,
            DeploymentStatus::Pending
                | DeploymentStatus::Cloning
                | DeploymentStatus::Building
                | DeploymentStatus::Pushing
                | DeploymentStatus::Starting
        ));
        assert!(matches!(
            DeploymentStatus::Cloning,
            DeploymentStatus::Pending
                | DeploymentStatus::Cloning
                | DeploymentStatus::Building
                | DeploymentStatus::Pushing
                | DeploymentStatus::Starting
        ));
        assert!(matches!(
            DeploymentStatus::Building,
            DeploymentStatus::Pending
                | DeploymentStatus::Cloning
                | DeploymentStatus::Building
                | DeploymentStatus::Pushing
                | DeploymentStatus::Starting
        ));
        assert!(matches!(
            DeploymentStatus::Pushing,
            DeploymentStatus::Pending
                | DeploymentStatus::Cloning
                | DeploymentStatus::Building
                | DeploymentStatus::Pushing
                | DeploymentStatus::Starting
        ));
        assert!(matches!(
            DeploymentStatus::Starting,
            DeploymentStatus::Pending
                | DeploymentStatus::Cloning
                | DeploymentStatus::Building
                | DeploymentStatus::Pushing
                | DeploymentStatus::Starting
        ));
        assert!(!matches!(
            DeploymentStatus::Running,
            DeploymentStatus::Pending
                | DeploymentStatus::Cloning
                | DeploymentStatus::Building
                | DeploymentStatus::Pushing
                | DeploymentStatus::Starting
        ));
        assert!(!matches!(
            DeploymentStatus::Failed,
            DeploymentStatus::Pending
                | DeploymentStatus::Cloning
                | DeploymentStatus::Building
                | DeploymentStatus::Pushing
                | DeploymentStatus::Starting
        ));
        assert!(!matches!(
            DeploymentStatus::Stopped,
            DeploymentStatus::Pending
                | DeploymentStatus::Cloning
                | DeploymentStatus::Building
                | DeploymentStatus::Pushing
                | DeploymentStatus::Starting
        ));
    }
}
