//! configuration for all containr services

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

/// main configuration for the containr paas
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Config {
    pub server: ServerConfig,
    pub database: DatabaseConfig,
    #[serde(default)]
    pub logging: LoggingConfig,
    pub proxy: ProxyConfig,
    pub github: GithubConfig,
    pub auth: AuthConfig,
    #[serde(default)]
    pub security: SecurityConfig,
    pub acme: AcmeConfig,
    #[serde(default)]
    pub storage: StorageConfig,
    #[serde(default)]
    pub updates: UpdatesConfig,
    #[serde(default)]
    pub runtime: RuntimeConfig,
}

/// default resource limits applied to application containers
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RuntimeConfig {
    /// apply the fallback limits below to post-upgrade services that do
    /// not configure an explicit limit
    #[serde(default = "default_runtime_fallback_limits_enabled")]
    pub fallback_limits_enabled: bool,
    #[serde(default = "default_runtime_memory_limit_mb")]
    pub default_memory_limit_mb: u64,
    #[serde(default = "default_runtime_cpu_limit")]
    pub default_cpu_limit: f64,
    #[serde(default = "default_runtime_pids_limit")]
    pub pids_limit: i64,
}

impl Default for RuntimeConfig {
    fn default() -> Self {
        Self {
            fallback_limits_enabled: default_runtime_fallback_limits_enabled(),
            default_memory_limit_mb: default_runtime_memory_limit_mb(),
            default_cpu_limit: default_runtime_cpu_limit(),
            pids_limit: default_runtime_pids_limit(),
        }
    }
}

fn default_runtime_fallback_limits_enabled() -> bool {
    true
}

fn default_runtime_memory_limit_mb() -> u64 {
    2048
}

fn default_runtime_cpu_limit() -> f64 {
    2.0
}

fn default_runtime_pids_limit() -> i64 {
    512
}

/// api server configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServerConfig {
    pub host: String,
    pub port: u16,
}

impl Default for ServerConfig {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".to_string(),
            port: 2077,
        }
    }
}

/// metadata database configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DatabaseConfig {
    pub path: String,
}

impl Default for DatabaseConfig {
    fn default() -> Self {
        Self {
            path: "./data/containr.sqlite3".to_string(),
        }
    }
}

impl DatabaseConfig {
    /// returns the effective sqlite file path
    pub fn sqlite_path(&self) -> PathBuf {
        let path = PathBuf::from(self.path.trim());
        if path.is_dir() {
            return path.join("containr.sqlite3");
        }
        path
    }
}

/// append-only file logging configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LoggingConfig {
    pub dir: String,
    #[serde(default = "default_log_retention_days")]
    pub retention_days: u32,
}

impl Default for LoggingConfig {
    fn default() -> Self {
        Self {
            dir: "./data/logs".to_string(),
            retention_days: default_log_retention_days(),
        }
    }
}

fn default_log_retention_days() -> u32 {
    14
}

/// reverse proxy configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ProxyConfig {
    pub http_port: u16,
    pub https_port: u16,
    pub base_domain: String,
    #[serde(default)]
    pub public_ip: Option<String>,
    #[serde(default)]
    pub load_balance: LoadBalanceAlgorithm,
    /// domains proxied to upstreams outside containr, such as a compose
    /// stack's published port. https is issued for each domain
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub external_routes: Vec<ExternalRoute>,
}

/// a domain served by the proxy for an upstream containr does not manage
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ExternalRoute {
    pub domain: String,
    /// `host:port`, e.g. `127.0.0.1:18080`
    pub upstream: String,
}

impl ExternalRoute {
    /// splits `upstream` into host and port
    pub fn host_port(&self) -> Option<(String, u16)> {
        let (host, port) = self.upstream.trim().rsplit_once(':')?;
        let host = host.trim_start_matches('[').trim_end_matches(']');
        if host.is_empty() {
            return None;
        }
        Some((host.to_string(), port.parse().ok()?))
    }
}

impl Default for ProxyConfig {
    fn default() -> Self {
        Self {
            http_port: 80,
            https_port: 443,
            base_domain: "svk77.com".to_string(),
            public_ip: None,
            load_balance: LoadBalanceAlgorithm::default(),
            external_routes: Vec::new(),
        }
    }
}

/// load balancing algorithm for proxy upstream selection
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum LoadBalanceAlgorithm {
    #[default]
    RoundRobin,
    LeastConnections,
}

/// github integration configuration
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct GithubConfig {
    pub client_id: String,
    pub client_secret: String,
    pub webhook_secret: String,
}

/// authentication configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthConfig {
    pub jwt_secret: String,
    pub jwt_expiry_hours: u64,
}

impl Default for AuthConfig {
    fn default() -> Self {
        Self {
            jwt_secret: "change-me-in-production".to_string(),
            jwt_expiry_hours: 24,
        }
    }
}

/// encryption configuration for sensitive data at rest
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SecurityConfig {
    pub encryption_key: String,
    #[serde(default = "default_cors_allowed_origins")]
    pub cors_allowed_origins: Vec<String>,
}

impl Default for SecurityConfig {
    fn default() -> Self {
        Self {
            encryption_key: String::new(),
            cors_allowed_origins: default_cors_allowed_origins(),
        }
    }
}

fn default_cors_allowed_origins() -> Vec<String> {
    vec![
        "http://localhost:3001".to_string(),
        "http://127.0.0.1:3001".to_string(),
        "http://localhost:5173".to_string(),
        "http://127.0.0.1:5173".to_string(),
    ]
}

/// release channel selected for self-updates
#[derive(
    Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize,
)]
#[serde(rename_all = "lowercase")]
pub enum UpdateChannel {
    /// stable releases; prerelease installs keep seeing prereleases until
    /// they reach a stable release (see docs/updates.md)
    #[default]
    Stable,
    /// stable and prerelease tags
    Prerelease,
}

impl UpdateChannel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Stable => "stable",
            Self::Prerelease => "prerelease",
        }
    }
}

/// self-update configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UpdatesConfig {
    /// github `owner/repo` whose releases provide containr binaries
    #[serde(default = "default_updates_repo")]
    pub repo: String,
    /// normalized release feed checked before falling back to github
    #[serde(default = "default_updates_feed_url")]
    pub feed_url: String,
    /// release channel to follow
    #[serde(default)]
    pub channel: UpdateChannel,
    /// hours between background checks; 0 disables the background task
    #[serde(default = "default_updates_check_interval_hours")]
    pub check_interval_hours: u64,
    /// install new releases automatically when no deployment is running
    #[serde(default)]
    pub auto_install: bool,
    /// accept unsigned or badly signed releases even when a trusted public
    /// key is embedded. sha256 verification always stays enabled
    #[serde(default)]
    pub allow_unsigned: bool,
}

fn default_updates_repo() -> String {
    "suryavirkapur/containr".to_string()
}

fn default_updates_feed_url() -> String {
    "https://containr.svk77.com/api/releases".to_string()
}

fn default_updates_check_interval_hours() -> u64 {
    6
}

impl Default for UpdatesConfig {
    fn default() -> Self {
        Self {
            repo: default_updates_repo(),
            feed_url: default_updates_feed_url(),
            channel: UpdateChannel::Stable,
            check_interval_hours: default_updates_check_interval_hours(),
            auto_install: false,
            allow_unsigned: false,
        }
    }
}

/// acme / let's encrypt configuration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AcmeConfig {
    pub email: String,
    pub certs_dir: String,
    pub staging: bool,
}

impl Default for AcmeConfig {
    fn default() -> Self {
        Self {
            email: String::new(),
            certs_dir: "./data/certs".to_string(),
            staging: true,
        }
    }
}

/// managed services storage configuration (bind mounts)
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StorageConfig {
    /// base directory for all managed service data
    /// structure: {data_dir}/{service_type}/{id}/data
    pub data_dir: PathBuf,
    /// maximum volume size in gb per database (0 = unlimited)
    pub max_volume_size_gb: u32,
    /// whether backup functionality is enabled
    pub backup_enabled: bool,
    /// rustfs endpoint used by containr for management calls
    #[serde(
        default = "default_rustfs_management_endpoint",
        alias = "rustfs_endpoint"
    )]
    pub rustfs_management_endpoint: String,
    /// rustfs hostname exposed to containers on the shared docker network
    #[serde(default = "default_rustfs_internal_host")]
    pub rustfs_internal_host: String,
    /// rustfs service port
    #[serde(default = "default_rustfs_port")]
    pub rustfs_port: u16,
    /// optional public s3 hostname routed through the containr proxy
    #[serde(default)]
    pub rustfs_public_hostname: Option<String>,
    /// rustfs access key used for bucket and backup management
    #[serde(default)]
    pub rustfs_access_key: String,
    /// rustfs secret key used for bucket and backup management
    #[serde(default)]
    pub rustfs_secret_key: String,
}

impl Default for StorageConfig {
    fn default() -> Self {
        Self {
            data_dir: PathBuf::from("/data/containr"),
            max_volume_size_gb: 10,
            backup_enabled: false,
            rustfs_management_endpoint: default_rustfs_management_endpoint(),
            rustfs_internal_host: default_rustfs_internal_host(),
            rustfs_port: default_rustfs_port(),
            rustfs_public_hostname: None,
            rustfs_access_key: String::new(),
            rustfs_secret_key: String::new(),
        }
    }
}

impl StorageConfig {
    /// returns the rustfs endpoint used by containr for management calls
    pub fn management_endpoint(&self) -> &str {
        &self.rustfs_management_endpoint
    }

    /// returns the internal s3 endpoint exposed on the shared docker network
    pub fn internal_endpoint(&self) -> String {
        format!(
            "http://{}:{}",
            self.rustfs_internal_host.trim(),
            self.rustfs_port
        )
    }

    /// returns the externally exposed s3 endpoint if configured
    pub fn public_endpoint(&self) -> Option<String> {
        self.rustfs_public_hostname
            .as_deref()
            .map(str::trim)
            .filter(|hostname| !hostname.is_empty())
            .map(normalize_public_endpoint)
    }

    /// returns the preferred s3 endpoint for clients
    pub fn preferred_endpoint(&self) -> String {
        self.public_endpoint()
            .unwrap_or_else(|| self.internal_endpoint())
    }

    /// returns the data directory path for a specific database
    pub fn database_data_path(&self, db_id: &str) -> PathBuf {
        self.data_dir.join("databases").join(db_id).join("data")
    }

    /// returns the backup directory path for a specific database
    pub fn database_backup_path(&self, db_id: &str) -> PathBuf {
        self.data_dir.join("databases").join(db_id).join("backups")
    }

    /// returns the data directory path for a specific queue
    pub fn queue_data_path(&self, queue_id: &str) -> PathBuf {
        self.data_dir.join("queues").join(queue_id).join("data")
    }
}

fn default_rustfs_management_endpoint() -> String {
    "http://127.0.0.1:9000".to_string()
}

fn default_rustfs_internal_host() -> String {
    "containr-storage".to_string()
}

fn default_rustfs_port() -> u16 {
    9000
}

fn normalize_public_endpoint(hostname: &str) -> String {
    if hostname.starts_with("http://") || hostname.starts_with("https://") {
        hostname.trim_end_matches('/').to_string()
    } else {
        format!("https://{}", hostname.trim_end_matches('/'))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toml_missing_optional_sections_use_defaults() {
        let config: Config = toml::from_str(
            r#"
[server]
host = "0.0.0.0"
port = 2077

[database]
path = "./data/containr.sqlite3"

[proxy]
http_port = 80
https_port = 443
base_domain = "example.com"

[github]
client_id = "id"
client_secret = "secret"
webhook_secret = "webhook"

[auth]
jwt_secret = "secret"
jwt_expiry_hours = 24

[acme]
email = "ops@example.com"
certs_dir = "./data/certs"
staging = true
"#,
        )
        .unwrap();

        assert!(config.security.encryption_key.is_empty());
        assert_eq!(config.database.path, "./data/containr.sqlite3");
        assert_eq!(config.logging.dir, "./data/logs");
        assert_eq!(config.logging.retention_days, 14);
        assert!(config
            .security
            .cors_allowed_origins
            .contains(&"http://localhost:3001".to_string()));
        assert_eq!(config.proxy.public_ip, None);
        assert_eq!(config.proxy.load_balance, LoadBalanceAlgorithm::RoundRobin);
        assert_eq!(config.storage.data_dir, PathBuf::from("/data/containr"));
        assert!(!config.storage.backup_enabled);
        assert_eq!(
            config.storage.rustfs_management_endpoint,
            "http://127.0.0.1:9000"
        );
        assert_eq!(config.storage.rustfs_internal_host, "containr-storage");
        assert_eq!(config.storage.rustfs_port, 9000);
        assert_eq!(config.storage.rustfs_public_hostname, None);
        assert!(config.storage.rustfs_access_key.is_empty());
        assert!(config.storage.rustfs_secret_key.is_empty());
        assert_eq!(
            config.updates.feed_url,
            "https://containr.svk77.com/api/releases"
        );
        assert_eq!(config.updates.channel, UpdateChannel::Stable);
        assert_eq!(config.updates.check_interval_hours, 6);
        assert!(!config.updates.auto_install);
        assert!(!config.updates.allow_unsigned);
    }

    #[test]
    fn storage_paths_are_scoped() {
        let storage = StorageConfig::default();

        assert_eq!(
            storage.database_data_path("db1"),
            PathBuf::from("/data/containr/databases/db1/data")
        );
        assert_eq!(
            storage.database_backup_path("db1"),
            PathBuf::from("/data/containr/databases/db1/backups")
        );
        assert_eq!(
            storage.queue_data_path("queue1"),
            PathBuf::from("/data/containr/queues/queue1/data")
        );
        assert_eq!(storage.internal_endpoint(), "http://containr-storage:9000");
        assert_eq!(storage.public_endpoint(), None);
        assert_eq!(
            storage.preferred_endpoint(),
            "http://containr-storage:9000"
        );
    }

    #[test]
    fn public_endpoint_normalization_accepts_host_or_url() {
        let mut storage = StorageConfig {
            rustfs_public_hostname: Some("s3.example.com".to_string()),
            ..StorageConfig::default()
        };
        assert_eq!(
            storage.public_endpoint(),
            Some("https://s3.example.com".to_string())
        );

        storage.rustfs_public_hostname =
            Some("https://s3.example.com/".to_string());
        assert_eq!(
            storage.public_endpoint(),
            Some("https://s3.example.com".to_string())
        );
    }

    #[test]
    fn sqlite_backend_toml_is_supported() {
        let config: Config = toml::from_str(
            r#"
[server]
host = "0.0.0.0"
port = 2077

[database]
path = "./data/containr.sqlite3"

[proxy]
http_port = 80
https_port = 443
base_domain = "example.com"

[github]
client_id = "id"
client_secret = "secret"
webhook_secret = "webhook"

[auth]
jwt_secret = "secret"
jwt_expiry_hours = 24

[acme]
email = "ops@example.com"
certs_dir = "./data/certs"
staging = true
"#,
        )
        .unwrap();

        assert_eq!(config.database.path, "./data/containr.sqlite3");
    }

    #[test]
    fn directory_database_path_resolves_to_sqlite_file() {
        let config = DatabaseConfig {
            path: "/var/lib/containr/containr.sqlite3".to_string(),
        };
        let root = std::env::temp_dir().join("containr-config-dir-test");
        let _ = std::fs::create_dir_all(&root);

        let directory_config = DatabaseConfig {
            path: root.to_string_lossy().to_string(),
        };

        assert_eq!(
            config.sqlite_path(),
            PathBuf::from("/var/lib/containr/containr.sqlite3")
        );
        assert_eq!(
            directory_config.sqlite_path(),
            root.join("containr.sqlite3")
        );
    }

    #[test]
    fn external_routes_parse_from_toml() {
        let proxy: ProxyConfig = toml::from_str(
            r#"
            http_port = 80
            https_port = 443
            base_domain = "example.com"

            [[external_routes]]
            domain = "api.example.org"
            upstream = "127.0.0.1:18080"

            [[external_routes]]
            domain = "bad.example.org"
            upstream = "no-port"
            "#,
        )
        .expect("proxy config");

        assert_eq!(proxy.external_routes.len(), 2);
        assert_eq!(
            proxy.external_routes[0].host_port(),
            Some(("127.0.0.1".to_string(), 18080))
        );
        assert_eq!(proxy.external_routes[1].host_port(), None);
        let none: ProxyConfig = toml::from_str(
            "http_port = 80\nhttps_port = 443\nbase_domain = \"x\"",
        )
        .expect("no routes");
        assert!(none.external_routes.is_empty());
    }
}
