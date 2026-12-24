//! data models for containr

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

/// represents a deployed project
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Project {
    pub id: Uuid,
    pub name: String,
    pub github_url: String,
    pub branch: String,
    /// custom domains for the app
    #[serde(default)]
    pub domains: Vec<String>,
    pub domain: Option<String>,
    /// shared environment variables for all services
    pub env_vars: Vec<EnvVar>,
    /// whether github push webhooks should trigger deployments automatically
    #[serde(default = "default_true")]
    pub auto_deploy_enabled: bool,
    /// only deploy when changed files match these paths; empty means all paths
    #[serde(default)]
    pub auto_deploy_watch_paths: Vec<String>,
    /// stop stale queued or in-progress deployments before queueing a new auto-deploy
    #[serde(default = "default_true")]
    pub auto_deploy_cleanup_stale_deployments: bool,
    /// secret token used by the ci deploy webhook
    #[serde(default)]
    pub deploy_webhook_token: Option<String>,
    #[serde(default = "default_port")]
    pub port: u16,
    /// container services for multi-container apps
    #[serde(default)]
    pub services: Vec<ContainerService>,
    /// rollout strategy used for deployments
    #[serde(default)]
    pub rollout_strategy: RolloutStrategy,
    pub owner_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn default_port() -> u16 {
    8080
}

fn default_true() -> bool {
    true
}

fn default_branch_name() -> String {
    "main".to_string()
}

/// generates a new plaintext deploy webhook secret. only its hash may be stored
pub fn new_deploy_webhook_token() -> String {
    Uuid::new_v4().simple().to_string()
}

/// storage format for deploy webhook token hashes
pub const DEPLOY_WEBHOOK_HASH_PREFIX: &str = "sha256:";

/// sha-256 hash of a deploy webhook secret, hex encoded with a version tag
pub fn hash_deploy_webhook_token(secret: &str) -> String {
    use sha2::{Digest, Sha256};
    format!(
        "{}{}",
        DEPLOY_WEBHOOK_HASH_PREFIX,
        hex::encode(Sha256::digest(secret.as_bytes()))
    )
}

/// constant-time comparison for small digests without content short-circuiting
pub fn deploy_webhook_hashes_equal(left: &str, right: &str) -> bool {
    let left = left.as_bytes();
    let right = right.as_bytes();
    if left.len() != right.len() {
        return false;
    }
    left.iter()
        .zip(right)
        .fold(0u8, |acc, (a, b)| acc | (a ^ b))
        == 0
}

pub type App = Project;

impl Project {
    /// creates a new project with default values
    pub fn new(name: String, github_url: String, owner_id: Uuid) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            name,
            github_url,
            branch: default_branch_name(),
            domains: Vec::new(),
            domain: None,
            env_vars: Vec::new(),
            auto_deploy_enabled: true,
            auto_deploy_watch_paths: Vec::new(),
            auto_deploy_cleanup_stale_deployments: true,
            deploy_webhook_token: Some(hash_deploy_webhook_token(
                &new_deploy_webhook_token(),
            )),
            port: 8080,
            services: Vec::new(),
            rollout_strategy: RolloutStrategy::default(),
            owner_id,
            created_at: now,
            updated_at: now,
        }
    }

    /// returns true if this project uses multi-container services
    pub fn has_services(&self) -> bool {
        !self.services.is_empty()
    }

    /// returns true when at least one service needs source checkout/build input
    pub fn requires_source_checkout(&self) -> bool {
        self.services
            .iter()
            .any(ContainerService::requires_source_checkout)
    }

    /// returns all custom domains configured across the project's web services
    pub fn custom_domains(&self) -> Vec<String> {
        let mut domains = Vec::new();
        for service in &self.services {
            for domain in &service.domains {
                if !domains.iter().any(|existing| existing == domain) {
                    domains.push(domain.clone());
                }
            }
        }
        domains
    }

    /// returns all custom domains with managed https enabled
    pub fn managed_certificate_domains(&self) -> Vec<String> {
        let mut domains = Vec::new();
        for service in &self.services {
            for domain in service.https_domains() {
                if !domains.iter().any(|existing| existing == &domain) {
                    domains.push(domain);
                }
            }
        }
        domains
    }

    /// returns the docker network name for this project group
    pub fn network_name(&self) -> String {
        format!("containr-{}", self.id)
    }

    /// ensures a deploy webhook token hash exists
    pub fn ensure_deploy_webhook_token(&mut self) {
        if self
            .deploy_webhook_token
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .is_empty()
        {
            self.deploy_webhook_token =
                Some(hash_deploy_webhook_token(&new_deploy_webhook_token()));
        }
    }

    /// rotates the deploy webhook secret, returning the plaintext once.
    /// only the sha-256 hash is retained on the project.
    pub fn rotate_deploy_webhook_token(&mut self) -> String {
        let secret = new_deploy_webhook_token();
        self.deploy_webhook_token = Some(hash_deploy_webhook_token(&secret));
        secret
    }
}

/// environment variable for an app
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EnvVar {
    pub key: String,
    pub value: String,
    pub secret: bool,
}

/// docker build argument for a service image
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct BuildArg {
    pub key: String,
    pub value: String,
    pub secret: bool,
}

/// restart policy for container services
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "lowercase")]
pub enum RestartPolicy {
    /// never restart
    Never,
    /// always restart
    #[default]
    Always,
    /// restart only on failure
    #[serde(alias = "on-failure", alias = "on_failure")]
    OnFailure,
    /// restart unless explicitly stopped
    #[serde(alias = "unless-stopped", alias = "unless_stopped")]
    UnlessStopped,
}

/// rollout strategy for replacing running containers
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum RolloutStrategy {
    /// stop old containers before starting new containers
    #[default]
    StopFirst,
    /// start new containers before stopping old containers
    StartFirst,
}

/// health check configuration for a service
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HealthCheck {
    /// http path to check (e.g. "/health")
    pub path: String,
    /// interval between checks in seconds
    #[serde(default = "default_health_interval")]
    pub interval_secs: u32,
    /// timeout for each check in seconds
    #[serde(default = "default_health_timeout")]
    pub timeout_secs: u32,
    /// number of retries before marking unhealthy
    #[serde(default = "default_health_retries")]
    pub retries: u32,
}

fn default_health_interval() -> u32 {
    30
}

fn default_health_timeout() -> u32 {
    5
}

fn default_health_retries() -> u32 {
    3
}

/// persistent mount configuration for a service
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceMount {
    /// unique mount name within the service
    pub name: String,
    /// container path where the volume is mounted
    pub target: String,
    /// whether the mount is read-only inside the container
    #[serde(default)]
    pub read_only: bool,
    /// absolute host path bind-mounted instead of a managed volume dir
    #[serde(default)]
    pub host_path: Option<String>,
    /// managed dir shared by every service in the project that mounts the
    /// same name, instead of one dir per service
    #[serde(default)]
    pub shared: bool,
}

/// a config file containr writes and mounts read-only at `path`
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConfigFile {
    /// absolute path of the file inside the container
    pub path: String,
    pub content: String,
}

/// http basic auth enforced by the proxy for a service's domains
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BasicAuth {
    pub username: String,
    /// argon2 phc hash of the password
    pub password_hash: String,
}

/// who may pass a service's containr login gate
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum LoginGateScope {
    /// only the user who owns the service
    #[default]
    Owner,
    /// anyone with a containr account on this server
    AllUsers,
}

/// requires a containr login before the proxy forwards requests to a
/// service's public domains
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct LoginGate {
    #[serde(default)]
    pub scope: LoginGateScope,
}

/// transport protocol of a published host port
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "lowercase")]
pub enum PortProtocol {
    #[default]
    Tcp,
    Udp,
}

impl PortProtocol {
    /// returns the docker/api name of the protocol
    pub fn as_str(self) -> &'static str {
        match self {
            PortProtocol::Tcp => "tcp",
            PortProtocol::Udp => "udp",
        }
    }

    /// parses a protocol name, accepting any case
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "tcp" => Some(PortProtocol::Tcp),
            "udp" => Some(PortProtocol::Udp),
            _ => None,
        }
    }
}

/// host port published to a container port
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PortMapping {
    pub host_port: u16,
    pub container_port: u16,
    #[serde(default)]
    pub protocol: PortProtocol,
    /// publish on all host interfaces instead of loopback only. stored rows
    /// written before this flag existed default to public because docker
    /// published them on `0.0.0.0`; api-created mappings always set it.
    #[serde(default = "legacy_port_mapping_public")]
    pub public: bool,
}

/// missing `public` markers in stored json describe pre-hardening rows
fn legacy_port_mapping_public() -> bool {
    true
}

/// what an api token may do
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApiTokenScope {
    /// read-only: GET requests and read-only mcp tools
    Read,
    /// everything the owning user can do
    Full,
}

impl ApiTokenScope {
    pub fn as_str(&self) -> &'static str {
        match self {
            ApiTokenScope::Read => "read",
            ApiTokenScope::Full => "full",
        }
    }

    /// parses a scope name, accepting any case
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "read" | "read_only" | "readonly" => Some(ApiTokenScope::Read),
            "full" | "write" | "read_write" => Some(ApiTokenScope::Full),
            _ => None,
        }
    }
}

/// revocable personal access token for the api and mcp endpoint. only the
/// sha-256 hash of the secret is kept.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApiToken {
    pub id: Uuid,
    pub user_id: Uuid,
    pub name: String,
    pub token_hash: String,
    /// first characters of the secret, shown so tokens can be told apart
    pub prefix: String,
    pub scope: ApiTokenScope,
    pub created_at: DateTime<Utc>,
    pub last_used_at: Option<DateTime<Utc>>,
    pub expires_at: Option<DateTime<Utc>>,
}

impl ApiToken {
    /// true once the token is past its expiry
    pub fn is_expired(&self, now: DateTime<Utc>) -> bool {
        self.expires_at.is_some_and(|expires_at| expires_at <= now)
    }
}

/// owner-scoped private container registry credentials
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainerRegistry {
    pub id: Uuid,
    pub owner_id: Uuid,
    /// registry host, e.g. ghcr.io or docker.io
    pub server: String,
    pub username: String,
    /// password encrypted with the server encryption key
    pub password_enc: String,
    pub created_at: DateTime<Utc>,
}

impl ContainerRegistry {
    /// creates a new registry record
    pub fn new(
        owner_id: Uuid,
        server: String,
        username: String,
        password_enc: String,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            owner_id,
            server,
            username,
            password_enc,
            created_at: Utc::now(),
        }
    }

    /// returns true when this registry serves the given image reference
    pub fn matches_image(&self, image: &str) -> bool {
        normalize_registry_host(&self.server) == image_registry_host(image)
    }
}

const DOCKER_HUB_HOST: &str = "docker.io";

/// normalizes a registry server into a comparable host name
/// canonical form of a git repo url for comparisons. github owner and repo
/// names are case-insensitive, so `https://github.com/Org/Repo.git` and
/// `github.com/org/repo/` are the same repo.
pub fn normalize_repo_url(url: &str) -> String {
    let url = url.trim().to_ascii_lowercase();
    let url = url
        .strip_prefix("git@")
        .map(|rest| rest.replacen(':', "/", 1))
        .unwrap_or(url);
    let url = url
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_start_matches("ssh://")
        .trim_start_matches("git@")
        .trim_start_matches("www.");
    url.trim_end_matches('/')
        .trim_end_matches(".git")
        .to_string()
}

/// true when both urls point at the same repo
pub fn same_repo_url(left: &str, right: &str) -> bool {
    let left = normalize_repo_url(left);
    !left.is_empty() && left == normalize_repo_url(right)
}

pub fn normalize_registry_host(server: &str) -> String {
    let trimmed = server.trim();
    let without_scheme = trimmed
        .strip_prefix("https://")
        .or_else(|| trimmed.strip_prefix("http://"))
        .unwrap_or(trimmed);
    let host = without_scheme
        .split('/')
        .next()
        .unwrap_or_default()
        .to_ascii_lowercase();
    match host.as_str() {
        ""
        | "docker.io"
        | "index.docker.io"
        | "registry-1.docker.io"
        | "registry.hub.docker.com" => DOCKER_HUB_HOST.to_string(),
        _ => host,
    }
}

/// returns the registry host serving an image reference
pub fn image_registry_host(image: &str) -> String {
    let image = image.trim();
    let Some((first, _)) = image.split_once('/') else {
        return DOCKER_HUB_HOST.to_string();
    };
    if first.contains('.') || first.contains(':') || first == "localhost" {
        normalize_registry_host(first)
    } else {
        DOCKER_HUB_HOST.to_string()
    }
}

/// returns true when the registry host is docker hub
pub fn is_docker_hub_host(host: &str) -> bool {
    normalize_registry_host(host) == DOCKER_HUB_HOST
}

/// container registry credentials for pulling a service image
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceRegistryAuth {
    /// optional registry server override
    pub server: Option<String>,
    pub username: String,
    /// plaintext password before save, encrypted at rest in persistence
    pub password: String,
}

/// render-style service category
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum ServiceType {
    /// routed public http service
    WebService,
    /// internal-only network service
    #[default]
    PrivateService,
    /// worker with no expected inbound traffic
    BackgroundWorker,
    /// scheduled one-shot job
    CronJob,
    /// managed postgresql service
    Postgres,
    /// managed redis/valkey service
    Redis,
    /// managed mariadb service
    Mariadb,
    /// managed qdrant service
    Qdrant,
    /// managed rabbitmq service
    RabbitMq,
}

/// container service definition for multi-container apps
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ContainerService {
    pub id: Uuid,
    pub app_id: Uuid,
    pub name: String,
    pub image: String,
    #[serde(default)]
    pub service_type: ServiceType,
    pub port: u16,
    #[serde(default)]
    pub expose_http: bool,
    #[serde(default)]
    pub additional_ports: Vec<u16>,
    #[serde(default = "default_replicas")]
    pub replicas: u32,
    #[serde(default)]
    pub memory_limit: Option<u64>,
    #[serde(default)]
    pub cpu_limit: Option<f64>,
    /// explicit docker pids limit; -1 means unlimited
    #[serde(default)]
    pub pids_limit: Option<i64>,
    /// pre-upgrade services are grandfathered out of fallback limits. when
    /// old serialized snapshots omit the field, treat them as legacy.
    #[serde(default = "default_legacy_no_default_limits")]
    pub legacy_no_default_limits: bool,
    #[serde(default)]
    pub depends_on: Vec<String>,
    #[serde(default)]
    pub health_check: Option<HealthCheck>,
    #[serde(default)]
    pub restart_policy: RestartPolicy,
    #[serde(default)]
    pub registry_auth: Option<ServiceRegistryAuth>,
    #[serde(default)]
    pub env_vars: Vec<EnvVar>,
    #[serde(default)]
    pub domains: Vec<String>,
    #[serde(default)]
    pub http_only_domains: Vec<String>,
    /// domains routed through the cloudflare tunnel. these are not served
    /// on the server's public http/https ports and get no local tls
    /// certificate; cloudflare terminates tls at the edge
    #[serde(default)]
    pub cloudflare_domains: Vec<String>,
    #[serde(default)]
    pub build_context: Option<String>,
    #[serde(default)]
    pub dockerfile_path: Option<String>,
    #[serde(default)]
    pub build_target: Option<String>,
    /// let dockerfile `RUN` steps use the network. off by default, so
    /// builds are isolated unless the owner opts in
    #[serde(default)]
    pub build_network: bool,
    #[serde(default)]
    pub build_args: Vec<BuildArg>,
    #[serde(default)]
    pub command: Option<Vec<String>>,
    #[serde(default)]
    pub entrypoint: Option<Vec<String>>,
    #[serde(default)]
    pub working_dir: Option<String>,
    #[serde(default)]
    pub schedule: Option<String>,
    #[serde(default)]
    pub mounts: Vec<ServiceMount>,
    /// free-text description of the service
    #[serde(default)]
    pub notes: Option<String>,
    /// http basic auth enforced by the proxy
    #[serde(default)]
    pub basic_auth: Option<BasicAuth>,
    /// containr login required by the proxy before forwarding
    #[serde(default)]
    pub login_gate: Option<LoginGate>,
    /// host ports published to the first replica
    #[serde(default)]
    pub port_mappings: Vec<PortMapping>,
    /// files written by containr and mounted read-only into the container
    #[serde(default)]
    pub files: Vec<ConfigFile>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

fn default_replicas() -> u32 {
    1
}

fn default_legacy_no_default_limits() -> bool {
    true
}

impl ContainerService {
    /// creates a new container service with default values
    pub fn new(app_id: Uuid, name: String, image: String, port: u16) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            app_id,
            name,
            image,
            service_type: ServiceType::PrivateService,
            port,
            expose_http: false,
            additional_ports: Vec::new(),
            replicas: 1,
            memory_limit: None,
            cpu_limit: None,
            pids_limit: None,
            legacy_no_default_limits: false,
            depends_on: Vec::new(),
            health_check: None,
            restart_policy: RestartPolicy::default(),
            registry_auth: None,
            env_vars: Vec::new(),
            domains: Vec::new(),
            http_only_domains: Vec::new(),
            cloudflare_domains: Vec::new(),
            build_context: None,
            dockerfile_path: None,
            build_target: None,
            build_network: false,
            build_args: Vec::new(),
            command: None,
            entrypoint: None,
            working_dir: None,
            schedule: None,
            mounts: Vec::new(),
            notes: None,
            basic_auth: None,
            login_gate: None,
            port_mappings: Vec::new(),
            files: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }

    /// returns the stable api name for a service type
    pub fn service_type_name(service_type: ServiceType) -> &'static str {
        match service_type {
            ServiceType::WebService => "web_service",
            ServiceType::PrivateService => "private_service",
            ServiceType::BackgroundWorker => "background_worker",
            ServiceType::CronJob => "cron_job",
            ServiceType::Postgres => "postgres",
            ServiceType::Redis => "redis",
            ServiceType::Mariadb => "mariadb",
            ServiceType::Qdrant => "qdrant",
            ServiceType::RabbitMq => "rabbitmq",
        }
    }

    /// returns true when the service expects an inbound port
    pub fn expects_inbound_port(&self) -> bool {
        !matches!(
            self.service_type,
            ServiceType::BackgroundWorker | ServiceType::CronJob
        )
    }

    /// returns true when the service should be routed publicly
    pub fn is_public_http(&self) -> bool {
        matches!(self.service_type, ServiceType::WebService)
    }

    /// returns true when the service is triggered on a schedule
    pub fn is_cron_job(&self) -> bool {
        matches!(self.service_type, ServiceType::CronJob)
    }

    /// returns true when the service requires source checkout to build an image
    pub fn requires_source_checkout(&self) -> bool {
        self.image.trim().is_empty()
    }

    /// returns the custom domains configured for this service
    pub fn custom_domains(&self) -> Vec<String> {
        let mut domains = Vec::new();
        for domain in &self.domains {
            if !domain.trim().is_empty()
                && !domains.iter().any(|existing| existing == domain)
            {
                domains.push(domain.clone());
            }
        }
        domains
    }

    /// returns the custom domains configured without managed https
    pub fn http_only_domains(&self) -> Vec<String> {
        let custom_domains = self.custom_domains();
        let mut domains = Vec::new();
        for domain in &self.http_only_domains {
            if custom_domains.iter().any(|existing| existing == domain)
                && !domains.iter().any(|existing| existing == domain)
            {
                domains.push(domain.clone());
            }
        }
        domains
    }

    /// returns the custom domains routed through the cloudflare tunnel.
    /// only domains that are still attached count
    pub fn cloudflare_domains(&self) -> Vec<String> {
        let custom_domains = self.custom_domains();
        let mut domains = Vec::new();
        for domain in &self.cloudflare_domains {
            if custom_domains.iter().any(|existing| existing == domain)
                && !domains.iter().any(|existing| existing == domain)
            {
                domains.push(domain.clone());
            }
        }
        domains
    }

    /// returns true when the given custom domain is tunnel-fronted
    pub fn domain_via_cloudflare(&self, domain: &str) -> bool {
        self.cloudflare_domains()
            .iter()
            .any(|existing| existing == domain)
    }

    /// returns the custom domains configured with managed https
    pub fn https_domains(&self) -> Vec<String> {
        let http_only_domains = self.http_only_domains();
        let cloudflare_domains = self.cloudflare_domains();
        self.custom_domains()
            .into_iter()
            .filter(|domain| {
                !http_only_domains.iter().any(|existing| existing == domain)
                    && !cloudflare_domains
                        .iter()
                        .any(|existing| existing == domain)
            })
            .collect()
    }

    /// returns true when the given custom domain should enforce https
    pub fn domain_https_enabled(&self, domain: &str) -> bool {
        self.https_domains()
            .iter()
            .any(|existing| existing == domain)
    }

    /// infers a service type from port and exposure flags
    pub fn infer_service_type(expose_http: bool, port: u16) -> ServiceType {
        if expose_http {
            ServiceType::WebService
        } else if port == 0 {
            ServiceType::BackgroundWorker
        } else {
            ServiceType::PrivateService
        }
    }
}

pub fn default_service_domain_label(service_id: Uuid) -> String {
    let bytes = service_id.as_bytes();
    let mut suffix = String::with_capacity(5);

    for index in 0..5 {
        let mixed = bytes[index] ^ bytes[index + 11];
        suffix.push(char::from(b'a' + (mixed % 26)));
    }

    format!("service-{}", suffix)
}

pub fn default_service_domain(
    service_id: Uuid,
    base_domain: &str,
) -> Option<String> {
    let base_domain = base_domain.trim().trim_end_matches('.');
    if base_domain.is_empty() {
        return None;
    }

    Some(format!(
        "{}.{}",
        default_service_domain_label(service_id),
        base_domain
    ))
}

pub fn default_service_domain_pattern(base_domain: &str) -> Option<String> {
    let base_domain = base_domain.trim().trim_end_matches('.');
    if base_domain.is_empty() {
        return None;
    }

    Some(format!(
        "service-{{random 5 lowercase letters}}.{}",
        base_domain
    ))
}

/// health status of a service instance
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "lowercase")]
pub enum ServiceHealth {
    #[default]
    Unknown,
    Healthy,
    Unhealthy,
    Starting,
}

/// deployment status for a single service instance
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ServiceDeployment {
    pub id: Uuid,
    pub service_id: Uuid,
    pub deployment_id: Uuid,
    /// replica index (0-based)
    pub replica_index: u32,
    pub status: DeploymentStatus,
    pub container_id: Option<String>,
    #[serde(default)]
    pub image_id: Option<String>,
    pub health: ServiceHealth,
    pub logs: Vec<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl ServiceDeployment {
    /// creates a new pending service deployment
    pub fn new(
        service_id: Uuid,
        deployment_id: Uuid,
        replica_index: u32,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            service_id,
            deployment_id,
            replica_index,
            status: DeploymentStatus::Pending,
            container_id: None,
            image_id: None,
            health: ServiceHealth::Unknown,
            logs: Vec::new(),
            started_at: None,
            finished_at: None,
            created_at: Utc::now(),
        }
    }
}

/// deployment status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DeploymentStatus {
    Pending,
    Cloning,
    Building,
    Pushing,
    Starting,
    Running,
    Failed,
    Stopped,
}

impl DeploymentStatus {
    /// true once the deployment can no longer change state on its own
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Running | Self::Failed | Self::Stopped)
    }
}

/// what queued a deployment, recorded for the audit trail
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize,
)]
#[serde(rename_all = "snake_case")]
pub enum DeploymentChannel {
    /// a person in the dashboard or the cli
    #[default]
    Manual,
    /// an api token used over the rest api (scripts, ci)
    Api,
    /// an llm assistant through the mcp endpoint
    Mcp,
    /// the service's own deploy webhook url
    Webhook,
    /// a github push (auto-deploy)
    Github,
    /// containr itself (recovery redeploys)
    System,
}

impl DeploymentChannel {
    pub fn as_str(&self) -> &'static str {
        match self {
            DeploymentChannel::Manual => "manual",
            DeploymentChannel::Api => "api",
            DeploymentChannel::Mcp => "mcp",
            DeploymentChannel::Webhook => "webhook",
            DeploymentChannel::Github => "github",
            DeploymentChannel::System => "system",
        }
    }

    /// parses a channel name, accepting any case
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "manual" => Some(DeploymentChannel::Manual),
            "api" => Some(DeploymentChannel::Api),
            "mcp" => Some(DeploymentChannel::Mcp),
            "webhook" => Some(DeploymentChannel::Webhook),
            "github" => Some(DeploymentChannel::Github),
            "system" => Some(DeploymentChannel::System),
            _ => None,
        }
    }
}

/// represents a single deployment of an app
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Deployment {
    pub id: Uuid,
    pub app_id: Uuid,
    pub commit_sha: String,
    pub commit_message: Option<String>,
    #[serde(default = "default_branch_name")]
    pub branch: String,
    #[serde(default)]
    pub source_url: Option<String>,
    #[serde(default)]
    pub rollout_strategy: RolloutStrategy,
    #[serde(default)]
    pub rollback_from_deployment_id: Option<Uuid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_snapshot: Option<App>,
    /// what queued this deployment (manual, api, mcp, webhook, github, system)
    #[serde(default)]
    pub triggered_via: DeploymentChannel,
    pub status: DeploymentStatus,
    /// deprecated: use service_deployments for multi-container apps
    pub container_id: Option<String>,
    pub image_id: Option<String>,
    /// per-service deployment status for multi-container apps
    #[serde(default)]
    pub service_deployments: Vec<ServiceDeployment>,
    /// deprecated: logs are now stored in a separate tree
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub logs: Vec<String>,
    pub started_at: Option<DateTime<Utc>>,
    pub finished_at: Option<DateTime<Utc>>,
    pub created_at: DateTime<Utc>,
}

impl Deployment {
    /// creates a new pending deployment
    pub fn new(app_id: Uuid, commit_sha: String) -> Self {
        Self {
            id: Uuid::new_v4(),
            app_id,
            commit_sha,
            commit_message: None,
            branch: default_branch_name(),
            source_url: None,
            rollout_strategy: RolloutStrategy::default(),
            rollback_from_deployment_id: None,
            app_snapshot: None,
            triggered_via: DeploymentChannel::Manual,
            status: DeploymentStatus::Pending,
            container_id: None,
            image_id: None,
            service_deployments: Vec::new(),
            logs: Vec::new(),
            started_at: None,
            finished_at: None,
            created_at: Utc::now(),
        }
    }
}

/// request-level http access log for a public service
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct HttpRequestLog {
    pub service_id: Uuid,
    pub app_id: Uuid,
    pub domain: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub upstream: String,
    pub protocol: String,
    pub created_at: DateTime<Utc>,
}

impl HttpRequestLog {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        service_id: Uuid,
        app_id: Uuid,
        domain: String,
        method: String,
        path: String,
        status: u16,
        upstream: String,
        protocol: String,
    ) -> Self {
        Self {
            service_id,
            app_id,
            domain,
            method,
            path,
            status,
            upstream,
            protocol,
            created_at: Utc::now(),
        }
    }
}

/// user account
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct User {
    pub id: Uuid,
    pub email: String,
    pub password_hash: Option<String>,
    pub github_id: Option<i64>,
    pub github_username: Option<String>,
    pub github_access_token: Option<String>,
    #[serde(default)]
    pub is_admin: bool,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl User {
    // creates a new user with email/password
    pub fn new_with_password(email: String, password_hash: String) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            email,
            password_hash: Some(password_hash),
            github_id: None,
            github_username: None,
            github_access_token: None,
            is_admin: false,
            created_at: now,
            updated_at: now,
        }
    }

    // creates a new user via github oauth
    pub fn new_with_github(
        email: String,
        github_id: i64,
        github_username: String,
    ) -> Self {
        let now = Utc::now();
        Self {
            id: Uuid::new_v4(),
            email,
            password_hash: None,
            github_id: Some(github_id),
            github_username: Some(github_username),
            github_access_token: None,
            is_admin: false,
            created_at: now,
            updated_at: now,
        }
    }
}

/// ssl certificate managed by acme
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Certificate {
    pub id: Uuid,
    pub domain: String,
    pub cert_pem: String,
    pub key_pem: String,
    pub expires_at: DateTime<Utc>,
    pub created_at: DateTime<Utc>,
}

/// certificate status
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum CertificateStatus {
    None,
    Pending,
    Valid,
    ExpiringSoon,
    Expired,
    Failed,
}

impl Certificate {
    // creates a new certificate record
    pub fn new(
        domain: String,
        cert_pem: String,
        key_pem: String,
        expires_at: DateTime<Utc>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            domain,
            cert_pem,
            key_pem,
            expires_at,
            created_at: Utc::now(),
        }
    }

    /// Returns the status of this certificate
    pub fn status(&self) -> CertificateStatus {
        let now = Utc::now();
        if self.expires_at < now {
            CertificateStatus::Expired
        } else if self.expires_at < now + chrono::Duration::days(30) {
            CertificateStatus::ExpiringSoon
        } else {
            CertificateStatus::Valid
        }
    }
}

/// the server's cloudflare account connection for tunnel-fronted domains
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudflareSettings {
    /// cloudflare api token, encrypted at rest
    pub api_token: String,
    pub account_id: String,
    /// cloudflare tunnel created by containr for this server
    pub tunnel_id: Option<String>,
    pub tunnel_name: Option<String>,
    /// token used by cloudflared to run the tunnel, encrypted at rest
    pub tunnel_token: Option<String>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// normalizes a hostname or suffix used in cloudflare security policy.
/// the result is lowercase, without a trailing dot, scheme or path.
pub fn normalize_cloudflare_hostname(input: &str) -> Option<String> {
    let host = input
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or_default()
        .trim()
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if host.is_empty()
        || host.chars().any(char::is_whitespace)
        || host.contains(':')
    {
        return None;
    }
    Some(host)
}

/// true when `hostname` is `suffix` itself or a subdomain of it
pub fn cloudflare_hostname_matches(hostname: &str, suffix: &str) -> bool {
    hostname == suffix
        || hostname
            .strip_suffix(suffix)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

/// an admin-managed grant allowing one owner's services to use a cloudflare
/// domain or zone suffix
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudflareDomainGrant {
    pub id: Uuid,
    pub owner_id: Uuid,
    /// lowercase domain or zone suffix; exact names and subdomains match
    pub domain: String,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

impl CloudflareDomainGrant {
    pub fn new(
        owner_id: Uuid,
        domain: String,
        created_by: Option<Uuid>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            owner_id,
            domain,
            created_by,
            created_at: Utc::now(),
        }
    }
}

/// an admin's exact-hostname approval to overwrite foreign dns records
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudflareTakeoverGrant {
    pub id: Uuid,
    pub hostname: String,
    pub owner_id: Uuid,
    pub created_by: Option<Uuid>,
    pub created_at: DateTime<Utc>,
}

impl CloudflareTakeoverGrant {
    pub fn new(
        owner_id: Uuid,
        hostname: String,
        created_by: Option<Uuid>,
    ) -> Self {
        Self {
            id: Uuid::new_v4(),
            hostname,
            owner_id,
            created_by,
            created_at: Utc::now(),
        }
    }
}

/// bookkeeping for a dns record containr created or adopted
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudflareDnsRecordOwnership {
    pub hostname: String,
    pub zone_id: String,
    pub record_id: String,
    pub service_id: Uuid,
    pub owner_id: Uuid,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

impl CloudflareDnsRecordOwnership {
    pub fn new(
        hostname: String,
        zone_id: String,
        record_id: String,
        service_id: Uuid,
        owner_id: Uuid,
    ) -> Self {
        let now = Utc::now();
        Self {
            hostname,
            zone_id,
            record_id,
            service_id,
            owner_id,
            created_at: now,
            updated_at: now,
        }
    }
}

/// route configuration for the proxy
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Route {
    pub domain: String,
    pub upstream_host: String,
    pub upstream_port: u16,
    pub ssl_enabled: bool,
}

/// source material used to prepare a deployment workspace
#[derive(Debug, Clone)]
pub enum DeploymentSource {
    RemoteGit { url: String, token: Option<String> },
    LocalPath { path: String },
    None,
}

/// deployment job sent between api and worker
#[derive(Debug, Clone)]
pub struct DeploymentJob {
    pub deployment_id: Uuid,
    pub app_id: Uuid,
    pub commit_sha: String,
    pub commit_message: Option<String>,
    pub branch: String,
    pub source: DeploymentSource,
    pub rollout_strategy: RolloutStrategy,
    pub rollback_from_deployment_id: Option<Uuid>,
    /// when set, only this service is built from the local source; its
    /// build context is the source root and its dockerfile is `Dockerfile`
    /// unless the service's dockerfile_path exists in the source
    pub local_build_service_id: Option<Uuid>,
}

/// github app configuration for coolify-style integration
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubAppConfig {
    pub id: Uuid,
    /// github app id
    pub app_id: i64,
    /// github app name (slug)
    pub app_name: String,
    /// github app client id
    pub client_id: String,
    /// github app client secret (encrypted)
    pub client_secret: String,
    /// github app private key (encrypted, pem format)
    pub private_key: String,
    /// webhook secret for verifying github webhooks (encrypted)
    pub webhook_secret: String,
    /// html url to the app on github
    pub html_url: String,
    /// owner user id
    pub owner_id: Uuid,
    /// installations of this app
    #[serde(default)]
    pub installations: Vec<GithubInstallation>,
    pub created_at: DateTime<Utc>,
    pub updated_at: DateTime<Utc>,
}

/// builder for github app config
pub struct GithubAppConfigBuilder {
    app_id: i64,
    app_name: String,
    client_id: String,
    client_secret: String,
    private_key: String,
    webhook_secret: String,
    html_url: String,
    owner_id: Uuid,
}

impl GithubAppConfigBuilder {
    /// creates a new builder with required fields
    pub fn new(
        app_id: i64,
        app_name: impl Into<String>,
        owner_id: Uuid,
    ) -> Self {
        Self {
            app_id,
            app_name: app_name.into(),
            client_id: String::new(),
            client_secret: String::new(),
            private_key: String::new(),
            webhook_secret: String::new(),
            html_url: String::new(),
            owner_id,
        }
    }

    /// sets the client id
    pub fn client_id(mut self, client_id: impl Into<String>) -> Self {
        self.client_id = client_id.into();
        self
    }

    /// sets the client secret
    pub fn client_secret(mut self, client_secret: impl Into<String>) -> Self {
        self.client_secret = client_secret.into();
        self
    }

    /// sets the private key
    pub fn private_key(mut self, private_key: impl Into<String>) -> Self {
        self.private_key = private_key.into();
        self
    }

    /// sets the webhook secret
    pub fn webhook_secret(mut self, webhook_secret: impl Into<String>) -> Self {
        self.webhook_secret = webhook_secret.into();
        self
    }

    /// sets the html url
    pub fn html_url(mut self, html_url: impl Into<String>) -> Self {
        self.html_url = html_url.into();
        self
    }

    /// builds the github app config
    pub fn build(self) -> GithubAppConfig {
        let now = Utc::now();
        GithubAppConfig {
            id: Uuid::new_v4(),
            app_id: self.app_id,
            app_name: self.app_name,
            client_id: self.client_id,
            client_secret: self.client_secret,
            private_key: self.private_key,
            webhook_secret: self.webhook_secret,
            html_url: self.html_url,
            owner_id: self.owner_id,
            installations: Vec::new(),
            created_at: now,
            updated_at: now,
        }
    }
}

impl GithubAppConfig {
    /// creates a new github app config using the builder pattern
    ///
    /// # example
    /// ```
    /// use uuid::Uuid;
    /// use containr_common::models::GithubAppConfig;
    ///
    /// let config = GithubAppConfig::builder(
    ///     12345,
    ///     "my-app",
    ///     Uuid::new_v4()
    /// )
    /// .client_id("client123")
    /// .client_secret("secret123")
    /// .build();
    /// ```
    pub fn builder(
        app_id: i64,
        app_name: impl Into<String>,
        owner_id: Uuid,
    ) -> GithubAppConfigBuilder {
        GithubAppConfigBuilder::new(app_id, app_name, owner_id)
    }
}

/// github app installation on a user/org account
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct GithubInstallation {
    /// github installation id
    pub id: i64,
    /// account login (username or org name)
    pub account_login: String,
    /// account type: "User" or "Organization"
    pub account_type: String,
    /// number of repos accessible
    pub repository_count: Option<i32>,
    pub created_at: DateTime<Utc>,
}

impl GithubInstallation {
    /// creates a new github installation
    pub fn new(id: i64, account_login: String, account_type: String) -> Self {
        Self {
            id,
            account_login,
            account_type,
            repository_count: None,
            created_at: Utc::now(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repo_urls_match_regardless_of_case_and_form() {
        let stored = "https://github.com/znskr/cartelerp";
        assert!(same_repo_url(stored, "https://github.com/Znskr/cartelerp"));
        assert!(same_repo_url(
            stored,
            "https://github.com/Znskr/cartelerp.git"
        ));
        assert!(same_repo_url(stored, "git@github.com:Znskr/cartelerp.git"));
        assert!(same_repo_url("github.com/znskr/cartelerp/", stored));
        assert!(!same_repo_url(stored, "https://github.com/znskr/cartel"));
        assert!(!same_repo_url("", ""));
    }
    use serde_json::json;

    #[test]
    fn test_app_new() {
        let owner_id = Uuid::new_v4();
        let app = App::new(
            "test-app".to_string(),
            "https://github.com/user/repo".to_string(),
            owner_id,
        );

        assert_eq!(app.name, "test-app");
        assert_eq!(app.github_url, "https://github.com/user/repo");
        assert_eq!(app.branch, "main");
        assert_eq!(app.owner_id, owner_id);
        assert!(app.env_vars.is_empty());
        assert!(app.services.is_empty());
        assert_eq!(app.port, 8080);
        assert!(app.domain.is_none());
        assert!(app.domains.is_empty());
        assert_eq!(app.rollout_strategy, RolloutStrategy::StopFirst);
        assert_eq!(app.created_at, app.updated_at);
    }

    #[test]
    fn test_app_has_services() {
        let owner_id = Uuid::new_v4();
        let mut app = App::new(
            "test-app".to_string(),
            "https://github.com/user/repo".to_string(),
            owner_id,
        );

        assert!(!app.has_services());

        app.services.push(ContainerService::new(
            app.id,
            "web".to_string(),
            "nginx:latest".to_string(),
            80,
        ));

        assert!(app.has_services());
    }

    #[test]
    fn test_app_requires_source_checkout_for_built_services() {
        let owner_id = Uuid::new_v4();
        let mut app = App::new("test-app".to_string(), String::new(), owner_id);

        app.services.push(ContainerService::new(
            app.id,
            "web".to_string(),
            "nginx:stable".to_string(),
            80,
        ));
        assert!(!app.requires_source_checkout());

        app.services.push(ContainerService::new(
            app.id,
            "worker".to_string(),
            String::new(),
            0,
        ));
        assert!(app.requires_source_checkout());
    }

    #[test]
    fn test_app_custom_domains_deduplicates_service_domains() {
        let owner_id = Uuid::new_v4();
        let mut app = App::new(
            "test-app".to_string(),
            "https://github.com/user/repo".to_string(),
            owner_id,
        );
        let mut web = ContainerService::new(
            app.id,
            "web".to_string(),
            "nginx:latest".to_string(),
            8080,
        );
        web.domains = vec![
            "demo.example.com".to_string(),
            "api.example.com".to_string(),
        ];
        let mut api = ContainerService::new(
            app.id,
            "api".to_string(),
            "nginx:latest".to_string(),
            3000,
        );
        api.domains = vec!["api.example.com".to_string()];
        app.services = vec![web, api];

        assert_eq!(
            app.custom_domains(),
            vec![
                "demo.example.com".to_string(),
                "api.example.com".to_string()
            ]
        );
    }

    #[test]
    fn test_app_deserialize_defaults() {
        let now = Utc::now();
        let value = json!({
            "id": Uuid::new_v4(),
            "name": "test-app",
            "github_url": "https://github.com/user/repo",
            "branch": "main",
            "env_vars": [],
            "owner_id": Uuid::new_v4(),
            "created_at": now,
            "updated_at": now
        });

        let app: App = serde_json::from_value(value).unwrap();

        assert_eq!(app.port, 8080);
        assert!(app.services.is_empty());
        assert!(app.domain.is_none());
        assert!(app.domains.is_empty());
        assert_eq!(app.rollout_strategy, RolloutStrategy::StopFirst);
    }

    #[test]
    fn test_health_check_deserialize_defaults() {
        let value = json!({
            "path": "/health"
        });

        let health_check: HealthCheck = serde_json::from_value(value).unwrap();

        assert_eq!(health_check.interval_secs, 30);
        assert_eq!(health_check.timeout_secs, 5);
        assert_eq!(health_check.retries, 3);
    }

    #[test]
    fn test_container_service_new() {
        let app_id = Uuid::new_v4();
        let service = ContainerService::new(
            app_id,
            "api".to_string(),
            "node:18".to_string(),
            3000,
        );

        assert_eq!(service.app_id, app_id);
        assert_eq!(service.name, "api");
        assert_eq!(service.image, "node:18");
        assert_eq!(service.port, 3000);
        assert!(!service.expose_http);
        assert!(service.additional_ports.is_empty());
        assert_eq!(service.replicas, 1);
        assert!(service.memory_limit.is_none());
        assert!(service.cpu_limit.is_none());
        assert!(service.depends_on.is_empty());
        assert!(service.health_check.is_none());
        assert_eq!(service.restart_policy, RestartPolicy::Always);
        assert!(service.registry_auth.is_none());
        assert!(service.domains.is_empty());
        assert!(service.command.is_none());
        assert!(service.entrypoint.is_none());
        assert!(service.working_dir.is_none());
        assert_eq!(service.created_at, service.updated_at);
    }

    #[test]
    fn test_container_service_deserialize_defaults() {
        let now = Utc::now();
        let value = json!({
            "id": Uuid::new_v4(),
            "app_id": Uuid::new_v4(),
            "name": "api",
            "image": "node:18",
            "port": 3000,
            "created_at": now,
            "updated_at": now
        });

        let service: ContainerService = serde_json::from_value(value).unwrap();

        assert!(!service.expose_http);
        assert_eq!(service.replicas, 1);
        assert!(service.additional_ports.is_empty());
        assert!(service.memory_limit.is_none());
        assert!(service.cpu_limit.is_none());
        assert!(service.depends_on.is_empty());
        assert!(service.health_check.is_none());
        assert_eq!(service.restart_policy, RestartPolicy::Always);
        assert!(service.registry_auth.is_none());
        assert!(service.domains.is_empty());
        assert!(service.command.is_none());
        assert!(service.entrypoint.is_none());
        assert!(service.working_dir.is_none());
        assert!(service.schedule.is_none());
    }

    #[test]
    fn test_cron_service_does_not_expect_inbound_port() {
        let app_id = Uuid::new_v4();
        let mut service = ContainerService::new(
            app_id,
            "cleanup".to_string(),
            "alpine:3.22".to_string(),
            0,
        );
        service.service_type = ServiceType::CronJob;
        service.schedule = Some("*/5 * * * *".to_string());

        assert!(service.is_cron_job());
        assert!(!service.expects_inbound_port());
        assert!(!service.requires_source_checkout());
    }

    #[test]
    fn test_restart_policy_aliases() {
        for (raw, expected) in [
            ("\"onfailure\"", RestartPolicy::OnFailure),
            ("\"on-failure\"", RestartPolicy::OnFailure),
            ("\"on_failure\"", RestartPolicy::OnFailure),
            ("\"unless-stopped\"", RestartPolicy::UnlessStopped),
            ("\"unless_stopped\"", RestartPolicy::UnlessStopped),
            ("\"unlessstopped\"", RestartPolicy::UnlessStopped),
        ] {
            let parsed: RestartPolicy =
                serde_json::from_str(raw).expect("policy should parse");
            assert_eq!(parsed, expected);
        }
    }

    #[test]
    fn test_registry_host_matching() {
        assert_eq!(image_registry_host("redis:7"), "docker.io");
        assert_eq!(image_registry_host("library/redis"), "docker.io");
        assert_eq!(image_registry_host("ghcr.io/a/b:1"), "ghcr.io");
        assert_eq!(image_registry_host("localhost:5000/img"), "localhost:5000");
        assert_eq!(
            normalize_registry_host("https://index.docker.io/v1/"),
            "docker.io"
        );
        assert_eq!(normalize_registry_host("GHCR.io"), "ghcr.io");

        let registry = ContainerRegistry::new(
            Uuid::new_v4(),
            "ghcr.io".to_string(),
            "u".to_string(),
            "p".to_string(),
        );
        assert!(registry.matches_image("ghcr.io/demo/app:1"));
        assert!(!registry.matches_image("redis:7"));
        assert!(is_docker_hub_host("registry-1.docker.io"));
    }

    #[test]
    fn test_container_service_new_parity_defaults() {
        let value = json!({
            "id": Uuid::new_v4(),
            "app_id": Uuid::new_v4(),
            "name": "api",
            "image": "node:18",
            "port": 3000,
            "port_mappings": [{"host_port": 2222, "container_port": 22}],
            "mounts": [{"name": "data", "target": "/data"}],
            "created_at": Utc::now(),
            "updated_at": Utc::now()
        });
        let service: ContainerService =
            serde_json::from_value(value).expect("service should parse");
        assert!(service.notes.is_none());
        assert!(service.basic_auth.is_none());
        assert_eq!(service.port_mappings[0].protocol, PortProtocol::Tcp);
        assert!(service.mounts[0].host_path.is_none());
    }

    #[test]
    fn test_service_deployment_new() {
        let service_id = Uuid::new_v4();
        let deployment_id = Uuid::new_v4();
        let sd = ServiceDeployment::new(service_id, deployment_id, 0);

        assert_eq!(sd.service_id, service_id);
        assert_eq!(sd.deployment_id, deployment_id);
        assert_eq!(sd.replica_index, 0);
        assert_eq!(sd.status, DeploymentStatus::Pending);
        assert_eq!(sd.health, ServiceHealth::Unknown);
        assert!(sd.container_id.is_none());
        assert!(sd.logs.is_empty());
    }

    #[test]
    fn test_deployment_new() {
        let app_id = Uuid::new_v4();
        let deployment = Deployment::new(app_id, "abc123".to_string());

        assert_eq!(deployment.app_id, app_id);
        assert_eq!(deployment.commit_sha, "abc123");
        assert!(deployment.commit_message.is_none());
        assert_eq!(deployment.status, DeploymentStatus::Pending);
        assert!(deployment.container_id.is_none());
        assert!(deployment.image_id.is_none());
        assert!(deployment.service_deployments.is_empty());
        assert!(deployment.logs.is_empty());
        assert!(deployment.started_at.is_none());
        assert!(deployment.finished_at.is_none());
    }

    #[test]
    fn test_deployment_status_serialization_strings() {
        let cases = [
            (DeploymentStatus::Pending, "pending"),
            (DeploymentStatus::Cloning, "cloning"),
            (DeploymentStatus::Building, "building"),
            (DeploymentStatus::Pushing, "pushing"),
            (DeploymentStatus::Starting, "starting"),
            (DeploymentStatus::Running, "running"),
            (DeploymentStatus::Failed, "failed"),
            (DeploymentStatus::Stopped, "stopped"),
        ];

        for (status, expected) in cases {
            let encoded = serde_json::to_string(&status).unwrap();
            assert_eq!(encoded, format!("\"{}\"", expected));
        }
    }

    #[test]
    fn test_rollout_strategy_serialization_strings() {
        let cases = [
            (RolloutStrategy::StopFirst, "stop_first"),
            (RolloutStrategy::StartFirst, "start_first"),
        ];

        for (strategy, expected) in cases {
            let encoded = serde_json::to_string(&strategy).unwrap();
            assert_eq!(encoded, format!("\"{}\"", expected));
        }
    }

    #[test]
    fn test_user_new_with_password() {
        let user = User::new_with_password(
            "test@example.com".to_string(),
            "password_hash".to_string(),
        );

        assert_eq!(user.email, "test@example.com");
        assert_eq!(user.password_hash, Some("password_hash".to_string()));
        assert!(user.github_id.is_none());
        assert!(user.github_username.is_none());
        assert!(user.github_access_token.is_none());
    }

    #[test]
    fn test_user_new_with_github() {
        let user = User::new_with_github(
            "test@example.com".to_string(),
            12345,
            "github-user".to_string(),
        );

        assert_eq!(user.email, "test@example.com");
        assert_eq!(user.github_id, Some(12345));
        assert_eq!(user.github_username, Some("github-user".to_string()));
        assert!(user.password_hash.is_none());
        assert!(user.github_access_token.is_none());
    }

    #[test]
    fn test_github_app_config_builder() {
        let owner_id = Uuid::new_v4();
        let config = GithubAppConfig::builder(12345, "my-app", owner_id)
            .client_id("client123")
            .client_secret("secret123")
            .private_key("private-key-data")
            .webhook_secret("webhook-secret")
            .html_url("https://github.com/apps/my-app")
            .build();

        assert_eq!(config.app_id, 12345);
        assert_eq!(config.app_name, "my-app");
        assert_eq!(config.client_id, "client123");
        assert_eq!(config.client_secret, "secret123");
        assert_eq!(config.private_key, "private-key-data");
        assert_eq!(config.webhook_secret, "webhook-secret");
        assert_eq!(config.html_url, "https://github.com/apps/my-app");
        assert_eq!(config.owner_id, owner_id);
        assert!(config.installations.is_empty());
    }

    #[test]
    fn test_github_app_config_builder_minimal() {
        let owner_id = Uuid::new_v4();
        let config =
            GithubAppConfig::builder(12345, "minimal-app", owner_id).build();

        assert_eq!(config.app_id, 12345);
        assert_eq!(config.app_name, "minimal-app");
        assert!(config.client_id.is_empty());
        assert!(config.client_secret.is_empty());
        assert_eq!(config.owner_id, owner_id);
    }

    #[test]
    fn test_github_installation_new() {
        let installation = GithubInstallation::new(
            67890,
            "test-user".to_string(),
            "User".to_string(),
        );

        assert_eq!(installation.id, 67890);
        assert_eq!(installation.account_login, "test-user");
        assert_eq!(installation.account_type, "User");
        assert!(installation.repository_count.is_none());
    }

    #[test]
    fn test_certificate_new() {
        let expires_at = Utc::now() + chrono::Duration::days(90);
        let cert = Certificate::new(
            "example.com".to_string(),
            "cert-data".to_string(),
            "key-data".to_string(),
            expires_at,
        );

        assert_eq!(cert.domain, "example.com");
        assert_eq!(cert.cert_pem, "cert-data");
        assert_eq!(cert.key_pem, "key-data");
        assert_eq!(cert.expires_at, expires_at);
    }

    #[test]
    fn test_certificate_status_valid() {
        let expires_at = Utc::now() + chrono::Duration::days(90);
        let cert = Certificate::new(
            "example.com".to_string(),
            "cert-data".to_string(),
            "key-data".to_string(),
            expires_at,
        );

        assert_eq!(cert.status(), CertificateStatus::Valid);
    }

    #[test]
    fn test_certificate_status_expiring_soon() {
        let expires_at = Utc::now() + chrono::Duration::days(15);
        let cert = Certificate::new(
            "example.com".to_string(),
            "cert-data".to_string(),
            "key-data".to_string(),
            expires_at,
        );

        assert_eq!(cert.status(), CertificateStatus::ExpiringSoon);
    }

    #[test]
    fn test_certificate_status_expired() {
        let expires_at = Utc::now() - chrono::Duration::days(1);
        let cert = Certificate::new(
            "example.com".to_string(),
            "cert-data".to_string(),
            "key-data".to_string(),
            expires_at,
        );

        assert_eq!(cert.status(), CertificateStatus::Expired);
    }

    #[test]
    fn test_service_health_serialization_strings() {
        let cases = [
            (ServiceHealth::Unknown, "unknown"),
            (ServiceHealth::Healthy, "healthy"),
            (ServiceHealth::Unhealthy, "unhealthy"),
            (ServiceHealth::Starting, "starting"),
        ];

        for (health, expected) in cases {
            let encoded = serde_json::to_string(&health).unwrap();
            assert_eq!(encoded, format!("\"{}\"", expected));
        }
    }

    #[test]
    fn test_cloudflare_domains_filter_to_attached_domains() {
        let mut service = ContainerService::new(
            Uuid::new_v4(),
            "web".to_string(),
            "node:18".to_string(),
            3000,
        );
        service.domains = vec![
            "app.example.com".to_string(),
            "api.example.com".to_string(),
            "old.example.com".to_string(),
        ];
        service.cloudflare_domains = vec![
            "app.example.com".to_string(),
            "app.example.com".to_string(),
            "gone.example.com".to_string(),
        ];
        service.http_only_domains = vec!["api.example.com".to_string()];

        // only attached custom domains count, deduplicated
        assert_eq!(
            service.cloudflare_domains(),
            vec!["app.example.com".to_string()]
        );
        assert!(service.domain_via_cloudflare("app.example.com"));
        assert!(!service.domain_via_cloudflare("api.example.com"));

        // cloudflare domains are not locally acme-managed; http-only stays
        // excluded too
        assert_eq!(
            service.https_domains(),
            vec!["old.example.com".to_string()]
        );
        assert!(!service.domain_https_enabled("app.example.com"));
        assert!(!service.domain_https_enabled("api.example.com"));
    }

    #[test]
    fn test_default_service_domain_helpers() {
        let service_id =
            Uuid::parse_str("12345678-1234-5678-9abc-def012345678")
                .expect("uuid should parse");

        let label = default_service_domain_label(service_id);
        assert!(label.starts_with("service-"));
        assert_eq!(label.len(), "service-".len() + 5);
        assert!(label["service-".len()..]
            .chars()
            .all(|value| value.is_ascii_lowercase()));

        assert_eq!(
            default_service_domain(service_id, "adm.svk77.com")
                .expect("domain should build"),
            format!("{}.adm.svk77.com", label)
        );
        assert_eq!(
            default_service_domain_pattern("adm.svk77.com")
                .expect("pattern should build"),
            "service-{random 5 lowercase letters}.adm.svk77.com"
        );
    }
}
