mod shared_mounts;

use std::collections::{HashMap, HashSet};
use std::io::ErrorKind;
use std::net::IpAddr;
use std::path::{Component, Path as FsPath, PathBuf};
use std::str::FromStr;
use std::time::Duration;

use axum::{http::StatusCode, Json};
use chrono::Utc;
use croner::Cron;
use hickory_resolver::config::{ResolverConfig, ResolverOpts};
use hickory_resolver::net::runtime::TokioRuntimeProvider;
use hickory_resolver::proto::rr::RecordType;
use hickory_resolver::{Resolver, TokioResolver};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tracing::{info, warn};
use utoipa::{IntoParams, ToSchema};
use uuid::Uuid;

use crate::auth::hash_password;
use crate::deployment_source::resolve_app_deployment_source;
use crate::github::DeploymentJob;
use crate::handlers::auth::ErrorResponse;
use crate::handlers::deployments::{
    can_rollback_to_deployment, create_and_queue_deployment,
    create_and_queue_local_build_deployment, DeploymentResponse,
    DeploymentTriggerRequest, DeploymentWaitResponse, LogsQuery,
    RollbackRequest,
};
use crate::security::{encrypt_value, resolve_encryption_secret};
use crate::state::AppState;
use containr_common::config::{ProxyConfig, RuntimeConfig};
use containr_common::managed_services::{
    DatabaseType, ManagedDatabase, ManagedQueue, QueueType, ServiceStatus,
};
use containr_common::models::{
    default_service_domain, App, BasicAuth, BuildArg, ConfigFile,
    ContainerService, Deployment, DeploymentChannel, DeploymentSource,
    DeploymentStatus, EnvVar, HealthCheck, HttpRequestLog, LoginGate,
    LoginGateScope, PortMapping, PortProtocol, RestartPolicy, RolloutStrategy,
    ServiceDeployment, ServiceMount, ServiceRegistryAuth, ServiceType,
};
use containr_common::resource_limits::{
    resolve_resource_limits, ResourceLimitResolution,
};
use containr_common::service_inventory::{
    ServiceInventoryItem, ServiceResourceKind,
};
use containr_common::Config;
use containr_runtime::{
    service_support, AppServiceManager, DatabaseManager,
    DockerContainerManager, ProxyRouteUpdate, QueueManager,
};

pub type ApiResult<T> = Result<T, (StatusCode, Json<ErrorResponse>)>;

/// default deployment wait when `timeout_secs` is omitted
const DEFAULT_WAIT_SECS: u64 = 60;
/// longest a deployment wait may block
const MAX_WAIT_SECS: u64 = 600;
/// how often deployment status is reloaded while waiting
const WAIT_POLL_INTERVAL: Duration = Duration::from_millis(500);

#[derive(Debug, Deserialize, IntoParams)]
pub struct ListServicesQuery {
    pub group_id: Option<String>,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct ServiceLogsQuery {
    #[serde(default = "default_tail")]
    pub tail: usize,
}

fn default_tail() -> usize {
    100
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ResourceLimitsResponse {
    /// explicit memory limit stored on the service, if any
    pub memory_limit_mb: Option<u64>,
    /// explicit cpu limit stored on the service, if any
    pub cpu_limit: Option<f64>,
    /// explicit docker pids limit stored on the service, if any
    pub pids_limit: Option<i64>,
    /// true for services present before fallback limits were introduced
    pub legacy_no_default_limits: bool,
    /// whether fallback limits are enabled in containr.toml
    pub fallback_limits_enabled: bool,
    /// explicit, fallback, none, or legacy_none
    pub memory_state: String,
    /// explicit, fallback, none, or legacy_none
    pub cpu_state: String,
    /// explicit, fallback, none, or legacy_none
    pub pids_state: String,
    pub effective_memory_limit_mb: Option<u64>,
    pub effective_cpu_limit: Option<f64>,
    pub effective_pids_limit: Option<i64>,
}

impl ResourceLimitsResponse {
    fn new(
        resolution: &ResourceLimitResolution,
        explicit_memory_bytes: Option<u64>,
        explicit_cpu_limit: Option<f64>,
        explicit_pids_limit: Option<i64>,
        legacy_no_default_limits: bool,
        runtime: &RuntimeConfig,
    ) -> Self {
        Self {
            memory_limit_mb: explicit_memory_bytes
                .map(|value| value / 1024 / 1024),
            cpu_limit: explicit_cpu_limit,
            pids_limit: explicit_pids_limit,
            legacy_no_default_limits,
            fallback_limits_enabled: runtime.fallback_limits_enabled,
            memory_state: resolution.memory_source.as_str().to_string(),
            cpu_state: resolution.cpu_source.as_str().to_string(),
            pids_state: resolution.pids_source.as_str().to_string(),
            effective_memory_limit_mb: resolution
                .memory_limit_bytes
                .map(|value| value / 1024 / 1024),
            effective_cpu_limit: resolution.cpu_limit,
            effective_pids_limit: resolution.pids_limit,
        }
    }
}

#[derive(Debug, Serialize, ToSchema)]
pub struct InventoryServiceResponse {
    pub id: String,
    pub group_id: Option<String>,
    pub project_id: Option<String>,
    pub project_name: Option<String>,
    pub resource_kind: String,
    pub service_type: String,
    pub name: String,
    pub image: Option<String>,
    pub status: String,
    pub network_name: String,
    /// hostname other services on the same network use to reach this
    /// service. for app services this is the service name (each replica is
    /// also reachable as `{name}-{replica_index}`); for managed databases
    /// and queues it is their generated internal host.
    pub internal_host: Option<String>,
    pub port: Option<u16>,
    pub external_port: Option<u16>,
    /// whether the external host port is reachable from other machines
    pub external_port_public: bool,
    pub proxy_port: Option<u16>,
    pub proxy_external_port: Option<u16>,
    /// whether the proxy host port is reachable from other machines
    pub proxy_external_port_public: bool,
    pub public_ip: Option<String>,
    pub connection_string: Option<String>,
    pub proxy_connection_string: Option<String>,
    pub domains: Vec<String>,
    pub http_only_domains: Vec<String>,
    /// custom domains served through the cloudflare tunnel
    pub cloudflare_domains: Vec<String>,
    pub default_urls: Vec<String>,
    pub schedule: Option<String>,
    pub resource_limits: ResourceLimitsResponse,
    pub notes: Option<String>,
    pub port_mappings: Vec<PortMappingResponse>,
    pub public_http: bool,
    pub desired_instances: u32,
    pub running_instances: u32,
    pub deployment_id: Option<String>,
    pub container_ids: Vec<String>,
    pub pitr_enabled: bool,
    pub proxy_enabled: bool,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Serialize, ToSchema)]
pub struct ServiceLogsResponse {
    pub logs: String,
}

#[derive(Debug, Deserialize, IntoParams)]
pub struct HttpRequestLogsQuery {
    #[serde(default = "default_tail")]
    pub limit: usize,
    #[serde(default)]
    pub offset: usize,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct EditableEnvVarResponse {
    pub key: String,
    pub value: String,
    pub secret: bool,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct HealthCheckResponse {
    pub path: String,
    pub interval_secs: u32,
    pub timeout_secs: u32,
    pub retries: u32,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ServiceRegistryAuthResponse {
    pub server: Option<String>,
    pub username: String,
    pub password: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ServiceSettingsServiceResponse {
    pub name: String,
    pub image: Option<String>,
    pub service_type: String,
    pub port: u16,
    pub expose_http: bool,
    pub domains: Vec<String>,
    pub http_only_domains: Vec<String>,
    /// custom domains served through the cloudflare tunnel
    pub cloudflare_domains: Vec<String>,
    pub additional_ports: Vec<u16>,
    pub replicas: u32,
    pub memory_limit_mb: Option<u64>,
    pub cpu_limit: Option<f64>,
    pub pids_limit: Option<i64>,
    pub legacy_no_default_limits: bool,
    pub depends_on: Vec<String>,
    pub health_check: Option<HealthCheckResponse>,
    pub restart_policy: String,
    pub registry_auth: Option<ServiceRegistryAuthResponse>,
    pub env_vars: Vec<EditableEnvVarResponse>,
    pub build_context: Option<String>,
    pub dockerfile_path: Option<String>,
    pub build_target: Option<String>,
    /// dockerfile `RUN` steps can use the network
    pub build_network: bool,
    pub build_args: Vec<EditableEnvVarResponse>,
    pub command: Option<Vec<String>>,
    pub entrypoint: Option<Vec<String>>,
    pub working_dir: Option<String>,
    pub schedule: Option<String>,
    pub mounts: Vec<ServiceMountRequest>,
    pub notes: Option<String>,
    pub basic_auth: Option<BasicAuthResponse>,
    pub login_gate: Option<LoginGateResponse>,
    pub port_mappings: Vec<PortMappingResponse>,
    pub files: Vec<ConfigFileRequest>,
}

/// a config file containr mounts read-only into the service's containers
#[derive(Debug, Clone, Serialize, Deserialize, ToSchema)]
pub struct ConfigFileRequest {
    /// absolute path inside the container
    pub path: String,
    pub content: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct LoginGateResponse {
    /// `owner` or `all_users`
    pub scope: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct BasicAuthResponse {
    pub username: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, ToSchema)]
pub struct PortMappingResponse {
    pub host_port: u16,
    pub container_port: u16,
    /// "tcp" or "udp"
    pub protocol: String,
    /// true when reachable from other machines; false is loopback-only
    pub public: bool,
}

impl From<&PortMapping> for PortMappingResponse {
    fn from(mapping: &PortMapping) -> Self {
        Self {
            host_port: mapping.host_port,
            container_port: mapping.container_port,
            protocol: mapping.protocol.as_str().to_string(),
            public: mapping.public,
        }
    }
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct PortMappingRequest {
    pub host_port: u16,
    pub container_port: u16,
    /// "tcp" (default) or "udp"
    pub protocol: Option<String>,
    /// publish on all host interfaces. omitted/false means loopback-only.
    pub public: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct BasicAuthRequest {
    /// null/absent/empty disables basic auth
    pub username: Option<String>,
    /// omitted on update keeps the existing password
    pub password: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct LoginGateRequest {
    /// `owner` (default) or `all_users`
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct MoveServiceRequest {
    /// target project (app) id; null moves the service out of any project
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct DockerfileDeployRequest {
    pub dockerfile: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ServiceContainerMetrics {
    pub container_id: String,
    pub name: String,
    pub cpu_percent: f64,
    pub memory_used_bytes: u64,
    pub memory_limit_bytes: u64,
    pub network_rx_bytes: u64,
    pub network_tx_bytes: u64,
    pub block_read_bytes: u64,
    pub block_write_bytes: u64,
    pub pids: u64,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ServiceMetricsResponse {
    pub containers: Vec<ServiceContainerMetrics>,
    /// rfc3339 timestamp
    pub collected_at: String,
}

/// deserializes a present field (including null) as `Some(value)` so an
/// absent field (`None`) can be told apart from an explicit null
fn deserialize_present<'de, D, T>(
    deserializer: D,
) -> Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Option::<T>::deserialize(deserializer).map(Some)
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct AutoDeploySettingsResponse {
    pub enabled: bool,
    pub watch_paths: Vec<String>,
    pub cleanup_stale_deployments: bool,
    pub webhook_path: String,
    pub webhook_token: String,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct ServiceSettingsResponse {
    pub service_id: String,
    pub resource_kind: String,
    pub github_url: String,
    pub branch: String,
    pub env_vars: Vec<EditableEnvVarResponse>,
    pub rollout_strategy: String,
    pub auto_deploy: AutoDeploySettingsResponse,
    pub service: ServiceSettingsServiceResponse,
}

/// one changed field in an update preview (values are masked like the
/// settings endpoint, so secrets never appear)
#[derive(Debug, Serialize, ToSchema)]
pub struct ServiceUpdateFieldChange {
    /// dotted path, e.g. `service.domains` or `env_vars.DATABASE_URL`
    pub field: String,
    /// value before the update; null when the entry is new
    pub from: Option<serde_json::Value>,
    /// value after the update; null when the entry is removed
    pub to: Option<serde_json::Value>,
}

/// what an update would change, returned by the preview endpoint
#[derive(Debug, Serialize, ToSchema)]
pub struct ServiceUpdatePreview {
    /// fields that would change; empty when the request is a no-op
    pub changes: Vec<ServiceUpdateFieldChange>,
    /// settings as they would look after the update (secrets masked)
    pub settings: ServiceSettingsResponse,
}

/// a validated update ready to be applied or previewed
struct ServiceUpdatePlan {
    app: App,
    previous_service: ContainerService,
    updated_service: ContainerService,
    mount_migrations: Vec<shared_mounts::MountMigration>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct AutoDeploySettingsRequest {
    pub enabled: Option<bool>,
    pub watch_paths: Option<Vec<String>>,
    pub cleanup_stale_deployments: Option<bool>,
    pub regenerate_webhook_token: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct UpdateServiceRequest {
    pub github_url: Option<String>,
    pub branch: Option<String>,
    pub env_vars: Option<Vec<EnvVarRequest>>,
    pub rollout_strategy: Option<String>,
    pub auto_deploy: Option<AutoDeploySettingsRequest>,
    pub service: Option<ServiceRequest>,
    /// direct host-port exposure for a managed database or queue. absent
    /// leaves it unchanged; this field is not valid for app services.
    pub networking: Option<ManagedNetworkingRequest>,
    /// resource limits for a managed database or queue. absent leaves them
    /// unchanged; null inside this object clears that explicit limit.
    pub resources: Option<ManagedResourcesRequest>,
}

/// direct host-port exposure settings for managed databases and queues.
/// port fields use tri-state semantics: absent keeps the current port, null
/// unpublishes it, and a number publishes that host port. newly published
/// ports are loopback-only unless the matching public flag is set to true.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ManagedNetworkingRequest {
    #[serde(default, deserialize_with = "deserialize_present")]
    #[schema(value_type = Option<u16>)]
    pub external_port: Option<Option<u16>>,
    pub external_port_public: Option<bool>,
    #[serde(default, deserialize_with = "deserialize_present")]
    #[schema(value_type = Option<u16>)]
    pub proxy_external_port: Option<Option<u16>>,
    pub proxy_external_port_public: Option<bool>,
}

/// explicit resource limits for managed databases and queues. fields are
/// tri-state: absent keeps the current value, null clears it, and a number
/// sets it. cleared values then follow the service's legacy/fallback state.
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ManagedResourcesRequest {
    #[serde(default, deserialize_with = "deserialize_present")]
    #[schema(value_type = Option<u64>)]
    pub memory_limit_mb: Option<Option<u64>>,
    #[serde(default, deserialize_with = "deserialize_present")]
    #[schema(value_type = Option<f64>)]
    pub cpu_limit: Option<Option<f64>>,
    #[serde(default, deserialize_with = "deserialize_present")]
    #[schema(value_type = Option<i64>)]
    pub pids_limit: Option<Option<i64>>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct HttpRequestLogResponse {
    pub domain: String,
    pub method: String,
    pub path: String,
    pub status: u16,
    pub upstream: String,
    pub protocol: String,
    pub created_at: String,
}

/// asks for the stored value of one secret environment variable
#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct RevealEnvVarRequest {
    pub key: String,
    /// `service` (default) for the service's own variables, `shared` for
    /// the project's
    pub scope: Option<String>,
}

#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RevealEnvVarResponse {
    pub key: String,
    pub value: String,
}

/// newly rotated deploy webhook secret; shown only in this response
#[derive(Debug, Clone, Serialize, ToSchema)]
pub struct RotateDeployWebhookResponse {
    pub webhook_token: String,
    pub webhook_path: String,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct EnvVarRequest {
    pub key: String,
    pub value: String,
    pub secret: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct HealthCheckRequest {
    pub path: String,
    pub interval_secs: Option<u32>,
    pub timeout_secs: Option<u32>,
    pub retries: Option<u32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, ToSchema)]
pub struct ServiceMountRequest {
    pub name: String,
    pub target: String,
    pub read_only: Option<bool>,
    /// absolute host path to bind instead of a managed volume (admin only)
    #[serde(default)]
    pub host_path: Option<String>,
    /// share the volume with every service in the project that mounts the
    /// same name
    #[serde(default)]
    pub shared: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ServiceRegistryAuthRequest {
    pub server: Option<String>,
    pub username: Option<String>,
    pub password: Option<String>,
}

#[derive(Debug, Clone, Deserialize, ToSchema)]
pub struct ServiceRequest {
    pub name: String,
    pub image: Option<String>,
    pub service_type: Option<String>,
    pub port: u16,
    pub expose_http: Option<bool>,
    pub domains: Option<Vec<String>>,
    pub domain: Option<String>,
    pub http_only_domains: Option<Vec<String>>,
    /// custom domains to serve through the cloudflare tunnel. entries must
    /// be in `domains`; absent keeps the current selection
    pub cloudflare_domains: Option<Vec<String>>,
    pub additional_ports: Option<Vec<u16>>,
    pub replicas: Option<u32>,
    pub memory_limit_mb: Option<u64>,
    pub cpu_limit: Option<f64>,
    /// explicit docker pids limit; -1 means unlimited. omitted/null leaves it unset
    pub pids_limit: Option<i64>,
    pub depends_on: Option<Vec<String>>,
    pub health_check: Option<HealthCheckRequest>,
    pub restart_policy: Option<String>,
    pub registry_auth: Option<ServiceRegistryAuthRequest>,
    pub env_vars: Option<Vec<EnvVarRequest>>,
    pub build_context: Option<String>,
    pub dockerfile_path: Option<String>,
    pub build_target: Option<String>,
    /// let dockerfile `RUN` steps use the network, e.g. to install packages.
    /// off for new services; absent keeps the current value
    pub build_network: Option<bool>,
    pub build_args: Option<Vec<EnvVarRequest>>,
    pub command: Option<Vec<String>>,
    pub entrypoint: Option<Vec<String>>,
    pub working_dir: Option<String>,
    pub schedule: Option<String>,
    pub mounts: Option<Vec<ServiceMountRequest>>,
    /// free-text description (max 4000 chars). absent keeps the current
    /// value, null clears it
    #[serde(default, deserialize_with = "deserialize_present")]
    #[schema(value_type = Option<String>)]
    pub notes: Option<Option<String>>,
    /// http basic auth for the service's domains. absent keeps the current
    /// value, null (or a null/empty username) disables it
    #[serde(default, deserialize_with = "deserialize_present")]
    #[schema(value_type = Option<BasicAuthRequest>)]
    pub basic_auth: Option<Option<BasicAuthRequest>>,
    /// require a containr login for the service's domains. absent keeps
    /// the current value, null disables it
    #[serde(default, deserialize_with = "deserialize_present")]
    #[schema(value_type = Option<LoginGateRequest>)]
    pub login_gate: Option<Option<LoginGateRequest>>,
    /// published host ports. absent keeps the current mappings
    pub port_mappings: Option<Vec<PortMappingRequest>>,
    /// config files mounted read-only. absent keeps the current files
    #[serde(default)]
    pub files: Option<Vec<ConfigFileRequest>>,
}

#[derive(Debug, Deserialize, ToSchema)]
#[serde(tag = "source", rename_all = "snake_case")]
pub enum CreateServiceRequest {
    GitRepository {
        name: String,
        github_url: String,
        branch: Option<String>,
        env_vars: Option<Vec<EnvVarRequest>>,
        service: Box<ServiceRequest>,
        rollout_strategy: Option<String>,
        /// owned project (app) id; when set the service is appended to
        /// that project and `name` is ignored
        group_id: Option<String>,
        /// queue the initial deployment (default true). when false an
        /// empty github_url and image are allowed; deploy later via
        /// /deploy/upload or /deploy/dockerfile
        deploy: Option<bool>,
    },
    Template {
        name: String,
        template: String,
        version: Option<String>,
        memory_limit_mb: Option<u64>,
        cpu_limit: Option<f64>,
        /// explicit docker pids limit; managed databases receive no fallback pids limit
        pids_limit: Option<i64>,
        group_id: Option<String>,
    },
    /// creates one project with several image-based services
    Stack {
        name: String,
        env_vars: Option<Vec<EnvVarRequest>>,
        services: Vec<ServiceRequest>,
        /// owned project (app) id; when set the services are appended to
        /// that project and `name` is ignored
        group_id: Option<String>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    Restart,
}

impl ServiceAction {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "start" => Some(Self::Start),
            "stop" => Some(Self::Stop),
            "restart" => Some(Self::Restart),
            _ => None,
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Start => "start",
            Self::Stop => "stop",
            Self::Restart => "restart",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TemplateKind {
    Postgresql,
    Redis,
    Mariadb,
    Qdrant,
    Rabbitmq,
}

impl TemplateKind {
    pub fn parse(value: &str) -> Option<Self> {
        match value.trim().to_ascii_lowercase().as_str() {
            "postgres" | "postgresql" => Some(Self::Postgresql),
            "redis" | "valkey" => Some(Self::Redis),
            "mariadb" | "mysql" => Some(Self::Mariadb),
            "qdrant" => Some(Self::Qdrant),
            "rabbitmq" => Some(Self::Rabbitmq),
            _ => None,
        }
    }

    #[allow(dead_code)]
    fn api_name(self) -> &'static str {
        match self {
            Self::Postgresql => "postgresql",
            Self::Redis => "redis",
            Self::Mariadb => "mariadb",
            Self::Qdrant => "qdrant",
            Self::Rabbitmq => "rabbitmq",
        }
    }

    fn is_queue(self) -> bool {
        matches!(self, Self::Rabbitmq)
    }
}

enum OwnedServiceRecord {
    App {
        app: App,
        service: Box<ContainerService>,
    },
    ManagedDatabase(ManagedDatabase),
    ManagedQueue(ManagedQueue),
}

pub fn supported_template_message() -> &'static str {
    "invalid template. supported: postgresql, redis, mariadb, qdrant, rabbitmq"
}

impl InventoryServiceResponse {
    fn from_inventory(
        service: &ServiceInventoryItem,
        proxy: &ProxyConfig,
        runtime: &RuntimeConfig,
    ) -> Self {
        let public_ip = proxy.public_ip.as_deref();
        let resource_resolution = resolve_resource_limits(
            service.memory_limit,
            service.cpu_limit,
            service.pids_limit,
            service.legacy_no_default_limits,
            runtime,
            service.resource_kind != ServiceResourceKind::ManagedDatabase,
        );
        Self {
            id: service.id.to_string(),
            group_id: service.group_id.map(|value| value.to_string()),
            project_id: service.project_id.map(|value| value.to_string()),
            project_name: service.project_name.clone(),
            resource_kind: service.resource_kind.as_str().to_string(),
            service_type: service.service_type_name().to_string(),
            name: service.name.clone(),
            image: service.image.clone(),
            status: service.status.as_str().to_string(),
            network_name: service.network_name.clone(),
            internal_host: service.internal_host.clone(),
            port: service.port,
            external_port: service.external_port,
            external_port_public: service.external_port_public,
            proxy_port: service.proxy_port,
            proxy_external_port: service.proxy_external_port,
            proxy_external_port_public: service.proxy_external_port_public,
            public_ip: normalize_public_ip(public_ip),
            connection_string: service.connection_string.clone(),
            proxy_connection_string: service.proxy_connection_string.clone(),
            domains: service.domains.clone(),
            http_only_domains: service.http_only_domains.clone(),
            cloudflare_domains: service.cloudflare_domains.clone(),
            default_urls: build_default_urls(service, proxy),
            schedule: service.schedule.clone(),
            resource_limits: ResourceLimitsResponse::new(
                &resource_resolution,
                service.memory_limit,
                service.cpu_limit,
                service.pids_limit,
                service.legacy_no_default_limits,
                runtime,
            ),
            notes: service.notes.clone(),
            port_mappings: service
                .port_mappings
                .iter()
                .map(PortMappingResponse::from)
                .collect(),
            public_http: service.public_http,
            desired_instances: service.desired_instances,
            running_instances: service.running_instances,
            deployment_id: service.deployment_id.map(|value| value.to_string()),
            container_ids: service.container_ids.clone(),
            pitr_enabled: service.pitr_enabled,
            proxy_enabled: service.proxy_enabled,
            created_at: service.created_at.to_rfc3339(),
            updated_at: service.updated_at.to_rfc3339(),
        }
    }
}

impl From<&HttpRequestLog> for HttpRequestLogResponse {
    fn from(log: &HttpRequestLog) -> Self {
        Self {
            domain: log.domain.clone(),
            method: log.method.clone(),
            path: log.path.clone(),
            status: log.status,
            upstream: log.upstream.clone(),
            protocol: log.protocol.clone(),
            created_at: log.created_at.to_rfc3339(),
        }
    }
}

#[derive(Clone)]
pub struct ServiceSvc {
    state: AppState,
}

impl ServiceSvc {
    pub fn new(state: AppState) -> Self {
        Self { state }
    }

    pub async fn create_service(
        &self,
        user_id: Uuid,
        req: CreateServiceRequest,
        via: DeploymentChannel,
    ) -> ApiResult<InventoryServiceResponse> {
        let config = self.state.config.read().await.clone();
        let service_id = match req {
            CreateServiceRequest::GitRepository {
                name,
                github_url,
                branch,
                env_vars,
                service,
                rollout_strategy,
                group_id,
                deploy,
            } => {
                let deploy = deploy.unwrap_or(true);
                match non_empty(group_id) {
                    Some(group_id) => {
                        let mut service = *service;
                        if service.name.trim().is_empty() {
                            service.name = name;
                        }
                        self.add_services_to_project(
                            &config,
                            user_id,
                            &group_id,
                            ProjectAddition {
                                github_url: Some(github_url),
                                branch,
                                env_vars,
                                services: vec![service],
                                require_images: false,
                                deploy,
                            },
                            via,
                        )
                        .await?
                    }
                    None => {
                        self.create_repository_service(
                            &config,
                            user_id,
                            name,
                            github_url,
                            branch,
                            env_vars,
                            *service,
                            rollout_strategy,
                            deploy,
                            via,
                        )
                        .await?
                    }
                }
            }
            CreateServiceRequest::Template {
                name,
                template,
                version,
                memory_limit_mb,
                cpu_limit,
                pids_limit,
                group_id,
            } => {
                self.create_template_service(
                    &config,
                    user_id,
                    name,
                    template,
                    version,
                    memory_limit_mb,
                    cpu_limit,
                    pids_limit,
                    group_id,
                )
                .await?
            }
            CreateServiceRequest::Stack {
                name,
                env_vars,
                services,
                group_id,
            } => match non_empty(group_id) {
                Some(group_id) => {
                    self.add_services_to_project(
                        &config,
                        user_id,
                        &group_id,
                        ProjectAddition {
                            github_url: None,
                            branch: None,
                            env_vars,
                            services,
                            require_images: true,
                            deploy: true,
                        },
                        via,
                    )
                    .await?
                }
                None => {
                    self.create_stack_service(
                        &config, user_id, name, env_vars, services, via,
                    )
                    .await?
                }
            },
        };

        self.service_response(
            user_id,
            service_id,
            &config.proxy,
            &config.runtime,
        )
    }

    pub async fn list_services(
        &self,
        user_id: Uuid,
        query: ListServicesQuery,
    ) -> ApiResult<Vec<InventoryServiceResponse>> {
        let config = self.state.config.read().await.clone();
        let group_id =
            resolve_group_id(&self.state, user_id, query.group_id.as_deref())?;
        let inventory = self
            .state
            .db
            .list_service_inventory_by_owner_and_group(user_id, group_id)
            .map_err(internal_error)?;

        Ok(inventory
            .iter()
            .map(|service| {
                InventoryServiceResponse::from_inventory(
                    service,
                    &config.proxy,
                    &config.runtime,
                )
            })
            .collect())
    }

    pub async fn get_service(
        &self,
        user_id: Uuid,
        service_id: Uuid,
    ) -> ApiResult<InventoryServiceResponse> {
        let config = self.state.config.read().await.clone();
        self.service_response(
            user_id,
            service_id,
            &config.proxy,
            &config.runtime,
        )
    }

    /// returns the real value of a (usually secret) environment variable.
    /// settings responses mask secrets, so the ui calls this on demand
    pub fn reveal_env_var(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        req: RevealEnvVarRequest,
    ) -> ApiResult<RevealEnvVarResponse> {
        let (app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let key = req.key.trim();
        let vars = match req.scope.as_deref().map(str::trim) {
            None | Some("") | Some("service") => &service.env_vars,
            Some("shared") => &app.env_vars,
            Some(other) => {
                return Err(bad_request(format!(
                    "unknown scope {}; use service or shared",
                    other
                )));
            }
        };
        let var = vars.iter().find(|var| var.key == key).ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: format!("variable {} not found", key),
                }),
            )
        })?;
        info!(
            user_id = %user_id,
            service_id = %service_id,
            key = %key,
            "revealed environment variable"
        );
        Ok(RevealEnvVarResponse {
            key: var.key.clone(),
            value: var.value.clone(),
        })
    }

    pub async fn get_service_settings(
        &self,
        user_id: Uuid,
        service_id: Uuid,
    ) -> ApiResult<ServiceSettingsResponse> {
        let (mut app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let webhook_token_missing = app
            .deploy_webhook_token
            .as_deref()
            .map(str::trim)
            .unwrap_or_default()
            .is_empty();
        app.ensure_deploy_webhook_token();
        if webhook_token_missing {
            self.state.db.save_app(&app).map_err(internal_error)?;
        }

        Ok(settings_response(&app, &service))
    }

    /// rotates the deploy webhook token and returns the new secret once.
    /// settings and mcp reads only ever expose the redacted form.
    pub fn rotate_deploy_webhook_token(
        &self,
        user_id: Uuid,
        service_id: Uuid,
    ) -> ApiResult<RotateDeployWebhookResponse> {
        let (mut app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let secret = app.rotate_deploy_webhook_token();
        app.updated_at = Utc::now();
        self.state.db.save_app(&app).map_err(internal_error)?;
        info!(
            user_id = %user_id,
            service_id = %service_id,
            "rotated deploy webhook token"
        );
        Ok(RotateDeployWebhookResponse {
            webhook_token: secret.clone(),
            webhook_path: format!(
                "/webhooks/deploy/{}?token={}",
                service.id, secret
            ),
        })
    }

    /// resolves what an update would change without persisting anything:
    /// validations, mount migrations and field-level diff included
    pub async fn preview_service_update(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        req: UpdateServiceRequest,
    ) -> ApiResult<ServiceUpdatePreview> {
        let (before_app, before_service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let plan = self.plan_service_update(user_id, service_id, req).await?;

        let mut changes = Vec::new();
        let before = serde_json::to_value(settings_response(
            &before_app,
            &before_service,
        ))
        .map_err(internal_error)?;
        let after = serde_json::to_value(settings_response(
            &plan.app,
            &plan.updated_service,
        ))
        .map_err(internal_error)?;
        diff_settings_values("", &before, &after, &mut changes);

        // masked secret values compare equal, so flag real secret changes
        // separately using the unmasked values
        let secret_changes: &[(&str, &[EnvVar], &[EnvVar])] = &[
            ("env_vars", &before_app.env_vars, &plan.app.env_vars),
            (
                "service.env_vars",
                &before_service.env_vars,
                &plan.updated_service.env_vars,
            ),
        ];
        for (prefix, before, after) in secret_changes {
            for after_var in *after {
                let changed = before
                    .iter()
                    .find(|var| var.key == after_var.key)
                    .is_some_and(|var| {
                        var.secret && var.value != after_var.value
                    });
                if changed {
                    changes.push(ServiceUpdateFieldChange {
                        field: format!("{}.{}", prefix, after_var.key),
                        from: Some(Value::String(SECRET_MASK.to_string())),
                        to: Some(Value::String(format!(
                            "{} (updated)",
                            SECRET_MASK
                        ))),
                    });
                }
            }
        }
        let secret_changes: &[(&str, &[BuildArg], &[BuildArg])] = &[(
            "service.build_args",
            &before_service.build_args,
            &plan.updated_service.build_args,
        )];
        for (prefix, before, after) in secret_changes {
            for after_var in *after {
                let changed = before
                    .iter()
                    .find(|var| var.key == after_var.key)
                    .is_some_and(|var| {
                        var.secret && var.value != after_var.value
                    });
                if changed {
                    changes.push(ServiceUpdateFieldChange {
                        field: format!("{}.{}", prefix, after_var.key),
                        from: Some(Value::String(SECRET_MASK.to_string())),
                        to: Some(Value::String(format!(
                            "{} (updated)",
                            SECRET_MASK
                        ))),
                    });
                }
            }
        }
        if let (Some(before_auth), Some(after_auth)) = (
            before_service.registry_auth.as_ref(),
            plan.updated_service.registry_auth.as_ref(),
        ) {
            if before_auth.password != after_auth.password {
                changes.push(ServiceUpdateFieldChange {
                    field: "service.registry_auth.password".to_string(),
                    from: Some(Value::String(SECRET_MASK.to_string())),
                    to: Some(Value::String(format!(
                        "{} (updated)",
                        SECRET_MASK
                    ))),
                });
            }
        }
        changes.sort_by(|a, b| a.field.cmp(&b.field));

        Ok(ServiceUpdatePreview {
            changes,
            settings: settings_response(&plan.app, &plan.updated_service),
        })
    }

    /// applies the request to a resolved app and validates the result.
    /// nothing is persisted and no side effects run — the caller decides
    /// whether to apply the plan or only preview it
    async fn plan_service_update(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        req: UpdateServiceRequest,
    ) -> ApiResult<ServiceUpdatePlan> {
        let config = self.state.config.read().await.clone();
        let (mut app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let previous_service = service.clone();
        let previous_github_url = app.github_url.trim().to_string();

        if let Some(github_url) = req.github_url {
            app.github_url = validate_source_url(&github_url)?.to_string();
        }

        if let Some(branch) = req.branch {
            let branch = branch.trim();
            if branch.is_empty() {
                return Err(bad_request("branch cannot be empty"));
            }
            app.branch = branch.to_string();
        }

        if let Some(env_vars) = req.env_vars {
            app.env_vars = build_app_env_vars(Some(env_vars), &app.env_vars)?;
        }

        app.rollout_strategy = resolve_rollout_strategy(
            req.rollout_strategy.as_deref(),
            app.rollout_strategy,
        )?;

        if let Some(auto_deploy) = req.auto_deploy {
            if let Some(enabled) = auto_deploy.enabled {
                app.auto_deploy_enabled = enabled;
            }
            if let Some(watch_paths) = auto_deploy.watch_paths {
                app.auto_deploy_watch_paths =
                    normalize_watch_paths(watch_paths)?;
            }
            if let Some(cleanup_stale_deployments) =
                auto_deploy.cleanup_stale_deployments
            {
                app.auto_deploy_cleanup_stale_deployments =
                    cleanup_stale_deployments;
            }
            if auto_deploy.regenerate_webhook_token == Some(true) {
                app.deploy_webhook_token = None;
                app.ensure_deploy_webhook_token();
            }
        }

        if let Some(updated_service_request) = req.service {
            let service_requests = app
                .services
                .iter()
                .map(|existing_service| {
                    if existing_service.id == service_id {
                        updated_service_request.clone()
                    } else {
                        service_request_from_model(existing_service)
                    }
                })
                .collect::<Vec<_>>();
            // build_services matches by name, so carry the rename onto the
            // existing record to keep the service id stable
            let mut existing_services = app.services.clone();
            if let Some(target) = existing_services
                .iter_mut()
                .find(|candidate| candidate.id == service_id)
            {
                target.name = updated_service_request.name.trim().to_string();
            }
            let is_admin = self.user_is_admin(user_id)?;
            app.services = build_services(
                &config,
                app.id,
                &existing_services,
                service_requests,
                is_admin,
            )?;
        }

        // services without a repo are deployed by upload/dockerfile, so
        // only reject clearing a repo that source builds still depend on
        if app.requires_source_checkout()
            && app.github_url.trim().is_empty()
            && !previous_github_url.is_empty()
        {
            return Err(bad_request(
                "github_url is required when a service needs a source build",
            ));
        }

        let updated_service = app
            .services
            .iter()
            .find(|candidate| candidate.id == service_id)
            .cloned()
            .ok_or_else(|| internal_error("updated service not found"))?;
        validate_port_mappings(&self.state, &config, &app)?;
        validate_app_service_domains(&self.state, &config, &app).await?;
        // a volume switched between per-service and shared keeps its data
        let mount_migrations = shared_mounts::plan(
            &self.state.data_dir,
            app.id,
            &previous_service,
            &updated_service,
        )?;

        Ok(ServiceUpdatePlan {
            app,
            previous_service,
            updated_service,
            mount_migrations,
        })
    }

    /// applies direct host-port exposure changes for managed databases and
    /// queues. running services are recreated immediately because docker port
    /// bindings cannot be edited in place.
    async fn update_managed_networking(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        networking: ManagedNetworkingRequest,
    ) -> ApiResult<InventoryServiceResponse> {
        let config = self.state.config.read().await.clone();
        match resolve_owned_service_record(&self.state, user_id, service_id)? {
            OwnedServiceRecord::App { .. } => Err(bad_request(
                "app services configure direct ports with service.port_mappings",
            )),
            OwnedServiceRecord::ManagedDatabase(mut database) => {
                if database.db_type != DatabaseType::Postgresql
                    && networking.proxy_external_port.is_some()
                {
                    return Err(bad_request(
                        "only postgresql databases have a proxy port",
                    ));
                }
                let old_ports = (
                    database.external_port,
                    database.external_port_public,
                    database.proxy_external_port,
                    database.proxy_external_port_public,
                );
                apply_managed_port(
                    networking.external_port,
                    networking.external_port_public,
                    &mut database.external_port,
                    &mut database.external_port_public,
                )?;
                apply_managed_port(
                    networking.proxy_external_port,
                    networking.proxy_external_port_public,
                    &mut database.proxy_external_port,
                    &mut database.proxy_external_port_public,
                )?;
                validate_managed_networking(
                    &self.state,
                    &config,
                    database.id,
                    database.external_port,
                    database.proxy_external_port,
                )?;
                let new_ports = (
                    database.external_port,
                    database.external_port_public,
                    database.proxy_external_port,
                    database.proxy_external_port_public,
                );
                if new_ports != old_ports {
                    database.updated_at = Utc::now();
                    self.state
                        .db
                        .save_managed_database(&database)
                        .map_err(internal_error)?;
                    if database.status == ServiceStatus::Running {
                        run_database_action(
                            &self.state,
                            ServiceAction::Restart,
                            &mut database,
                        )
                        .await?;
                    }
                }
                self.service_response(user_id, service_id, &config.proxy, &config.runtime)
            }
            OwnedServiceRecord::ManagedQueue(mut queue) => {
                if networking.proxy_external_port.is_some()
                    || networking.proxy_external_port_public.is_some()
                {
                    return Err(bad_request("queues do not have a proxy port"));
                }
                let old_ports = (queue.external_port, queue.external_port_public);
                apply_managed_port(
                    networking.external_port,
                    networking.external_port_public,
                    &mut queue.external_port,
                    &mut queue.external_port_public,
                )?;
                validate_managed_networking(
                    &self.state,
                    &config,
                    queue.id,
                    queue.external_port,
                    None,
                )?;
                let new_ports = (queue.external_port, queue.external_port_public);
                if new_ports != old_ports {
                    queue.updated_at = Utc::now();
                    self.state
                        .db
                        .save_managed_queue(&queue)
                        .map_err(internal_error)?;
                    if queue.status == ServiceStatus::Running {
                        run_queue_action(
                            &self.state,
                            ServiceAction::Restart,
                            &mut queue,
                        )
                        .await?;
                    }
                }
                self.service_response(user_id, service_id, &config.proxy, &config.runtime)
            }
        }
    }

    /// applies explicit resource limit changes to a managed database or
    /// queue. running services are recreated because docker resource limits
    /// cannot be edited in place.
    async fn update_managed_resources(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        resources: ManagedResourcesRequest,
    ) -> ApiResult<InventoryServiceResponse> {
        let config = self.state.config.read().await.clone();
        match resolve_owned_service_record(&self.state, user_id, service_id)? {
            OwnedServiceRecord::App { .. } => Err(bad_request(
                "app services configure resources with service memory_limit_mb, cpu_limit and pids_limit",
            )),
            OwnedServiceRecord::ManagedDatabase(mut database) => {
                let changed = apply_managed_resources(
                    &resources,
                    &mut database.memory_limit,
                    &mut database.cpu_limit,
                    &mut database.pids_limit,
                )?;
                if changed {
                    if database.memory_limit.is_some()
                        || database.cpu_limit.is_some()
                        || database.pids_limit.is_some()
                    {
                        database.legacy_no_default_limits = false;
                    }
                    database.updated_at = Utc::now();
                    self.state
                        .db
                        .save_managed_database(&database)
                        .map_err(internal_error)?;
                    if database.status == ServiceStatus::Running {
                        run_database_action(
                            &self.state,
                            ServiceAction::Restart,
                            &mut database,
                        )
                        .await?;
                    }
                }
                self.service_response(user_id, service_id, &config.proxy, &config.runtime)
            }
            OwnedServiceRecord::ManagedQueue(mut queue) => {
                let changed = apply_managed_resources(
                    &resources,
                    &mut queue.memory_limit,
                    &mut queue.cpu_limit,
                    &mut queue.pids_limit,
                )?;
                if changed {
                    if queue.memory_limit.is_some()
                        || queue.cpu_limit.is_some()
                        || queue.pids_limit.is_some()
                    {
                        queue.legacy_no_default_limits = false;
                    }
                    queue.updated_at = Utc::now();
                    self.state
                        .db
                        .save_managed_queue(&queue)
                        .map_err(internal_error)?;
                    if queue.status == ServiceStatus::Running {
                        run_queue_action(
                            &self.state,
                            ServiceAction::Restart,
                            &mut queue,
                        )
                        .await?;
                    }
                }
                self.service_response(user_id, service_id, &config.proxy, &config.runtime)
            }
        }
    }

    pub async fn update_service(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        req: UpdateServiceRequest,
    ) -> ApiResult<InventoryServiceResponse> {
        if let Some(resources) = req.resources.clone() {
            if req.networking.is_some()
                || req.github_url.is_some()
                || req.branch.is_some()
                || req.env_vars.is_some()
                || req.rollout_strategy.is_some()
                || req.auto_deploy.is_some()
                || req.service.is_some()
            {
                return Err(bad_request(
                    "managed resources must be updated in their own request",
                ));
            }
            return self
                .update_managed_resources(user_id, service_id, resources)
                .await;
        }
        if let Some(networking) = req.networking.clone() {
            if req.github_url.is_some()
                || req.branch.is_some()
                || req.env_vars.is_some()
                || req.rollout_strategy.is_some()
                || req.auto_deploy.is_some()
                || req.service.is_some()
            {
                return Err(bad_request(
                    "managed networking cannot be updated in the same request as app service settings",
                ));
            }
            return self
                .update_managed_networking(user_id, service_id, networking)
                .await;
        }
        let config = self.state.config.read().await.clone();
        let plan = self.plan_service_update(user_id, service_id, req).await?;
        let ServiceUpdatePlan {
            mut app,
            previous_service,
            updated_service,
            mount_migrations,
        } = plan;

        let moved = shared_mounts::apply(mount_migrations).await?;
        app.updated_at = Utc::now();
        if let Err(save_error) = self.state.db.save_app(&app) {
            shared_mounts::undo(moved).await;
            return Err(internal_error(save_error));
        }

        if previous_service.replicas != updated_service.replicas {
            reconcile_app_service_replicas(
                &self.state,
                &app,
                &updated_service,
                resolve_encryption_secret(&config),
            )
            .await?;
        }

        if previous_service.is_public_http() || updated_service.is_public_http()
        {
            refresh_proxy_routes(&self.state, app.id).await;
        }

        let managed_certificate_domains = app.managed_certificate_domains();
        if !managed_certificate_domains.is_empty() {
            if let Some(tx) = &self.state.cert_request_tx {
                for domain in managed_certificate_domains {
                    let _ = tx.try_send(domain);
                }
            } else {
                warn!(
                    "certificate issuance not available for updated app domain"
                );
            }
        }

        self.service_response(
            user_id,
            updated_service.id,
            &config.proxy,
            &config.runtime,
        )
    }

    pub async fn get_service_logs(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        tail: usize,
    ) -> ApiResult<ServiceLogsResponse> {
        let config = self.state.config.read().await.clone();
        let logs = match resolve_owned_service_record(
            &self.state,
            user_id,
            service_id,
        )? {
            OwnedServiceRecord::App { app, service } => {
                get_app_service_logs(
                    &self.state,
                    &app,
                    &service,
                    tail,
                    resolve_encryption_secret(&config),
                )
                .await?
            }
            OwnedServiceRecord::ManagedDatabase(database) => {
                DatabaseManager::new()
                    .get_logs(&database, tail)
                    .await
                    .map_err(|error| {
                        service_manager_error("read service logs", error)
                    })?
            }
            OwnedServiceRecord::ManagedQueue(queue) => {
                let Some(container_id) = queue.container_id.as_deref() else {
                    return Ok(ServiceLogsResponse {
                        logs: String::new(),
                    });
                };
                DockerContainerManager::new()
                    .get_logs(container_id, tail)
                    .await
                    .map_err(|error| {
                        service_manager_error("read service logs", error)
                    })?
            }
        };

        Ok(ServiceLogsResponse { logs })
    }

    pub fn list_http_request_logs(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        limit: usize,
        offset: usize,
    ) -> ApiResult<Vec<HttpRequestLogResponse>> {
        let (_, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        if !service.is_public_http() {
            return Err(bad_request(
                "http request logs are only available for public web services",
            ));
        }

        let logs = self
            .state
            .db
            .list_http_request_logs(service_id, limit, offset)
            .map_err(internal_error)?;
        Ok(logs.iter().map(HttpRequestLogResponse::from).collect())
    }

    pub async fn run_action(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        action: ServiceAction,
    ) -> ApiResult<InventoryServiceResponse> {
        let config = self.state.config.read().await.clone();

        match resolve_owned_service_record(&self.state, user_id, service_id)? {
            OwnedServiceRecord::App { app, service } => match action {
                ServiceAction::Start => {
                    start_app_service(
                        &self.state,
                        &app,
                        &service,
                        resolve_encryption_secret(&config),
                    )
                    .await?;
                }
                ServiceAction::Stop => {
                    stop_app_service(
                        &self.state,
                        &app,
                        &service,
                        resolve_encryption_secret(&config),
                    )
                    .await?;
                }
                ServiceAction::Restart => {
                    if service.is_cron_job() {
                        return Err(bad_request(
                            "cron jobs are scheduled and cannot be restarted manually",
                        ));
                    }
                    stop_app_service(
                        &self.state,
                        &app,
                        &service,
                        resolve_encryption_secret(&config),
                    )
                    .await?;
                    start_app_service(
                        &self.state,
                        &app,
                        &service,
                        resolve_encryption_secret(&config),
                    )
                    .await?;
                }
            },
            OwnedServiceRecord::ManagedDatabase(mut database) => {
                run_database_action(&self.state, action, &mut database).await?;
            }
            OwnedServiceRecord::ManagedQueue(mut queue) => {
                run_queue_action(&self.state, action, &mut queue).await?;
            }
        }

        self.service_response(
            user_id,
            service_id,
            &config.proxy,
            &config.runtime,
        )
    }

    pub async fn delete_service(
        &self,
        user_id: Uuid,
        service_id: Uuid,
    ) -> ApiResult<()> {
        let config = self.state.config.read().await.clone();

        match resolve_owned_service_record(&self.state, user_id, service_id)? {
            OwnedServiceRecord::App { app, service } => {
                delete_app_service(
                    &self.state,
                    &config,
                    &app,
                    &service,
                    resolve_encryption_secret(&config),
                )
                .await?;
            }
            OwnedServiceRecord::ManagedDatabase(mut database) => {
                let _ =
                    DatabaseManager::new().stop_database(&mut database).await;
                let database_root = database.root_path();
                if database_root.starts_with(&config.storage.data_dir) {
                    let _ = tokio::fs::remove_dir_all(&database_root).await;
                }
                self.state
                    .db
                    .delete_managed_database(database.id)
                    .map_err(internal_error)?;
            }
            OwnedServiceRecord::ManagedQueue(mut queue) => {
                let _ = QueueManager::new().stop_queue(&mut queue).await;
                let queue_root = queue.root_path();
                if queue_root.starts_with(&config.storage.data_dir) {
                    let _ = tokio::fs::remove_dir_all(&queue_root).await;
                }
                self.state
                    .db
                    .delete_managed_queue(queue.id)
                    .map_err(internal_error)?;
            }
        }

        Ok(())
    }

    pub fn list_service_deployments(
        &self,
        user_id: Uuid,
        service_id: Uuid,
    ) -> ApiResult<Vec<DeploymentResponse>> {
        let (app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let deployments = sort_deployments_desc(
            self.state
                .db
                .list_deployments_by_app(app.id)
                .map_err(internal_error)?,
        );

        Ok(deployments
            .iter()
            .filter(|deployment| {
                deployment_is_for_service(deployment, &service)
            })
            .map(|deployment| {
                deployment_response_for_service(deployment, &service)
            })
            .collect())
    }

    pub fn resolve_owned_app_service(
        &self,
        user_id: Uuid,
        service_id: Uuid,
    ) -> ApiResult<(App, ContainerService)> {
        resolve_owned_app_service_record(&self.state, user_id, service_id)
    }

    pub fn get_service_deployment(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        deployment_id: Uuid,
    ) -> ApiResult<DeploymentResponse> {
        let (app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let deployment = self
            .state
            .db
            .get_deployment(deployment_id)
            .map_err(internal_error)?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(ErrorResponse {
                        error: "deployment not found".to_string(),
                    }),
                )
            })?;

        if deployment.app_id != app.id
            || !deployment_has_service_image(&deployment, &service)
        {
            return Err((
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "deployment not found".to_string(),
                }),
            ));
        }

        Ok(deployment_response_for_service(&deployment, &service))
    }

    pub async fn trigger_service_deployment(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        body: Option<DeploymentTriggerRequest>,
        via: DeploymentChannel,
    ) -> ApiResult<DeploymentResponse> {
        let (app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        if app.requires_source_checkout() && app.github_url.trim().is_empty() {
            return Err(bad_request(
                "this service has no source; deploy it by uploading code or a \
                 Dockerfile",
            ));
        }
        let trigger = body;
        let commit_sha = trigger
            .as_ref()
            .and_then(|value| value.commit_sha.clone())
            .unwrap_or_else(|| "manual".to_string());
        let commit_message = trigger
            .as_ref()
            .and_then(|value| value.commit_message.clone())
            .or_else(|| Some("manual deployment".to_string()));
        let rollout_strategy = resolve_rollout_strategy(
            trigger
                .as_ref()
                .and_then(|value| value.rollout_strategy.as_deref()),
            app.rollout_strategy,
        )?;
        let branch = trigger
            .as_ref()
            .and_then(|value| value.branch.clone())
            .unwrap_or_else(|| app.branch.clone());

        let deployment = create_and_queue_deployment(
            &self.state,
            user_id,
            &app,
            commit_sha,
            commit_message,
            branch,
            rollout_strategy,
            None,
            None,
            false,
            via,
        )
        .await?;

        let deployment =
            match trigger.as_ref().and_then(|value| value.timeout_secs) {
                Some(secs) => self.wait_for_settle(deployment.id, secs).await?,
                None => deployment,
            };

        Ok(deployment_response_for_service(&deployment, &service))
    }

    pub async fn rollback_service_deployment(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        target_deployment_id: Uuid,
        body: Option<RollbackRequest>,
        via: DeploymentChannel,
    ) -> ApiResult<DeploymentResponse> {
        let (app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let target = self
            .state
            .db
            .get_deployment(target_deployment_id)
            .map_err(internal_error)?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(ErrorResponse {
                        error: "deployment not found".to_string(),
                    }),
                )
            })?;

        if target.app_id != app.id
            || !deployment_has_service_image(&target, &service)
        {
            return Err((
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "deployment not found".to_string(),
                }),
            ));
        }

        if !can_rollback_to_deployment(&app, &target) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error:
                        "target deployment cannot be rolled back (missing image artifact)"
                            .to_string(),
                }),
            ));
        }

        let req = body;
        let rollout_strategy = resolve_rollout_strategy(
            req.as_ref()
                .and_then(|value| value.rollout_strategy.as_deref()),
            app.rollout_strategy,
        )?;
        let deployment = create_and_queue_deployment(
            &self.state,
            user_id,
            &app,
            target.commit_sha.clone(),
            Some(format!("rollback to deployment {}", target_deployment_id)),
            app.branch.clone(),
            rollout_strategy,
            Some(target_deployment_id),
            None,
            false,
            via,
        )
        .await?;

        let deployment = match req.as_ref().and_then(|value| value.timeout_secs)
        {
            Some(secs) => self.wait_for_settle(deployment.id, secs).await?,
            None => deployment,
        };

        Ok(deployment_response_for_service(&deployment, &service))
    }

    /// polls until the deployment reaches a terminal state or the timeout
    /// elapses; `timed_out` is true when it was still in progress
    pub async fn wait_for_service_deployment(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        deployment_id: Uuid,
        timeout_secs: Option<u64>,
    ) -> ApiResult<DeploymentWaitResponse> {
        let (_, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        // 404 early when the deployment doesn't belong to this service
        self.require_service_deployment(user_id, service_id, deployment_id)?;
        let timeout_secs =
            timeout_secs.unwrap_or(DEFAULT_WAIT_SECS).min(MAX_WAIT_SECS);
        let deadline =
            tokio::time::Instant::now() + Duration::from_secs(timeout_secs);
        let deployment = loop {
            let deployment = self
                .state
                .db
                .get_deployment(deployment_id)
                .map_err(internal_error)?
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        Json(ErrorResponse {
                            error: "deployment not found".to_string(),
                        }),
                    )
                })?;
            if deployment.status.is_terminal()
                || tokio::time::Instant::now() >= deadline
            {
                break deployment;
            }
            tokio::time::sleep(WAIT_POLL_INTERVAL).await;
        };
        let timed_out = !deployment.status.is_terminal();
        Ok(DeploymentWaitResponse {
            deployment: deployment_response_for_service(&deployment, &service),
            timed_out,
        })
    }

    /// reloads a deployment until its status is terminal or `secs` pass
    async fn wait_for_settle(
        &self,
        deployment_id: Uuid,
        secs: u64,
    ) -> ApiResult<Deployment> {
        let deadline = tokio::time::Instant::now()
            + Duration::from_secs(secs.min(MAX_WAIT_SECS));
        loop {
            let deployment = self
                .state
                .db
                .get_deployment(deployment_id)
                .map_err(internal_error)?
                .ok_or_else(|| {
                    (
                        StatusCode::NOT_FOUND,
                        Json(ErrorResponse {
                            error: "deployment not found".to_string(),
                        }),
                    )
                })?;
            if deployment.status.is_terminal()
                || tokio::time::Instant::now() >= deadline
            {
                return Ok(deployment);
            }
            tokio::time::sleep(WAIT_POLL_INTERVAL).await;
        }
    }

    pub fn get_service_deployment_logs(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        deployment_id: Uuid,
        query: LogsQuery,
    ) -> ApiResult<Vec<String>> {
        self.require_service_deployment(user_id, service_id, deployment_id)?;

        let limit = query.limit.unwrap_or(100);
        let offset = query.offset.unwrap_or(0);
        self.state
            .db
            .get_deployment_logs(deployment_id, limit, offset)
            .map_err(internal_error)
    }

    /// loads a deployment only if it belongs to the user's service
    pub fn require_service_deployment(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        deployment_id: Uuid,
    ) -> ApiResult<Deployment> {
        let (app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let deployment = self
            .state
            .db
            .get_deployment(deployment_id)
            .map_err(internal_error)?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(ErrorResponse {
                        error: "deployment not found".to_string(),
                    }),
                )
            })?;

        if deployment.app_id != app.id
            || !deployment_has_service_image(&deployment, &service)
        {
            return Err((
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "deployment not found".to_string(),
                }),
            ));
        }

        Ok(deployment)
    }

    #[allow(clippy::too_many_arguments, dead_code)]
    async fn create_repository_service(
        &self,
        config: &Config,
        user_id: Uuid,
        name: String,
        github_url: String,
        branch: Option<String>,
        env_vars: Option<Vec<EnvVarRequest>>,
        mut service: ServiceRequest,
        rollout_strategy: Option<String>,
        deploy: bool,
        via: DeploymentChannel,
    ) -> ApiResult<Uuid> {
        if name.is_empty() || name.len() > 64 {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "name must be 1-64 characters".to_string(),
                }),
            ));
        }

        if service.name.trim().is_empty() {
            service.name = name.clone();
        }

        let github_url = validate_source_url(&github_url)?.to_string();
        let mut app = App::new(name, github_url, user_id);
        if let Some(branch) = branch {
            app.branch = branch;
        }
        if let Some(env_vars) = env_vars {
            app.env_vars = env_vars
                .into_iter()
                .map(|env_var| EnvVar {
                    key: env_var.key,
                    value: env_var.value,
                    secret: env_var.secret.unwrap_or(false),
                })
                .collect();
        }
        if let Some(strategy) = rollout_strategy.as_deref() {
            app.rollout_strategy = parse_rollout_strategy(strategy)
                .ok_or_else(|| {
                    (
                        StatusCode::BAD_REQUEST,
                        Json(ErrorResponse {
                            error:
                                "invalid rollout strategy. use stop_first or start_first"
                                    .to_string(),
                        }),
                    )
                })?;
        }

        let is_admin = self.user_is_admin(user_id)?;
        app.services =
            build_services(config, app.id, &[], vec![service], is_admin)?;
        if deploy
            && app.requires_source_checkout()
            && app.github_url.trim().is_empty()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error:
                        "github_url is required when a service needs a source build"
                            .to_string(),
                }),
            ));
        }

        validate_port_mappings(&self.state, config, &app)?;
        validate_app_service_domains(&self.state, config, &app).await?;

        self.state.db.save_app(&app).map_err(internal_error)?;

        if deploy {
            if let Err(error) = create_and_queue_deployment(
                &self.state,
                user_id,
                &app,
                "initial".to_string(),
                Some("initial deployment".to_string()),
                app.branch.clone(),
                app.rollout_strategy,
                None,
                None,
                false,
                via,
            )
            .await
            {
                let _ = self.state.db.delete_app(app.id);
                return Err(error);
            }
        }

        let managed_certificate_domains = app.managed_certificate_domains();
        if !managed_certificate_domains.is_empty() {
            if let Some(tx) = &self.state.cert_request_tx {
                for domain in managed_certificate_domains {
                    let _ = tx.try_send(domain);
                }
            } else {
                warn!("certificate issuance not available for new app domain");
            }
        }
        nudge_cloudflare_sync(&self.state);

        let service_id =
            app.services.first().map(|service| service.id).ok_or_else(
                || internal_error("created app did not contain a service"),
            )?;
        Ok(service_id)
    }

    #[allow(clippy::too_many_arguments, dead_code)]
    async fn create_template_service(
        &self,
        config: &Config,
        user_id: Uuid,
        name: String,
        template: String,
        version: Option<String>,
        memory_limit_mb: Option<u64>,
        cpu_limit: Option<f64>,
        pids_limit: Option<i64>,
        group_id: Option<String>,
    ) -> ApiResult<Uuid> {
        if name.is_empty() || name.len() > 64 {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "name must be 1-64 characters".to_string(),
                }),
            ));
        }

        let template = TemplateKind::parse(&template)
            .ok_or_else(|| bad_request(supported_template_message()))?;

        if template.is_queue() {
            let queue_type = match template {
                TemplateKind::Rabbitmq => QueueType::Rabbitmq,
                _ => {
                    return Err(bad_request(
                        "invalid queue_type. supported: rabbitmq",
                    ));
                }
            };
            let mut queue = ManagedQueue::new_with_path(
                user_id,
                name,
                queue_type,
                &config.storage.data_dir,
            );
            if let Some(version) = version {
                queue.version = version;
            }
            if let Some(memory_limit_mb) = memory_limit_mb {
                queue.memory_limit = Some(memory_limit_mb * 1024 * 1024);
            }
            if let Some(cpu_limit) = cpu_limit {
                queue.cpu_limit = Some(cpu_limit);
            }
            queue.pids_limit = pids_limit;
            queue.group_id =
                resolve_group_id(&self.state, user_id, group_id.as_deref())?;

            self.state
                .db
                .save_managed_queue(&queue)
                .map_err(internal_error)?;

            let manager = QueueManager::new();
            if let Err(error) = manager.start_queue(&mut queue).await {
                queue.status = ServiceStatus::Failed;
                queue.updated_at = Utc::now();
                let _ = self.state.db.save_managed_queue(&queue);
                return Err(service_manager_error("create queue", error));
            }

            self.state
                .db
                .save_managed_queue(&queue)
                .map_err(internal_error)?;
            return Ok(queue.id);
        }

        let db_type = match template {
            TemplateKind::Postgresql => DatabaseType::Postgresql,
            TemplateKind::Redis => DatabaseType::Valkey,
            TemplateKind::Mariadb => DatabaseType::Mariadb,
            TemplateKind::Qdrant => DatabaseType::Qdrant,
            TemplateKind::Rabbitmq => unreachable!(),
        };
        let mut database = ManagedDatabase::new_with_path(
            user_id,
            name,
            db_type,
            &config.storage.data_dir,
        );
        if let Some(version) = version {
            database.version = version;
        }
        if let Some(memory_limit_mb) = memory_limit_mb {
            database.memory_limit = Some(memory_limit_mb * 1024 * 1024);
        }
        if let Some(cpu_limit) = cpu_limit {
            database.cpu_limit = Some(cpu_limit);
        }
        database.pids_limit = pids_limit;
        database.group_id =
            resolve_group_id(&self.state, user_id, group_id.as_deref())?;
        mark_database_starting(&mut database);

        self.state
            .db
            .save_managed_database(&database)
            .map_err(internal_error)?;

        let manager = DatabaseManager::new();
        if let Err(error) = manager.start_database(&mut database).await {
            database.status = ServiceStatus::Failed;
            database.updated_at = Utc::now();
            let _ = self.state.db.save_managed_database(&database);
            return Err(service_manager_error("create database", error));
        }

        self.state
            .db
            .save_managed_database(&database)
            .map_err(internal_error)?;
        Ok(database.id)
    }

    fn user_is_admin(&self, user_id: Uuid) -> ApiResult<bool> {
        Ok(self
            .state
            .db
            .get_user(user_id)
            .map_err(internal_error)?
            .map(|user| user.is_admin)
            .unwrap_or(false))
    }

    /// appends new services to an existing owned project, reusing its
    /// network, and optionally queues a deployment of the project. returns
    /// the id of the first new service.
    async fn add_services_to_project(
        &self,
        config: &Config,
        user_id: Uuid,
        group_id: &str,
        addition: ProjectAddition,
        via: DeploymentChannel,
    ) -> ApiResult<Uuid> {
        let app_id = resolve_group_id(&self.state, user_id, Some(group_id))?
            .ok_or_else(|| bad_request("group_id is required"))?;
        let previous = self
            .state
            .db
            .get_app(app_id)
            .map_err(internal_error)?
            .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "group not found".to_string(),
                }),
            )
        })?;
        let mut app = previous.clone();

        if addition.services.is_empty() {
            return Err(bad_request("at least one service is required"));
        }
        let mut names = app
            .services
            .iter()
            .map(|service| service.name.clone())
            .collect::<HashSet<_>>();
        for service in &addition.services {
            let name = service.name.trim();
            if name.is_empty() {
                return Err(bad_request("service name cannot be empty"));
            }
            if !names.insert(name.to_string()) {
                return Err(bad_request(format!(
                    "service name {} already exists in this project",
                    name
                )));
            }
            if addition.require_images
                && service
                    .image
                    .as_deref()
                    .map(str::trim)
                    .unwrap_or_default()
                    .is_empty()
            {
                return Err(bad_request(format!(
                    "stack service {} needs an image; source builds are not \
                     supported in stacks",
                    name
                )));
            }
        }

        if let Some(github_url) = non_empty(addition.github_url) {
            let github_url = validate_source_url(&github_url)?.to_string();
            let current = app.github_url.trim();
            if current.is_empty() {
                app.github_url = github_url;
                if let Some(branch) = non_empty(addition.branch) {
                    app.branch = branch;
                }
            } else if current.trim_end_matches(".git")
                != github_url.trim_end_matches(".git")
            {
                return Err(bad_request(
                    "a project builds from a single repository; use an image \
                     or create a new project",
                ));
            }
        }

        if let Some(env_vars) = addition.env_vars {
            // shared env vars only add missing keys; existing ones win
            for env_var in build_app_env_vars(Some(env_vars), &[])? {
                if !app
                    .env_vars
                    .iter()
                    .any(|existing| existing.key == env_var.key)
                {
                    app.env_vars.push(env_var);
                }
            }
        }

        let is_admin = self.user_is_admin(user_id)?;
        let new_services =
            build_services(config, app.id, &[], addition.services, is_admin)?;
        let first_id = new_services
            .first()
            .map(|service| service.id)
            .ok_or_else(|| internal_error("no services were created"))?;
        app.services.extend(new_services);

        if addition.deploy
            && app.requires_source_checkout()
            && app.github_url.trim().is_empty()
        {
            return Err(bad_request(
                "github_url is required when a service needs a source build",
            ));
        }

        validate_port_mappings(&self.state, config, &app)?;
        validate_app_service_domains(&self.state, config, &app).await?;
        app.updated_at = Utc::now();
        self.state.db.save_app(&app).map_err(internal_error)?;

        if addition.deploy {
            if let Err(error) = create_and_queue_deployment(
                &self.state,
                user_id,
                &app,
                "manual".to_string(),
                Some("deployment after adding services".to_string()),
                app.branch.clone(),
                app.rollout_strategy,
                None,
                None,
                false,
                via,
            )
            .await
            {
                let _ = self.state.db.save_app(&previous);
                return Err(error);
            }
        }

        if let Some(tx) = &self.state.cert_request_tx {
            for domain in app.managed_certificate_domains() {
                let _ = tx.try_send(domain);
            }
        }
        refresh_proxy_routes(&self.state, app.id).await;

        Ok(first_id)
    }

    /// creates one project holding several image-based services and queues
    /// its initial deployment. returns the id of the first service.
    async fn create_stack_service(
        &self,
        config: &Config,
        user_id: Uuid,
        name: String,
        env_vars: Option<Vec<EnvVarRequest>>,
        services: Vec<ServiceRequest>,
        via: DeploymentChannel,
    ) -> ApiResult<Uuid> {
        let name = name.trim().to_string();
        if name.is_empty() || name.len() > 64 {
            return Err(bad_request("name must be 1-64 characters"));
        }
        if services.is_empty() {
            return Err(bad_request("stack must define at least one service"));
        }
        if let Some(service) = services.iter().find(|service| {
            service
                .image
                .as_deref()
                .map(str::trim)
                .unwrap_or_default()
                .is_empty()
        }) {
            return Err(bad_request(format!(
                "stack service {} needs an image; source builds are not \
                 supported in stacks",
                service.name.trim()
            )));
        }

        let mut app = App::new(name, String::new(), user_id);
        app.env_vars = build_app_env_vars(env_vars, &[])?;
        let is_admin = self.user_is_admin(user_id)?;
        app.services = build_services(config, app.id, &[], services, is_admin)?;
        if app.requires_source_checkout() {
            return Err(bad_request("stack services must use prebuilt images"));
        }

        validate_port_mappings(&self.state, config, &app)?;
        validate_app_service_domains(&self.state, config, &app).await?;
        self.state.db.save_app(&app).map_err(internal_error)?;

        if let Err(error) = create_and_queue_deployment(
            &self.state,
            user_id,
            &app,
            "initial".to_string(),
            Some("initial deployment".to_string()),
            app.branch.clone(),
            app.rollout_strategy,
            None,
            None,
            false,
            via,
        )
        .await
        {
            let _ = self.state.db.delete_app(app.id);
            return Err(error);
        }

        let managed_certificate_domains = app.managed_certificate_domains();
        if let Some(tx) = &self.state.cert_request_tx {
            for domain in managed_certificate_domains {
                let _ = tx.try_send(domain);
            }
        }
        nudge_cloudflare_sync(&self.state);

        app.services
            .first()
            .map(|service| service.id)
            .ok_or_else(|| internal_error("created stack has no services"))
    }

    /// moves a managed database or queue into or out of a project and
    /// reconnects its container to the matching network
    pub async fn move_service(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        req: MoveServiceRequest,
    ) -> ApiResult<InventoryServiceResponse> {
        let config = self.state.config.read().await.clone();
        let group_id =
            resolve_group_id(&self.state, user_id, req.group_id.as_deref())?;

        match resolve_owned_service_record(&self.state, user_id, service_id)? {
            OwnedServiceRecord::App { .. } => {
                return Err(bad_request("app services cannot be moved"));
            }
            OwnedServiceRecord::ManagedDatabase(mut database) => {
                if database.group_id != group_id {
                    ensure_database_not_starting(&database)?;
                    let manager = DatabaseManager::new();
                    let was_running = manager.is_running(&database).await;
                    if was_running {
                        manager.stop_database(&mut database).await.map_err(
                            |error| {
                                service_manager_error("move service", error)
                            },
                        )?;
                    }
                    database.group_id = group_id;
                    database.updated_at = Utc::now();
                    self.state
                        .db
                        .save_managed_database(&database)
                        .map_err(internal_error)?;
                    if was_running {
                        mark_database_starting(&mut database);
                        self.state
                            .db
                            .save_managed_database(&database)
                            .map_err(internal_error)?;
                        if let Err(error) =
                            manager.start_database(&mut database).await
                        {
                            database.status = ServiceStatus::Failed;
                            database.updated_at = Utc::now();
                            let _ =
                                self.state.db.save_managed_database(&database);
                            return Err(service_manager_error(
                                "move service",
                                error,
                            ));
                        }
                        self.state
                            .db
                            .save_managed_database(&database)
                            .map_err(internal_error)?;
                    }
                }
            }
            OwnedServiceRecord::ManagedQueue(mut queue) => {
                if queue.group_id != group_id {
                    let manager = QueueManager::new();
                    let was_running = queue.container_id.is_some()
                        && queue.status == ServiceStatus::Running;
                    if was_running {
                        manager.stop_queue(&mut queue).await.map_err(
                            |error| {
                                service_manager_error("move service", error)
                            },
                        )?;
                    }
                    queue.group_id = group_id;
                    queue.updated_at = Utc::now();
                    self.state
                        .db
                        .save_managed_queue(&queue)
                        .map_err(internal_error)?;
                    if was_running {
                        if let Err(error) =
                            manager.start_queue(&mut queue).await
                        {
                            queue.status = ServiceStatus::Failed;
                            queue.updated_at = Utc::now();
                            let _ = self.state.db.save_managed_queue(&queue);
                            return Err(service_manager_error(
                                "move service",
                                error,
                            ));
                        }
                        self.state
                            .db
                            .save_managed_queue(&queue)
                            .map_err(internal_error)?;
                    }
                }
            }
        }

        self.service_response(
            user_id,
            service_id,
            &config.proxy,
            &config.runtime,
        )
    }

    /// queues a deployment that builds only this service from an extracted
    /// local source directory. the directory is removed by the worker once
    /// the job finishes.
    pub async fn deploy_local_source(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        source_dir: PathBuf,
        label: &str,
        via: DeploymentChannel,
    ) -> ApiResult<DeploymentResponse> {
        let (app, service) =
            resolve_owned_app_service_record(&self.state, user_id, service_id)?;
        let deployment = create_and_queue_local_build_deployment(
            &self.state,
            user_id,
            &app,
            service.id,
            source_dir.to_string_lossy().to_string(),
            label.to_string(),
            format!("{} deployment of {}", label, service.name),
            via,
        )
        .await?;

        Ok(deployment_response_for_service(&deployment, &service))
    }

    /// ensures the caller owns an app service that can take source deploys
    pub fn require_app_service(
        &self,
        user_id: Uuid,
        service_id: Uuid,
    ) -> ApiResult<()> {
        resolve_owned_app_service_record(&self.state, user_id, service_id)
            .map(|_| ())
    }

    /// one-shot docker stats for the service's running containers
    pub async fn service_metrics(
        &self,
        user_id: Uuid,
        service_id: Uuid,
    ) -> ApiResult<ServiceMetricsResponse> {
        let container_ids = match resolve_owned_service_record(
            &self.state,
            user_id,
            service_id,
        )? {
            OwnedServiceRecord::App { app, service } => {
                if service.is_cron_job() {
                    let config = self.state.config.read().await.clone();
                    app_service_manager(
                        &self.state,
                        resolve_encryption_secret(&config),
                    )
                    .await?
                    .list_cron_job_containers(&app, &service)
                    .await
                    .map_err(|error| {
                        service_manager_error("list containers", error)
                    })?
                } else {
                    resolve_app_service_deployment(&self.state, &app, &service)?
                        .map(|deployment| {
                            deployment
                                .service_deployments
                                .iter()
                                .filter(|sd| {
                                    sd.service_id == service.id
                                        && sd.status
                                            == DeploymentStatus::Running
                                })
                                .filter_map(|sd| sd.container_id.clone())
                                .collect::<Vec<_>>()
                        })
                        .unwrap_or_default()
                }
            }
            OwnedServiceRecord::ManagedDatabase(database) => {
                database.container_id.into_iter().collect()
            }
            OwnedServiceRecord::ManagedQueue(queue) => {
                queue.container_id.into_iter().collect()
            }
        };

        // stats take a second or two per container, so collect them
        // concurrently and bound each one so a stuck daemon can't hang us
        let docker = DockerContainerManager::new();
        let collected =
            futures::future::join_all(container_ids.iter().map(|id| {
                let docker = &docker;
                async move {
                    let collect = async {
                        match docker.is_running(id).await {
                            Ok(true) => {}
                            _ => return None,
                        }
                        match docker.get_container_metrics(id).await {
                            Ok(metrics) => Some(metrics),
                            Err(error) => {
                                warn!(
                                    container = %id,
                                    error = %error,
                                    "failed to read container stats"
                                );
                                None
                            }
                        }
                    };
                    tokio::time::timeout(METRICS_TIMEOUT, collect)
                        .await
                        .ok()
                        .flatten()
                }
            }))
            .await;
        let containers = collected
            .into_iter()
            .flatten()
            .map(|metrics| ServiceContainerMetrics {
                container_id: metrics.container_id,
                name: metrics.name,
                cpu_percent: metrics.cpu_percent,
                memory_used_bytes: metrics.memory_used_bytes,
                memory_limit_bytes: metrics.memory_limit_bytes,
                network_rx_bytes: metrics.network_rx_bytes,
                network_tx_bytes: metrics.network_tx_bytes,
                block_read_bytes: metrics.block_read_bytes,
                block_write_bytes: metrics.block_write_bytes,
                pids: metrics.pids,
            })
            .collect::<Vec<_>>();

        Ok(ServiceMetricsResponse {
            containers,
            collected_at: Utc::now().to_rfc3339(),
        })
    }

    fn service_response(
        &self,
        user_id: Uuid,
        service_id: Uuid,
        proxy: &ProxyConfig,
        runtime: &RuntimeConfig,
    ) -> ApiResult<InventoryServiceResponse> {
        let inventory = self
            .state
            .db
            .get_service_inventory_by_id(user_id, service_id)
            .map_err(internal_error)?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(ErrorResponse {
                        error: "service not found".to_string(),
                    }),
                )
            })?;

        Ok(InventoryServiceResponse::from_inventory(
            &inventory, proxy, runtime,
        ))
    }
}

/// services to append to an existing project
struct ProjectAddition {
    github_url: Option<String>,
    branch: Option<String>,
    env_vars: Option<Vec<EnvVarRequest>>,
    services: Vec<ServiceRequest>,
    require_images: bool,
    deploy: bool,
}

fn non_empty(value: Option<String>) -> Option<String> {
    value
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

fn normalize_public_ip(public_ip: Option<&str>) -> Option<String> {
    let public_ip = public_ip?.trim();
    if public_ip.is_empty() {
        return None;
    }

    Some(public_ip.to_string())
}

/// generated `service-xxxxx.<base_domain>` url served by the proxy.
///
/// default domains never get acme certificates, so they are plain http.
fn build_default_urls(
    service: &ServiceInventoryItem,
    proxy: &ProxyConfig,
) -> Vec<String> {
    if service.resource_kind != ServiceResourceKind::AppService
        || !service.public_http
    {
        return Vec::new();
    }
    let Some(domain) = default_service_domain(service.id, &proxy.base_domain)
    else {
        return Vec::new();
    };
    let url = match proxy.http_port {
        80 => format!("http://{}", domain),
        port => format!("http://{}:{}", domain, port),
    };
    vec![url]
}

fn internal_error<E: std::fmt::Display>(
    error: E,
) -> (StatusCode, Json<ErrorResponse>) {
    tracing::error!("internal error: {}", error);
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorResponse {
            error: "internal server error".to_string(),
        }),
    )
}

fn bad_request(
    message: impl Into<String>,
) -> (StatusCode, Json<ErrorResponse>) {
    (
        StatusCode::BAD_REQUEST,
        Json(ErrorResponse {
            error: message.into(),
        }),
    )
}

fn conflict(message: impl Into<String>) -> (StatusCode, Json<ErrorResponse>) {
    (
        StatusCode::CONFLICT,
        Json(ErrorResponse {
            error: message.into(),
        }),
    )
}

fn service_manager_error<E: std::fmt::Display>(
    action: &str,
    error: E,
) -> (StatusCode, Json<ErrorResponse>) {
    tracing::error!("failed to {}: {}", action, error);
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorResponse {
            error: format!("failed to {}: {}", action, error),
        }),
    )
}

fn resolve_group_id(
    state: &AppState,
    user_id: Uuid,
    group_id: Option<&str>,
) -> ApiResult<Option<Uuid>> {
    let Some(group_id) =
        group_id.map(str::trim).filter(|value| !value.is_empty())
    else {
        return Ok(None);
    };

    let group_id = Uuid::parse_str(group_id)
        .map_err(|_| bad_request("group_id must be a valid uuid"))?;
    let group = state
        .db
        .get_app(group_id)
        .map_err(internal_error)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "group not found".to_string(),
                }),
            )
        })?;

    if group.owner_id != user_id {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "access denied".to_string(),
            }),
        ));
    }

    Ok(Some(group_id))
}

fn resolve_owned_service_record(
    state: &AppState,
    user_id: Uuid,
    service_id: Uuid,
) -> ApiResult<OwnedServiceRecord> {
    if let Some(service) =
        state.db.get_service(service_id).map_err(internal_error)?
    {
        let app = state
            .db
            .get_app(service.app_id)
            .map_err(internal_error)?
            .ok_or_else(|| {
                (
                    StatusCode::NOT_FOUND,
                    Json(ErrorResponse {
                        error: "service group not found".to_string(),
                    }),
                )
            })?;

        if app.owner_id != user_id {
            return Err((
                StatusCode::FORBIDDEN,
                Json(ErrorResponse {
                    error: "access denied".to_string(),
                }),
            ));
        }

        let service = app
            .services
            .iter()
            .find(|candidate| candidate.id == service_id)
            .cloned()
            .unwrap_or(service);

        return Ok(OwnedServiceRecord::App {
            app,
            service: Box::new(service),
        });
    }

    if let Some(database) = state
        .db
        .get_managed_database(service_id)
        .map_err(internal_error)?
    {
        if database.owner_id != user_id {
            return Err((
                StatusCode::FORBIDDEN,
                Json(ErrorResponse {
                    error: "access denied".to_string(),
                }),
            ));
        }

        return Ok(OwnedServiceRecord::ManagedDatabase(database));
    }

    if let Some(queue) = state
        .db
        .get_managed_queue(service_id)
        .map_err(internal_error)?
    {
        if queue.owner_id != user_id {
            return Err((
                StatusCode::FORBIDDEN,
                Json(ErrorResponse {
                    error: "access denied".to_string(),
                }),
            ));
        }

        return Ok(OwnedServiceRecord::ManagedQueue(queue));
    }

    Err((
        StatusCode::NOT_FOUND,
        Json(ErrorResponse {
            error: "service not found".to_string(),
        }),
    ))
}

fn resolve_owned_app_service_record(
    state: &AppState,
    user_id: Uuid,
    service_id: Uuid,
) -> ApiResult<(App, ContainerService)> {
    match resolve_owned_service_record(state, user_id, service_id)? {
        OwnedServiceRecord::App { app, service } => Ok((app, *service)),
        OwnedServiceRecord::ManagedDatabase(_)
        | OwnedServiceRecord::ManagedQueue(_) => Err(bad_request(
            "deployments are only supported for repository services",
        )),
    }
}

fn parse_restart_policy(value: Option<&str>) -> RestartPolicy {
    match value.unwrap_or("always").to_lowercase().as_str() {
        "never" | "no" => RestartPolicy::Never,
        "onfailure" | "on-failure" | "on_failure" => RestartPolicy::OnFailure,
        "unless-stopped" | "unless_stopped" | "unlessstopped" => {
            RestartPolicy::UnlessStopped
        }
        _ => RestartPolicy::Always,
    }
}

fn restart_policy_label(value: RestartPolicy) -> &'static str {
    match value {
        RestartPolicy::Never => "never",
        RestartPolicy::Always => "always",
        RestartPolicy::OnFailure => "on-failure",
        RestartPolicy::UnlessStopped => "unless-stopped",
    }
}

fn rollout_strategy_label(value: RolloutStrategy) -> &'static str {
    match value {
        RolloutStrategy::StopFirst => "stop_first",
        RolloutStrategy::StartFirst => "start_first",
    }
}

const SECRET_MASK: &str = "********";
const METRICS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(10);

fn mask_secret_value(secret: bool, value: &str) -> String {
    if secret && !value.is_empty() {
        SECRET_MASK.to_string()
    } else {
        value.to_string()
    }
}

fn masked_env_var_response(env_var: &EnvVar) -> EditableEnvVarResponse {
    EditableEnvVarResponse {
        key: env_var.key.clone(),
        value: mask_secret_value(env_var.secret, &env_var.value),
        secret: env_var.secret,
    }
}

fn masked_build_arg_response(build_arg: &BuildArg) -> EditableEnvVarResponse {
    EditableEnvVarResponse {
        key: build_arg.key.clone(),
        value: mask_secret_value(build_arg.secret, &build_arg.value),
        secret: build_arg.secret,
    }
}

/// the masked, editable view of a service used by the settings and
/// update-preview endpoints
fn settings_response(
    app: &App,
    service: &ContainerService,
) -> ServiceSettingsResponse {
    let webhook_configured = app
        .deploy_webhook_token
        .as_deref()
        .map(str::trim)
        .is_some_and(|value| !value.is_empty());
    ServiceSettingsResponse {
        service_id: service.id.to_string(),
        resource_kind: "app_service".to_string(),
        github_url: app.github_url.clone(),
        branch: app.branch.clone(),
        env_vars: app.env_vars.iter().map(masked_env_var_response).collect(),
        rollout_strategy: rollout_strategy_label(app.rollout_strategy)
            .to_string(),
        auto_deploy: AutoDeploySettingsResponse {
            enabled: app.auto_deploy_enabled,
            watch_paths: app.auto_deploy_watch_paths.clone(),
            cleanup_stale_deployments: app
                .auto_deploy_cleanup_stale_deployments,
            webhook_path: format!("/webhooks/deploy/{}", service.id),
            webhook_token: if webhook_configured {
                SECRET_MASK.to_string()
            } else {
                String::new()
            },
        },
        service: service_settings_service_response(service),
    }
}

/// arrays whose elements are objects keyed by a string field are diffed
/// per key; anything else is compared whole
const KEYED_ARRAY_FIELDS: &[&str] = &["key", "name", "path"];

fn keyed_array(
    items: &[serde_json::Value],
) -> Option<std::collections::BTreeMap<String, &serde_json::Value>> {
    if items.is_empty() {
        return None;
    }
    let mut keyed = std::collections::BTreeMap::new();
    for item in items {
        let object = item.as_object()?;
        let key = KEYED_ARRAY_FIELDS
            .iter()
            .find_map(|field| object.get(*field)?.as_str())?;
        keyed.insert(key.to_string(), item);
    }
    Some(keyed)
}

fn join_path(path: &str, segment: &str) -> String {
    if path.is_empty() {
        segment.to_string()
    } else {
        format!("{}.{}", path, segment)
    }
}

/// recursively collects differences between two settings documents
fn diff_settings_values(
    path: &str,
    before: &serde_json::Value,
    after: &serde_json::Value,
    changes: &mut Vec<ServiceUpdateFieldChange>,
) {
    if before == after {
        return;
    }
    match (before, after) {
        (
            serde_json::Value::Object(before),
            serde_json::Value::Object(after),
        ) => {
            let keys: std::collections::BTreeSet<&String> =
                before.keys().chain(after.keys()).collect();
            for key in keys {
                let child = join_path(path, key);
                match (before.get(key), after.get(key)) {
                    (None, Some(value)) => {
                        changes.push(ServiceUpdateFieldChange {
                            field: child,
                            from: None,
                            to: Some(value.clone()),
                        })
                    }
                    (Some(value), None) => {
                        changes.push(ServiceUpdateFieldChange {
                            field: child,
                            from: Some(value.clone()),
                            to: None,
                        })
                    }
                    (Some(before), Some(after)) => {
                        diff_settings_values(&child, before, after, changes)
                    }
                    _ => {}
                }
            }
        }
        (serde_json::Value::Array(before), serde_json::Value::Array(after)) => {
            match (keyed_array(before), keyed_array(after)) {
                (Some(before), Some(after)) => {
                    let keys: std::collections::BTreeSet<&String> =
                        before.keys().chain(after.keys()).collect();
                    for key in keys {
                        let child = join_path(path, key);
                        match (before.get(key), after.get(key)) {
                            (None, Some(value)) => {
                                changes.push(ServiceUpdateFieldChange {
                                    field: child,
                                    from: None,
                                    to: Some((*value).clone()),
                                })
                            }
                            (Some(value), None) => {
                                changes.push(ServiceUpdateFieldChange {
                                    field: child,
                                    from: Some((*value).clone()),
                                    to: None,
                                })
                            }
                            (Some(before), Some(after)) => {
                                diff_settings_values(
                                    &child, before, after, changes,
                                )
                            }
                            _ => {}
                        }
                    }
                }
                _ => changes.push(ServiceUpdateFieldChange {
                    field: path.to_string(),
                    from: Some(before.clone().into()),
                    to: Some(after.clone().into()),
                }),
            }
        }
        _ => changes.push(ServiceUpdateFieldChange {
            field: path.to_string(),
            from: Some(before.clone()),
            to: Some(after.clone()),
        }),
    }
}

fn service_settings_service_response(
    service: &ContainerService,
) -> ServiceSettingsServiceResponse {
    ServiceSettingsServiceResponse {
        name: service.name.clone(),
        image: normalize_optional_string(Some(service.image.clone())),
        service_type: ContainerService::service_type_name(service.service_type)
            .to_string(),
        port: service.port,
        expose_http: service.expose_http,
        domains: service.domains.clone(),
        http_only_domains: service.http_only_domains(),
        cloudflare_domains: service.cloudflare_domains(),
        additional_ports: service.additional_ports.clone(),
        replicas: service.replicas,
        memory_limit_mb: service.memory_limit.map(|value| value / 1024 / 1024),
        cpu_limit: service.cpu_limit,
        pids_limit: service.pids_limit,
        legacy_no_default_limits: service.legacy_no_default_limits,
        depends_on: service.depends_on.clone(),
        health_check: service.health_check.as_ref().map(|health_check| {
            HealthCheckResponse {
                path: health_check.path.clone(),
                interval_secs: health_check.interval_secs,
                timeout_secs: health_check.timeout_secs,
                retries: health_check.retries,
            }
        }),
        restart_policy: restart_policy_label(service.restart_policy)
            .to_string(),
        registry_auth: service.registry_auth.as_ref().map(|auth| {
            ServiceRegistryAuthResponse {
                server: auth.server.clone(),
                username: auth.username.clone(),
                password: mask_secret_value(true, &auth.password),
            }
        }),
        env_vars: service
            .env_vars
            .iter()
            .map(masked_env_var_response)
            .collect(),
        build_context: service.build_context.clone(),
        dockerfile_path: service.dockerfile_path.clone(),
        build_target: service.build_target.clone(),
        build_network: service.build_network,
        build_args: service
            .build_args
            .iter()
            .map(masked_build_arg_response)
            .collect(),
        command: service.command.clone(),
        entrypoint: service.entrypoint.clone(),
        working_dir: service.working_dir.clone(),
        schedule: service.schedule.clone(),
        mounts: service
            .mounts
            .iter()
            .map(mount_request_from_model)
            .collect(),
        notes: service.notes.clone(),
        basic_auth: service.basic_auth.as_ref().map(|auth| BasicAuthResponse {
            username: auth.username.clone(),
        }),
        login_gate: service.login_gate.map(|gate| LoginGateResponse {
            scope: login_gate_scope_name(gate.scope).to_string(),
        }),
        port_mappings: service
            .port_mappings
            .iter()
            .map(PortMappingResponse::from)
            .collect(),
        files: service.files.iter().map(config_file_request).collect(),
    }
}

fn config_file_request(file: &ConfigFile) -> ConfigFileRequest {
    ConfigFileRequest {
        path: file.path.clone(),
        content: file.content.clone(),
    }
}

fn mount_request_from_model(mount: &ServiceMount) -> ServiceMountRequest {
    ServiceMountRequest {
        name: mount.name.clone(),
        target: mount.target.clone(),
        read_only: Some(mount.read_only),
        host_path: mount.host_path.clone(),
        shared: Some(mount.shared),
    }
}

fn service_request_from_model(service: &ContainerService) -> ServiceRequest {
    ServiceRequest {
        name: service.name.clone(),
        image: normalize_optional_string(Some(service.image.clone())),
        service_type: Some(
            ContainerService::service_type_name(service.service_type)
                .to_string(),
        ),
        port: service.port,
        expose_http: Some(service.expose_http),
        domains: if service.domains.is_empty() {
            None
        } else {
            Some(service.domains.clone())
        },
        domain: None,
        http_only_domains: if service.http_only_domains().is_empty() {
            None
        } else {
            Some(service.http_only_domains())
        },
        cloudflare_domains: if service.cloudflare_domains().is_empty() {
            None
        } else {
            Some(service.cloudflare_domains())
        },
        additional_ports: if service.additional_ports.is_empty() {
            None
        } else {
            Some(service.additional_ports.clone())
        },
        replicas: Some(service.replicas),
        memory_limit_mb: service.memory_limit.map(|value| value / 1024 / 1024),
        cpu_limit: service.cpu_limit,
        pids_limit: service.pids_limit,
        depends_on: if service.depends_on.is_empty() {
            None
        } else {
            Some(service.depends_on.clone())
        },
        health_check: service.health_check.as_ref().map(|health_check| {
            HealthCheckRequest {
                path: health_check.path.clone(),
                interval_secs: Some(health_check.interval_secs),
                timeout_secs: Some(health_check.timeout_secs),
                retries: Some(health_check.retries),
            }
        }),
        restart_policy: Some(
            restart_policy_label(service.restart_policy).to_string(),
        ),
        registry_auth: service.registry_auth.as_ref().map(|auth| {
            ServiceRegistryAuthRequest {
                server: auth.server.clone(),
                username: Some(auth.username.clone()),
                password: Some(mask_secret_value(true, &auth.password)),
            }
        }),
        env_vars: if service.env_vars.is_empty() {
            None
        } else {
            Some(
                service
                    .env_vars
                    .iter()
                    .map(|env_var| EnvVarRequest {
                        key: env_var.key.clone(),
                        value: mask_secret_value(
                            env_var.secret,
                            &env_var.value,
                        ),
                        secret: Some(env_var.secret),
                    })
                    .collect(),
            )
        },
        build_context: service.build_context.clone(),
        dockerfile_path: service.dockerfile_path.clone(),
        build_target: service.build_target.clone(),
        build_network: Some(service.build_network),
        build_args: if service.build_args.is_empty() {
            None
        } else {
            Some(
                service
                    .build_args
                    .iter()
                    .map(|build_arg| EnvVarRequest {
                        key: build_arg.key.clone(),
                        value: mask_secret_value(
                            build_arg.secret,
                            &build_arg.value,
                        ),
                        secret: Some(build_arg.secret),
                    })
                    .collect(),
            )
        },
        command: service.command.clone(),
        entrypoint: service.entrypoint.clone(),
        working_dir: service.working_dir.clone(),
        schedule: service.schedule.clone(),
        mounts: if service.mounts.is_empty() {
            None
        } else {
            Some(
                service
                    .mounts
                    .iter()
                    .map(mount_request_from_model)
                    .collect(),
            )
        },
        notes: Some(service.notes.clone()),
        // a missing password keeps the stored hash
        basic_auth: Some(service.basic_auth.as_ref().map(|auth| {
            BasicAuthRequest {
                username: Some(auth.username.clone()),
                password: None,
            }
        })),
        login_gate: Some(service.login_gate.map(|gate| LoginGateRequest {
            scope: Some(login_gate_scope_name(gate.scope).to_string()),
        })),
        port_mappings: Some(
            service
                .port_mappings
                .iter()
                .map(|mapping| PortMappingRequest {
                    host_port: mapping.host_port,
                    container_port: mapping.container_port,
                    protocol: Some(mapping.protocol.as_str().to_string()),
                    public: Some(mapping.public),
                })
                .collect(),
        ),
        files: Some(service.files.iter().map(config_file_request).collect()),
    }
}

fn normalize_watch_paths(paths: Vec<String>) -> ApiResult<Vec<String>> {
    let mut normalized = Vec::new();
    for path in paths {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            continue;
        }
        if trimmed.starts_with('/') {
            return Err(bad_request(
                "watch paths must be relative repository paths or glob patterns",
            ));
        }
        if !normalized.iter().any(|existing| existing == trimmed) {
            normalized.push(trimmed.to_string());
        }
    }
    Ok(normalized)
}

fn parse_service_type(value: &str) -> Option<ServiceType> {
    match value.trim().to_ascii_lowercase().as_str() {
        "web_service" | "web-service" | "webservice" | "web" => {
            Some(ServiceType::WebService)
        }
        "private_service" | "private-service" | "privateservice"
        | "private" => Some(ServiceType::PrivateService),
        "background_worker" | "background-worker" | "backgroundworker"
        | "worker" | "background" => Some(ServiceType::BackgroundWorker),
        "cron_job" | "cron-job" | "cronjob" | "cron" => {
            Some(ServiceType::CronJob)
        }
        _ => None,
    }
}

fn resolve_service_type(
    request: &ServiceRequest,
    existing: Option<&ContainerService>,
) -> ApiResult<ServiceType> {
    if let Some(service_type) = request.service_type.as_deref() {
        return parse_service_type(service_type).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error:
                        "invalid service type. use web_service, private_service, background_worker, or cron_job"
                            .to_string(),
                }),
            )
        });
    }

    if request.expose_http == Some(true) {
        return Ok(ServiceType::WebService);
    }

    if request.expose_http == Some(false) {
        if request.port == 0 {
            return Ok(ServiceType::BackgroundWorker);
        }
        return Ok(ServiceType::PrivateService);
    }

    if request.port == 0 {
        return Ok(ServiceType::BackgroundWorker);
    }

    Ok(existing
        .map(|service| service.service_type)
        .unwrap_or(ServiceType::PrivateService))
}

fn validate_mount_name(name: &str) -> bool {
    !name.is_empty()
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

fn build_service_mounts(
    mounts: Option<Vec<ServiceMountRequest>>,
    existing: &[ServiceMount],
    is_admin: bool,
) -> ApiResult<Vec<ServiceMount>> {
    let mut seen_names = HashSet::new();
    let mut seen_targets = HashSet::new();
    let mut parsed = Vec::new();

    for mount in mounts.unwrap_or_default() {
        let name = mount.name.trim().to_string();
        let target = mount.target.trim().to_string();

        if !validate_mount_name(&name) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error:
                        "invalid mount name. use letters, numbers, hyphens, or underscores"
                            .to_string(),
                }),
            ));
        }

        if !target.starts_with('/') {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "mount target must be an absolute container path"
                        .to_string(),
                }),
            ));
        }

        if !seen_names.insert(name.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!("duplicate mount name: {}", name),
                }),
            ));
        }

        if !seen_targets.insert(target.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!("duplicate mount target: {}", target),
                }),
            ));
        }

        let host_path = normalize_host_path(mount.host_path)?;
        let shared = mount.shared.unwrap_or(false);
        if shared && host_path.is_some() {
            return Err(bad_request(
                "a host path mount cannot also be a shared volume",
            ));
        }
        if host_path.is_some() && !is_admin {
            // non-admins may resubmit a host path an admin already set
            let unchanged = existing.iter().any(|existing| {
                existing.name == name && existing.host_path == host_path
            });
            if !unchanged {
                return Err(forbidden("only admins can mount host paths"));
            }
        }

        parsed.push(ServiceMount {
            name,
            target,
            read_only: mount.read_only.unwrap_or(false),
            host_path,
            shared,
        });
    }

    Ok(parsed)
}

const MAX_CONFIG_FILES: usize = 32;
const MAX_CONFIG_FILE_BYTES: usize = 256 * 1024;

/// validates config files: absolute, distinct paths that aren't inside a
/// volume (the volume mount would hide them)
fn build_config_files(
    files: Vec<ConfigFileRequest>,
    mounts: &[ServiceMount],
) -> ApiResult<Vec<ConfigFile>> {
    if files.len() > MAX_CONFIG_FILES {
        return Err(bad_request(format!(
            "a service can have at most {} config files",
            MAX_CONFIG_FILES
        )));
    }
    let mut seen = HashSet::new();
    let mut parsed = Vec::new();
    for file in files {
        let path = file.path.trim().to_string();
        let valid = path.starts_with('/')
            && !path.ends_with('/')
            && !FsPath::new(&path)
                .components()
                .any(|part| matches!(part, Component::ParentDir));
        if !valid {
            return Err(bad_request(format!(
                "config file path must be an absolute file path: {:?}",
                path
            )));
        }
        if file.content.len() > MAX_CONFIG_FILE_BYTES {
            return Err(bad_request(format!(
                "config file {} is larger than {} KiB",
                path,
                MAX_CONFIG_FILE_BYTES / 1024
            )));
        }
        if !seen.insert(path.clone()) {
            return Err(bad_request(format!(
                "duplicate config file path: {}",
                path
            )));
        }
        let shadowed = mounts.iter().any(|mount| {
            let target = mount.target.trim_end_matches('/');
            path == target || path.starts_with(&format!("{}/", target))
        });
        if shadowed {
            return Err(bad_request(format!(
                "config file {} is inside a volume; put it outside the \
                 volume's path",
                path
            )));
        }
        parsed.push(ConfigFile {
            path,
            content: file.content,
        });
    }
    Ok(parsed)
}

fn forbidden(message: impl Into<String>) -> (StatusCode, Json<ErrorResponse>) {
    (
        StatusCode::FORBIDDEN,
        Json(ErrorResponse {
            error: message.into(),
        }),
    )
}

/// validates an optional absolute host path for bind mounts
fn normalize_host_path(value: Option<String>) -> ApiResult<Option<String>> {
    let Some(value) = normalize_optional_string(value) else {
        return Ok(None);
    };
    let path = FsPath::new(&value);
    if !path.is_absolute() {
        return Err(bad_request("mount host_path must be an absolute path"));
    }
    if path
        .components()
        .any(|component| matches!(component, Component::ParentDir))
    {
        return Err(bad_request("mount host_path cannot contain '..'"));
    }
    Ok(Some(value))
}

const MAX_NOTES_CHARS: usize = 4000;

/// resolves the notes field: absent keeps, null/empty clears
fn resolve_service_notes(
    value: Option<Option<String>>,
    existing: Option<&str>,
) -> ApiResult<Option<String>> {
    match value {
        None => Ok(existing.map(ToOwned::to_owned)),
        Some(value) => {
            let notes = normalize_optional_string(value);
            if notes
                .as_deref()
                .is_some_and(|notes| notes.chars().count() > MAX_NOTES_CHARS)
            {
                return Err(bad_request(format!(
                    "notes must be at most {} characters",
                    MAX_NOTES_CHARS
                )));
            }
            Ok(notes)
        }
    }
}

/// resolves basic auth: absent keeps, null or empty username disables and
/// an omitted password keeps the stored hash
fn login_gate_scope_name(scope: LoginGateScope) -> &'static str {
    match scope {
        LoginGateScope::Owner => "owner",
        LoginGateScope::AllUsers => "all_users",
    }
}

/// absent keeps the current gate, null removes it
fn resolve_login_gate(
    requested: Option<Option<LoginGateRequest>>,
    existing: Option<LoginGate>,
) -> ApiResult<Option<LoginGate>> {
    let Some(requested) = requested else {
        return Ok(existing);
    };
    let Some(request) = requested else {
        return Ok(None);
    };
    let scope = match request.scope.as_deref().map(str::trim) {
        None | Some("") | Some("owner") => LoginGateScope::Owner,
        Some("all_users") => LoginGateScope::AllUsers,
        Some(other) => {
            return Err(bad_request(format!(
                "unknown login gate scope {}; use owner or all_users",
                other
            )));
        }
    };
    Ok(Some(LoginGate { scope }))
}

fn resolve_service_basic_auth(
    value: Option<Option<BasicAuthRequest>>,
    existing: Option<&BasicAuth>,
) -> ApiResult<Option<BasicAuth>> {
    let request = match value {
        None => return Ok(existing.cloned()),
        Some(None) => return Ok(None),
        Some(Some(request)) => request,
    };
    let Some(username) = normalize_optional_string(request.username) else {
        return Ok(None);
    };
    if username.contains(':') {
        return Err(bad_request("basic auth username cannot contain ':'"));
    }

    let password = request.password.filter(|password| !password.is_empty());
    let password_hash = match password {
        Some(password) => hash_password(&password).map_err(internal_error)?,
        None => existing
            .map(|existing| existing.password_hash.clone())
            .ok_or_else(|| {
                bad_request("basic auth password is required when enabling it")
            })?,
    };

    Ok(Some(BasicAuth {
        username,
        password_hash,
    }))
}

/// parses port mappings: absent keeps the current mappings
fn resolve_port_mappings(
    value: Option<Vec<PortMappingRequest>>,
    existing: &[PortMapping],
    service_type: ServiceType,
) -> ApiResult<Vec<PortMapping>> {
    let Some(requests) = value else {
        return Ok(existing.to_vec());
    };

    let mut seen = HashSet::new();
    let mut mappings = Vec::new();
    for request in requests {
        if request.host_port == 0 || request.container_port == 0 {
            return Err(bad_request(
                "port mapping ports must be between 1 and 65535",
            ));
        }
        let protocol = match request.protocol.as_deref().map(str::trim) {
            None | Some("") => PortProtocol::Tcp,
            Some(value) => PortProtocol::parse(value).ok_or_else(|| {
                bad_request("port mapping protocol must be tcp or udp")
            })?,
        };
        if !seen.insert((request.host_port, protocol)) {
            return Err(bad_request(format!(
                "duplicate host port mapping: {}/{}",
                request.host_port,
                protocol.as_str()
            )));
        }
        mappings.push(PortMapping {
            host_port: request.host_port,
            container_port: request.container_port,
            protocol,
            public: request.public.unwrap_or(false),
        });
    }

    if !mappings.is_empty() && matches!(service_type, ServiceType::CronJob) {
        return Err(bad_request("cron jobs cannot publish host ports"));
    }

    Ok(mappings)
}

fn validate_pids_limit(value: Option<i64>) -> ApiResult<Option<i64>> {
    if let Some(limit) = value {
        if limit == 0 || limit < -1 {
            return Err(bad_request(
                "pids_limit must be positive, or -1 for unlimited",
            ));
        }
    }
    Ok(value)
}

/// applies tri-state managed resource updates; true when anything changed
fn apply_managed_resources(
    request: &ManagedResourcesRequest,
    memory_limit: &mut Option<u64>,
    cpu_limit: &mut Option<f64>,
    pids_limit: &mut Option<i64>,
) -> ApiResult<bool> {
    let before = (*memory_limit, *cpu_limit, *pids_limit);
    if let Some(value) = request.memory_limit_mb {
        *memory_limit = value.map(|limit| limit * 1024 * 1024);
    }
    if let Some(value) = request.cpu_limit {
        *cpu_limit = value;
    }
    if let Some(value) = request.pids_limit {
        *pids_limit = validate_pids_limit(value)?;
    }
    Ok(before != (*memory_limit, *cpu_limit, *pids_limit))
}

/// resolves one managed external port. changing or clearing a port resets
/// it to private unless the request explicitly carries a public flag.
fn apply_managed_port(
    requested_port: Option<Option<u16>>,
    requested_public: Option<bool>,
    current_port: &mut Option<u16>,
    current_public: &mut bool,
) -> ApiResult<()> {
    let next_port = match requested_port {
        None => *current_port,
        Some(None) => None,
        Some(Some(port)) => {
            if port == 0 {
                return Err(bad_request(
                    "external ports must be between 1 and 65535",
                ));
            }
            Some(port)
        }
    };
    let changed = next_port != *current_port;
    let next_public = if next_port.is_none() {
        false
    } else if let Some(public) = requested_public {
        public
    } else if changed {
        false
    } else {
        *current_public
    };
    *current_port = next_port;
    *current_public = next_public;
    Ok(())
}

/// rejects reserved or already allocated tcp host ports for managed services
fn validate_managed_networking(
    state: &AppState,
    config: &Config,
    service_id: Uuid,
    external_port: Option<u16>,
    proxy_external_port: Option<u16>,
) -> ApiResult<()> {
    if external_port.is_some() && external_port == proxy_external_port {
        return Err(bad_request(
            "database and proxy external ports must be different",
        ));
    }

    let reserved = [
        config.proxy.http_port,
        config.proxy.https_port,
        config.server.port,
    ];
    for port in [external_port, proxy_external_port].into_iter().flatten() {
        if reserved.contains(&port) {
            return Err(bad_request(format!(
                "host port {} is reserved for containr",
                port
            )));
        }
        for app in state.db.list_apps().map_err(internal_error)? {
            for service in &app.services {
                if service
                    .port_mappings
                    .iter()
                    .any(|mapping| mapping.host_port == port)
                {
                    return Err(conflict(format!(
                        "host port {} is already mapped by an app service",
                        port
                    )));
                }
            }
        }
        for database in
            state.db.list_managed_databases().map_err(internal_error)?
        {
            if database.id != service_id
                && [database.external_port, database.proxy_external_port]
                    .into_iter()
                    .flatten()
                    .any(|used| used == port)
            {
                return Err(conflict(format!(
                    "host port {} is already mapped by another database",
                    port
                )));
            }
        }
        for queue in state.db.list_managed_queues().map_err(internal_error)? {
            if queue.id != service_id && queue.external_port == Some(port) {
                return Err(conflict(format!(
                    "host port {} is already mapped by a queue",
                    port
                )));
            }
        }
    }
    Ok(())
}

/// rejects host ports reserved by containr or mapped by another service
fn validate_port_mappings(
    state: &AppState,
    config: &Config,
    app: &App,
) -> ApiResult<()> {
    let reserved = [
        (config.proxy.http_port, "proxy http"),
        (config.proxy.https_port, "proxy https"),
        (config.server.port, "api"),
    ];
    let mut seen: HashMap<(u16, PortProtocol), &str> = HashMap::new();

    for service in &app.services {
        for mapping in &service.port_mappings {
            if let Some((_, label)) =
                reserved.iter().find(|(port, _)| *port == mapping.host_port)
            {
                return Err(bad_request(format!(
                    "host port {} is reserved for the {} port",
                    mapping.host_port, label
                )));
            }
            let key = (mapping.host_port, mapping.protocol);
            if let Some(other) = seen.insert(key, service.name.as_str()) {
                return Err(bad_request(format!(
                    "host port {}/{} is mapped by both {} and {}",
                    mapping.host_port,
                    mapping.protocol.as_str(),
                    other,
                    service.name
                )));
            }
        }
    }

    if seen.is_empty() {
        return Ok(());
    }

    for other_app in state.db.list_apps().map_err(internal_error)? {
        if other_app.id == app.id {
            continue;
        }
        for service in &other_app.services {
            for mapping in &service.port_mappings {
                if seen.contains_key(&(mapping.host_port, mapping.protocol)) {
                    return Err(conflict(format!(
                        "host port {}/{} is already mapped by another service",
                        mapping.host_port,
                        mapping.protocol.as_str()
                    )));
                }
            }
        }
    }

    for port in seen.keys().map(|(port, _)| *port) {
        let database_conflict = state
            .db
            .list_managed_databases()
            .map_err(internal_error)?
            .into_iter()
            .any(|database| {
                [database.external_port, database.proxy_external_port]
                    .into_iter()
                    .flatten()
                    .any(|used| used == port)
            });
        let queue_conflict = state
            .db
            .list_managed_queues()
            .map_err(internal_error)?
            .into_iter()
            .any(|queue| queue.external_port == Some(port));
        if database_conflict || queue_conflict {
            return Err(conflict(format!(
                "host port {} is already mapped by a managed service",
                port
            )));
        }
    }

    Ok(())
}

fn normalize_optional_string(value: Option<String>) -> Option<String> {
    value.and_then(|value| {
        let trimmed = value.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    })
}

fn normalize_cron_schedule(
    value: Option<String>,
    existing: Option<&str>,
) -> ApiResult<Option<String>> {
    match value {
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }

            Cron::from_str(trimmed).map_err(|error| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: format!("invalid cron schedule: {}", error),
                    }),
                )
            })?;

            Ok(Some(trimmed.to_string()))
        }
        None => Ok(existing.map(|existing| existing.to_string())),
    }
}

fn normalize_optional_args(
    value: Option<Vec<String>>,
    existing: Option<&[String]>,
) -> Option<Vec<String>> {
    match value {
        Some(value) => {
            let normalized = value
                .into_iter()
                .map(|entry| entry.trim().to_string())
                .filter(|entry| !entry.is_empty())
                .collect::<Vec<_>>();
            if normalized.is_empty() {
                None
            } else {
                Some(normalized)
            }
        }
        None => existing.map(|existing| existing.to_vec()),
    }
}

fn normalize_additional_ports(
    value: Option<Vec<u16>>,
    existing: &[u16],
    primary_port: u16,
) -> ApiResult<Vec<u16>> {
    let ports = value.unwrap_or_else(|| existing.to_vec());
    let mut seen = HashSet::new();
    let mut normalized = Vec::new();

    for port in ports {
        if port == 0 {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error:
                        "additional service ports must be between 1 and 65535"
                            .to_string(),
                }),
            ));
        }
        if port == primary_port {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!(
                        "additional port {} duplicates the primary port",
                        port
                    ),
                }),
            ));
        }
        if !seen.insert(port) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!("duplicate additional port: {}", port),
                }),
            ));
        }
        normalized.push(port);
    }

    Ok(normalized)
}

fn normalize_working_dir(
    value: Option<String>,
    existing: Option<&str>,
) -> ApiResult<Option<String>> {
    match value {
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }
            if !trimmed.starts_with('/') {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error:
                            "working directory must be an absolute container path"
                                .to_string(),
                    }),
                ));
            }
            Ok(Some(trimmed.to_string()))
        }
        None => Ok(existing.map(|existing| existing.to_string())),
    }
}

fn normalize_repo_relative_path(
    field: &str,
    value: Option<String>,
    existing: Option<&str>,
) -> ApiResult<Option<String>> {
    match value {
        Some(value) => {
            let trimmed = value.trim();
            if trimmed.is_empty() {
                return Ok(None);
            }

            let path = FsPath::new(trimmed);
            if path.is_absolute() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: format!(
                            "{field} must be relative to the repository root"
                        ),
                    }),
                ));
            }

            for component in path.components() {
                match component {
                    Component::Normal(_) | Component::CurDir => {}
                    _ => {
                        return Err((
                            StatusCode::BAD_REQUEST,
                            Json(ErrorResponse {
                                error: format!(
                                    "{field} cannot contain parent traversal or absolute components"
                                ),
                            }),
                        ));
                    }
                }
            }

            Ok(Some(trimmed.to_string()))
        }
        None => Ok(existing.map(|existing| existing.to_string())),
    }
}

/// resolves a submitted value, restoring masked secrets from the stored copy
fn resolve_masked_value(
    value: String,
    secret: Option<bool>,
    existing: Option<(&str, bool)>,
    label: &str,
    key: &str,
) -> ApiResult<(String, bool)> {
    // a masked value for a stored secret always keeps the real value, even
    // if the client sent secret: false alongside the mask
    if value == SECRET_MASK {
        if let Some((existing_value, true)) = existing {
            return Ok((existing_value.to_string(), true));
        }
    }

    let secret = secret
        .unwrap_or_else(|| existing.map(|(_, secret)| secret).unwrap_or(false));
    if secret && value == SECRET_MASK {
        let existing_value =
            existing.map(|(value, _)| value).ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: format!(
                            "missing original value for masked {} {}",
                            label, key
                        ),
                    }),
                )
            })?;
        return Ok((existing_value.to_string(), secret));
    }

    Ok((value, secret))
}

fn build_service_env_vars(
    requests: Option<Vec<EnvVarRequest>>,
    existing: &[EnvVar],
) -> ApiResult<Vec<EnvVar>> {
    let Some(requests) = requests else {
        return Ok(existing.to_vec());
    };

    let existing_by_key = existing
        .iter()
        .map(|env_var| (env_var.key.clone(), env_var.clone()))
        .collect::<HashMap<_, _>>();
    let mut seen_keys = HashSet::new();
    let mut env_vars = Vec::new();

    for request in requests {
        let key = request.key.trim().to_string();
        if key.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "service env var key cannot be empty".to_string(),
                }),
            ));
        }

        if !seen_keys.insert(key.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!("duplicate service env var key: {}", key),
                }),
            ));
        }

        let existing_value = existing_by_key
            .get(&key)
            .map(|item| (item.value.as_str(), item.secret));
        let (value, secret) = resolve_masked_value(
            request.value,
            request.secret,
            existing_value,
            "service env var",
            &key,
        )?;

        env_vars.push(EnvVar { key, value, secret });
    }

    Ok(env_vars)
}

fn build_app_env_vars(
    requests: Option<Vec<EnvVarRequest>>,
    existing: &[EnvVar],
) -> ApiResult<Vec<EnvVar>> {
    let Some(requests) = requests else {
        return Ok(existing.to_vec());
    };

    let existing_by_key = existing
        .iter()
        .map(|env_var| (env_var.key.clone(), env_var.clone()))
        .collect::<HashMap<_, _>>();
    let mut seen_keys = HashSet::new();
    let mut env_vars = Vec::new();

    for request in requests {
        let key = request.key.trim().to_string();
        if key.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "shared env var key cannot be empty".to_string(),
                }),
            ));
        }

        if !seen_keys.insert(key.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!("duplicate shared env var key: {}", key),
                }),
            ));
        }

        let existing_value = existing_by_key
            .get(&key)
            .map(|item| (item.value.as_str(), item.secret));
        let (value, secret) = resolve_masked_value(
            request.value,
            request.secret,
            existing_value,
            "shared env var",
            &key,
        )?;

        env_vars.push(EnvVar { key, value, secret });
    }

    Ok(env_vars)
}

fn build_service_build_args(
    requests: Option<Vec<EnvVarRequest>>,
    existing: &[BuildArg],
) -> ApiResult<Vec<BuildArg>> {
    let Some(requests) = requests else {
        return Ok(existing.to_vec());
    };

    let existing_by_key = existing
        .iter()
        .map(|build_arg| (build_arg.key.clone(), build_arg.clone()))
        .collect::<HashMap<_, _>>();
    let mut seen_keys = HashSet::new();
    let mut build_args = Vec::new();

    for request in requests {
        let key = request.key.trim().to_string();
        if key.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "service build arg key cannot be empty".to_string(),
                }),
            ));
        }

        if !seen_keys.insert(key.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!("duplicate service build arg key: {}", key),
                }),
            ));
        }

        let existing_value = existing_by_key
            .get(&key)
            .map(|item| (item.value.as_str(), item.secret));
        let (value, secret) = resolve_masked_value(
            request.value,
            request.secret,
            existing_value,
            "service build arg",
            &key,
        )?;

        build_args.push(BuildArg { key, value, secret });
    }

    Ok(build_args)
}

fn build_service_registry_auth(
    config: &Config,
    existing_auth: Option<&ServiceRegistryAuth>,
    registry_auth: Option<ServiceRegistryAuthRequest>,
) -> ApiResult<Option<ServiceRegistryAuth>> {
    let Some(registry_auth) = registry_auth else {
        return Ok(existing_auth.cloned());
    };

    let server = normalize_optional_string(registry_auth.server);
    let username = normalize_optional_string(registry_auth.username);
    let password = normalize_optional_string(registry_auth.password);

    if server.is_none() && username.is_none() && password.is_none() {
        return Ok(None);
    }

    let username = username.ok_or_else(|| {
        (
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error:
                    "registry username is required when registry auth is set"
                        .to_string(),
            }),
        )
    })?;

    let password = match password.as_deref() {
        Some("********") | None => existing_auth
            .map(|existing| existing.password.clone())
            .ok_or_else(|| {
                (
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error:
                            "registry password is required for new registry auth"
                                .to_string(),
                    }),
                )
            })?,
        Some(password) => encrypt_value(config, password).map_err(|error| {
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse { error }),
            )
        })?,
    };

    Ok(Some(ServiceRegistryAuth {
        server,
        username,
        password,
    }))
}

fn build_services(
    config: &Config,
    app_id: Uuid,
    existing_services: &[ContainerService],
    requests: Vec<ServiceRequest>,
    is_admin: bool,
) -> ApiResult<Vec<ContainerService>> {
    if requests.is_empty() {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "services must define at least one service".to_string(),
            }),
        ));
    }

    let existing_by_name = existing_services
        .iter()
        .map(|service| (service.name.clone(), service.clone()))
        .collect::<HashMap<_, _>>();
    let mut seen_names = HashSet::new();
    let mut services = Vec::new();

    for request in requests {
        let service_name = request.name.trim().to_string();
        if service_name.is_empty() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "service name cannot be empty".to_string(),
                }),
            ));
        }
        if !seen_names.insert(service_name.clone()) {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!("duplicate service name: {}", service_name),
                }),
            ));
        }

        let mut service = existing_by_name
            .get(&service_name)
            .cloned()
            .unwrap_or_else(|| {
                ContainerService::new(
                    app_id,
                    service_name.clone(),
                    request.image.clone().unwrap_or_default(),
                    request.port,
                )
            });
        let service_type = resolve_service_type(&request, Some(&service))?;
        let requested_domains = requested_service_domains(&request);
        let requested_http_only_domains = requested_http_only_domains(&request);
        let requested_cloudflare_domains =
            request.cloudflare_domains.clone().map(normalize_domains);
        let port = request.port;
        let schedule = normalize_cron_schedule(
            request.schedule,
            service.schedule.as_deref(),
        )?;

        if matches!(
            service_type,
            ServiceType::BackgroundWorker | ServiceType::CronJob
        ) {
            if request.expose_http == Some(true) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error:
                            "background workers cannot receive public http traffic"
                                .to_string(),
                    }),
                ));
            }
            if requested_domains
                .as_ref()
                .is_some_and(|domains| !domains.is_empty())
            {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: "only web services can use custom domains"
                            .to_string(),
                    }),
                ));
            }
        } else if port == 0 {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "web and private services require a container port"
                        .to_string(),
                }),
            ));
        }

        if matches!(service_type, ServiceType::PrivateService)
            && requested_domains
                .as_ref()
                .is_some_and(|domains| !domains.is_empty())
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "only web services can use custom domains"
                        .to_string(),
                }),
            ));
        }

        if matches!(
            service_type,
            ServiceType::BackgroundWorker | ServiceType::CronJob
        ) && port == 0
            && request.health_check.is_some()
        {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error:
                        "background workers need a port before enabling http health checks"
                            .to_string(),
                }),
            ));
        }

        if matches!(service_type, ServiceType::CronJob) {
            if port != 0 {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: "cron jobs must use port 0".to_string(),
                    }),
                ));
            }
            if request.replicas.unwrap_or(1) != 1 {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: "cron jobs support exactly one replica"
                            .to_string(),
                    }),
                ));
            }
            if request
                .additional_ports
                .as_ref()
                .is_some_and(|ports| !ports.is_empty())
            {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: "cron jobs cannot expose additional ports"
                            .to_string(),
                    }),
                ));
            }
            if schedule.is_none() {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: "cron jobs require a schedule".to_string(),
                    }),
                ));
            }
        } else if schedule.is_some() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "schedule is only supported for cron jobs"
                        .to_string(),
                }),
            ));
        }

        service.app_id = app_id;
        service.name = service_name;
        service.image = request.image.unwrap_or_default();
        service.service_type = service_type;
        service.port = port;
        service.expose_http = service.is_public_http();
        service.additional_ports = normalize_additional_ports(
            request.additional_ports,
            &service.additional_ports,
            service.port,
        )?;
        service.replicas = request.replicas.unwrap_or(1);
        service.memory_limit = request.memory_limit_mb.map(|m| m * 1024 * 1024);
        service.cpu_limit = request.cpu_limit;
        service.pids_limit = validate_pids_limit(request.pids_limit)?;
        if service.memory_limit.is_some()
            || service.cpu_limit.is_some()
            || service.pids_limit.is_some()
        {
            service.legacy_no_default_limits = false;
        }
        service.depends_on = request.depends_on.unwrap_or_default();
        service.registry_auth = build_service_registry_auth(
            config,
            service.registry_auth.as_ref(),
            request.registry_auth,
        )?;
        service.env_vars =
            build_service_env_vars(request.env_vars, &service.env_vars)?;
        service.domains = if matches!(service_type, ServiceType::WebService) {
            requested_domains.unwrap_or_else(|| service.custom_domains())
        } else {
            Vec::new()
        };
        service.http_only_domains =
            if matches!(service_type, ServiceType::WebService) {
                normalize_http_only_domains(
                    requested_http_only_domains
                        .unwrap_or_else(|| service.http_only_domains()),
                    &service.domains,
                )
            } else {
                Vec::new()
            };
        service.cloudflare_domains =
            if matches!(service_type, ServiceType::WebService) {
                normalize_http_only_domains(
                    requested_cloudflare_domains
                        .unwrap_or_else(|| service.cloudflare_domains()),
                    &service.domains,
                )
            } else {
                Vec::new()
            };
        service.build_context = normalize_repo_relative_path(
            "service build context",
            request.build_context,
            service.build_context.as_deref(),
        )?;
        service.dockerfile_path = normalize_repo_relative_path(
            "service dockerfile path",
            request.dockerfile_path,
            service.dockerfile_path.as_deref(),
        )?;
        service.build_target = match request.build_target {
            Some(build_target) => normalize_optional_string(Some(build_target)),
            None => service.build_target.clone(),
        };
        service.build_network =
            request.build_network.unwrap_or(service.build_network);
        service.build_args =
            build_service_build_args(request.build_args, &service.build_args)?;
        service.command = normalize_optional_args(
            request.command,
            service.command.as_deref(),
        );
        service.entrypoint = normalize_optional_args(
            request.entrypoint,
            service.entrypoint.as_deref(),
        );
        service.working_dir = normalize_working_dir(
            request.working_dir,
            service.working_dir.as_deref(),
        )?;
        service.schedule = schedule;
        service.mounts =
            build_service_mounts(request.mounts, &service.mounts, is_admin)?;
        service.notes =
            resolve_service_notes(request.notes, service.notes.as_deref())?;
        service.basic_auth = resolve_service_basic_auth(
            request.basic_auth,
            service.basic_auth.as_ref(),
        )?;
        service.login_gate =
            resolve_login_gate(request.login_gate, service.login_gate)?;
        if service.basic_auth.is_some() && service.login_gate.is_some() {
            return Err(bad_request(format!(
                "service {} can use basic auth or the containr login, not \
                 both",
                service.name
            )));
        }
        service.port_mappings = resolve_port_mappings(
            request.port_mappings,
            &service.port_mappings,
            service_type,
        )?;
        // re-checked when only the volumes change, so a new volume can't
        // hide an existing file
        let files = request.files.unwrap_or_else(|| {
            service.files.iter().map(config_file_request).collect()
        });
        service.files = build_config_files(files, &service.mounts)?;
        service.health_check =
            request.health_check.map(|health_check| HealthCheck {
                path: health_check.path,
                interval_secs: health_check.interval_secs.unwrap_or(30),
                timeout_secs: health_check.timeout_secs.unwrap_or(5),
                retries: health_check.retries.unwrap_or(3),
            });
        service.restart_policy =
            parse_restart_policy(request.restart_policy.as_deref());
        service.updated_at = Utc::now();
        services.push(service);
    }

    Ok(services)
}

fn normalize_domain(input: &str) -> Option<String> {
    let trimmed = input
        .trim()
        .trim_start_matches("https://")
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap_or("")
        .trim_end_matches('.');
    if trimmed.is_empty() {
        return None;
    }
    Some(trimmed.to_lowercase())
}

fn normalize_domains(domains: Vec<String>) -> Vec<String> {
    let mut normalized = Vec::new();
    for domain in domains {
        if let Some(value) = normalize_domain(&domain) {
            if !normalized.iter().any(|existing| existing == &value) {
                normalized.push(value);
            }
        }
    }
    normalized
}

fn normalize_http_only_domains(
    http_only_domains: Vec<String>,
    domains: &[String],
) -> Vec<String> {
    normalize_domains(http_only_domains)
        .into_iter()
        .filter(|domain| domains.iter().any(|existing| existing == domain))
        .collect()
}

fn merge_domains(
    domain: Option<String>,
    domains: Option<Vec<String>>,
) -> Vec<String> {
    let mut combined = Vec::new();
    if let Some(domains) = domains {
        combined.extend(domains);
    }
    if let Some(domain) = domain {
        combined.push(domain);
    }
    normalize_domains(combined)
}

fn requested_service_domains(request: &ServiceRequest) -> Option<Vec<String>> {
    if request.domain.is_none() && request.domains.is_none() {
        return None;
    }

    Some(merge_domains(
        request.domain.clone(),
        request.domains.clone(),
    ))
}

fn requested_http_only_domains(
    request: &ServiceRequest,
) -> Option<Vec<String>> {
    request.http_only_domains.clone().map(normalize_domains)
}

async fn validate_app_service_domains(
    state: &AppState,
    config: &Config,
    app: &App,
) -> ApiResult<Vec<String>> {
    let mut domains = Vec::new();
    let mut cloudflare_domains = Vec::new();
    let mut seen = HashSet::new();

    for service in &app.services {
        if !service.domains.is_empty() && !service.is_public_http() {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: "only web services can use custom domains"
                        .to_string(),
                }),
            ));
        }

        let via_cloudflare = service.cloudflare_domains();
        let http_only = service.http_only_domains();
        for domain in &via_cloudflare {
            if http_only.iter().any(|entry| entry == domain) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: format!(
                            "cloudflare domain {} cannot be http-only; it \
                             gets https at the cloudflare edge",
                            domain
                        ),
                    }),
                ));
            }
        }

        for domain in service.custom_domains() {
            if !seen.insert(domain.clone()) {
                return Err((
                    StatusCode::BAD_REQUEST,
                    Json(ErrorResponse {
                        error: format!("duplicate custom domain: {}", domain),
                    }),
                ));
            }
            if via_cloudflare.iter().any(|entry| entry == &domain) {
                cloudflare_domains.push(domain);
            } else {
                domains.push(domain);
            }
        }
    }

    if !domains.is_empty() {
        // cloudflare manages dns for its own domains, so they skip the
        // resolve-to-this-server check
        validate_domains(
            &domains,
            &config.proxy.base_domain,
            config.proxy.public_ip.as_deref(),
        )
        .await
        .map_err(|error| {
            (StatusCode::BAD_REQUEST, Json(ErrorResponse { error }))
        })?;
    }

    if !cloudflare_domains.is_empty() {
        validate_cloudflare_domains(state, &cloudflare_domains, app.owner_id)
            .await?;
    }

    for domain in domains.iter().chain(cloudflare_domains.iter()) {
        if let Some(existing) =
            state.db.get_app_by_domain(domain).map_err(internal_error)?
        {
            if existing.id != app.id {
                return Err((
                    StatusCode::CONFLICT,
                    Json(ErrorResponse {
                        error: "domain already in use".to_string(),
                    }),
                ));
            }
        }
    }

    let mut all_domains = domains;
    all_domains.extend(cloudflare_domains);
    Ok(all_domains)
}

/// cloudflare-fronted domains need a connected account and a zone that
/// covers them; containr creates their dns records itself
async fn validate_cloudflare_domains(
    state: &AppState,
    domains: &[String],
    owner_id: Uuid,
) -> ApiResult<()> {
    let connected = state
        .db
        .get_cloudflare_settings()
        .map_err(internal_error)?
        .is_some();
    if !connected {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error:
                    "connect cloudflare in settings before enabling it on a domain"
                        .to_string(),
            }),
        ));
    }

    for domain in domains {
        if !state
            .db
            .cloudflare_domain_allowed(owner_id, domain)
            .map_err(internal_error)?
        {
            return Err((
                StatusCode::FORBIDDEN,
                Json(ErrorResponse {
                    error: format!(
                        "no cloudflare domain grant allows {} for this service                          owner; ask an admin to grant the domain first",
                        domain
                    ),
                }),
            ));
        }
    }

    let Some(manager) = &state.cloudflare else {
        return Ok(());
    };
    let mut zones = manager.zone_names().await;
    if zones.is_empty() {
        zones = manager
            .refresh_zones()
            .await
            .map(|list| list.iter().map(|zone| zone.name.clone()).collect())
            .unwrap_or_default();
    }
    if zones.is_empty() {
        // the zone list could not be fetched; the sync reports dns state
        // on the status endpoint instead of blocking the update
        return Ok(());
    }

    for domain in domains {
        let covered = zones.iter().any(|zone| {
            domain == zone || domain.ends_with(&format!(".{}", zone))
        });
        if !covered {
            return Err((
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error: format!(
                        "no cloudflare zone covers {}; available zones: {}",
                        domain,
                        zones.join(", ")
                    ),
                }),
            ));
        }
    }
    Ok(())
}

async fn validate_domains(
    domains: &[String],
    base_domain: &str,
    public_ip: Option<&str>,
) -> Result<(), String> {
    for domain in domains {
        validate_domain(domain, base_domain, public_ip).await?;
    }
    Ok(())
}

async fn validate_domain(
    domain: &str,
    base_domain: &str,
    public_ip: Option<&str>,
) -> Result<(), String> {
    let base_domain = base_domain.trim().to_lowercase();

    if domain == base_domain {
        return Err("domain is reserved for the dashboard".to_string());
    }

    if domain.starts_with("www.") {
        return Err("www subdomains are not supported".to_string());
    }

    let resolver = Resolver::builder_with_config(
        ResolverConfig::default(),
        TokioRuntimeProvider::default(),
    )
    .with_options(ResolverOpts::default())
    .build()
    .map_err(|e| format!("failed to start dns resolver: {}", e))?;

    let domain_ips = lookup_resolved_ips(&resolver, domain).await;
    if let Some(public_ip) =
        public_ip.map(str::trim).filter(|value| !value.is_empty())
    {
        let public_ip: IpAddr = public_ip
            .parse()
            .map_err(|_| "public_ip is not a valid IP address".to_string())?;
        if domain_ips.contains(&public_ip) {
            return Ok(());
        }
    }

    let base_domain_ips = lookup_resolved_ips(&resolver, &base_domain).await;
    if !domain_ips.is_empty()
        && !base_domain_ips.is_empty()
        && domain_ips.iter().any(|ip| base_domain_ips.contains(ip))
    {
        return Ok(());
    }

    let cname_lookup = resolver
        .lookup(domain, RecordType::CNAME)
        .await
        .map_err(|_| {
            "domain must resolve to the same public target as the base domain"
                .to_string()
        })?;

    let suffix = format!(".{}", base_domain.trim_end_matches('.'));
    for record in cname_lookup.answers() {
        if let hickory_resolver::proto::rr::RData::CNAME(cname) = &record.data {
            let target = cname.to_utf8();
            let target = target.trim_end_matches('.');
            if target.eq_ignore_ascii_case(&base_domain)
                || target.ends_with(&suffix)
            {
                return Ok(());
            }
        }
    }

    Err(
        "domain must resolve to the same public target as the base domain or CNAME to it"
            .to_string(),
    )
}

async fn lookup_resolved_ips(
    resolver: &TokioResolver,
    domain: &str,
) -> HashSet<IpAddr> {
    resolver
        .lookup_ip(domain)
        .await
        .map(|lookup| lookup.iter().collect::<HashSet<_>>())
        .unwrap_or_default()
}

fn sort_deployments_desc(mut deployments: Vec<Deployment>) -> Vec<Deployment> {
    deployments
        .sort_by_key(|deployment| std::cmp::Reverse(deployment.created_at));
    deployments
}

fn deployment_has_service_image(
    deployment: &Deployment,
    service: &ContainerService,
) -> bool {
    if !service.image.trim().is_empty() {
        return true;
    }

    if deployment.image_id.is_some() {
        return true;
    }

    deployment
        .service_deployments
        .iter()
        .any(|service_deployment| {
            service_deployment.service_id == service.id
                && service_deployment.image_id.is_some()
        })
}

fn deployment_is_for_service(
    deployment: &Deployment,
    service: &ContainerService,
) -> bool {
    if !service.image.trim().is_empty() {
        return true;
    }

    // a build that is still running or failed before starting containers
    // has no service deployments yet; show it so failures are visible
    deployment.service_deployments.is_empty()
        || deployment
            .service_deployments
            .iter()
            .any(|sd| sd.service_id == service.id)
}

fn deployment_response_for_service(
    deployment: &Deployment,
    service: &ContainerService,
) -> DeploymentResponse {
    let mut response = DeploymentResponse::from(deployment);
    response.image_id = resolve_service_image(deployment, service, 0);
    response
}

fn resolve_app_service_deployment(
    state: &AppState,
    app: &App,
    service: &ContainerService,
) -> ApiResult<Option<Deployment>> {
    let deployments = sort_deployments_desc(
        state
            .db
            .list_deployments_by_app(app.id)
            .map_err(internal_error)?,
    );

    Ok(deployments
        .iter()
        .find(|deployment| {
            deployment.status == DeploymentStatus::Running
                && deployment_has_service_image(deployment, service)
        })
        .cloned()
        .or_else(|| {
            deployments.into_iter().find(|deployment| {
                deployment_has_service_image(deployment, service)
            })
        }))
}

fn resolve_service_image(
    deployment: &Deployment,
    service: &ContainerService,
    replica_index: u32,
) -> Option<String> {
    deployment
        .service_deployments
        .iter()
        .find(|service_deployment| {
            service_deployment.service_id == service.id
                && service_deployment.replica_index == replica_index
                && service_deployment.image_id.is_some()
        })
        .and_then(|service_deployment| service_deployment.image_id.clone())
        .or_else(|| {
            deployment
                .service_deployments
                .iter()
                .find(|service_deployment| {
                    service_deployment.service_id == service.id
                })
                .and_then(|service_deployment| {
                    service_deployment.image_id.clone()
                })
        })
        .or_else(|| {
            if service.image.trim().is_empty() {
                deployment.image_id.clone()
            } else {
                Some(service.image.clone())
            }
        })
}

fn ensure_service_deployment_index(
    deployment: &mut Deployment,
    service_id: Uuid,
    replica_index: u32,
) -> usize {
    if let Some(index) =
        deployment
            .service_deployments
            .iter()
            .position(|service_deployment| {
                service_deployment.service_id == service_id
                    && service_deployment.replica_index == replica_index
            })
    {
        return index;
    }

    deployment.service_deployments.push(ServiceDeployment::new(
        service_id,
        deployment.id,
        replica_index,
    ));
    deployment.service_deployments.len() - 1
}

fn persist_deployment(
    state: &AppState,
    deployment: &Deployment,
) -> ApiResult<()> {
    state
        .db
        .save_deployment(deployment)
        .map_err(internal_error)?;
    for service_deployment in &deployment.service_deployments {
        state
            .db
            .save_service_deployment(service_deployment)
            .map_err(internal_error)?;
    }
    Ok(())
}

async fn refresh_proxy_routes(state: &AppState, app_id: Uuid) {
    if let Some(sender) = &state.proxy_update_tx {
        let _ = sender.send(ProxyRouteUpdate::RefreshApp { app_id }).await;
    }
    nudge_cloudflare_sync(state);
}

/// route changes may add or remove cloudflare domains; the manager syncs
/// tunnel ingress, dns records and the firewall in the background
fn nudge_cloudflare_sync(state: &AppState) {
    if let Some(manager) = &state.cloudflare {
        manager.request_sync();
    }
}

fn app_mount_root(data_dir: &FsPath, app_id: Uuid) -> PathBuf {
    data_dir
        .join("builds")
        .join("app-mounts")
        .join(app_id.to_string())
}

fn service_mount_root(
    data_dir: &FsPath,
    app_id: Uuid,
    service_id: Uuid,
) -> PathBuf {
    app_mount_root(data_dir, app_id).join(service_id.to_string())
}

async fn app_service_manager(
    state: &AppState,
    encryption_secret: Option<String>,
) -> ApiResult<AppServiceManager> {
    AppServiceManager::new(state.data_dir.join("builds"), encryption_secret)
        .await
        .map(|manager| manager.with_database(state.db.clone()))
        .map_err(internal_error)
}

async fn get_app_service_logs(
    state: &AppState,
    app: &App,
    service: &ContainerService,
    tail: usize,
    encryption_secret: Option<String>,
) -> ApiResult<String> {
    let manager = app_service_manager(state, encryption_secret).await?;

    if service.is_cron_job() {
        let containers = manager
            .list_cron_job_containers(app, service)
            .await
            .map_err(|error| {
            service_manager_error("list cron logs", error)
        })?;
        let mut output = Vec::new();

        for container in containers {
            let logs =
                manager.get_service_logs(&container, tail).await.map_err(
                    |error| service_manager_error("read service logs", error),
                )?;
            if !logs.trim().is_empty() {
                output.push(format!(
                    "==> {} <==\n{}",
                    container,
                    logs.trim_end()
                ));
            }
        }

        return Ok(output.join("\n\n"));
    }

    let deployment = resolve_app_service_deployment(state, app, service)?
        .ok_or_else(|| bad_request("service has not been deployed"))?;
    let container_ids = deployment
        .service_deployments
        .iter()
        .filter(|service_deployment| {
            service_deployment.service_id == service.id
        })
        .filter_map(|service_deployment| {
            service_deployment.container_id.clone()
        })
        .collect::<Vec<_>>();

    if container_ids.is_empty() {
        return Ok(String::new());
    }

    let mut output = Vec::new();
    let multi_container = container_ids.len() > 1;
    for container_id in container_ids {
        let logs = manager
            .get_service_logs(&container_id, tail)
            .await
            .map_err(|error| {
                service_manager_error("read service logs", error)
            })?;
        if multi_container {
            output.push(format!(
                "==> {} <==\n{}",
                container_id,
                logs.trim_end()
            ));
        } else {
            output.push(logs.trim_end().to_string());
        }
    }

    Ok(output.join("\n\n"))
}

async fn stop_app_service(
    state: &AppState,
    app: &App,
    service: &ContainerService,
    encryption_secret: Option<String>,
) -> ApiResult<()> {
    let mut deployment =
        resolve_app_service_deployment(state, app, service)?
            .ok_or_else(|| bad_request("service has not been deployed"))?;
    let manager = app_service_manager(state, encryption_secret).await?;
    let mut changed = false;

    if service.is_cron_job() {
        let containers = manager
            .list_cron_job_containers(app, service)
            .await
            .map_err(|error| {
            service_manager_error("stop service", error)
        })?;
        for container in containers {
            let _ = manager.stop_service_replica(&container).await;
            changed = true;
        }
    }

    for service_deployment in
        deployment
            .service_deployments
            .iter_mut()
            .filter(|service_deployment| {
                service_deployment.service_id == service.id
            })
    {
        if let Some(container_id) = service_deployment.container_id.clone() {
            let _ = manager.stop_service_replica(&container_id).await;
        }
        service_deployment.status = DeploymentStatus::Stopped;
        service_deployment.finished_at = Some(Utc::now());
        service_deployment.container_id = None;
        changed = true;
    }

    if changed {
        persist_deployment(state, &deployment)?;
        if service.is_public_http() {
            refresh_proxy_routes(state, app.id).await;
        }
    }

    Ok(())
}

async fn start_app_service(
    state: &AppState,
    app: &App,
    service: &ContainerService,
    encryption_secret: Option<String>,
) -> ApiResult<()> {
    if service.is_cron_job() {
        return Err(bad_request(
            "cron jobs are scheduled and cannot be started manually",
        ));
    }

    let mut deployment =
        resolve_app_service_deployment(state, app, service)?
            .ok_or_else(|| bad_request("service has no deployed image"))?;
    let manager = app_service_manager(state, encryption_secret).await?;
    let mut changed = false;

    for replica_index in 0..service.replicas.max(1) {
        let index = ensure_service_deployment_index(
            &mut deployment,
            service.id,
            replica_index,
        );
        let already_running = deployment.service_deployments[index].status
            == DeploymentStatus::Running
            && deployment.service_deployments[index].container_id.is_some();
        if already_running {
            continue;
        }

        let image = resolve_service_image(&deployment, service, replica_index)
            .ok_or_else(|| bad_request("service has no deployed image"))?;
        let container_id = manager
            .start_service_replica(
                app,
                service,
                &deployment,
                &image,
                replica_index,
            )
            .await
            .map_err(|error| service_manager_error("start service", error))?;

        let service_deployment = &mut deployment.service_deployments[index];
        service_deployment.image_id = Some(image);
        service_deployment.container_id = Some(container_id);
        service_deployment.status = DeploymentStatus::Running;
        service_deployment.started_at = Some(Utc::now());
        service_deployment.finished_at = None;
        changed = true;
    }

    if changed {
        deployment.status = DeploymentStatus::Running;
        if deployment.started_at.is_none() {
            deployment.started_at = Some(Utc::now());
        }
        deployment.finished_at = Some(Utc::now());
        persist_deployment(state, &deployment)?;
        if service.is_public_http() {
            refresh_proxy_routes(state, app.id).await;
        }
    }

    Ok(())
}

async fn reconcile_app_service_replicas(
    state: &AppState,
    app: &App,
    service: &ContainerService,
    encryption_secret: Option<String>,
) -> ApiResult<()> {
    if service.is_cron_job() {
        return Ok(());
    }

    let Some(mut deployment) =
        resolve_app_service_deployment(state, app, service)?
    else {
        return Ok(());
    };
    let manager = app_service_manager(state, encryption_secret).await?;
    let desired_replicas = service.replicas.max(1);
    let mut changed = false;

    for replica_index in 0..desired_replicas {
        let index = ensure_service_deployment_index(
            &mut deployment,
            service.id,
            replica_index,
        );
        let already_running = deployment.service_deployments[index].status
            == DeploymentStatus::Running
            && deployment.service_deployments[index].container_id.is_some();
        if already_running {
            continue;
        }

        let image = resolve_service_image(&deployment, service, replica_index)
            .ok_or_else(|| bad_request("service has no deployed image"))?;
        let container_id = manager
            .start_service_replica(
                app,
                service,
                &deployment,
                &image,
                replica_index,
            )
            .await
            .map_err(|error| service_manager_error("scale service", error))?;

        let service_deployment = &mut deployment.service_deployments[index];
        service_deployment.image_id = Some(image);
        service_deployment.container_id = Some(container_id);
        service_deployment.status = DeploymentStatus::Running;
        service_deployment.started_at = Some(Utc::now());
        service_deployment.finished_at = None;
        changed = true;
    }

    for service_deployment in
        deployment
            .service_deployments
            .iter_mut()
            .filter(|service_deployment| {
                service_deployment.service_id == service.id
                    && service_deployment.replica_index >= desired_replicas
            })
    {
        if let Some(container_id) = service_deployment.container_id.clone() {
            let _ = manager.stop_service_replica(&container_id).await;
        }
        service_deployment.status = DeploymentStatus::Stopped;
        service_deployment.finished_at = Some(Utc::now());
        service_deployment.container_id = None;
        changed = true;
    }

    if changed {
        if deployment.started_at.is_none() {
            deployment.started_at = Some(Utc::now());
        }
        deployment.finished_at = Some(Utc::now());
        if deployment
            .service_deployments
            .iter()
            .any(|service_deployment| {
                service_deployment.service_id == service.id
                    && service_deployment.status == DeploymentStatus::Running
            })
        {
            deployment.status = DeploymentStatus::Running;
        }
        persist_deployment(state, &deployment)?;
    }

    Ok(())
}

async fn delete_app_runtime(state: &AppState, app: &App) -> ApiResult<()> {
    let db_manager = DatabaseManager::new();
    let grouped_databases = state
        .db
        .list_managed_databases_by_owner(app.owner_id)
        .map_err(internal_error)?
        .into_iter()
        .filter(|database| database.group_id == Some(app.id))
        .collect::<Vec<_>>();

    for mut database in grouped_databases {
        let _ = db_manager.stop_database(&mut database).await;
        let database_root = database.root_path();
        if database_root.starts_with(&state.data_dir) {
            if let Err(error) = tokio::fs::remove_dir_all(&database_root).await
            {
                if error.kind() != ErrorKind::NotFound {
                    warn!(
                        database_id = %database.id,
                        error = %error,
                        "failed to remove database data"
                    );
                }
            }
        }
        state
            .db
            .delete_managed_database(database.id)
            .map_err(internal_error)?;
    }

    let queue_manager = QueueManager::new();
    let grouped_queues = state
        .db
        .list_managed_queues_by_owner(app.owner_id)
        .map_err(internal_error)?
        .into_iter()
        .filter(|queue| queue.group_id == Some(app.id))
        .collect::<Vec<_>>();

    for mut queue in grouped_queues {
        let _ = queue_manager.stop_queue(&mut queue).await;
        let queue_root = queue.root_path();
        if queue_root.starts_with(&state.data_dir) {
            if let Err(error) = tokio::fs::remove_dir_all(&queue_root).await {
                if error.kind() != ErrorKind::NotFound {
                    warn!(
                        queue_id = %queue.id,
                        error = %error,
                        "failed to remove queue data"
                    );
                }
            }
        }
        state
            .db
            .delete_managed_queue(queue.id)
            .map_err(internal_error)?;
    }

    let docker_manager = DockerContainerManager::new();
    let container_prefix = format!("containr-{}", app.id);
    let cron_prefix = format!(
        "containr-cron-{}-",
        app.id.to_string().split('-').next().unwrap_or_default()
    );
    let container_names = docker_manager
        .list_containers()
        .await
        .map_err(internal_error)?
        .into_iter()
        .map(|container| container.id)
        .filter(|name| {
            name.starts_with(&container_prefix)
                || name.starts_with(&cron_prefix)
        })
        .collect::<Vec<_>>();

    docker_manager
        .stop_service_group(container_names)
        .await
        .map_err(internal_error)?;
    docker_manager
        .remove_network(&app.network_name())
        .await
        .map_err(internal_error)?;

    let shared_root = app_mount_root(&state.data_dir, app.id)
        .join(service_support::SHARED_MOUNTS_DIR);
    let mount_roots = app
        .services
        .iter()
        .map(|service| service_mount_root(&state.data_dir, app.id, service.id))
        .chain(std::iter::once(shared_root));
    for mount_root in mount_roots {
        if let Err(error) = tokio::fs::remove_dir_all(&mount_root).await {
            if error.kind() != ErrorKind::NotFound {
                return Err(internal_error(format!(
                    "failed to remove service mount data: {}",
                    error
                )));
            }
        }
    }

    Ok(())
}

/// clears group links on managed databases/queues of a deleted app
fn detach_managed_services_from_app(
    state: &AppState,
    app: &App,
) -> ApiResult<()> {
    for mut database in state
        .db
        .list_managed_databases_by_owner(app.owner_id)
        .map_err(internal_error)?
        .into_iter()
        .filter(|database| database.group_id == Some(app.id))
    {
        database.group_id = None;
        database.updated_at = Utc::now();
        state
            .db
            .save_managed_database(&database)
            .map_err(internal_error)?;
    }

    for mut queue in state
        .db
        .list_managed_queues_by_owner(app.owner_id)
        .map_err(internal_error)?
        .into_iter()
        .filter(|queue| queue.group_id == Some(app.id))
    {
        queue.group_id = None;
        queue.updated_at = Utc::now();
        state
            .db
            .save_managed_queue(&queue)
            .map_err(internal_error)?;
    }

    Ok(())
}

async fn delete_app_service(
    state: &AppState,
    config: &Config,
    app: &App,
    service: &ContainerService,
    encryption_secret: Option<String>,
) -> ApiResult<()> {
    if app.services.len() == 1 {
        let _ = stop_app_service(state, app, service, encryption_secret).await;
        delete_app_runtime(state, app).await?;
        state.db.delete_app(app.id).map_err(internal_error)?;
        detach_managed_services_from_app(state, app)?;
        // the app is gone, so this drops its routes
        refresh_proxy_routes(state, app.id).await;
        return Ok(());
    }

    let _ = stop_app_service(state, app, service, encryption_secret).await;

    let mut updated_app = app.clone();
    updated_app
        .services
        .retain(|candidate| candidate.id != service.id);
    updated_app.updated_at = Utc::now();
    state.db.save_app(&updated_app).map_err(internal_error)?;

    for mut deployment in state
        .db
        .list_deployments_by_app(app.id)
        .map_err(internal_error)?
    {
        let mut changed = false;
        for service_deployment in deployment
            .service_deployments
            .iter_mut()
            .filter(|service_deployment| {
                service_deployment.service_id == service.id
            })
        {
            service_deployment.status = DeploymentStatus::Stopped;
            service_deployment.finished_at = Some(Utc::now());
            service_deployment.container_id = None;
            changed = true;
        }

        if changed {
            persist_deployment(state, &deployment)?;
        }
    }

    let mount_root = service_mount_root(&state.data_dir, app.id, service.id);
    if let Err(error) = tokio::fs::remove_dir_all(&mount_root).await {
        if error.kind() != ErrorKind::NotFound {
            return Err(internal_error(error));
        }
    }

    if service.is_public_http() {
        refresh_proxy_routes(state, app.id).await;
    }

    let domains = updated_app.managed_certificate_domains();
    if !domains.is_empty() {
        if let Some(tx) = &state.cert_request_tx {
            for domain in domains {
                let _ = tx.try_send(domain);
            }
        } else {
            warn!("certificate issuance not available for updated app domain");
        }
    } else if !config.proxy.base_domain.is_empty() {
        let _ = &config.proxy.base_domain;
    }

    Ok(())
}

fn ensure_database_not_starting(database: &ManagedDatabase) -> ApiResult<()> {
    if database.status == ServiceStatus::Starting {
        return Err(conflict("database is already starting"));
    }

    Ok(())
}

fn mark_database_starting(database: &mut ManagedDatabase) {
    database.status = ServiceStatus::Starting;
    database.container_id = None;
    database.updated_at = Utc::now();
}

pub(crate) async fn run_database_action(
    state: &AppState,
    action: ServiceAction,
    database: &mut ManagedDatabase,
) -> ApiResult<()> {
    let manager = DatabaseManager::new();

    match action {
        ServiceAction::Start => {
            ensure_database_not_starting(database)?;
            if manager.is_running(database).await {
                return Err(bad_request("database is already running"));
            }

            mark_database_starting(database);
            state
                .db
                .save_managed_database(database)
                .map_err(internal_error)?;

            if let Err(error) = manager.start_database(database).await {
                database.status = ServiceStatus::Failed;
                database.updated_at = Utc::now();
                let _ = state.db.save_managed_database(database);
                return Err(service_manager_error("start service", error));
            }
        }
        ServiceAction::Stop => {
            manager.stop_database(database).await.map_err(|error| {
                service_manager_error("stop service", error)
            })?;
        }
        ServiceAction::Restart => {
            ensure_database_not_starting(database)?;
            manager.stop_database(database).await.map_err(|error| {
                service_manager_error("restart service", error)
            })?;

            mark_database_starting(database);
            state
                .db
                .save_managed_database(database)
                .map_err(internal_error)?;

            if let Err(error) = manager.start_database(database).await {
                database.status = ServiceStatus::Failed;
                database.updated_at = Utc::now();
                let _ = state.db.save_managed_database(database);
                return Err(service_manager_error("restart service", error));
            }
        }
    }

    state
        .db
        .save_managed_database(database)
        .map_err(internal_error)?;
    Ok(())
}

async fn run_queue_action(
    state: &AppState,
    action: ServiceAction,
    queue: &mut ManagedQueue,
) -> ApiResult<()> {
    let manager = QueueManager::new();

    match action {
        ServiceAction::Start => {
            manager.start_queue(queue).await.map_err(|error| {
                service_manager_error("start service", error)
            })?;
        }
        ServiceAction::Stop => {
            manager.stop_queue(queue).await.map_err(|error| {
                service_manager_error("stop service", error)
            })?;
        }
        ServiceAction::Restart => {
            manager.stop_queue(queue).await.map_err(|error| {
                service_manager_error("restart service", error)
            })?;
            manager.start_queue(queue).await.map_err(|error| {
                service_manager_error("restart service", error)
            })?;
        }
    }

    state.db.save_managed_queue(queue).map_err(internal_error)?;
    Ok(())
}

/// trims and validates a repository url from user input. empty values
/// pass through (a service can defer source configuration); anything
/// else must be an https url to a public host
fn validate_source_url(input: &str) -> ApiResult<&str> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok("");
    }
    containr_common::git_url::validate_git_source_url(trimmed).map_err(
        |reason| bad_request(format!("invalid repository url: {}", reason)),
    )?;
    Ok(trimmed)
}

fn resolve_rollout_strategy(
    override_value: Option<&str>,
    default_value: RolloutStrategy,
) -> ApiResult<RolloutStrategy> {
    match override_value {
        None => Ok(default_value),
        Some(value) => parse_rollout_strategy(value).ok_or_else(|| {
            (
                StatusCode::BAD_REQUEST,
                Json(ErrorResponse {
                    error:
                        "invalid rollout strategy. use stop_first or start_first"
                            .to_string(),
                }),
            )
        }),
    }
}

fn parse_rollout_strategy(value: &str) -> Option<RolloutStrategy> {
    match value.trim().to_ascii_lowercase().as_str() {
        "stop_first" | "stop-first" | "stopfirst" => {
            Some(RolloutStrategy::StopFirst)
        }
        "start_first" | "start-first" | "startfirst" => {
            Some(RolloutStrategy::StartFirst)
        }
        _ => None,
    }
}

#[allow(dead_code)]
pub(crate) async fn replay_deployment_job(
    state: &AppState,
    app: &App,
    deployment: &Deployment,
) -> anyhow::Result<()> {
    let source_url = deployment
        .source_url
        .clone()
        .unwrap_or_else(|| app.github_url.clone());
    let source =
        resolve_source_deployment_source(state, app.owner_id, &source_url)
            .await
            .map_err(|(status, error)| {
                anyhow::anyhow!(
                    "source recovery failed with status {}: {}",
                    status,
                    error.error
                )
            })?;

    state.db.append_deployment_log(
        deployment.id,
        "deployment requeued after containr restart",
    )?;

    let job = DeploymentJob {
        deployment_id: deployment.id,
        app_id: app.id,
        commit_sha: deployment.commit_sha.clone(),
        commit_message: deployment.commit_message.clone(),
        branch: deployment.branch.clone(),
        source,
        rollout_strategy: deployment.rollout_strategy,
        rollback_from_deployment_id: deployment.rollback_from_deployment_id,
        local_build_service_id: None,
    };

    state.deployment_tx.send(job).await.map_err(|error| {
        anyhow::anyhow!("failed to requeue deployment: {}", error)
    })?;

    Ok(())
}

#[allow(dead_code)]
fn deployment_source_url(source: &DeploymentSource) -> String {
    match source {
        DeploymentSource::RemoteGit { url, .. } => url.clone(),
        DeploymentSource::LocalPath { path } => path.clone(),
        DeploymentSource::None => String::new(),
    }
}

#[allow(dead_code)]
pub(crate) async fn resolve_source_deployment_source(
    state: &AppState,
    owner_id: Uuid,
    source_url: &str,
) -> ApiResult<DeploymentSource> {
    let app = App {
        id: Uuid::nil(),
        name: "replay".to_string(),
        github_url: source_url.to_string(),
        branch: "main".to_string(),
        domains: Vec::new(),
        domain: None,
        env_vars: Vec::new(),
        auto_deploy_enabled: true,
        auto_deploy_watch_paths: Vec::new(),
        auto_deploy_cleanup_stale_deployments: true,
        deploy_webhook_token: None,
        port: 8080,
        services: Vec::new(),
        rollout_strategy: RolloutStrategy::StopFirst,
        owner_id,
        created_at: Utc::now(),
        updated_at: Utc::now(),
    };

    resolve_app_deployment_source(state, owner_id, &app).await
}

#[cfg(test)]
mod services_test {
    use super::{
        build_app_env_vars, build_default_urls, build_service_env_vars,
        default_service_domain, diff_settings_values,
        supported_template_message, EnvVar, EnvVarRequest, ProxyConfig,
        ServiceAction, ServiceInventoryItem, ServiceResourceKind, ServiceType,
        TemplateKind,
    };
    use chrono::Utc;
    use containr_common::service_inventory::ServiceRuntimeStatus;
    use serde_json::json;
    use uuid::Uuid;

    #[test]
    fn diff_reports_scalar_object_and_keyed_array_changes() {
        let before = json!({
            "branch": "main",
            "env_vars": [
                { "key": "A", "value": "1", "secret": false },
                { "key": "B", "value": "x", "secret": true },
            ],
            "service": { "replicas": 1, "domains": ["a.example.com"] },
        });
        let after = json!({
            "branch": "dev",
            "env_vars": [
                { "key": "A", "value": "2", "secret": false },
                { "key": "C", "value": "new", "secret": false },
            ],
            "service": { "replicas": 3, "domains": ["b.example.com"] },
        });
        let mut changes = Vec::new();
        diff_settings_values("", &before, &after, &mut changes);
        changes.sort_by(|a, b| a.field.cmp(&b.field));
        let fields: Vec<&str> =
            changes.iter().map(|change| change.field.as_str()).collect();
        assert_eq!(
            fields,
            vec![
                "branch",
                "env_vars.A.value",
                "env_vars.B",
                "env_vars.C",
                "service.domains",
                "service.replicas",
            ]
        );
        let added = changes
            .iter()
            .find(|change| change.field == "env_vars.C")
            .expect("added var");
        assert_eq!(added.from, None);
        let removed = changes
            .iter()
            .find(|change| change.field == "env_vars.B")
            .expect("removed var");
        assert_eq!(removed.to, None);
        // masked secrets compare equal, so no diff for B's value itself
        assert!(!fields.contains(&"env_vars.B.value"));
    }

    #[test]
    fn masked_env_var_keeps_existing_secret_even_if_marked_plain() {
        let existing = vec![EnvVar {
            key: "TOKEN".to_string(),
            value: "real-value".to_string(),
            secret: true,
        }];
        let request = || {
            Some(vec![EnvVarRequest {
                key: "TOKEN".to_string(),
                value: "********".to_string(),
                secret: Some(false),
            }])
        };

        for result in [
            build_service_env_vars(request(), &existing),
            build_app_env_vars(request(), &existing),
        ] {
            let env_vars = result.expect("masked value should resolve");
            assert_eq!(env_vars[0].value, "real-value");
            assert!(env_vars[0].secret);
        }
    }

    #[test]
    fn masked_env_var_without_original_is_rejected() {
        let result = build_app_env_vars(
            Some(vec![EnvVarRequest {
                key: "NEW".to_string(),
                value: "********".to_string(),
                secret: Some(true),
            }]),
            &[],
        );
        assert!(result.is_err());
    }

    #[test]
    fn service_action_parser_accepts_canonical_actions() {
        assert_eq!(ServiceAction::parse("start"), Some(ServiceAction::Start));
        assert_eq!(ServiceAction::parse("stop"), Some(ServiceAction::Stop));
        assert_eq!(
            ServiceAction::parse("restart"),
            Some(ServiceAction::Restart)
        );
        assert_eq!(ServiceAction::parse("unknown"), None);
    }

    #[test]
    fn template_kind_accepts_current_service_templates() {
        assert_eq!(
            TemplateKind::parse("postgresql"),
            Some(TemplateKind::Postgresql)
        );
        assert_eq!(TemplateKind::parse("valkey"), Some(TemplateKind::Redis));
        assert_eq!(TemplateKind::parse("mariadb"), Some(TemplateKind::Mariadb));
        assert_eq!(TemplateKind::parse("qdrant"), Some(TemplateKind::Qdrant));
        assert_eq!(
            TemplateKind::parse("rabbitmq"),
            Some(TemplateKind::Rabbitmq)
        );
        assert_eq!(TemplateKind::parse("unknown"), None);
    }

    #[test]
    fn template_kind_reports_queue_template_only_for_rabbitmq() {
        assert!(TemplateKind::Rabbitmq.is_queue());
        assert!(!TemplateKind::Postgresql.is_queue());
    }

    #[test]
    fn supported_template_message_lists_current_templates() {
        assert_eq!(
            supported_template_message(),
            "invalid template. supported: postgresql, redis, mariadb, qdrant, rabbitmq"
        );
    }

    mod parity {
        use super::super::{
            build_config_files, build_service_mounts, resolve_port_mappings,
            resolve_service_basic_auth, resolve_service_notes,
            validate_port_mappings, BasicAuthRequest, ConfigFileRequest,
            PortMappingRequest, ServiceMountRequest, ServiceRequest,
            MAX_CONFIG_FILE_BYTES,
        };
        use crate::state::AppState;
        use axum::http::StatusCode;
        use containr_common::models::{
            App, BasicAuth, ContainerService, DeploymentChannel, PortMapping,
            PortProtocol, ServiceMount, ServiceType, User,
        };
        use containr_common::{Config, Database, DatabaseConfig};
        use std::sync::Arc;
        use tokio::sync::{mpsc, RwLock};
        use uuid::Uuid;

        fn mapping(
            host: u16,
            container: u16,
            proto: Option<&str>,
        ) -> PortMappingRequest {
            PortMappingRequest {
                host_port: host,
                container_port: container,
                protocol: proto.map(ToOwned::to_owned),
                public: None,
            }
        }

        fn state() -> (AppState, tempfile::TempDir) {
            let dir = tempfile::tempdir().expect("tempdir");
            let db = Database::open(&DatabaseConfig {
                path: dir
                    .path()
                    .join("db.sqlite3")
                    .to_string_lossy()
                    .into_owned(),
            })
            .expect("db");
            let (tx, _rx) = mpsc::channel(1);
            let state = AppState::new(
                Arc::new(RwLock::new(Config::default())),
                dir.path().join("config.toml"),
                dir.path().to_path_buf(),
                db,
                tx,
                None,
                None,
                None,
            )
            .expect("state");
            (state, dir)
        }

        fn app_with_mappings(db: &Database, mappings: Vec<PortMapping>) -> App {
            let user = User::new_with_password(
                format!("{}@example.com", Uuid::new_v4()),
                "hash".to_string(),
            );
            db.save_user(&user).expect("save user");
            let mut app = App::new("a".to_string(), String::new(), user.id);
            let mut service = ContainerService::new(
                app.id,
                "web".to_string(),
                "nginx".to_string(),
                80,
            );
            service.port_mappings = mappings;
            app.services.push(service);
            app
        }

        #[test]
        fn port_mappings_are_parsed_and_validated() {
            let parsed = resolve_port_mappings(
                Some(vec![
                    mapping(2222, 22, None),
                    mapping(5353, 53, Some("UDP")),
                    mapping(5353, 53, Some("tcp")),
                ]),
                &[],
                ServiceType::WebService,
            )
            .expect("valid mappings");
            assert_eq!(parsed.len(), 3);
            assert_eq!(parsed[0].protocol, PortProtocol::Tcp);
            assert_eq!(parsed[1].protocol, PortProtocol::Udp);
            assert!(!parsed[0].public);
            assert!(!parsed[1].public);

            let public = resolve_port_mappings(
                Some(vec![PortMappingRequest {
                    public: Some(true),
                    ..mapping(2223, 22, None)
                }]),
                &[],
                ServiceType::WebService,
            )
            .expect("public mapping");
            assert!(public[0].public);

            let existing = parsed.clone();
            assert_eq!(
                resolve_port_mappings(None, &existing, ServiceType::WebService)
                    .expect("keep"),
                existing
            );

            for invalid in [
                vec![mapping(0, 22, None)],
                vec![mapping(22, 0, None)],
                vec![mapping(22, 22, Some("sctp"))],
                vec![mapping(22, 22, None), mapping(22, 23, Some("tcp"))],
            ] {
                assert!(resolve_port_mappings(
                    Some(invalid),
                    &[],
                    ServiceType::WebService
                )
                .is_err());
            }
            assert!(resolve_port_mappings(
                Some(vec![mapping(2222, 22, None)]),
                &[],
                ServiceType::CronJob
            )
            .is_err());
        }

        #[test]
        fn managed_ports_default_private_and_toggle_explicitly() {
            let mut port = Some(15432);
            let mut public = true;
            super::super::apply_managed_port(
                None,
                None,
                &mut port,
                &mut public,
            )
            .expect("keep");
            assert_eq!(port, Some(15432));
            assert!(public);

            super::super::apply_managed_port(
                Some(Some(15433)),
                None,
                &mut port,
                &mut public,
            )
            .expect("new port");
            assert_eq!(port, Some(15433));
            assert!(!public);

            super::super::apply_managed_port(
                None,
                Some(true),
                &mut port,
                &mut public,
            )
            .expect("make public");
            assert!(public);
            super::super::apply_managed_port(
                None,
                Some(false),
                &mut port,
                &mut public,
            )
            .expect("make private");
            assert!(!public);
            super::super::apply_managed_port(
                Some(None),
                None,
                &mut port,
                &mut public,
            )
            .expect("clear");
            assert_eq!(port, None);
            assert!(!public);
        }

        #[test]
        fn port_mappings_reject_reserved_and_taken_ports() {
            let (state, _dir) = state();
            let config = Config::default();
            let tcp = |host| PortMapping {
                host_port: host,
                container_port: 80,
                protocol: PortProtocol::Tcp,
                public: true,
            };

            for reserved in [
                config.proxy.http_port,
                config.proxy.https_port,
                config.server.port,
            ] {
                let app = app_with_mappings(&state.db, vec![tcp(reserved)]);
                assert!(validate_port_mappings(&state, &config, &app).is_err());
            }

            let first = app_with_mappings(&state.db, vec![tcp(8081)]);
            state.db.save_app(&first).expect("save first");
            let second = app_with_mappings(&state.db, vec![tcp(8081)]);
            let error = validate_port_mappings(&state, &config, &second)
                .expect_err("taken port");
            assert_eq!(error.0, StatusCode::CONFLICT);

            // the same app re-validating its own mapping is fine
            assert!(validate_port_mappings(&state, &config, &first).is_ok());

            let udp = PortMapping {
                protocol: PortProtocol::Udp,
                ..tcp(8081)
            };
            let third = app_with_mappings(&state.db, vec![udp]);
            assert!(validate_port_mappings(&state, &config, &third).is_ok());

            let mut duplicate = app_with_mappings(&state.db, vec![tcp(9000)]);
            let mut sibling = duplicate.services[0].clone();
            sibling.id = Uuid::new_v4();
            sibling.name = "api".to_string();
            duplicate.services.push(sibling);
            assert!(
                validate_port_mappings(&state, &config, &duplicate).is_err()
            );
        }

        #[test]
        fn basic_auth_resolution_keeps_and_disables() {
            let existing = BasicAuth {
                username: "admin".to_string(),
                password_hash: "stored".to_string(),
            };
            let request = |username: Option<&str>, password: Option<&str>| {
                Some(Some(BasicAuthRequest {
                    username: username.map(ToOwned::to_owned),
                    password: password.map(ToOwned::to_owned),
                }))
            };

            assert_eq!(
                resolve_service_basic_auth(None, Some(&existing))
                    .expect("absent keeps"),
                Some(existing.clone())
            );
            assert!(resolve_service_basic_auth(Some(None), Some(&existing))
                .expect("null disables")
                .is_none());
            assert!(resolve_service_basic_auth(
                request(None, Some("pw")),
                Some(&existing)
            )
            .expect("missing username disables")
            .is_none());
            assert!(resolve_service_basic_auth(
                request(Some("  "), None),
                Some(&existing)
            )
            .expect("empty username disables")
            .is_none());

            let renamed = resolve_service_basic_auth(
                request(Some("ops"), None),
                Some(&existing),
            )
            .expect("keeps hash")
            .expect("enabled");
            assert_eq!(renamed.username, "ops");
            assert_eq!(renamed.password_hash, "stored");

            assert!(resolve_service_basic_auth(
                request(Some("ops"), None),
                None
            )
            .is_err());
            assert!(resolve_service_basic_auth(
                request(Some("a:b"), Some("pw")),
                None
            )
            .is_err());

            let created = resolve_service_basic_auth(
                request(Some("ops"), Some("pw")),
                None,
            )
            .expect("hashes")
            .expect("enabled");
            assert!(crate::auth::verify_password("pw", &created.password_hash)
                .expect("verify"));
        }

        #[test]
        fn restart_policy_accepts_aliases() {
            use super::super::parse_restart_policy;
            use containr_common::models::RestartPolicy;
            for (raw, expected) in [
                ("on-failure", RestartPolicy::OnFailure),
                ("on_failure", RestartPolicy::OnFailure),
                ("unless-stopped", RestartPolicy::UnlessStopped),
                ("unless_stopped", RestartPolicy::UnlessStopped),
                ("no", RestartPolicy::Never),
                ("always", RestartPolicy::Always),
            ] {
                assert_eq!(parse_restart_policy(Some(raw)), expected);
            }
        }

        #[test]
        fn secret_env_vars_can_be_revealed_by_the_owner() {
            use super::super::{RevealEnvVarRequest, ServiceSvc};
            use containr_common::models::EnvVar;

            let (state, _dir) = state();
            let mut app = app_with_mappings(&state.db, Vec::new());
            app.env_vars = vec![EnvVar {
                key: "SHARED_TOKEN".to_string(),
                value: "shared-value".to_string(),
                secret: true,
            }];
            app.services[0].env_vars = vec![EnvVar {
                key: "POSTGRES_PASSWORD".to_string(),
                value: "s3cret".to_string(),
                secret: true,
            }];
            state.db.save_app(&app).expect("save app");
            let service_id = app.services[0].id;
            let svc = ServiceSvc::new(state.clone());
            let ask = |key: &str, scope: Option<&str>| RevealEnvVarRequest {
                key: key.to_string(),
                scope: scope.map(ToOwned::to_owned),
            };

            let revealed = svc
                .reveal_env_var(
                    app.owner_id,
                    service_id,
                    ask("POSTGRES_PASSWORD", None),
                )
                .expect("reveal service var");
            assert_eq!(revealed.value, "s3cret");
            let shared = svc
                .reveal_env_var(
                    app.owner_id,
                    service_id,
                    ask("SHARED_TOKEN", Some("shared")),
                )
                .expect("reveal shared var");
            assert_eq!(shared.value, "shared-value");

            let missing = svc
                .reveal_env_var(app.owner_id, service_id, ask("NOPE", None))
                .expect_err("unknown key");
            assert_eq!(missing.0, StatusCode::NOT_FOUND);

            let stranger = User::new_with_password(
                "stranger@example.com".to_string(),
                "hash".to_string(),
            );
            state.db.save_user(&stranger).expect("save stranger");
            assert!(svc
                .reveal_env_var(
                    stranger.id,
                    service_id,
                    ask("POSTGRES_PASSWORD", None)
                )
                .is_err());
        }

        #[tokio::test]
        async fn webhook_settings_are_redacted_and_rotation_returns_secret_once(
        ) {
            use super::super::{settings_response, ServiceSvc};

            let (state, _dir) = state();
            let app = app_with_mappings(&state.db, Vec::new());
            state.db.save_app(&app).expect("save app");
            let service = app.services[0].clone();

            let settings = settings_response(&app, &service);
            assert_eq!(settings.auto_deploy.webhook_token, "********");
            assert!(!settings.auto_deploy.webhook_path.contains("token="));

            let rotated = ServiceSvc::new(state.clone())
                .rotate_deploy_webhook_token(app.owner_id, service.id)
                .expect("rotate");
            assert!(rotated.webhook_path.contains("token="));
            assert!(!rotated.webhook_token.is_empty());
            let stored = state
                .db
                .get_app(app.id)
                .expect("load")
                .expect("app")
                .deploy_webhook_token
                .expect("hash");
            assert_ne!(stored, rotated.webhook_token);
            assert!(stored.starts_with("sha256:"));
        }

        #[tokio::test]
        async fn cloudflare_domains_require_owner_grants_and_are_unique() {
            use super::super::{validate_app_service_domains, ServiceSvc};
            use chrono::Utc;
            use containr_common::models::{
                CloudflareDomainGrant, CloudflareSettings, ServiceType,
            };

            let (state, _dir) = state();
            let mut first = app_with_mappings(&state.db, Vec::new());
            first.services[0].service_type = ServiceType::WebService;
            first.services[0].domains = vec!["app.example.com".to_string()];
            first.services[0].cloudflare_domains =
                vec!["app.example.com".to_string()];

            state
                .db
                .save_cloudflare_settings(&CloudflareSettings {
                    api_token: "enc:token".to_string(),
                    account_id: "acct".to_string(),
                    tunnel_id: Some("tunnel".to_string()),
                    tunnel_name: Some("containr".to_string()),
                    tunnel_token: Some("enc:tunnel".to_string()),
                    created_at: Utc::now(),
                    updated_at: Utc::now(),
                })
                .expect("cloudflare settings");

            let error = validate_app_service_domains(
                &state,
                &Config::default(),
                &first,
            )
            .await
            .expect_err("missing grant");
            assert_eq!(error.0, StatusCode::FORBIDDEN);

            state
                .db
                .save_cloudflare_domain_grant(&CloudflareDomainGrant::new(
                    first.owner_id,
                    "example.com".to_string(),
                    None,
                ))
                .expect("save grant");
            validate_app_service_domains(&state, &Config::default(), &first)
                .await
                .expect("grant allows hostname");
            state.db.save_app(&first).expect("save first app");

            let mut second = app_with_mappings(&state.db, Vec::new());
            second.services[0].service_type = ServiceType::WebService;
            second.services[0].domains = vec!["app.example.com".to_string()];
            second.services[0].cloudflare_domains =
                vec!["app.example.com".to_string()];
            state
                .db
                .save_cloudflare_domain_grant(&CloudflareDomainGrant::new(
                    second.owner_id,
                    "example.com".to_string(),
                    None,
                ))
                .expect("save second grant");
            let error = validate_app_service_domains(
                &state,
                &Config::default(),
                &second,
            )
            .await
            .expect_err("duplicate hostname");
            assert_eq!(error.0, StatusCode::CONFLICT);

            let _ = ServiceSvc::new(state.clone());
        }

        #[tokio::test]
        async fn services_can_be_added_to_existing_projects() {
            use super::super::{CreateServiceRequest, ServiceSvc};

            let (state, _dir) = state();
            let mut app = app_with_mappings(&state.db, Vec::new());
            app.github_url = "https://github.com/a/b".to_string();
            state.db.save_app(&app).expect("save app");
            let svc = ServiceSvc::new(state.clone());
            let request = |name: &str, github_url: &str| {
                serde_json::from_value::<CreateServiceRequest>(
                    serde_json::json!({
                        "source": "git_repository",
                        "name": "ignored",
                        "github_url": github_url,
                        "group_id": app.id.to_string(),
                        "deploy": false,
                        "service": {"name": name, "port": 8080}
                    }),
                )
                .expect("parse request")
            };

            let error = svc
                .create_service(
                    app.owner_id,
                    request("web", ""),
                    DeploymentChannel::Manual,
                )
                .await
                .expect_err("duplicate name");
            assert_eq!(error.0, StatusCode::BAD_REQUEST);

            let error = svc
                .create_service(
                    app.owner_id,
                    request("api", "https://github.com/other/repo"),
                    DeploymentChannel::Manual,
                )
                .await
                .expect_err("different repository");
            assert!(error.1.error.contains("single repository"));

            let created = svc
                .create_service(
                    app.owner_id,
                    request("api", ""),
                    DeploymentChannel::Manual,
                )
                .await
                .expect("service added");
            assert_eq!(created.name, "api");
            assert_eq!(created.project_id, Some(app.id.to_string()));
            let stored = state.db.get_app(app.id).expect("get").expect("app");
            assert_eq!(stored.services.len(), 2);
            assert!(stored
                .services
                .iter()
                .all(|service| service.app_id == app.id));
        }

        #[tokio::test]
        async fn sourceless_services_skip_deploy_and_reject_redeploy() {
            use super::super::{CreateServiceRequest, ServiceSvc};

            let (state, _dir) = state();
            let user = User::new_with_password(
                "x@example.com".to_string(),
                "hash".to_string(),
            );
            state.db.save_user(&user).expect("save user");
            let svc = ServiceSvc::new(state.clone());
            let request = serde_json::from_value::<CreateServiceRequest>(
                serde_json::json!({
                    "source": "git_repository",
                    "name": "upload-app",
                    "github_url": "",
                    "deploy": false,
                    "service": {"name": "web", "port": 8080}
                }),
            )
            .expect("parse request");
            let created = svc
                .create_service(user.id, request, DeploymentChannel::Manual)
                .await
                .expect("created without deploy");
            let service_id = Uuid::parse_str(&created.id).expect("uuid");
            let app_id = Uuid::parse_str(&created.project_id.expect("project"))
                .expect("uuid");
            assert!(state
                .db
                .list_deployments_by_app(app_id)
                .expect("deployments")
                .is_empty());

            let error = svc
                .trigger_service_deployment(
                    user.id,
                    service_id,
                    None,
                    DeploymentChannel::Manual,
                )
                .await
                .expect_err("no source");
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert!(error.1.error.contains("has no source"));
        }

        #[test]
        fn notes_are_limited_and_clearable() {
            assert_eq!(
                resolve_service_notes(None, Some("keep")).expect("keep"),
                Some("keep".to_string())
            );
            assert!(resolve_service_notes(Some(None), Some("keep"))
                .expect("clear")
                .is_none());
            assert!(resolve_service_notes(Some(Some("x".repeat(4001))), None)
                .is_err());
            assert!(resolve_service_notes(Some(Some("x".repeat(4000))), None)
                .is_ok());
        }

        #[test]
        fn host_path_mounts_require_admin() {
            let mount = |host_path: Option<&str>| ServiceMountRequest {
                name: "data".to_string(),
                target: "/data".to_string(),
                read_only: None,
                host_path: host_path.map(ToOwned::to_owned),
                shared: None,
            };

            let error = build_service_mounts(
                Some(vec![mount(Some("/srv"))]),
                &[],
                false,
            )
            .expect_err("non-admin host path");
            assert_eq!(error.0, StatusCode::FORBIDDEN);

            let mounts = build_service_mounts(
                Some(vec![mount(Some("/srv"))]),
                &[],
                true,
            )
            .expect("admin host path");
            assert_eq!(mounts[0].host_path.as_deref(), Some("/srv"));

            let existing = vec![ServiceMount {
                name: "data".to_string(),
                target: "/data".to_string(),
                read_only: false,
                host_path: Some("/srv".to_string()),
                shared: false,
            }];
            assert!(build_service_mounts(
                Some(vec![mount(Some("/srv"))]),
                &existing,
                false
            )
            .is_ok());

            for invalid in ["relative/path", "/srv/../etc"] {
                let error = build_service_mounts(
                    Some(vec![mount(Some(invalid))]),
                    &[],
                    true,
                )
                .expect_err("invalid host path");
                assert_eq!(error.0, StatusCode::BAD_REQUEST);
            }

            let shared_host_path = ServiceMountRequest {
                shared: Some(true),
                ..mount(Some("/srv"))
            };
            let error =
                build_service_mounts(Some(vec![shared_host_path]), &[], true)
                    .expect_err("shared host path");
            assert_eq!(error.0, StatusCode::BAD_REQUEST);

            let shared = ServiceMountRequest {
                shared: Some(true),
                ..mount(None)
            };
            let mounts = build_service_mounts(Some(vec![shared]), &[], false)
                .expect("shared mount");
            assert!(mounts[0].shared);
        }

        #[test]
        fn config_files_are_validated() {
            let file = |path: &str| ConfigFileRequest {
                path: path.to_string(),
                content: "x".to_string(),
            };
            let volume = ServiceMount {
                name: "data".to_string(),
                target: "/data".to_string(),
                read_only: false,
                host_path: None,
                shared: false,
            };

            let files = build_config_files(
                vec![file(" /etc/app/config.yml "), file("/data.yml")],
                std::slice::from_ref(&volume),
            )
            .expect("valid files");
            assert_eq!(files[0].path, "/etc/app/config.yml");

            for invalid in ["relative.yml", "/etc/app/", "/etc/../shadow"] {
                assert!(
                    build_config_files(vec![file(invalid)], &[]).is_err(),
                    "{invalid}"
                );
            }
            assert!(build_config_files(
                vec![file("/a.yml"), file("/a.yml")],
                &[]
            )
            .is_err());
            // a volume mounted over the file would hide it
            assert!(build_config_files(
                vec![file("/data/config.yml")],
                std::slice::from_ref(&volume)
            )
            .is_err());
            let huge = ConfigFileRequest {
                path: "/big".to_string(),
                content: "x".repeat(MAX_CONFIG_FILE_BYTES + 1),
            };
            assert!(build_config_files(vec![huge], &[]).is_err());
        }

        #[test]
        fn service_request_distinguishes_absent_and_null() {
            let absent: ServiceRequest = serde_json::from_value(
                serde_json::json!({"name": "web", "port": 80}),
            )
            .expect("parse");
            assert!(absent.notes.is_none());
            assert!(absent.basic_auth.is_none());
            assert!(absent.port_mappings.is_none());

            let null: ServiceRequest =
                serde_json::from_value(serde_json::json!({
                    "name": "web",
                    "port": 80,
                    "notes": null,
                    "basic_auth": null,
                    "port_mappings": [{"host_port": 1, "container_port": 2}],
                    "mounts": [{"name": "m", "target": "/m", "host_path": "/h"}]
                }))
                .expect("parse");
            assert_eq!(null.notes, Some(None));
            assert!(matches!(null.basic_auth, Some(None)));
            assert_eq!(
                null.mounts.expect("mounts")[0].host_path.as_deref(),
                Some("/h")
            );
        }
    }

    fn inventory_item(
        resource_kind: ServiceResourceKind,
        public_http: bool,
    ) -> ServiceInventoryItem {
        ServiceInventoryItem {
            id: Uuid::new_v4(),
            owner_id: Uuid::new_v4(),
            group_id: None,
            project_id: None,
            project_name: None,
            resource_kind,
            service_type: ServiceType::WebService,
            name: "web".to_string(),
            image: None,
            status: ServiceRuntimeStatus::Running,
            network_name: "net".to_string(),
            internal_host: None,
            port: Some(80),
            external_port: None,
            external_port_public: false,
            proxy_port: None,
            proxy_external_port: None,
            proxy_external_port_public: false,
            connection_string: None,
            proxy_connection_string: None,
            domains: vec!["app.example.com".to_string()],
            http_only_domains: Vec::new(),
            cloudflare_domains: Vec::new(),
            schedule: None,
            memory_limit: None,
            cpu_limit: None,
            pids_limit: None,
            legacy_no_default_limits: false,
            notes: None,
            port_mappings: Vec::new(),
            public_http,
            desired_instances: 1,
            running_instances: 1,
            container_ids: Vec::new(),
            deployment_id: None,
            pitr_enabled: false,
            proxy_enabled: false,
            created_at: Utc::now(),
            updated_at: Utc::now(),
        }
    }

    #[test]
    fn default_urls_only_contain_the_generated_domain() {
        let mut proxy = ProxyConfig {
            base_domain: "example.com".to_string(),
            ..ProxyConfig::default()
        };
        let service = inventory_item(ServiceResourceKind::AppService, true);
        let domain = default_service_domain(service.id, "example.com")
            .expect("base domain is set");

        assert_eq!(
            build_default_urls(&service, &proxy),
            vec![format!("http://{}", domain)]
        );

        proxy.http_port = 8080;
        assert_eq!(
            build_default_urls(&service, &proxy),
            vec![format!("http://{}:8080", domain)]
        );
    }

    #[test]
    fn default_urls_skip_private_and_managed_services() {
        let proxy = ProxyConfig::default();
        let private = inventory_item(ServiceResourceKind::AppService, false);
        let database =
            inventory_item(ServiceResourceKind::ManagedDatabase, true);

        assert!(build_default_urls(&private, &proxy).is_empty());
        assert!(build_default_urls(&database, &proxy).is_empty());
    }
}
