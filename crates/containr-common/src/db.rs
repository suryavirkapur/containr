//! Database layer for containr using proper relational tables

use std::collections::HashMap;
use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration as StdDuration;

use chrono::{DateTime, Utc};
use serde_json;
use sqlx::migrate::Migrator;
use sqlx::sqlite::{
    Sqlite, SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions,
    SqliteRow, SqliteSynchronous,
};
use sqlx::{Pool, Row};
use uuid::Uuid;

use crate::config::DatabaseConfig;
use crate::error::{Error, Result};
use crate::managed_services::{
    DatabaseCredentials, DatabaseType, ManagedDatabase, ManagedQueue,
    QueueCredentials, QueueType, ServiceStatus, StorageBucket,
};
use crate::models::{
    cloudflare_hostname_matches, ApiToken, ApiTokenScope, App, Certificate,
    CloudflareDnsRecordOwnership, CloudflareDomainGrant, CloudflareSettings,
    CloudflareTakeoverGrant, ContainerRegistry, ContainerService, Deployment,
    DeploymentChannel, DeploymentStatus, GithubAppConfig, HttpRequestLog,
    Project, ServiceDeployment, User,
};
use crate::service_inventory::{
    summarize_app_service_runtime, ServiceInventoryItem, ServiceResourceKind,
    ServiceRuntimeStatus,
};

const MIGRATOR: Migrator = sqlx::migrate!("./migrations");
const MAX_HTTP_REQUEST_LOGS_PER_SERVICE: i64 = 2000;

/// Database wrapper providing typed access through sqlite/sqlx store
#[derive(Clone)]
pub struct Database {
    store: Arc<SqliteDatabase>,
}

impl Database {
    pub fn open(config: &DatabaseConfig) -> Result<Self> {
        let store = SqliteDatabase::open(&config.sqlite_path())?;
        Ok(Self {
            store: Arc::new(store),
        })
    }

    pub fn flush(&self) -> Result<()> {
        self.store.flush()
    }

    pub fn save_user(&self, user: &User) -> Result<()> {
        self.store.save_user(user)
    }

    pub fn get_user(&self, id: Uuid) -> Result<Option<User>> {
        self.store.get_user(id)
    }

    pub fn list_users(&self) -> Result<Vec<User>> {
        self.store.list_users()
    }

    pub fn has_admin_user(&self) -> Result<bool> {
        Ok(self.list_users()?.into_iter().any(|u| u.is_admin))
    }

    pub fn get_user_by_email(&self, email: &str) -> Result<Option<User>> {
        self.store.get_user_by_email(email)
    }

    pub fn delete_user(&self, id: Uuid) -> Result<bool> {
        self.store.delete_user(id)
    }

    pub fn save_registry(&self, registry: &ContainerRegistry) -> Result<()> {
        self.store.save_registry(registry)
    }

    pub fn get_registry(&self, id: Uuid) -> Result<Option<ContainerRegistry>> {
        self.store.get_registry(id)
    }

    pub fn list_registries_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<ContainerRegistry>> {
        self.store.list_registries_by_owner(owner_id)
    }

    pub fn delete_registry(&self, id: Uuid) -> Result<bool> {
        self.store.delete_registry(id)
    }

    pub fn save_api_token(&self, token: &ApiToken) -> Result<()> {
        self.store.save_api_token(token)
    }

    pub fn get_api_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ApiToken>> {
        self.store.get_api_token_by_hash(token_hash)
    }

    pub fn list_api_tokens_by_user(
        &self,
        user_id: Uuid,
    ) -> Result<Vec<ApiToken>> {
        self.store.list_api_tokens_by_user(user_id)
    }

    /// deletes one of the user's tokens; false when it isn't theirs
    pub fn delete_api_token(&self, user_id: Uuid, id: Uuid) -> Result<bool> {
        self.store.delete_api_token(user_id, id)
    }

    pub fn touch_api_token(
        &self,
        id: Uuid,
        used_at: DateTime<Utc>,
    ) -> Result<()> {
        self.store.touch_api_token(id, used_at)
    }

    /// writes a consistent snapshot of the database to `path`
    pub fn backup_to(&self, path: &Path) -> Result<()> {
        self.store.backup_to(path)
    }

    pub fn get_user_by_github_id(
        &self,
        github_id: i64,
    ) -> Result<Option<User>> {
        self.store.get_user_by_github_id(github_id)
    }

    pub fn save_app(&self, app: &App) -> Result<()> {
        self.store.save_app(app)
    }

    pub fn save_project(&self, project: &Project) -> Result<()> {
        self.save_app(project)
    }

    pub fn get_app(&self, id: Uuid) -> Result<Option<App>> {
        self.store.get_app(id)
    }

    pub fn get_project(&self, id: Uuid) -> Result<Option<Project>> {
        self.get_app(id)
    }

    pub fn list_apps(&self) -> Result<Vec<App>> {
        self.store.list_apps()
    }

    pub fn list_projects(&self) -> Result<Vec<Project>> {
        self.list_apps()
    }

    pub fn list_apps_by_owner(&self, owner_id: Uuid) -> Result<Vec<App>> {
        self.store.list_apps_by_owner(owner_id)
    }

    pub fn list_projects_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<Project>> {
        self.list_apps_by_owner(owner_id)
    }

    pub fn get_app_by_domain(&self, domain: &str) -> Result<Option<App>> {
        self.store.get_app_by_domain(domain)
    }

    pub fn get_project_by_domain(
        &self,
        domain: &str,
    ) -> Result<Option<Project>> {
        self.get_app_by_domain(domain)
    }

    pub fn delete_app(&self, id: Uuid) -> Result<bool> {
        self.store.delete_app(id)
    }

    pub fn delete_project(&self, id: Uuid) -> Result<bool> {
        self.delete_app(id)
    }

    pub fn get_app_by_github_url(
        &self,
        github_url: &str,
        branch: &str,
    ) -> Result<Option<App>> {
        self.store.get_app_by_github_url(github_url, branch)
    }

    pub fn get_project_by_github_url(
        &self,
        github_url: &str,
        branch: &str,
    ) -> Result<Option<Project>> {
        self.get_app_by_github_url(github_url, branch)
    }

    pub fn save_service(&self, service: &ContainerService) -> Result<()> {
        self.store.save_service(service)
    }

    pub fn get_service(&self, id: Uuid) -> Result<Option<ContainerService>> {
        self.store.get_service(id)
    }

    pub fn list_services_by_app(
        &self,
        app_id: Uuid,
    ) -> Result<Vec<ContainerService>> {
        self.store.list_services_by_app(app_id)
    }

    pub fn delete_service(&self, id: Uuid) -> Result<bool> {
        self.store.delete_service(id)
    }

    pub fn delete_services_by_app(&self, app_id: Uuid) -> Result<usize> {
        let services = self.list_services_by_app(app_id)?;
        let count = services.len();
        for s in services {
            self.delete_service(s.id)?;
        }
        Ok(count)
    }

    pub fn save_service_deployment(
        &self,
        deployment: &ServiceDeployment,
    ) -> Result<()> {
        self.store.save_service_deployment(deployment)
    }

    pub fn get_service_deployment(
        &self,
        id: Uuid,
    ) -> Result<Option<ServiceDeployment>> {
        self.store.get_service_deployment(id)
    }

    pub fn list_service_deployments(
        &self,
        deployment_id: Uuid,
    ) -> Result<Vec<ServiceDeployment>> {
        self.store.list_service_deployments(deployment_id)
    }

    pub fn list_service_deployments_by_service(
        &self,
        service_id: Uuid,
    ) -> Result<Vec<ServiceDeployment>> {
        self.store.list_service_deployments_by_service(service_id)
    }

    pub fn save_deployment(&self, deployment: &Deployment) -> Result<()> {
        self.store.save_deployment(deployment)
    }

    pub fn get_deployment(&self, id: Uuid) -> Result<Option<Deployment>> {
        self.store.get_deployment(id)
    }

    pub fn list_deployments_by_app(
        &self,
        app_id: Uuid,
    ) -> Result<Vec<Deployment>> {
        self.store.list_deployments_by_app(app_id)
    }

    pub fn get_latest_deployment(
        &self,
        app_id: Uuid,
    ) -> Result<Option<Deployment>> {
        let deployments = self.list_deployments_by_app(app_id)?;
        Ok(deployments.into_iter().next())
    }

    pub fn delete_deployment(&self, id: Uuid) -> Result<bool> {
        self.store.delete_deployment(id)
    }

    pub fn append_deployment_log(
        &self,
        deployment_id: Uuid,
        line: &str,
    ) -> Result<()> {
        self.store.append_deployment_log(deployment_id, line)
    }

    pub fn get_deployment_logs(
        &self,
        deployment_id: Uuid,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<String>> {
        self.store.get_deployment_logs(deployment_id, limit, offset)
    }

    pub fn append_http_request_log(&self, log: &HttpRequestLog) -> Result<()> {
        self.store.append_http_request_log(log)
    }

    pub fn list_http_request_logs(
        &self,
        service_id: Uuid,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HttpRequestLog>> {
        self.store.list_http_request_logs(service_id, limit, offset)
    }

    pub fn delete_http_request_logs(&self, service_id: Uuid) -> Result<usize> {
        self.store.delete_http_request_logs(service_id)
    }

    pub fn save_certificate(&self, cert: &Certificate) -> Result<()> {
        self.store.save_certificate(cert)
    }

    pub fn get_certificate(&self, id: Uuid) -> Result<Option<Certificate>> {
        self.store.get_certificate(id)
    }

    pub fn get_certificate_by_domain(
        &self,
        domain: &str,
    ) -> Result<Option<Certificate>> {
        self.store.get_certificate_by_domain(domain)
    }

    pub fn list_certificates(&self) -> Result<Vec<Certificate>> {
        self.store.list_certificates()
    }

    pub fn delete_certificate(&self, id: Uuid) -> Result<bool> {
        self.store.delete_certificate(id)
    }

    pub fn delete_certificate_by_domain(&self, domain: &str) -> Result<bool> {
        self.store.delete_certificate_by_domain(domain)
    }

    pub fn save_managed_database(&self, db: &ManagedDatabase) -> Result<()> {
        self.store.save_managed_database(db)
    }

    pub fn get_managed_database(
        &self,
        id: Uuid,
    ) -> Result<Option<ManagedDatabase>> {
        self.store.get_managed_database(id)
    }

    pub fn list_managed_databases(&self) -> Result<Vec<ManagedDatabase>> {
        self.store.list_managed_databases()
    }

    pub fn list_managed_databases_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<ManagedDatabase>> {
        self.store.list_managed_databases_by_owner(owner_id)
    }

    pub fn delete_managed_database(&self, id: Uuid) -> Result<bool> {
        self.store.delete_managed_database(id)
    }

    pub fn save_managed_queue(&self, queue: &ManagedQueue) -> Result<()> {
        self.store.save_managed_queue(queue)
    }

    pub fn get_managed_queue(&self, id: Uuid) -> Result<Option<ManagedQueue>> {
        self.store.get_managed_queue(id)
    }

    pub fn list_managed_queues(&self) -> Result<Vec<ManagedQueue>> {
        self.store.list_managed_queues()
    }

    pub fn list_managed_queues_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<ManagedQueue>> {
        self.store.list_managed_queues_by_owner(owner_id)
    }

    pub fn delete_managed_queue(&self, id: Uuid) -> Result<bool> {
        self.store.delete_managed_queue(id)
    }

    pub fn save_storage_bucket(&self, bucket: &StorageBucket) -> Result<()> {
        self.store.save_storage_bucket(bucket)
    }

    pub fn get_storage_bucket(
        &self,
        id: Uuid,
    ) -> Result<Option<StorageBucket>> {
        self.store.get_storage_bucket(id)
    }

    pub fn list_storage_buckets_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<StorageBucket>> {
        self.store.list_storage_buckets_by_owner(owner_id)
    }

    pub fn get_storage_bucket_by_name(
        &self,
        name: &str,
    ) -> Result<Option<StorageBucket>> {
        self.store.get_storage_bucket_by_name(name)
    }

    pub fn delete_storage_bucket(&self, id: Uuid) -> Result<bool> {
        self.store.delete_storage_bucket(id)
    }

    pub fn save_github_app(&self, app: &GithubAppConfig) -> Result<()> {
        self.store.save_github_app(app)
    }

    pub fn get_github_app(
        &self,
        owner_id: Uuid,
    ) -> Result<Option<GithubAppConfig>> {
        self.store.get_github_app(owner_id)
    }

    pub fn delete_github_app(&self, owner_id: Uuid) -> Result<bool> {
        self.store.delete_github_app(owner_id)
    }

    /// the single cloudflare account connection for this server
    pub fn get_cloudflare_settings(
        &self,
    ) -> Result<Option<CloudflareSettings>> {
        self.store.get_cloudflare_settings()
    }

    pub fn save_cloudflare_settings(
        &self,
        settings: &CloudflareSettings,
    ) -> Result<()> {
        self.store.save_cloudflare_settings(settings)
    }

    pub fn delete_cloudflare_settings(&self) -> Result<()> {
        self.store.delete_cloudflare_settings()
    }

    pub fn save_cloudflare_domain_grant(
        &self,
        grant: &CloudflareDomainGrant,
    ) -> Result<()> {
        self.store.save_cloudflare_domain_grant(grant)
    }

    pub fn list_cloudflare_domain_grants(
        &self,
    ) -> Result<Vec<CloudflareDomainGrant>> {
        self.store.list_cloudflare_domain_grants(None)
    }

    pub fn list_cloudflare_domain_grants_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<CloudflareDomainGrant>> {
        self.store.list_cloudflare_domain_grants(Some(owner_id))
    }

    pub fn delete_cloudflare_domain_grant(&self, id: Uuid) -> Result<bool> {
        self.store.delete_cloudflare_domain_grant(id)
    }

    /// true when the owner has an exact or parent-domain grant for hostname
    pub fn cloudflare_domain_allowed(
        &self,
        owner_id: Uuid,
        hostname: &str,
    ) -> Result<bool> {
        let hostname = hostname.trim().trim_end_matches('.').to_lowercase();
        Ok(self
            .list_cloudflare_domain_grants_by_owner(owner_id)?
            .iter()
            .any(|grant| cloudflare_hostname_matches(&hostname, &grant.domain)))
    }

    pub fn save_cloudflare_takeover_grant(
        &self,
        grant: &CloudflareTakeoverGrant,
    ) -> Result<()> {
        self.store.save_cloudflare_takeover_grant(grant)
    }

    pub fn list_cloudflare_takeover_grants(
        &self,
    ) -> Result<Vec<CloudflareTakeoverGrant>> {
        self.store.list_cloudflare_takeover_grants(None)
    }

    pub fn delete_cloudflare_takeover_grant(&self, id: Uuid) -> Result<bool> {
        self.store.delete_cloudflare_takeover_grant(id)
    }

    pub fn cloudflare_takeover_allowed(
        &self,
        owner_id: Uuid,
        hostname: &str,
    ) -> Result<bool> {
        self.store.cloudflare_takeover_allowed(owner_id, hostname)
    }

    /// removes the exact-hostname takeover approval after it was used
    pub fn consume_cloudflare_takeover_grant(
        &self,
        owner_id: Uuid,
        hostname: &str,
    ) -> Result<()> {
        self.store
            .consume_cloudflare_takeover_grant(owner_id, hostname)
    }

    pub fn save_cloudflare_dns_record_ownership(
        &self,
        ownership: &CloudflareDnsRecordOwnership,
    ) -> Result<()> {
        self.store.save_cloudflare_dns_record_ownership(ownership)
    }

    pub fn list_cloudflare_dns_record_ownerships(
        &self,
        hostname: &str,
    ) -> Result<Vec<CloudflareDnsRecordOwnership>> {
        self.store.list_cloudflare_dns_record_ownerships(hostname)
    }

    pub fn cloudflare_dns_record_owned(
        &self,
        hostname: &str,
        zone_id: &str,
        record_id: &str,
    ) -> Result<bool> {
        self.store
            .cloudflare_dns_record_owned(hostname, zone_id, record_id)
    }

    pub fn delete_cloudflare_dns_record_ownership(
        &self,
        hostname: &str,
        record_id: &str,
    ) -> Result<()> {
        self.store
            .delete_cloudflare_dns_record_ownership(hostname, record_id)
    }

    pub fn list_service_inventory_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<ServiceInventoryItem>> {
        self.list_service_inventory_by_owner_and_group(owner_id, None)
    }

    pub fn list_service_inventory_by_owner_and_group(
        &self,
        owner_id: Uuid,
        group_id: Option<Uuid>,
    ) -> Result<Vec<ServiceInventoryItem>> {
        let apps = self.list_apps_by_owner(owner_id)?;
        let group_names: HashMap<Uuid, String> =
            apps.iter().map(|a| (a.id, a.name.clone())).collect();
        let mut inventory = Vec::new();

        for app in &apps {
            if let Some(gid) = group_id {
                if app.id != gid {
                    continue;
                }
            }

            let deployments = self.list_deployments_by_app(app.id)?;
            for svc in &app.services {
                let runtime = summarize_app_service_runtime(svc, &deployments);
                let image = runtime.image.clone().or_else(|| {
                    if svc.image.trim().is_empty() {
                        None
                    } else {
                        Some(svc.image.clone())
                    }
                });

                inventory.push(ServiceInventoryItem {
                    id: svc.id,
                    owner_id: app.owner_id,
                    group_id: Some(app.id),
                    project_id: Some(app.id),
                    project_name: Some(app.name.clone()),
                    resource_kind: ServiceResourceKind::AppService,
                    service_type: svc.service_type,
                    name: svc.name.clone(),
                    image,
                    status: runtime.status,
                    network_name: app.network_name(),
                    internal_host: Some(svc.name.clone()),
                    port: if svc.port == 0 { None } else { Some(svc.port) },
                    external_port: None,
                    external_port_public: false,
                    proxy_port: None,
                    proxy_external_port: None,
                    proxy_external_port_public: false,
                    connection_string: None,
                    proxy_connection_string: None,
                    domains: svc.custom_domains(),
                    http_only_domains: svc.http_only_domains(),
                    cloudflare_domains: svc.cloudflare_domains(),
                    schedule: svc.schedule.clone(),
                    memory_limit: svc.memory_limit,
                    cpu_limit: svc.cpu_limit,
                    pids_limit: svc.pids_limit,
                    legacy_no_default_limits: svc.legacy_no_default_limits,
                    notes: svc.notes.clone(),
                    port_mappings: svc.port_mappings.clone(),
                    public_http: svc.is_public_http(),
                    desired_instances: runtime.desired_instances,
                    running_instances: runtime.running_instances,
                    container_ids: runtime.container_ids,
                    deployment_id: runtime.deployment_id,
                    pitr_enabled: false,
                    proxy_enabled: false,
                    created_at: svc.created_at,
                    updated_at: svc.updated_at,
                });
            }
        }

        for db in self.list_managed_databases_by_owner(owner_id)? {
            if group_id.is_some() && db.group_id != group_id {
                continue;
            }
            inventory.push(ServiceInventoryItem {
                id: db.id,
                owner_id: db.owner_id,
                group_id: db.group_id,
                project_id: db.group_id,
                project_name: db
                    .group_id
                    .and_then(|gid| group_names.get(&gid).cloned()),
                resource_kind: ServiceResourceKind::ManagedDatabase,
                service_type: db.db_type.service_type(),
                name: db.name.clone(),
                image: Some(db.docker_image()),
                status: ServiceRuntimeStatus::from_managed_status(db.status),
                network_name: db.network_name(),
                internal_host: Some(db.normalized_internal_host()),
                port: Some(db.port),
                external_port: db.external_port,
                external_port_public: db.external_port_public,
                proxy_port: db.proxy_port(),
                proxy_external_port: db.proxy_external_port,
                proxy_external_port_public: db.proxy_external_port_public,
                connection_string: Some(db.connection_string()),
                proxy_connection_string: db.proxy_connection_string(),
                domains: Vec::new(),
                http_only_domains: Vec::new(),
                cloudflare_domains: Vec::new(),
                schedule: None,
                memory_limit: db.memory_limit,
                cpu_limit: db.cpu_limit,
                pids_limit: db.pids_limit,
                legacy_no_default_limits: db.legacy_no_default_limits,
                notes: None,
                port_mappings: Vec::new(),
                public_http: false,
                desired_instances: 1,
                running_instances: if matches!(
                    db.status,
                    ServiceStatus::Running
                ) {
                    1
                } else {
                    0
                },
                container_ids: db.container_id.clone().into_iter().collect(),
                deployment_id: None,
                pitr_enabled: db.pitr_enabled,
                proxy_enabled: db.proxy_enabled,
                created_at: db.created_at,
                updated_at: db.updated_at,
            });
        }

        for queue in self.list_managed_queues_by_owner(owner_id)? {
            if group_id.is_some() && queue.group_id != group_id {
                continue;
            }
            inventory.push(ServiceInventoryItem {
                id: queue.id,
                owner_id: queue.owner_id,
                group_id: queue.group_id,
                project_id: queue.group_id,
                project_name: queue
                    .group_id
                    .and_then(|gid| group_names.get(&gid).cloned()),
                resource_kind: ServiceResourceKind::ManagedQueue,
                service_type: queue.queue_type.service_type(),
                name: queue.name.clone(),
                image: Some(queue.docker_image()),
                status: ServiceRuntimeStatus::from_managed_status(queue.status),
                network_name: queue.network_name(),
                internal_host: Some(queue.normalized_internal_host()),
                port: Some(queue.port),
                external_port: queue.external_port,
                external_port_public: queue.external_port_public,
                proxy_port: None,
                proxy_external_port: None,
                proxy_external_port_public: false,
                connection_string: Some(queue.connection_string()),
                proxy_connection_string: None,
                domains: Vec::new(),
                http_only_domains: Vec::new(),
                cloudflare_domains: Vec::new(),
                schedule: None,
                memory_limit: queue.memory_limit,
                cpu_limit: queue.cpu_limit,
                pids_limit: queue.pids_limit,
                legacy_no_default_limits: queue.legacy_no_default_limits,
                notes: None,
                port_mappings: Vec::new(),
                public_http: false,
                desired_instances: 1,
                running_instances: if matches!(
                    queue.status,
                    ServiceStatus::Running
                ) {
                    1
                } else {
                    0
                },
                container_ids: queue.container_id.clone().into_iter().collect(),
                deployment_id: None,
                pitr_enabled: false,
                proxy_enabled: false,
                created_at: queue.created_at,
                updated_at: queue.updated_at,
            });
        }

        inventory.sort_by(|l, r| {
            let lg = l.project_name.as_deref().unwrap_or("");
            let rg = r.project_name.as_deref().unwrap_or("");
            lg.cmp(rg)
                .then_with(|| l.name.cmp(&r.name))
                .then_with(|| l.created_at.cmp(&r.created_at))
        });

        Ok(inventory)
    }

    pub fn get_service_inventory_by_id(
        &self,
        owner_id: Uuid,
        service_id: Uuid,
    ) -> Result<Option<ServiceInventoryItem>> {
        Ok(self
            .list_service_inventory_by_owner(owner_id)?
            .into_iter()
            .find(|s| s.id == service_id))
    }
}

/// SQLite database implementation
struct SqliteDatabase {
    runtime: std::sync::Mutex<Option<tokio::runtime::Runtime>>,
    pool: Pool<Sqlite>,
}

impl SqliteDatabase {
    fn open(path: &Path) -> Result<Self> {
        ensure_parent_dir(path)?;
        let runtime = std::sync::Mutex::new(Some(
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(1)
                .enable_all()
                .build()
                .map_err(|e| {
                    Error::Internal(format!("failed to build runtime: {}", e))
                })?,
        ));

        let options = SqliteConnectOptions::new()
            .filename(path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(StdDuration::from_secs(5))
            .foreign_keys(true);

        let pool = Self::run_with_runtime(&runtime, async {
            SqlitePoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .map_err(Error::from)
        })?;

        let store = Self { runtime, pool };
        store.run(async {
            MIGRATOR.run(&store.pool).await.map_err(Error::from)?;
            Ok(())
        })?;
        store.migrate_deploy_webhook_token_hashes()?;

        Ok(store)
    }

    fn run<T>(
        &self,
        future: impl Future<Output = Result<T>> + Send,
    ) -> Result<T>
    where
        T: Send,
    {
        Self::run_with_runtime(&self.runtime, future)
    }

    fn run_with_runtime<T>(
        runtime: &std::sync::Mutex<Option<tokio::runtime::Runtime>>,
        future: impl Future<Output = Result<T>> + Send,
    ) -> Result<T>
    where
        T: Send,
    {
        if tokio::runtime::Handle::try_current().is_ok() {
            std::thread::scope(|scope| {
                let task = scope.spawn(|| {
                    let runtime = runtime.lock().map_err(|_| {
                        Error::Internal("runtime mutex poisoned".to_string())
                    })?;
                    let runtime = runtime.as_ref().ok_or_else(|| {
                        Error::Internal("runtime not available".to_string())
                    })?;
                    runtime.block_on(future)
                });
                task.join().map_err(|_| {
                    Error::Internal("runtime worker panicked".to_string())
                })?
            })
        } else {
            let runtime = runtime.lock().map_err(|_| {
                Error::Internal("runtime mutex poisoned".to_string())
            })?;
            let runtime = runtime.as_ref().ok_or_else(|| {
                Error::Internal("runtime not available".to_string())
            })?;
            runtime.block_on(future)
        }
    }

    /// one-way storage migration: deploy webhook secrets are bearer tokens,
    /// so only their sha-256 hashes are kept. plaintext rows left by older
    /// versions are converted before the api starts serving requests.
    fn migrate_deploy_webhook_token_hashes(&self) -> Result<()> {
        self.run(async {
            let rows = sqlx::query(
                "SELECT id, deploy_webhook_token FROM apps WHERE deploy_webhook_token NOT LIKE 'sha256:%'",
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from)?;
            for row in rows {
                let id: String = row.try_get("id").map_err(Error::from)?;
                let token: String = row
                    .try_get("deploy_webhook_token")
                    .map_err(Error::from)?;
                if token.trim().is_empty() {
                    continue;
                }
                sqlx::query(
                    "UPDATE apps SET deploy_webhook_token = ? WHERE id = ?",
                )
                .bind(crate::models::hash_deploy_webhook_token(&token))
                .bind(id)
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            }
            Ok(())
        })
    }

    fn flush(&self) -> Result<()> {
        self.run(async {
            sqlx::query("pragma wal_checkpoint(passive);")
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(())
        })
    }

    // ==================== USER ====================
    fn save_user(&self, user: &User) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO users (id, email, password_hash, github_id, github_username, github_access_token, is_admin, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET email=excluded.email, password_hash=excluded.password_hash, github_id=excluded.github_id, github_username=excluded.github_username, github_access_token=excluded.github_access_token, is_admin=excluded.is_admin, updated_at=excluded.updated_at"#
            )
            .bind(user.id.to_string())
            .bind(&user.email)
            .bind(&user.password_hash)
            .bind(user.github_id)
            .bind(&user.github_username)
            .bind(&user.github_access_token)
            .bind(if user.is_admin { 1 } else { 0 })
            .bind(user.created_at.to_rfc3339())
            .bind(user.updated_at.to_rfc3339())
            .execute(&self.pool).await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_user(&self, id: Uuid) -> Result<Option<User>> {
        self.run(async {
            let row = sqlx::query("SELECT * FROM users WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_user(row.as_ref())
        })
    }

    fn list_users(&self) -> Result<Vec<User>> {
        self.run(async {
            let rows =
                sqlx::query("SELECT * FROM users ORDER BY created_at ASC")
                    .fetch_all(&self.pool)
                    .await
                    .map_err(Error::from)?;
            let mut users = Vec::new();
            for row in rows {
                if let Some(u) = row_to_user(Some(&row))? {
                    users.push(u);
                }
            }
            Ok(users)
        })
    }

    fn get_user_by_email(&self, email: &str) -> Result<Option<User>> {
        self.run(async {
            let row = sqlx::query("SELECT * FROM users WHERE email = ?")
                .bind(email)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_user(row.as_ref())
        })
    }

    fn get_user_by_github_id(&self, github_id: i64) -> Result<Option<User>> {
        self.run(async {
            let row = sqlx::query("SELECT * FROM users WHERE github_id = ?")
                .bind(github_id)
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_user(row.as_ref())
        })
    }

    fn delete_user(&self, id: Uuid) -> Result<bool> {
        self.run(async {
            let r = sqlx::query("DELETE FROM users WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    fn backup_to(&self, path: &Path) -> Result<()> {
        let target = path.to_string_lossy().to_string();
        self.run(async {
            sqlx::query("VACUUM INTO ?")
                .bind(target)
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(())
        })
    }

    // ==================== REGISTRY ====================
    fn save_registry(&self, registry: &ContainerRegistry) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO registries (id, owner_id, server, username, password_enc, created_at)
                   VALUES (?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET owner_id=excluded.owner_id, server=excluded.server, username=excluded.username, password_enc=excluded.password_enc"#,
            )
            .bind(registry.id.to_string())
            .bind(registry.owner_id.to_string())
            .bind(&registry.server)
            .bind(&registry.username)
            .bind(&registry.password_enc)
            .bind(registry.created_at.to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_registry(&self, id: Uuid) -> Result<Option<ContainerRegistry>> {
        self.run(async {
            let row = sqlx::query("SELECT * FROM registries WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_registry(row.as_ref())
        })
    }

    fn list_registries_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<ContainerRegistry>> {
        self.run(async {
            let rows = sqlx::query(
                "SELECT * FROM registries WHERE owner_id = ? ORDER BY created_at ASC",
            )
            .bind(owner_id.to_string())
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from)?;
            let mut registries = Vec::new();
            for row in rows {
                if let Some(registry) = row_to_registry(Some(&row))? {
                    registries.push(registry);
                }
            }
            Ok(registries)
        })
    }

    fn delete_registry(&self, id: Uuid) -> Result<bool> {
        self.run(async {
            let r = sqlx::query("DELETE FROM registries WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    // ==================== API TOKENS ====================
    fn save_api_token(&self, token: &ApiToken) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO api_tokens (id, user_id, name, token_hash, prefix, scope, created_at, last_used_at, expires_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET name=excluded.name, scope=excluded.scope, last_used_at=excluded.last_used_at, expires_at=excluded.expires_at"#,
            )
            .bind(token.id.to_string())
            .bind(token.user_id.to_string())
            .bind(&token.name)
            .bind(&token.token_hash)
            .bind(&token.prefix)
            .bind(token.scope.as_str())
            .bind(token.created_at.to_rfc3339())
            .bind(token.last_used_at.map(|t| t.to_rfc3339()))
            .bind(token.expires_at.map(|t| t.to_rfc3339()))
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_api_token_by_hash(
        &self,
        token_hash: &str,
    ) -> Result<Option<ApiToken>> {
        self.run(async {
            let row =
                sqlx::query("SELECT * FROM api_tokens WHERE token_hash = ?")
                    .bind(token_hash)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(Error::from)?;
            row_to_api_token(row.as_ref())
        })
    }

    fn list_api_tokens_by_user(&self, user_id: Uuid) -> Result<Vec<ApiToken>> {
        self.run(async {
            let rows = sqlx::query(
                "SELECT * FROM api_tokens WHERE user_id = ? ORDER BY created_at DESC",
            )
            .bind(user_id.to_string())
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from)?;
            let mut tokens = Vec::new();
            for row in rows {
                if let Some(token) = row_to_api_token(Some(&row))? {
                    tokens.push(token);
                }
            }
            Ok(tokens)
        })
    }

    fn delete_api_token(&self, user_id: Uuid, id: Uuid) -> Result<bool> {
        self.run(async {
            let r = sqlx::query(
                "DELETE FROM api_tokens WHERE id = ? AND user_id = ?",
            )
            .bind(id.to_string())
            .bind(user_id.to_string())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    fn touch_api_token(&self, id: Uuid, used_at: DateTime<Utc>) -> Result<()> {
        self.run(async {
            sqlx::query("UPDATE api_tokens SET last_used_at = ? WHERE id = ?")
                .bind(used_at.to_rfc3339())
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(())
        })
    }

    // ==================== APP ====================
    fn save_app(&self, app: &App) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await.map_err(Error::from)?;

            sqlx::query(
                r#"INSERT INTO apps (id, name, github_url, branch, domains, env_vars, auto_deploy_enabled, auto_deploy_watch_paths, auto_deploy_cleanup_stale_deployments, deploy_webhook_token, port, rollout_strategy, owner_id, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET name=excluded.name, github_url=excluded.github_url, branch=excluded.branch, domains=excluded.domains, env_vars=excluded.env_vars, auto_deploy_enabled=excluded.auto_deploy_enabled, auto_deploy_watch_paths=excluded.auto_deploy_watch_paths, auto_deploy_cleanup_stale_deployments=excluded.auto_deploy_cleanup_stale_deployments, deploy_webhook_token=excluded.deploy_webhook_token, port=excluded.port, rollout_strategy=excluded.rollout_strategy, owner_id=excluded.owner_id, updated_at=excluded.updated_at"#
            )
            .bind(app.id.to_string())
            .bind(&app.name)
            .bind(&app.github_url)
            .bind(&app.branch)
            .bind(serde_json::to_string(&app.domains)?)
            .bind(serde_json::to_string(&app.env_vars)?)
            .bind(if app.auto_deploy_enabled { 1 } else { 0 })
            .bind(serde_json::to_string(&app.auto_deploy_watch_paths)?)
            .bind(if app.auto_deploy_cleanup_stale_deployments { 1 } else { 0 })
            .bind(&app.deploy_webhook_token)
            .bind(app.port as i64)
            .bind(serde_json::to_string(&app.rollout_strategy)?)
            .bind(app.owner_id.to_string())
            .bind(app.created_at.to_rfc3339())
            .bind(app.updated_at.to_rfc3339())
            .execute(&mut *tx).await.map_err(Error::from)?;

            // upsert instead of delete + reinsert: deleting a service row
            // cascades to its service_deployments history.
            for svc in &app.services {
                insert_service(&mut tx, svc).await?;
            }

            let existing: Vec<String> =
                sqlx::query_scalar("SELECT id FROM services WHERE app_id = ?")
                    .bind(app.id.to_string())
                    .fetch_all(&mut *tx)
                    .await
                    .map_err(Error::from)?;
            let keep: std::collections::HashSet<String> =
                app.services.iter().map(|s| s.id.to_string()).collect();
            for id in existing.into_iter().filter(|id| !keep.contains(id)) {
                sqlx::query("DELETE FROM services WHERE id = ?")
                    .bind(&id)
                    .execute(&mut *tx)
                    .await
                    .map_err(Error::from)?;
                sqlx::query(
                    "DELETE FROM http_request_logs WHERE service_id = ?",
                )
                .bind(&id)
                .execute(&mut *tx)
                .await
                .map_err(Error::from)?;
            }

            tx.commit().await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_app(&self, id: Uuid) -> Result<Option<App>> {
        let mut app = self.run(async {
            let row = sqlx::query("SELECT * FROM apps WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_app(row.as_ref())
        })?;
        if let Some(ref mut a) = app {
            a.services = self.list_services_by_app(a.id)?;
        }
        Ok(app)
    }

    fn list_apps(&self) -> Result<Vec<App>> {
        let apps = self.run(async {
            let rows =
                sqlx::query("SELECT * FROM apps ORDER BY created_at DESC")
                    .fetch_all(&self.pool)
                    .await
                    .map_err(Error::from)?;
            let mut apps = Vec::new();
            for row in rows {
                if let Some(a) = row_to_app(Some(&row))? {
                    apps.push(a);
                }
            }
            Ok(apps)
        })?;
        let mut result = Vec::new();
        for mut a in apps {
            a.services = self.list_services_by_app(a.id)?;
            result.push(a);
        }
        Ok(result)
    }

    fn list_apps_by_owner(&self, owner_id: Uuid) -> Result<Vec<App>> {
        let apps = self.run(async {
            let rows = sqlx::query("SELECT * FROM apps WHERE owner_id = ? ORDER BY created_at DESC")
                .bind(owner_id.to_string())
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            let mut apps = Vec::new();
            for row in rows {
                if let Some(a) = row_to_app(Some(&row))? {
                    apps.push(a);
                }
            }
            Ok(apps)
        })?;
        let mut result = Vec::new();
        for mut a in apps {
            a.services = self.list_services_by_app(a.id)?;
            result.push(a);
        }
        Ok(result)
    }

    fn get_app_by_domain(&self, domain: &str) -> Result<Option<App>> {
        let apps = self.list_apps()?;
        Ok(apps
            .into_iter()
            .find(|a| a.custom_domains().iter().any(|d| d == domain)))
    }

    fn delete_app(&self, id: Uuid) -> Result<bool> {
        let Some(app) = self.get_app(id)? else {
            return Ok(false);
        };
        for dep in self.list_deployments_by_app(app.id)? {
            let _ = self.delete_deployment(dep.id);
        }
        for svc in &app.services {
            let _ = self.delete_http_request_logs(svc.id);
        }
        self.run(async {
            sqlx::query("DELETE FROM apps WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(())
        })?;
        Ok(true)
    }

    fn get_app_by_github_url(
        &self,
        github_url: &str,
        branch: &str,
    ) -> Result<Option<App>> {
        let apps = self.list_apps()?;
        Ok(apps.into_iter().find(|a| {
            crate::models::same_repo_url(&a.github_url, github_url)
                && a.branch == branch
        }))
    }

    // ==================== SERVICE ====================
    fn save_service(&self, svc: &ContainerService) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await.map_err(Error::from)?;
            insert_service(&mut tx, svc).await?;
            tx.commit().await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_service(&self, id: Uuid) -> Result<Option<ContainerService>> {
        self.run(async {
            let row = sqlx::query("SELECT * FROM services WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_service(row.as_ref())
        })
    }

    fn list_services_by_app(
        &self,
        app_id: Uuid,
    ) -> Result<Vec<ContainerService>> {
        self.run(async {
            let rows = sqlx::query(
                "SELECT * FROM services WHERE app_id = ? ORDER BY name ASC",
            )
            .bind(app_id.to_string())
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from)?;
            let mut services = Vec::new();
            for row in rows {
                if let Some(s) = row_to_service(Some(&row))? {
                    services.push(s);
                }
            }
            Ok(services)
        })
    }

    fn delete_service(&self, id: Uuid) -> Result<bool> {
        let deleted = self.run(async {
            let r = sqlx::query("DELETE FROM services WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })?;
        if deleted {
            let _ = self.delete_http_request_logs(id);
        }
        Ok(deleted)
    }

    // ==================== SERVICE DEPLOYMENT ====================
    fn save_service_deployment(&self, sd: &ServiceDeployment) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO service_deployments (id, service_id, deployment_id, replica_index, status, container_id, image_id, health, logs, started_at, finished_at, created_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET service_id=excluded.service_id, deployment_id=excluded.deployment_id, replica_index=excluded.replica_index, status=excluded.status, container_id=excluded.container_id, image_id=excluded.image_id, health=excluded.health, logs=excluded.logs, started_at=excluded.started_at, finished_at=excluded.finished_at, created_at=excluded.created_at"#
            )
            .bind(sd.id.to_string())
            .bind(sd.service_id.to_string())
            .bind(sd.deployment_id.to_string())
            .bind(sd.replica_index as i64)
            .bind(serde_json::to_string(&sd.status)?)
            .bind(&sd.container_id)
            .bind(&sd.image_id)
            .bind(serde_json::to_string(&sd.health)?)
            .bind(serde_json::to_string(&sd.logs)?)
            .bind(sd.started_at.map(|t| t.to_rfc3339()))
            .bind(sd.finished_at.map(|t| t.to_rfc3339()))
            .bind(sd.created_at.to_rfc3339())
            .execute(&self.pool).await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_service_deployment(
        &self,
        id: Uuid,
    ) -> Result<Option<ServiceDeployment>> {
        self.run(async {
            let row =
                sqlx::query("SELECT * FROM service_deployments WHERE id = ?")
                    .bind(id.to_string())
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(Error::from)?;
            row_to_service_deployment(row.as_ref())
        })
    }

    fn list_service_deployments(
        &self,
        deployment_id: Uuid,
    ) -> Result<Vec<ServiceDeployment>> {
        self.run(async {
            let rows = sqlx::query("SELECT * FROM service_deployments WHERE deployment_id = ? ORDER BY service_id, replica_index")
                .bind(deployment_id.to_string())
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            let mut sds = Vec::new();
            for row in rows {
                if let Some(s) = row_to_service_deployment(Some(&row))? {
                    sds.push(s);
                }
            }
            Ok(sds)
        })
    }

    fn list_service_deployments_by_service(
        &self,
        service_id: Uuid,
    ) -> Result<Vec<ServiceDeployment>> {
        self.run(async {
            let rows = sqlx::query("SELECT * FROM service_deployments WHERE service_id = ? ORDER BY created_at DESC")
                .bind(service_id.to_string())
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            let mut sds = Vec::new();
            for row in rows {
                if let Some(s) = row_to_service_deployment(Some(&row))? {
                    sds.push(s);
                }
            }
            Ok(sds)
        })
    }

    // ==================== DEPLOYMENT ====================
    fn save_deployment(&self, dep: &Deployment) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await.map_err(Error::from)?;

            sqlx::query(
                r#"INSERT INTO deployments (id, app_id, commit_sha, commit_message, branch, source_url, rollout_strategy, rollback_from_deployment_id, app_snapshot, triggered_via, status, container_id, image_id, started_at, finished_at, created_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET app_id=excluded.app_id, commit_sha=excluded.commit_sha, commit_message=excluded.commit_message, branch=excluded.branch, source_url=excluded.source_url, rollout_strategy=excluded.rollout_strategy, rollback_from_deployment_id=excluded.rollback_from_deployment_id, app_snapshot=excluded.app_snapshot, triggered_via=excluded.triggered_via, status=excluded.status, container_id=excluded.container_id, image_id=excluded.image_id, started_at=excluded.started_at, finished_at=excluded.finished_at, created_at=excluded.created_at"#
            )
            .bind(dep.id.to_string())
            .bind(dep.app_id.to_string())
            .bind(&dep.commit_sha)
            .bind(dep.commit_message.as_deref().unwrap_or(""))
            .bind(&dep.branch)
            .bind(&dep.source_url)
            .bind(serde_json::to_string(&dep.rollout_strategy)?)
            .bind(dep.rollback_from_deployment_id.map(|id| id.to_string()))
            .bind(dep.app_snapshot.as_ref().map(|s| serde_json::to_string(s).unwrap_or_default()))
            .bind(serde_json::to_string(&dep.triggered_via)?)
            .bind(serde_json::to_string(&dep.status)?)
            .bind(&dep.container_id)
            .bind(&dep.image_id)
            .bind(dep.started_at.map(|t| t.to_rfc3339()))
            .bind(dep.finished_at.map(|t| t.to_rfc3339()))
            .bind(dep.created_at.to_rfc3339())
            .execute(&mut *tx).await.map_err(Error::from)?;

            sqlx::query("DELETE FROM service_deployments WHERE deployment_id = ?")
                .bind(dep.id.to_string())
                .execute(&mut *tx).await.map_err(Error::from)?;

            for sd in &dep.service_deployments {
                sqlx::query(
                    r#"INSERT INTO service_deployments (id, service_id, deployment_id, replica_index, status, container_id, image_id, health, logs, started_at, finished_at, created_at)
                       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                       ON CONFLICT(id) DO UPDATE SET service_id=excluded.service_id, deployment_id=excluded.deployment_id, replica_index=excluded.replica_index, status=excluded.status, container_id=excluded.container_id, image_id=excluded.image_id, health=excluded.health, logs=excluded.logs, started_at=excluded.started_at, finished_at=excluded.finished_at, created_at=excluded.created_at"#
                )
                .bind(sd.id.to_string())
                .bind(sd.service_id.to_string())
                .bind(dep.id.to_string())
                .bind(sd.replica_index as i64)
                .bind(serde_json::to_string(&sd.status)?)
                .bind(&sd.container_id)
                .bind(&sd.image_id)
                .bind(serde_json::to_string(&sd.health)?)
                .bind(serde_json::to_string(&sd.logs)?)
                .bind(sd.started_at.map(|t| t.to_rfc3339()))
                .bind(sd.finished_at.map(|t| t.to_rfc3339()))
                .bind(sd.created_at.to_rfc3339())
                .execute(&mut *tx).await.map_err(Error::from)?;
            }

            tx.commit().await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_deployment(&self, id: Uuid) -> Result<Option<Deployment>> {
        let mut dep = self.run(async {
            let row = sqlx::query("SELECT * FROM deployments WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_deployment(row.as_ref())
        })?;
        if let Some(ref mut d) = dep {
            d.service_deployments = self.list_service_deployments(d.id)?;
            d.logs.clear();
        }
        Ok(dep)
    }

    fn list_deployments_by_app(&self, app_id: Uuid) -> Result<Vec<Deployment>> {
        let deps = self.run(async {
            let rows = sqlx::query("SELECT * FROM deployments WHERE app_id = ? ORDER BY created_at DESC")
                .bind(app_id.to_string())
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            let mut deps = Vec::new();
            for row in rows {
                if let Some(d) = row_to_deployment(Some(&row))? {
                    deps.push(d);
                }
            }
            Ok(deps)
        })?;
        let mut result = Vec::new();
        for mut d in deps {
            d.service_deployments = self.list_service_deployments(d.id)?;
            d.logs.clear();
            result.push(d);
        }
        Ok(result)
    }

    fn delete_deployment(&self, id: Uuid) -> Result<bool> {
        let deleted = self.run(async {
            let r = sqlx::query("DELETE FROM deployments WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })?;
        if !deleted {
            return Ok(false);
        }
        self.run(async {
            sqlx::query(
                "DELETE FROM service_deployments WHERE deployment_id = ?",
            )
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            sqlx::query("DELETE FROM deployment_logs WHERE deployment_id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(())
        })?;
        Ok(true)
    }

    fn append_deployment_log(
        &self,
        deployment_id: Uuid,
        line: &str,
    ) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await.map_err(Error::from)?;
            let next_idx: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(idx), -1) + 1 FROM deployment_logs WHERE deployment_id = ?")
                .bind(deployment_id.to_string())
                .fetch_one(&mut *tx).await.map_err(Error::from)?;
            sqlx::query("INSERT INTO deployment_logs (deployment_id, idx, line) VALUES (?, ?, ?)")
                .bind(deployment_id.to_string())
                .bind(next_idx)
                .bind(line)
                .execute(&mut *tx).await.map_err(Error::from)?;
            tx.commit().await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_deployment_logs(
        &self,
        deployment_id: Uuid,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<String>> {
        self.run(async {
            let rows = sqlx::query("SELECT line FROM deployment_logs WHERE deployment_id = ? ORDER BY idx ASC LIMIT ? OFFSET ?")
                .bind(deployment_id.to_string())
                .bind(limit as i64)
                .bind(offset as i64)
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            rows.into_iter().map(|r| r.try_get::<String, _>("line").map_err(Error::from)).collect()
        })
    }

    // ==================== HTTP REQUEST LOG ====================
    fn append_http_request_log(&self, log: &HttpRequestLog) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await.map_err(Error::from)?;
            let next_idx: i64 = sqlx::query_scalar("SELECT COALESCE(MAX(idx), -1) + 1 FROM http_request_logs WHERE service_id = ?")
                .bind(log.service_id.to_string())
                .fetch_one(&mut *tx).await.map_err(Error::from)?;
            let value = serde_json::to_string(log)?;
            sqlx::query("INSERT INTO http_request_logs (service_id, idx, value) VALUES (?, ?, ?)")
                .bind(log.service_id.to_string())
                .bind(next_idx)
                .bind(value)
                .execute(&mut *tx).await.map_err(Error::from)?;
            sqlx::query("DELETE FROM http_request_logs WHERE service_id = ? AND idx <= (SELECT COALESCE(MAX(idx), -1) - ? FROM http_request_logs WHERE service_id = ?)")
                .bind(log.service_id.to_string())
                .bind(MAX_HTTP_REQUEST_LOGS_PER_SERVICE)
                .bind(log.service_id.to_string())
                .execute(&mut *tx).await.map_err(Error::from)?;
            tx.commit().await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn list_http_request_logs(
        &self,
        service_id: Uuid,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<HttpRequestLog>> {
        self.run(async {
            let rows = sqlx::query("SELECT value FROM http_request_logs WHERE service_id = ? ORDER BY idx DESC LIMIT ? OFFSET ?")
                .bind(service_id.to_string())
                .bind(limit as i64)
                .bind(offset as i64)
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            rows.into_iter().map(|r| {
                let v: String = r.try_get("value").map_err(Error::from)?;
                serde_json::from_str(&v).map_err(Error::from)
            }).collect()
        })
    }

    fn delete_http_request_logs(&self, service_id: Uuid) -> Result<usize> {
        self.run(async {
            let r = sqlx::query(
                "DELETE FROM http_request_logs WHERE service_id = ?",
            )
            .bind(service_id.to_string())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(r.rows_affected() as usize)
        })
    }

    // ==================== CERTIFICATE ====================
    fn save_certificate(&self, cert: &Certificate) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO certificates (id, domain, cert_pem, key_pem, expires_at, created_at)
                   VALUES (?, ?, ?, ?, ?, ?)
                   ON CONFLICT(domain) DO UPDATE SET cert_pem=excluded.cert_pem, key_pem=excluded.key_pem, expires_at=excluded.expires_at, created_at=excluded.created_at"#
            )
            .bind(cert.id.to_string())
            .bind(&cert.domain)
            .bind(&cert.cert_pem)
            .bind(&cert.key_pem)
            .bind(cert.expires_at.to_rfc3339())
            .bind(cert.created_at.to_rfc3339())
            .execute(&self.pool).await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_certificate(&self, id: Uuid) -> Result<Option<Certificate>> {
        self.run(async {
            let row = sqlx::query("SELECT * FROM certificates WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_certificate(row.as_ref())
        })
    }

    fn get_certificate_by_domain(
        &self,
        domain: &str,
    ) -> Result<Option<Certificate>> {
        self.run(async {
            let row =
                sqlx::query("SELECT * FROM certificates WHERE domain = ?")
                    .bind(domain)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(Error::from)?;
            row_to_certificate(row.as_ref())
        })
    }

    fn list_certificates(&self) -> Result<Vec<Certificate>> {
        self.run(async {
            let rows =
                sqlx::query("SELECT * FROM certificates ORDER BY domain")
                    .fetch_all(&self.pool)
                    .await
                    .map_err(Error::from)?;
            let mut certs = Vec::new();
            for row in rows {
                if let Some(c) = row_to_certificate(Some(&row))? {
                    certs.push(c);
                }
            }
            Ok(certs)
        })
    }

    fn delete_certificate(&self, id: Uuid) -> Result<bool> {
        self.run(async {
            let r = sqlx::query("DELETE FROM certificates WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    fn delete_certificate_by_domain(&self, domain: &str) -> Result<bool> {
        self.run(async {
            let r = sqlx::query("DELETE FROM certificates WHERE domain = ?")
                .bind(domain)
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    // ==================== MANAGED DATABASE ====================
    fn save_managed_database(&self, db: &ManagedDatabase) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO managed_databases (id, owner_id, group_id, name, db_type, version, container_id, volume_name, host_data_path, internal_host, port, external_port, external_port_public, pitr_enabled, pitr_last_base_backup_at, pitr_last_base_backup_label, proxy_enabled, proxy_external_port, proxy_external_port_public, credentials, memory_limit, cpu_limit, pids_limit, legacy_no_default_limits, status, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET owner_id=excluded.owner_id, group_id=excluded.group_id, name=excluded.name, db_type=excluded.db_type, version=excluded.version, container_id=excluded.container_id, volume_name=excluded.volume_name, host_data_path=excluded.host_data_path, internal_host=excluded.internal_host, port=excluded.port, external_port=excluded.external_port, external_port_public=excluded.external_port_public, pitr_enabled=excluded.pitr_enabled, pitr_last_base_backup_at=excluded.pitr_last_base_backup_at, pitr_last_base_backup_label=excluded.pitr_last_base_backup_label, proxy_enabled=excluded.proxy_enabled, proxy_external_port=excluded.proxy_external_port, proxy_external_port_public=excluded.proxy_external_port_public, credentials=excluded.credentials, memory_limit=excluded.memory_limit, cpu_limit=excluded.cpu_limit, pids_limit=excluded.pids_limit, legacy_no_default_limits=excluded.legacy_no_default_limits, status=excluded.status, created_at=excluded.created_at, updated_at=excluded.updated_at"#
            )
            .bind(db.id.to_string())
            .bind(db.owner_id.to_string())
            .bind(db.group_id.map(|id| id.to_string()))
            .bind(&db.name)
            .bind(serde_json::to_string(&db.db_type)?)
            .bind(&db.version)
            .bind(&db.container_id)
            .bind(&db.volume_name)
            .bind(&db.host_data_path)
            .bind(&db.internal_host)
            .bind(db.port as i64)
            .bind(db.external_port.map(|p| p as i64))
            .bind(if db.external_port_public { 1 } else { 0 })
            .bind(if db.pitr_enabled { 1 } else { 0 })
            .bind(db.pitr_last_base_backup_at.map(|t| t.to_rfc3339()))
            .bind(&db.pitr_last_base_backup_label)
            .bind(if db.proxy_enabled { 1 } else { 0 })
            .bind(db.proxy_external_port.map(|p| p as i64))
            .bind(if db.proxy_external_port_public { 1 } else { 0 })
            .bind(serde_json::to_string(&db.credentials)?)
            .bind(db.memory_limit.map(|value| value.to_string()))
            .bind(db.cpu_limit.map(|value| value.to_string()))
            .bind(db.pids_limit.map(|value| value.to_string()))
            .bind(if db.legacy_no_default_limits { 1 } else { 0 })
            .bind(serde_json::to_string(&db.status)?)
            .bind(db.created_at.to_rfc3339())
            .bind(db.updated_at.to_rfc3339())
            .execute(&self.pool).await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_managed_database(
        &self,
        id: Uuid,
    ) -> Result<Option<ManagedDatabase>> {
        self.run(async {
            let row =
                sqlx::query("SELECT * FROM managed_databases WHERE id = ?")
                    .bind(id.to_string())
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(Error::from)?;
            row_to_managed_database(row.as_ref())
        })
    }

    fn list_managed_databases(&self) -> Result<Vec<ManagedDatabase>> {
        self.run(async {
            let rows = sqlx::query(
                "SELECT * FROM managed_databases ORDER BY created_at DESC",
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from)?;
            let mut dbs = Vec::new();
            for row in rows {
                if let Some(d) = row_to_managed_database(Some(&row))? {
                    dbs.push(d);
                }
            }
            Ok(dbs)
        })
    }

    fn list_managed_databases_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<ManagedDatabase>> {
        self.run(async {
            let rows = sqlx::query("SELECT * FROM managed_databases WHERE owner_id = ? ORDER BY created_at DESC")
                .bind(owner_id.to_string())
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            let mut dbs = Vec::new();
            for row in rows {
                if let Some(d) = row_to_managed_database(Some(&row))? {
                    dbs.push(d);
                }
            }
            Ok(dbs)
        })
    }

    fn delete_managed_database(&self, id: Uuid) -> Result<bool> {
        self.run(async {
            let r = sqlx::query("DELETE FROM managed_databases WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    // ==================== MANAGED QUEUE ====================
    fn save_managed_queue(&self, q: &ManagedQueue) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO managed_queues (id, owner_id, group_id, name, queue_type, version, container_id, volume_name, host_data_path, internal_host, port, external_port, external_port_public, credentials, memory_limit, cpu_limit, pids_limit, legacy_no_default_limits, status, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET owner_id=excluded.owner_id, group_id=excluded.group_id, name=excluded.name, queue_type=excluded.queue_type, version=excluded.version, container_id=excluded.container_id, volume_name=excluded.volume_name, host_data_path=excluded.host_data_path, internal_host=excluded.internal_host, port=excluded.port, external_port=excluded.external_port, external_port_public=excluded.external_port_public, credentials=excluded.credentials, memory_limit=excluded.memory_limit, cpu_limit=excluded.cpu_limit, pids_limit=excluded.pids_limit, legacy_no_default_limits=excluded.legacy_no_default_limits, status=excluded.status, created_at=excluded.created_at, updated_at=excluded.updated_at"#
            )
            .bind(q.id.to_string())
            .bind(q.owner_id.to_string())
            .bind(q.group_id.map(|id| id.to_string()))
            .bind(&q.name)
            .bind(serde_json::to_string(&q.queue_type)?)
            .bind(&q.version)
            .bind(&q.container_id)
            .bind(&q.volume_name)
            .bind(&q.host_data_path)
            .bind(&q.internal_host)
            .bind(q.port as i64)
            .bind(q.external_port.map(|p| p as i64))
            .bind(if q.external_port_public { 1 } else { 0 })
            .bind(serde_json::to_string(&q.credentials)?)
            .bind(q.memory_limit.map(|value| value.to_string()))
            .bind(q.cpu_limit.map(|value| value.to_string()))
            .bind(q.pids_limit.map(|value| value.to_string()))
            .bind(if q.legacy_no_default_limits { 1 } else { 0 })
            .bind(serde_json::to_string(&q.status)?)
            .bind(q.created_at.to_rfc3339())
            .bind(q.updated_at.to_rfc3339())
            .execute(&self.pool).await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_managed_queue(&self, id: Uuid) -> Result<Option<ManagedQueue>> {
        self.run(async {
            let row = sqlx::query("SELECT * FROM managed_queues WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_managed_queue(row.as_ref())
        })
    }

    fn list_managed_queues(&self) -> Result<Vec<ManagedQueue>> {
        self.run(async {
            let rows = sqlx::query(
                "SELECT * FROM managed_queues ORDER BY created_at DESC",
            )
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from)?;
            let mut qs = Vec::new();
            for row in rows {
                if let Some(q) = row_to_managed_queue(Some(&row))? {
                    qs.push(q);
                }
            }
            Ok(qs)
        })
    }

    fn list_managed_queues_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<ManagedQueue>> {
        self.run(async {
            let rows = sqlx::query("SELECT * FROM managed_queues WHERE owner_id = ? ORDER BY created_at DESC")
                .bind(owner_id.to_string())
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            let mut qs = Vec::new();
            for row in rows {
                if let Some(q) = row_to_managed_queue(Some(&row))? {
                    qs.push(q);
                }
            }
            Ok(qs)
        })
    }

    fn delete_managed_queue(&self, id: Uuid) -> Result<bool> {
        self.run(async {
            let r = sqlx::query("DELETE FROM managed_queues WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    // ==================== STORAGE BUCKET ====================
    fn save_storage_bucket(&self, b: &StorageBucket) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO storage_buckets (id, owner_id, name, access_key, secret_key, size_bytes, endpoint, created_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET owner_id=excluded.owner_id, name=excluded.name, access_key=excluded.access_key, secret_key=excluded.secret_key, size_bytes=excluded.size_bytes, endpoint=excluded.endpoint, created_at=excluded.created_at"#
            )
            .bind(b.id.to_string())
            .bind(b.owner_id.to_string())
            .bind(&b.name)
            .bind(&b.access_key)
            .bind(&b.secret_key)
            .bind(b.size_bytes as i64)
            .bind(&b.endpoint)
            .bind(b.created_at.to_rfc3339())
            .execute(&self.pool).await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_storage_bucket(&self, id: Uuid) -> Result<Option<StorageBucket>> {
        self.run(async {
            let row = sqlx::query("SELECT * FROM storage_buckets WHERE id = ?")
                .bind(id.to_string())
                .fetch_optional(&self.pool)
                .await
                .map_err(Error::from)?;
            row_to_storage_bucket(row.as_ref())
        })
    }

    fn list_storage_buckets_by_owner(
        &self,
        owner_id: Uuid,
    ) -> Result<Vec<StorageBucket>> {
        self.run(async {
            let rows = sqlx::query("SELECT * FROM storage_buckets WHERE owner_id = ? ORDER BY created_at DESC")
                .bind(owner_id.to_string())
                .fetch_all(&self.pool).await.map_err(Error::from)?;
            let mut bs = Vec::new();
            for row in rows {
                if let Some(b) = row_to_storage_bucket(Some(&row))? {
                    bs.push(b);
                }
            }
            Ok(bs)
        })
    }

    fn get_storage_bucket_by_name(
        &self,
        name: &str,
    ) -> Result<Option<StorageBucket>> {
        self.run(async {
            let row =
                sqlx::query("SELECT * FROM storage_buckets WHERE name = ?")
                    .bind(name)
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(Error::from)?;
            row_to_storage_bucket(row.as_ref())
        })
    }

    fn delete_storage_bucket(&self, id: Uuid) -> Result<bool> {
        self.run(async {
            let r = sqlx::query("DELETE FROM storage_buckets WHERE id = ?")
                .bind(id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    // ==================== GITHUB APP ====================
    fn save_github_app(&self, app: &GithubAppConfig) -> Result<()> {
        self.run(async {
            let mut tx = self.pool.begin().await.map_err(Error::from)?;

            // one github app per owner: drop stale configs so a re-created
            // app isn't shadowed by the old credentials.
            sqlx::query("DELETE FROM github_apps WHERE owner_id = ? AND id != ?")
                .bind(app.owner_id.to_string())
                .bind(app.id.to_string())
                .execute(&mut *tx)
                .await
                .map_err(Error::from)?;

            sqlx::query(
                r#"INSERT INTO github_apps (id, app_id, app_name, client_id, client_secret, private_key, webhook_secret, html_url, owner_id, installations, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET app_id=excluded.app_id, app_name=excluded.app_name, client_id=excluded.client_id, client_secret=excluded.client_secret, private_key=excluded.private_key, webhook_secret=excluded.webhook_secret, html_url=excluded.html_url, owner_id=excluded.owner_id, installations=excluded.installations, created_at=excluded.created_at, updated_at=excluded.updated_at"#
            )
            .bind(app.id.to_string())
            .bind(app.app_id)
            .bind(&app.app_name)
            .bind(&app.client_id)
            .bind(&app.client_secret)
            .bind(&app.private_key)
            .bind(&app.webhook_secret)
            .bind(&app.html_url)
            .bind(app.owner_id.to_string())
            .bind(serde_json::to_string(&app.installations)?)
            .bind(app.created_at.to_rfc3339())
            .bind(app.updated_at.to_rfc3339())
            .execute(&mut *tx).await.map_err(Error::from)?;

            tx.commit().await.map_err(Error::from)?;
            Ok(())
        })
    }

    fn get_github_app(
        &self,
        owner_id: Uuid,
    ) -> Result<Option<GithubAppConfig>> {
        self.run(async {
            let row =
                sqlx::query("SELECT * FROM github_apps WHERE owner_id = ?")
                    .bind(owner_id.to_string())
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(Error::from)?;
            row_to_github_app(row.as_ref())
        })
    }

    fn delete_github_app(&self, owner_id: Uuid) -> Result<bool> {
        self.run(async {
            let r = sqlx::query("DELETE FROM github_apps WHERE owner_id = ?")
                .bind(owner_id.to_string())
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(r.rows_affected() > 0)
        })
    }

    fn get_cloudflare_settings(&self) -> Result<Option<CloudflareSettings>> {
        self.run(async {
            let row =
                sqlx::query("SELECT * FROM cloudflare_settings WHERE id = 1")
                    .fetch_optional(&self.pool)
                    .await
                    .map_err(Error::from)?;
            row_to_cloudflare_settings(row.as_ref())
        })
    }

    fn save_cloudflare_settings(
        &self,
        settings: &CloudflareSettings,
    ) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO cloudflare_settings (id, api_token, account_id, tunnel_id, tunnel_name, tunnel_token, created_at, updated_at)
                   VALUES (1, ?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET api_token=excluded.api_token, account_id=excluded.account_id, tunnel_id=excluded.tunnel_id, tunnel_name=excluded.tunnel_name, tunnel_token=excluded.tunnel_token, created_at=excluded.created_at, updated_at=excluded.updated_at"#,
            )
            .bind(&settings.api_token)
            .bind(&settings.account_id)
            .bind(&settings.tunnel_id)
            .bind(&settings.tunnel_name)
            .bind(&settings.tunnel_token)
            .bind(settings.created_at.to_rfc3339())
            .bind(settings.updated_at.to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(())
        })
    }

    fn delete_cloudflare_settings(&self) -> Result<()> {
        self.run(async {
            sqlx::query("DELETE FROM cloudflare_settings WHERE id = 1")
                .execute(&self.pool)
                .await
                .map_err(Error::from)?;
            Ok(())
        })
    }

    fn save_cloudflare_domain_grant(
        &self,
        grant: &CloudflareDomainGrant,
    ) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO cloudflare_domain_grants (id, owner_id, domain, created_by, created_at)
                   VALUES (?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET owner_id=excluded.owner_id, domain=excluded.domain, created_by=excluded.created_by"#,
            )
            .bind(grant.id.to_string())
            .bind(grant.owner_id.to_string())
            .bind(&grant.domain)
            .bind(grant.created_by.map(|id| id.to_string()))
            .bind(grant.created_at.to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(())
        })
    }

    fn list_cloudflare_domain_grants(
        &self,
        owner_id: Option<Uuid>,
    ) -> Result<Vec<CloudflareDomainGrant>> {
        self.run(async {
            let rows = if let Some(owner_id) = owner_id {
                sqlx::query(
                    "SELECT * FROM cloudflare_domain_grants WHERE owner_id = ? ORDER BY domain ASC",
                )
                .bind(owner_id.to_string())
                .fetch_all(&self.pool)
                .await
                .map_err(Error::from)?
            } else {
                sqlx::query(
                    "SELECT * FROM cloudflare_domain_grants ORDER BY owner_id ASC, domain ASC",
                )
                .fetch_all(&self.pool)
                .await
                .map_err(Error::from)?
            };
            let mut grants = Vec::new();
            for row in rows {
                if let Some(grant) = row_to_cloudflare_domain_grant(Some(&row))?
                {
                    grants.push(grant);
                }
            }
            Ok(grants)
        })
    }

    fn delete_cloudflare_domain_grant(&self, id: Uuid) -> Result<bool> {
        self.run(async {
            let result = sqlx::query(
                "DELETE FROM cloudflare_domain_grants WHERE id = ?",
            )
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(result.rows_affected() > 0)
        })
    }

    fn save_cloudflare_takeover_grant(
        &self,
        grant: &CloudflareTakeoverGrant,
    ) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO cloudflare_takeover_grants (id, hostname, owner_id, created_by, created_at)
                   VALUES (?, ?, ?, ?, ?)
                   ON CONFLICT(id) DO UPDATE SET hostname=excluded.hostname, owner_id=excluded.owner_id, created_by=excluded.created_by"#,
            )
            .bind(grant.id.to_string())
            .bind(&grant.hostname)
            .bind(grant.owner_id.to_string())
            .bind(grant.created_by.map(|id| id.to_string()))
            .bind(grant.created_at.to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(())
        })
    }

    fn list_cloudflare_takeover_grants(
        &self,
        owner_id: Option<Uuid>,
    ) -> Result<Vec<CloudflareTakeoverGrant>> {
        self.run(async {
            let rows = if let Some(owner_id) = owner_id {
                sqlx::query(
                    "SELECT * FROM cloudflare_takeover_grants WHERE owner_id = ? ORDER BY hostname ASC",
                )
                .bind(owner_id.to_string())
                .fetch_all(&self.pool)
                .await
                .map_err(Error::from)?
            } else {
                sqlx::query(
                    "SELECT * FROM cloudflare_takeover_grants ORDER BY owner_id ASC, hostname ASC",
                )
                .fetch_all(&self.pool)
                .await
                .map_err(Error::from)?
            };
            let mut grants = Vec::new();
            for row in rows {
                if let Some(grant) =
                    row_to_cloudflare_takeover_grant(Some(&row))?
                {
                    grants.push(grant);
                }
            }
            Ok(grants)
        })
    }

    fn delete_cloudflare_takeover_grant(&self, id: Uuid) -> Result<bool> {
        self.run(async {
            let result = sqlx::query(
                "DELETE FROM cloudflare_takeover_grants WHERE id = ?",
            )
            .bind(id.to_string())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(result.rows_affected() > 0)
        })
    }

    fn cloudflare_takeover_allowed(
        &self,
        owner_id: Uuid,
        hostname: &str,
    ) -> Result<bool> {
        self.run(async {
            let hostname = hostname.trim().trim_end_matches('.').to_lowercase();
            let row = sqlx::query(
                "SELECT id FROM cloudflare_takeover_grants WHERE owner_id = ? AND hostname = ?",
            )
            .bind(owner_id.to_string())
            .bind(hostname)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(row.is_some())
        })
    }

    fn consume_cloudflare_takeover_grant(
        &self,
        owner_id: Uuid,
        hostname: &str,
    ) -> Result<()> {
        self.run(async {
            let hostname = hostname.trim().trim_end_matches('.').to_lowercase();
            sqlx::query(
                "DELETE FROM cloudflare_takeover_grants WHERE owner_id = ? AND hostname = ?",
            )
            .bind(owner_id.to_string())
            .bind(hostname)
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(())
        })
    }

    fn save_cloudflare_dns_record_ownership(
        &self,
        ownership: &CloudflareDnsRecordOwnership,
    ) -> Result<()> {
        self.run(async {
            sqlx::query(
                r#"INSERT INTO cloudflare_dns_records (hostname, zone_id, record_id, service_id, owner_id, created_at, updated_at)
                   VALUES (?, ?, ?, ?, ?, ?, ?)
                   ON CONFLICT(hostname, record_id) DO UPDATE SET zone_id=excluded.zone_id, service_id=excluded.service_id, owner_id=excluded.owner_id, updated_at=excluded.updated_at"#,
            )
            .bind(&ownership.hostname)
            .bind(&ownership.zone_id)
            .bind(&ownership.record_id)
            .bind(ownership.service_id.to_string())
            .bind(ownership.owner_id.to_string())
            .bind(ownership.created_at.to_rfc3339())
            .bind(ownership.updated_at.to_rfc3339())
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(())
        })
    }

    fn list_cloudflare_dns_record_ownerships(
        &self,
        hostname: &str,
    ) -> Result<Vec<CloudflareDnsRecordOwnership>> {
        self.run(async {
            let hostname = hostname.trim().trim_end_matches('.').to_lowercase();
            let rows = sqlx::query(
                "SELECT * FROM cloudflare_dns_records WHERE hostname = ? ORDER BY created_at ASC",
            )
            .bind(hostname)
            .fetch_all(&self.pool)
            .await
            .map_err(Error::from)?;
            let mut records = Vec::new();
            for row in rows {
                if let Some(record) =
                    row_to_cloudflare_dns_record_ownership(Some(&row))?
                {
                    records.push(record);
                }
            }
            Ok(records)
        })
    }

    fn cloudflare_dns_record_owned(
        &self,
        hostname: &str,
        zone_id: &str,
        record_id: &str,
    ) -> Result<bool> {
        self.run(async {
            let hostname = hostname.trim().trim_end_matches('.').to_lowercase();
            let row = sqlx::query(
                "SELECT hostname FROM cloudflare_dns_records WHERE hostname = ? AND zone_id = ? AND record_id = ?",
            )
            .bind(hostname)
            .bind(zone_id)
            .bind(record_id)
            .fetch_optional(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(row.is_some())
        })
    }

    fn delete_cloudflare_dns_record_ownership(
        &self,
        hostname: &str,
        record_id: &str,
    ) -> Result<()> {
        self.run(async {
            let hostname = hostname.trim().trim_end_matches('.').to_lowercase();
            sqlx::query(
                "DELETE FROM cloudflare_dns_records WHERE hostname = ? AND record_id = ?",
            )
            .bind(hostname)
            .bind(record_id)
            .execute(&self.pool)
            .await
            .map_err(Error::from)?;
            Ok(())
        })
    }
}

fn row_to_cloudflare_settings(
    row: Option<&SqliteRow>,
) -> Result<Option<CloudflareSettings>> {
    let Some(row) = row else {
        return Ok(None);
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let updated_at: String = row.try_get("updated_at").map_err(Error::from)?;
    Ok(Some(CloudflareSettings {
        api_token: row.try_get("api_token").map_err(Error::from)?,
        account_id: row.try_get("account_id").map_err(Error::from)?,
        tunnel_id: row.try_get("tunnel_id").map_err(Error::from)?,
        tunnel_name: row.try_get("tunnel_name").map_err(Error::from)?,
        tunnel_token: row.try_get("tunnel_token").map_err(Error::from)?,
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        updated_at: DateTime::parse_from_rfc3339(&updated_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn parse_uuid_column(row: &SqliteRow, column: &str) -> Result<Uuid> {
    Uuid::parse_str(&row.try_get::<String, _>(column).map_err(Error::from)?)
        .map_err(|e| Error::Internal(e.to_string()))
}

fn parse_time_column(row: &SqliteRow, column: &str) -> Result<DateTime<Utc>> {
    let value: String = row.try_get(column).map_err(Error::from)?;
    DateTime::parse_from_rfc3339(&value)
        .map(|time| time.with_timezone(&Utc))
        .map_err(|e| Error::Internal(e.to_string()))
}

fn row_to_cloudflare_domain_grant(
    row: Option<&SqliteRow>,
) -> Result<Option<CloudflareDomainGrant>> {
    let Some(row) = row else {
        return Ok(None);
    };
    let created_by: Option<String> =
        row.try_get("created_by").map_err(Error::from)?;
    Ok(Some(CloudflareDomainGrant {
        id: parse_uuid_column(row, "id")?,
        owner_id: parse_uuid_column(row, "owner_id")?,
        domain: row.try_get("domain").map_err(Error::from)?,
        created_by: created_by
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|e| Error::Internal(e.to_string()))?,
        created_at: parse_time_column(row, "created_at")?,
    }))
}

fn row_to_cloudflare_takeover_grant(
    row: Option<&SqliteRow>,
) -> Result<Option<CloudflareTakeoverGrant>> {
    let Some(row) = row else {
        return Ok(None);
    };
    let created_by: Option<String> =
        row.try_get("created_by").map_err(Error::from)?;
    Ok(Some(CloudflareTakeoverGrant {
        id: parse_uuid_column(row, "id")?,
        hostname: row.try_get("hostname").map_err(Error::from)?,
        owner_id: parse_uuid_column(row, "owner_id")?,
        created_by: created_by
            .as_deref()
            .map(Uuid::parse_str)
            .transpose()
            .map_err(|e| Error::Internal(e.to_string()))?,
        created_at: parse_time_column(row, "created_at")?,
    }))
}

fn row_to_cloudflare_dns_record_ownership(
    row: Option<&SqliteRow>,
) -> Result<Option<CloudflareDnsRecordOwnership>> {
    let Some(row) = row else {
        return Ok(None);
    };
    Ok(Some(CloudflareDnsRecordOwnership {
        hostname: row.try_get("hostname").map_err(Error::from)?,
        zone_id: row.try_get("zone_id").map_err(Error::from)?,
        record_id: row.try_get("record_id").map_err(Error::from)?,
        service_id: parse_uuid_column(row, "service_id")?,
        owner_id: parse_uuid_column(row, "owner_id")?,
        created_at: parse_time_column(row, "created_at")?,
        updated_at: parse_time_column(row, "updated_at")?,
    }))
}

// ==================== ROW HELPERS ====================
fn row_to_registry(
    row: Option<&SqliteRow>,
) -> Result<Option<ContainerRegistry>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    Ok(Some(ContainerRegistry {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        owner_id: Uuid::parse_str(
            &row.try_get::<String, _>("owner_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        server: row.try_get("server").map_err(Error::from)?,
        username: row.try_get("username").map_err(Error::from)?,
        password_enc: row.try_get("password_enc").map_err(Error::from)?,
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn parse_optional_time(value: Option<String>) -> Result<Option<DateTime<Utc>>> {
    value
        .filter(|v| !v.is_empty())
        .map(|v| {
            DateTime::parse_from_rfc3339(&v)
                .map(|t| t.with_timezone(&Utc))
                .map_err(|e| Error::Internal(e.to_string()))
        })
        .transpose()
}

fn row_to_api_token(row: Option<&SqliteRow>) -> Result<Option<ApiToken>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let scope: String = row.try_get("scope").map_err(Error::from)?;
    Ok(Some(ApiToken {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        user_id: Uuid::parse_str(
            &row.try_get::<String, _>("user_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        name: row.try_get("name").map_err(Error::from)?,
        token_hash: row.try_get("token_hash").map_err(Error::from)?,
        prefix: row.try_get("prefix").map_err(Error::from)?,
        // an unknown scope falls back to the narrowest one
        scope: ApiTokenScope::parse(&scope).unwrap_or(ApiTokenScope::Read),
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        last_used_at: parse_optional_time(
            row.try_get("last_used_at").map_err(Error::from)?,
        )?,
        expires_at: parse_optional_time(
            row.try_get("expires_at").map_err(Error::from)?,
        )?,
    }))
}

fn row_to_user(row: Option<&SqliteRow>) -> Result<Option<User>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let updated_at: String = row.try_get("updated_at").map_err(Error::from)?;
    Ok(Some(User {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        email: row.try_get("email").map_err(Error::from)?,
        password_hash: row.try_get("password_hash").map_err(Error::from)?,
        github_id: row.try_get("github_id").map_err(Error::from)?,
        github_username: row.try_get("github_username").map_err(Error::from)?,
        github_access_token: row
            .try_get("github_access_token")
            .map_err(Error::from)?,
        is_admin: row.try_get::<i32, _>("is_admin").map_err(Error::from)? != 0,
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        updated_at: DateTime::parse_from_rfc3339(&updated_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_app(row: Option<&SqliteRow>) -> Result<Option<App>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let updated_at: String = row.try_get("updated_at").map_err(Error::from)?;
    let domains: String = row.try_get("domains").map_err(Error::from)?;
    let env_vars: String = row.try_get("env_vars").map_err(Error::from)?;
    let auto_deploy_watch_paths: String = row
        .try_get("auto_deploy_watch_paths")
        .map_err(Error::from)?;
    let deploy_webhook_token: Option<String> =
        row.try_get("deploy_webhook_token").map_err(Error::from)?;
    let port: i64 = row.try_get("port").map_err(Error::from)?;
    let rollout_strategy: String =
        row.try_get("rollout_strategy").map_err(Error::from)?;
    Ok(Some(App {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        name: row.try_get("name").map_err(Error::from)?,
        github_url: row.try_get("github_url").map_err(Error::from)?,
        branch: row.try_get("branch").map_err(Error::from)?,
        domains: serde_json::from_str(&domains).unwrap_or_default(),
        domain: None,
        env_vars: serde_json::from_str(&env_vars).unwrap_or_default(),
        auto_deploy_enabled: row
            .try_get::<i32, _>("auto_deploy_enabled")
            .map_err(Error::from)?
            != 0,
        auto_deploy_watch_paths: serde_json::from_str(&auto_deploy_watch_paths)
            .unwrap_or_default(),
        auto_deploy_cleanup_stale_deployments: row
            .try_get::<i32, _>("auto_deploy_cleanup_stale_deployments")
            .map_err(Error::from)?
            != 0,
        deploy_webhook_token,
        port: port as u16,
        services: Vec::new(),
        rollout_strategy: serde_json::from_str(&rollout_strategy)
            .unwrap_or_default(),
        owner_id: Uuid::parse_str(
            &row.try_get::<String, _>("owner_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        updated_at: DateTime::parse_from_rfc3339(&updated_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_service(row: Option<&SqliteRow>) -> Result<Option<ContainerService>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let updated_at: String = row.try_get("updated_at").map_err(Error::from)?;
    let additional_ports: String =
        row.try_get("additional_ports").map_err(Error::from)?;
    let memory_limit: Option<String> =
        row.try_get("memory_limit").map_err(Error::from)?;
    let cpu_limit: Option<String> =
        row.try_get("cpu_limit").map_err(Error::from)?;
    let pids_limit: Option<String> =
        row.try_get("pids_limit").map_err(Error::from)?;
    let depends_on: String = row.try_get("depends_on").map_err(Error::from)?;
    let health_check: Option<String> =
        row.try_get("health_check").map_err(Error::from)?;
    let restart_policy: String =
        row.try_get("restart_policy").map_err(Error::from)?;
    let registry_auth: Option<String> =
        row.try_get("registry_auth").map_err(Error::from)?;
    let env_vars: String = row.try_get("env_vars").map_err(Error::from)?;
    let domains: String = row.try_get("domains").map_err(Error::from)?;
    let http_only_domains: String =
        row.try_get("http_only_domains").map_err(Error::from)?;
    let cloudflare_domains: String = row
        .try_get("cloudflare_domains")
        .unwrap_or_else(|_| "[]".to_string());
    let build_args: String = row.try_get("build_args").map_err(Error::from)?;
    let command: Option<String> =
        row.try_get("command").map_err(Error::from)?;
    let entrypoint: Option<String> =
        row.try_get("entrypoint").map_err(Error::from)?;
    let mounts: String = row.try_get("mounts").map_err(Error::from)?;
    let service_type: String =
        row.try_get("service_type").map_err(Error::from)?;
    let basic_auth: Option<String> =
        row.try_get("basic_auth").map_err(Error::from)?;
    let login_gate: Option<String> =
        row.try_get("login_gate").map_err(Error::from)?;
    let port_mappings: String =
        row.try_get("port_mappings").map_err(Error::from)?;
    let files: String = row.try_get("files").map_err(Error::from)?;
    Ok(Some(ContainerService {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        app_id: Uuid::parse_str(
            &row.try_get::<String, _>("app_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        name: row.try_get("name").map_err(Error::from)?,
        image: row.try_get("image").map_err(Error::from)?,
        service_type: serde_json::from_str(&service_type).unwrap_or_default(),
        port: row.try_get::<i64, _>("port").map_err(Error::from)? as u16,
        expose_http: row
            .try_get::<i32, _>("expose_http")
            .map_err(Error::from)?
            != 0,
        additional_ports: serde_json::from_str(&additional_ports)
            .unwrap_or_default(),
        replicas: row.try_get::<i64, _>("replicas").map_err(Error::from)?
            as u32,
        memory_limit: memory_limit.and_then(|s| s.parse::<u64>().ok()),
        cpu_limit: cpu_limit.and_then(|s| s.parse::<f64>().ok()),
        pids_limit: pids_limit.and_then(|s| s.parse::<i64>().ok()),
        legacy_no_default_limits: row
            .try_get::<i32, _>("legacy_no_default_limits")
            .map_err(Error::from)?
            != 0,
        depends_on: serde_json::from_str(&depends_on).unwrap_or_default(),
        health_check: health_check.and_then(|h| serde_json::from_str(&h).ok()),
        restart_policy: serde_json::from_str(&restart_policy)
            .unwrap_or_default(),
        registry_auth: registry_auth
            .and_then(|r| serde_json::from_str(&r).ok()),
        env_vars: serde_json::from_str(&env_vars).unwrap_or_default(),
        domains: serde_json::from_str(&domains).unwrap_or_default(),
        http_only_domains: serde_json::from_str(&http_only_domains)
            .unwrap_or_default(),
        cloudflare_domains: serde_json::from_str(&cloudflare_domains)
            .unwrap_or_default(),
        build_context: row.try_get("build_context").map_err(Error::from)?,
        dockerfile_path: row.try_get("dockerfile_path").map_err(Error::from)?,
        build_target: row.try_get("build_target").map_err(Error::from)?,
        build_network: row
            .try_get::<i32, _>("build_network")
            .map_err(Error::from)?
            != 0,
        build_args: serde_json::from_str(&build_args).unwrap_or_default(),
        command: command.and_then(|c| serde_json::from_str(&c).ok()),
        entrypoint: entrypoint.and_then(|e| serde_json::from_str(&e).ok()),
        working_dir: row.try_get("working_dir").map_err(Error::from)?,
        schedule: row.try_get("schedule").map_err(Error::from)?,
        mounts: serde_json::from_str(&mounts).unwrap_or_default(),
        notes: row.try_get("notes").map_err(Error::from)?,
        basic_auth: basic_auth.and_then(|b| serde_json::from_str(&b).ok()),
        login_gate: login_gate.and_then(|g| serde_json::from_str(&g).ok()),
        port_mappings: serde_json::from_str(&port_mappings).unwrap_or_default(),
        files: serde_json::from_str(&files).unwrap_or_default(),
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        updated_at: DateTime::parse_from_rfc3339(&updated_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_service_deployment(
    row: Option<&SqliteRow>,
) -> Result<Option<ServiceDeployment>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let started_at: Option<String> =
        row.try_get("started_at").map_err(Error::from)?;
    let finished_at: Option<String> =
        row.try_get("finished_at").map_err(Error::from)?;
    let logs: String = row.try_get("logs").map_err(Error::from)?;
    let status: String = row.try_get("status").map_err(Error::from)?;
    let health: String = row.try_get("health").map_err(Error::from)?;
    Ok(Some(ServiceDeployment {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        service_id: Uuid::parse_str(
            &row.try_get::<String, _>("service_id")
                .map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        deployment_id: Uuid::parse_str(
            &row.try_get::<String, _>("deployment_id")
                .map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        replica_index: row
            .try_get::<i64, _>("replica_index")
            .map_err(Error::from)? as u32,
        status: serde_json::from_str(&status)
            .unwrap_or(DeploymentStatus::Pending),
        container_id: row.try_get("container_id").map_err(Error::from)?,
        image_id: row.try_get("image_id").map_err(Error::from)?,
        health: serde_json::from_str(&health).unwrap_or_default(),
        logs: serde_json::from_str(&logs).unwrap_or_default(),
        started_at: started_at.and_then(|t| {
            DateTime::parse_from_rfc3339(&t)
                .ok()
                .map(|t| t.with_timezone(&Utc))
        }),
        finished_at: finished_at.and_then(|t| {
            DateTime::parse_from_rfc3339(&t)
                .ok()
                .map(|t| t.with_timezone(&Utc))
        }),
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_deployment(row: Option<&SqliteRow>) -> Result<Option<Deployment>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let started_at: Option<String> =
        row.try_get("started_at").map_err(Error::from)?;
    let finished_at: Option<String> =
        row.try_get("finished_at").map_err(Error::from)?;
    let rollback_from_deployment_id: Option<String> = row
        .try_get("rollback_from_deployment_id")
        .map_err(Error::from)?;
    let app_snapshot: Option<String> =
        row.try_get("app_snapshot").map_err(Error::from)?;
    let commit_message: Option<String> = row
        .try_get::<Option<String>, _>("commit_message")
        .map_err(Error::from)?
        .filter(|message| !message.is_empty());
    let source_url: Option<String> =
        row.try_get("source_url").map_err(Error::from)?;
    let rollout_strategy: String =
        row.try_get("rollout_strategy").map_err(Error::from)?;
    let status: String = row.try_get("status").map_err(Error::from)?;
    let triggered_via: Option<String> =
        row.try_get("triggered_via").map_err(Error::from)?;
    let container_id: Option<String> =
        row.try_get("container_id").map_err(Error::from)?;
    let image_id: Option<String> =
        row.try_get("image_id").map_err(Error::from)?;
    Ok(Some(Deployment {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        app_id: Uuid::parse_str(
            &row.try_get::<String, _>("app_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        commit_sha: row.try_get("commit_sha").map_err(Error::from)?,
        commit_message,
        branch: row.try_get("branch").map_err(Error::from)?,
        source_url,
        rollout_strategy: serde_json::from_str(&rollout_strategy)
            .unwrap_or_default(),
        rollback_from_deployment_id: rollback_from_deployment_id
            .and_then(|s| Uuid::parse_str(&s).ok()),
        app_snapshot: app_snapshot.and_then(|s| serde_json::from_str(&s).ok()),
        status: serde_json::from_str(&status)
            .unwrap_or(DeploymentStatus::Pending),
        triggered_via: triggered_via
            .map(|value| {
                serde_json::from_str(&value).unwrap_or_else(|_| {
                    DeploymentChannel::parse(&value).unwrap_or_default()
                })
            })
            .unwrap_or_default(),
        container_id,
        image_id,
        service_deployments: Vec::new(),
        logs: Vec::new(),
        started_at: started_at.and_then(|t| {
            DateTime::parse_from_rfc3339(&t)
                .ok()
                .map(|t| t.with_timezone(&Utc))
        }),
        finished_at: finished_at.and_then(|t| {
            DateTime::parse_from_rfc3339(&t)
                .ok()
                .map(|t| t.with_timezone(&Utc))
        }),
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_certificate(row: Option<&SqliteRow>) -> Result<Option<Certificate>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let expires_at: String = row.try_get("expires_at").map_err(Error::from)?;
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    Ok(Some(Certificate {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        domain: row.try_get("domain").map_err(Error::from)?,
        cert_pem: row.try_get("cert_pem").map_err(Error::from)?,
        key_pem: row.try_get("key_pem").map_err(Error::from)?,
        expires_at: DateTime::parse_from_rfc3339(&expires_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_managed_database(
    row: Option<&SqliteRow>,
) -> Result<Option<ManagedDatabase>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let updated_at: String = row.try_get("updated_at").map_err(Error::from)?;
    let pitr_last_base_backup_at: Option<String> = row
        .try_get("pitr_last_base_backup_at")
        .map_err(Error::from)?;
    let group_id: Option<String> =
        row.try_get("group_id").map_err(Error::from)?;
    let container_id: Option<String> =
        row.try_get("container_id").map_err(Error::from)?;
    let external_port: Option<i64> =
        row.try_get("external_port").map_err(Error::from)?;
    let pitr_last_base_backup_label: Option<String> = row
        .try_get("pitr_last_base_backup_label")
        .map_err(Error::from)?;
    let proxy_external_port: Option<i64> =
        row.try_get("proxy_external_port").map_err(Error::from)?;
    let credentials: String =
        row.try_get("credentials").map_err(Error::from)?;
    let memory_limit: Option<String> =
        row.try_get("memory_limit").map_err(Error::from)?;
    let cpu_limit: Option<String> =
        row.try_get("cpu_limit").map_err(Error::from)?;
    let pids_limit: Option<String> =
        row.try_get("pids_limit").map_err(Error::from)?;
    let db_type: String = row.try_get("db_type").map_err(Error::from)?;
    let status: String = row.try_get("status").map_err(Error::from)?;
    Ok(Some(ManagedDatabase {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        owner_id: Uuid::parse_str(
            &row.try_get::<String, _>("owner_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        group_id: group_id.and_then(|s| Uuid::parse_str(&s).ok()),
        name: row.try_get("name").map_err(Error::from)?,
        db_type: serde_json::from_str(&db_type)
            .unwrap_or(DatabaseType::Postgresql),
        version: row.try_get("version").map_err(Error::from)?,
        container_id,
        volume_name: row.try_get("volume_name").map_err(Error::from)?,
        host_data_path: row.try_get("host_data_path").map_err(Error::from)?,
        internal_host: row.try_get("internal_host").map_err(Error::from)?,
        port: row.try_get::<i64, _>("port").map_err(Error::from)? as u16,
        external_port: external_port.map(|p| p as u16),
        external_port_public: row
            .try_get::<i32, _>("external_port_public")
            .map_err(Error::from)?
            != 0,
        pitr_enabled: row
            .try_get::<i32, _>("pitr_enabled")
            .map_err(Error::from)?
            != 0,
        pitr_last_base_backup_at: pitr_last_base_backup_at.and_then(|t| {
            DateTime::parse_from_rfc3339(&t)
                .ok()
                .map(|t| t.with_timezone(&Utc))
        }),
        pitr_last_base_backup_label,
        proxy_enabled: row
            .try_get::<i32, _>("proxy_enabled")
            .map_err(Error::from)?
            != 0,
        proxy_external_port: proxy_external_port.map(|p| p as u16),
        proxy_external_port_public: row
            .try_get::<i32, _>("proxy_external_port_public")
            .map_err(Error::from)?
            != 0,
        credentials: serde_json::from_str(&credentials).unwrap_or_else(|_| {
            DatabaseCredentials {
                username: "".to_string(),
                password: "".to_string(),
                database_name: "".to_string(),
            }
        }),
        memory_limit: memory_limit.and_then(|s| s.parse::<u64>().ok()),
        cpu_limit: cpu_limit.and_then(|s| s.parse::<f64>().ok()),
        pids_limit: pids_limit.and_then(|s| s.parse::<i64>().ok()),
        legacy_no_default_limits: row
            .try_get::<i32, _>("legacy_no_default_limits")
            .map_err(Error::from)?
            != 0,
        status: serde_json::from_str(&status).unwrap_or(ServiceStatus::Pending),
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        updated_at: DateTime::parse_from_rfc3339(&updated_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_managed_queue(
    row: Option<&SqliteRow>,
) -> Result<Option<ManagedQueue>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let updated_at: String = row.try_get("updated_at").map_err(Error::from)?;
    let group_id: Option<String> =
        row.try_get("group_id").map_err(Error::from)?;
    let container_id: Option<String> =
        row.try_get("container_id").map_err(Error::from)?;
    let external_port: Option<i64> =
        row.try_get("external_port").map_err(Error::from)?;
    let credentials: String =
        row.try_get("credentials").map_err(Error::from)?;
    let memory_limit: Option<String> =
        row.try_get("memory_limit").map_err(Error::from)?;
    let cpu_limit: Option<String> =
        row.try_get("cpu_limit").map_err(Error::from)?;
    let pids_limit: Option<String> =
        row.try_get("pids_limit").map_err(Error::from)?;
    let queue_type: String = row.try_get("queue_type").map_err(Error::from)?;
    let status: String = row.try_get("status").map_err(Error::from)?;
    Ok(Some(ManagedQueue {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        owner_id: Uuid::parse_str(
            &row.try_get::<String, _>("owner_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        group_id: group_id.and_then(|s| Uuid::parse_str(&s).ok()),
        name: row.try_get("name").map_err(Error::from)?,
        queue_type: serde_json::from_str(&queue_type)
            .unwrap_or(QueueType::Rabbitmq),
        version: row.try_get("version").map_err(Error::from)?,
        container_id,
        volume_name: row.try_get("volume_name").map_err(Error::from)?,
        host_data_path: row.try_get("host_data_path").map_err(Error::from)?,
        internal_host: row.try_get("internal_host").map_err(Error::from)?,
        port: row.try_get::<i64, _>("port").map_err(Error::from)? as u16,
        external_port: external_port.map(|p| p as u16),
        external_port_public: row
            .try_get::<i32, _>("external_port_public")
            .map_err(Error::from)?
            != 0,
        credentials: serde_json::from_str(&credentials).unwrap_or_else(|_| {
            QueueCredentials {
                username: "".to_string(),
                password: "".to_string(),
            }
        }),
        memory_limit: memory_limit.and_then(|s| s.parse::<u64>().ok()),
        cpu_limit: cpu_limit.and_then(|s| s.parse::<f64>().ok()),
        pids_limit: pids_limit.and_then(|s| s.parse::<i64>().ok()),
        legacy_no_default_limits: row
            .try_get::<i32, _>("legacy_no_default_limits")
            .map_err(Error::from)?
            != 0,
        status: serde_json::from_str(&status).unwrap_or(ServiceStatus::Pending),
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        updated_at: DateTime::parse_from_rfc3339(&updated_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_storage_bucket(
    row: Option<&SqliteRow>,
) -> Result<Option<StorageBucket>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let size_bytes: i64 = row.try_get("size_bytes").map_err(Error::from)?;
    Ok(Some(StorageBucket {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        owner_id: Uuid::parse_str(
            &row.try_get::<String, _>("owner_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        name: row.try_get("name").map_err(Error::from)?,
        access_key: row.try_get("access_key").map_err(Error::from)?,
        secret_key: row.try_get("secret_key").map_err(Error::from)?,
        size_bytes: size_bytes as u64,
        endpoint: row.try_get("endpoint").map_err(Error::from)?,
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

fn row_to_github_app(
    row: Option<&SqliteRow>,
) -> Result<Option<GithubAppConfig>> {
    let row = match row {
        Some(r) => r,
        None => return Ok(None),
    };
    let created_at: String = row.try_get("created_at").map_err(Error::from)?;
    let updated_at: String = row.try_get("updated_at").map_err(Error::from)?;
    let installations: String =
        row.try_get("installations").map_err(Error::from)?;
    Ok(Some(GithubAppConfig {
        id: Uuid::parse_str(
            &row.try_get::<String, _>("id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        app_id: row.try_get::<i64, _>("app_id").map_err(Error::from)?,
        app_name: row.try_get("app_name").map_err(Error::from)?,
        client_id: row.try_get("client_id").map_err(Error::from)?,
        client_secret: row.try_get("client_secret").map_err(Error::from)?,
        private_key: row.try_get("private_key").map_err(Error::from)?,
        webhook_secret: row.try_get("webhook_secret").map_err(Error::from)?,
        html_url: row.try_get("html_url").map_err(Error::from)?,
        owner_id: Uuid::parse_str(
            &row.try_get::<String, _>("owner_id").map_err(Error::from)?,
        )
        .map_err(|e| Error::Internal(e.to_string()))?,
        installations: serde_json::from_str(&installations).unwrap_or_default(),
        created_at: DateTime::parse_from_rfc3339(&created_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
        updated_at: DateTime::parse_from_rfc3339(&updated_at)
            .map_err(|e| Error::Internal(e.to_string()))?
            .with_timezone(&Utc),
    }))
}

async fn insert_service(
    tx: &mut sqlx::Transaction<'_, Sqlite>,
    svc: &ContainerService,
) -> Result<()> {
    let health_check = svc
        .health_check
        .as_ref()
        .map(|h| serde_json::to_string(h).unwrap_or_default());
    let registry_auth = svc
        .registry_auth
        .as_ref()
        .map(|r| serde_json::to_string(r).unwrap_or_default());
    let command = svc
        .command
        .as_ref()
        .map(|c| serde_json::to_string(c).unwrap_or_default());
    let entrypoint = svc
        .entrypoint
        .as_ref()
        .map(|e| serde_json::to_string(e).unwrap_or_default());
    let basic_auth = match svc.basic_auth.as_ref() {
        Some(auth) => Some(serde_json::to_string(auth)?),
        None => None,
    };
    let login_gate = match svc.login_gate.as_ref() {
        Some(gate) => Some(serde_json::to_string(gate)?),
        None => None,
    };

    sqlx::query(
        r#"INSERT INTO services (id, app_id, name, image, service_type, port, expose_http, additional_ports, replicas, memory_limit, cpu_limit, pids_limit, legacy_no_default_limits, depends_on, health_check, restart_policy, registry_auth, env_vars, domains, http_only_domains, cloudflare_domains, build_context, dockerfile_path, build_target, build_network, build_args, command, entrypoint, working_dir, schedule, mounts, notes, basic_auth, login_gate, port_mappings, files, created_at, updated_at)
           VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)
           ON CONFLICT(id) DO UPDATE SET app_id=excluded.app_id, name=excluded.name, image=excluded.image, service_type=excluded.service_type, port=excluded.port, expose_http=excluded.expose_http, additional_ports=excluded.additional_ports, replicas=excluded.replicas, memory_limit=excluded.memory_limit, cpu_limit=excluded.cpu_limit, pids_limit=excluded.pids_limit, legacy_no_default_limits=excluded.legacy_no_default_limits, depends_on=excluded.depends_on, health_check=excluded.health_check, restart_policy=excluded.restart_policy, registry_auth=excluded.registry_auth, env_vars=excluded.env_vars, domains=excluded.domains, http_only_domains=excluded.http_only_domains, cloudflare_domains=excluded.cloudflare_domains, build_context=excluded.build_context, dockerfile_path=excluded.dockerfile_path, build_target=excluded.build_target, build_network=excluded.build_network, build_args=excluded.build_args, command=excluded.command, entrypoint=excluded.entrypoint, working_dir=excluded.working_dir, schedule=excluded.schedule, mounts=excluded.mounts, notes=excluded.notes, basic_auth=excluded.basic_auth, login_gate=excluded.login_gate, port_mappings=excluded.port_mappings, files=excluded.files, created_at=excluded.created_at, updated_at=excluded.updated_at"#
    )
    .bind(svc.id.to_string())
    .bind(svc.app_id.to_string())
    .bind(&svc.name)
    .bind(&svc.image)
    .bind(serde_json::to_string(&svc.service_type)?)
    .bind(svc.port as i64)
    .bind(if svc.expose_http { 1 } else { 0 })
    .bind(serde_json::to_string(&svc.additional_ports)?)
    .bind(svc.replicas as i64)
    .bind(svc.memory_limit.map(|m| m.to_string()))
    .bind(svc.cpu_limit.map(|c| c.to_string()))
    .bind(svc.pids_limit.map(|p| p.to_string()))
    .bind(if svc.legacy_no_default_limits { 1 } else { 0 })
    .bind(serde_json::to_string(&svc.depends_on)?)
    .bind(health_check)
    .bind(serde_json::to_string(&svc.restart_policy)?)
    .bind(registry_auth)
    .bind(serde_json::to_string(&svc.env_vars)?)
    .bind(serde_json::to_string(&svc.domains)?)
    .bind(serde_json::to_string(&svc.http_only_domains)?)
    .bind(serde_json::to_string(&svc.cloudflare_domains)?)
    .bind(&svc.build_context)
    .bind(&svc.dockerfile_path)
    .bind(&svc.build_target)
    .bind(if svc.build_network { 1 } else { 0 })
    .bind(serde_json::to_string(&svc.build_args)?)
    .bind(command)
    .bind(entrypoint)
    .bind(&svc.working_dir)
    .bind(&svc.schedule)
    .bind(serde_json::to_string(&svc.mounts)?)
    .bind(&svc.notes)
    .bind(basic_auth)
    .bind(login_gate)
    .bind(serde_json::to_string(&svc.port_mappings)?)
    .bind(serde_json::to_string(&svc.files)?)
    .bind(svc.created_at.to_rfc3339())
    .bind(svc.updated_at.to_rfc3339())
    .execute(&mut **tx).await.map_err(Error::from)?;
    Ok(())
}

impl Drop for SqliteDatabase {
    fn drop(&mut self) {
        if let Ok(mut runtime) = self.runtime.lock() {
            if let Some(runtime) = runtime.take() {
                runtime.shutdown_background();
            }
        }
    }
}

fn ensure_parent_dir(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        if !parent.as_os_str().is_empty() {
            std::fs::create_dir_all(parent).map_err(|e| {
                Error::Internal(format!(
                    "failed to create database directory: {}",
                    e
                ))
            })?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{GithubAppConfigBuilder, User};

    fn open_temp_db() -> (Database, std::path::PathBuf) {
        let dir = std::env::temp_dir()
            .join(format!("containr-db-test-{}", Uuid::new_v4()));
        if let Err(e) = std::fs::create_dir_all(&dir) {
            panic!("failed to create temp dir: {e}");
        }
        let config = DatabaseConfig {
            path: dir.join("test.sqlite3").to_string_lossy().into_owned(),
        };
        match Database::open(&config) {
            Ok(db) => (db, dir),
            Err(e) => panic!("failed to open db: {e}"),
        }
    }

    fn seed_app(db: &Database) -> App {
        let user = User::new_with_password(
            format!("{}@example.com", Uuid::new_v4()),
            "hash".to_string(),
        );
        db.save_user(&user).expect("save user");
        let mut app = App::new(
            "app".to_string(),
            "https://github.com/a/b".to_string(),
            user.id,
        );
        app.services.push(ContainerService::new(
            app.id,
            "web".to_string(),
            "nginx".to_string(),
            80,
        ));
        db.save_app(&app).expect("save app");
        app
    }

    #[test]
    fn save_app_keeps_service_deployment_history() {
        let (db, dir) = open_temp_db();
        let mut app = seed_app(&db);
        let svc_id = app.services[0].id;

        let mut dep = Deployment::new(app.id, "abc".to_string());
        assert!(dep.commit_message.is_none());
        dep.service_deployments
            .push(ServiceDeployment::new(svc_id, dep.id, 0));
        db.save_deployment(&dep)
            .expect("save deployment w/o message");

        app.name = "renamed".to_string();
        db.save_app(&app).expect("resave app");
        let history = db
            .list_service_deployments_by_service(svc_id)
            .expect("list service deployments");
        assert_eq!(history.len(), 1);

        app.services.clear();
        db.save_app(&app).expect("save app without services");
        assert!(db.get_service(svc_id).expect("get service").is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn legacy_resource_limit_migration_marks_existing_services() {
        let (db, dir) = open_temp_db();
        let app = seed_app(&db);
        let owner_id = app.owner_id;
        let database = ManagedDatabase::new(
            owner_id,
            "postgres".to_string(),
            DatabaseType::Postgresql,
        );
        let queue = ManagedQueue::new(
            owner_id,
            "queue".to_string(),
            QueueType::Rabbitmq,
        );
        db.save_managed_database(&database).expect("save database");
        db.save_managed_queue(&queue).expect("save queue");

        // Rows inserted after migration 010 normally default to post-upgrade
        // behavior. Re-run only the migration's row updates here to simulate
        // rows that existed when the upgrade was applied.
        db.store
            .run(async {
                for statement in [
                    "update services set legacy_no_default_limits = 1",
                    "update managed_databases set legacy_no_default_limits = 1",
                    "update managed_queues set legacy_no_default_limits = 1",
                ] {
                    sqlx::query(statement)
                        .execute(&db.store.pool)
                        .await
                        .map_err(Error::from)?;
                }
                Ok(())
            })
            .expect("apply legacy updates");

        let service = db
            .get_service(app.services[0].id)
            .expect("get service")
            .expect("service");
        let database = db
            .get_managed_database(database.id)
            .expect("get database")
            .expect("database");
        let queue = db
            .get_managed_queue(queue.id)
            .expect("get queue")
            .expect("queue");
        assert!(service.legacy_no_default_limits);
        assert!(database.legacy_no_default_limits);
        assert!(queue.legacy_no_default_limits);
        assert!(service.memory_limit.is_none());
        assert!(service.cpu_limit.is_none());
        assert!(service.pids_limit.is_none());

        let resolved = crate::resource_limits::resolve_resource_limits(
            service.memory_limit,
            service.cpu_limit,
            service.pids_limit,
            service.legacy_no_default_limits,
            &crate::config::RuntimeConfig::default(),
            true,
        );
        assert_eq!(resolved.memory_limit_bytes, None);
        assert_eq!(resolved.cpu_limit, None);
        assert_eq!(resolved.pids_limit, None);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_certificate_replaces_existing_domain() {
        let (db, dir) = open_temp_db();
        let first = Certificate::new(
            "example.com".to_string(),
            "old".to_string(),
            "old".to_string(),
            Utc::now(),
        );
        db.save_certificate(&first).expect("save first cert");
        let renewed = Certificate::new(
            "example.com".to_string(),
            "new".to_string(),
            "new".to_string(),
            Utc::now(),
        );
        db.save_certificate(&renewed).expect("save renewed cert");
        let stored = db
            .get_certificate_by_domain("example.com")
            .expect("get cert")
            .expect("cert exists");
        assert_eq!(stored.cert_pem, "new");

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn save_github_app_replaces_previous_config() {
        let (db, dir) = open_temp_db();
        let app = seed_app(&db);
        let build = |app_id: i64| {
            GithubAppConfigBuilder::new(app_id, "a", app.owner_id)
                .webhook_secret("w")
                .build()
        };
        db.save_github_app(&build(1)).expect("save first");
        db.save_github_app(&build(2)).expect("save second");
        let stored = db
            .get_github_app(app.owner_id)
            .expect("get github app")
            .expect("exists");
        assert_eq!(stored.app_id, 2);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_parity_fields_round_trip() {
        use crate::models::{BasicAuth, PortMapping, PortProtocol};

        let (db, dir) = open_temp_db();
        let mut app = seed_app(&db);
        let service = &mut app.services[0];
        service.notes = Some("hello".to_string());
        service.basic_auth = Some(BasicAuth {
            username: "admin".to_string(),
            password_hash: "$argon2id$hash".to_string(),
        });
        service.port_mappings = vec![PortMapping {
            host_port: 5353,
            container_port: 53,
            protocol: PortProtocol::Udp,
            public: true,
        }];
        service.mounts = vec![crate::models::ServiceMount {
            name: "sock".to_string(),
            target: "/var/run/x.sock".to_string(),
            read_only: true,
            host_path: Some("/var/run/x.sock".to_string()),
            shared: false,
        }];
        db.save_app(&app).expect("save app");

        let stored = db
            .get_service(app.services[0].id)
            .expect("get service")
            .expect("service exists");
        assert_eq!(stored.notes.as_deref(), Some("hello"));
        assert_eq!(stored.basic_auth, app.services[0].basic_auth);
        assert_eq!(stored.port_mappings, app.services[0].port_mappings);
        assert_eq!(
            stored.mounts[0].host_path.as_deref(),
            Some("/var/run/x.sock")
        );

        let inventory = db
            .get_service_inventory_by_id(app.owner_id, stored.id)
            .expect("inventory")
            .expect("inventory item");
        assert_eq!(inventory.notes.as_deref(), Some("hello"));
        assert_eq!(inventory.port_mappings.len(), 1);
        assert!(inventory.port_mappings[0].public);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn public_port_migration_marks_existing_publications() {
        let (db, dir) = open_temp_db();
        let mut app = seed_app(&db);
        app.services[0].port_mappings.clear();
        db.save_app(&app).expect("save app");
        let owner = app.owner_id;
        let mut database = crate::managed_services::ManagedDatabase::new(
            owner,
            "db".to_string(),
            crate::managed_services::DatabaseType::Postgresql,
        );
        database.external_port = Some(15432);
        database.proxy_external_port = Some(16432);
        db.save_managed_database(&database).expect("save database");
        let mut queue = crate::managed_services::ManagedQueue::new(
            owner,
            "queue".to_string(),
            crate::managed_services::QueueType::Rabbitmq,
        );
        queue.external_port = Some(15672);
        db.save_managed_queue(&queue).expect("save queue");

        // rows written before the flag existed have no `public` property in
        // the json mapping and zero in the new managed columns
        let legacy_mapping =
            r#"[{"host_port":18080,"container_port":80,"protocol":"tcp"}]"#
                .to_string();
        db.store
            .run(async {
                sqlx::query(
                    "UPDATE services SET port_mappings = ? WHERE id = ?",
                )
                .bind(&legacy_mapping)
                .bind(app.services[0].id.to_string())
                .execute(&db.store.pool)
                .await
                .map_err(Error::from)?;
                let migration =
                    include_str!("../migrations/009_public_port_flags.sql");
                let without_comments = migration
                    .lines()
                    .filter(|line| !line.trim_start().starts_with("--"))
                    .collect::<Vec<_>>()
                    .join("\n");
                let statements = without_comments
                    .split(';')
                    .map(str::trim)
                    .filter(|statement| statement.starts_with("update "))
                    .map(ToOwned::to_owned)
                    .collect::<Vec<_>>();
                for statement in statements {
                    sqlx::query(sqlx::AssertSqlSafe(statement))
                        .execute(&db.store.pool)
                        .await
                        .map_err(Error::from)?;
                }
                Ok(())
            })
            .expect("run port migration updates");

        let service = db
            .get_service(app.services[0].id)
            .expect("get service")
            .expect("service");
        assert_eq!(service.port_mappings.len(), 1);
        assert!(service.port_mappings[0].public);
        let database = db
            .get_managed_database(database.id)
            .expect("get database")
            .expect("database");
        assert!(database.external_port_public);
        assert!(database.proxy_external_port_public);
        let queue = db
            .get_managed_queue(queue.id)
            .expect("get queue")
            .expect("queue");
        assert!(queue.external_port_public);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn missing_mapping_public_marker_is_legacy_public() {
        let mapping: crate::models::PortMapping = serde_json::from_str(
            r#"{"host_port":18080,"container_port":80,"protocol":"tcp"}"#,
        )
        .expect("legacy mapping");
        assert!(mapping.public);
    }

    #[test]
    fn registry_round_trip_and_delete_user_cascades() {
        let (db, dir) = open_temp_db();
        let app = seed_app(&db);
        let registry = ContainerRegistry::new(
            app.owner_id,
            "ghcr.io".to_string(),
            "user".to_string(),
            "enc:secret".to_string(),
        );
        db.save_registry(&registry).expect("save registry");
        let listed = db
            .list_registries_by_owner(app.owner_id)
            .expect("list registries");
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].server, "ghcr.io");
        assert_eq!(listed[0].password_enc, "enc:secret");
        assert!(db.get_registry(registry.id).expect("get").is_some());

        assert!(db.delete_user(app.owner_id).expect("delete user"));
        assert!(db.get_registry(registry.id).expect("get").is_none());
        assert!(db.get_app(app.id).expect("get app").is_none());
        assert!(!db.delete_registry(registry.id).expect("delete registry"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cloudflare_settings_roundtrip() {
        let (db, dir) = open_temp_db();
        assert!(db
            .get_cloudflare_settings()
            .expect("get settings")
            .is_none());

        let settings = CloudflareSettings {
            api_token: "enc:token".to_string(),
            account_id: "acct-1".to_string(),
            tunnel_id: Some("tunnel-1".to_string()),
            tunnel_name: Some("containr".to_string()),
            tunnel_token: Some("enc:tunnel".to_string()),
            created_at: Utc::now(),
            updated_at: Utc::now(),
        };
        db.save_cloudflare_settings(&settings)
            .expect("save settings");

        let loaded = db
            .get_cloudflare_settings()
            .expect("get settings")
            .expect("settings exist");
        assert_eq!(loaded.api_token, "enc:token");
        assert_eq!(loaded.account_id, "acct-1");
        assert_eq!(loaded.tunnel_id.as_deref(), Some("tunnel-1"));
        assert_eq!(loaded.tunnel_token.as_deref(), Some("enc:tunnel"));

        let updated = CloudflareSettings {
            tunnel_id: Some("tunnel-2".to_string()),
            ..settings
        };
        db.save_cloudflare_settings(&updated)
            .expect("update settings");
        let reloaded = db
            .get_cloudflare_settings()
            .expect("get settings")
            .expect("settings exist");
        assert_eq!(reloaded.tunnel_id.as_deref(), Some("tunnel-2"));

        db.delete_cloudflare_settings().expect("delete settings");
        assert!(db
            .get_cloudflare_settings()
            .expect("get settings")
            .is_none());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn service_cloudflare_domains_persist() {
        let (db, dir) = open_temp_db();
        let mut app = seed_app(&db);
        app.services[0].domains = vec!["app.example.com".to_string()];
        app.services[0].cloudflare_domains =
            vec!["app.example.com".to_string()];
        db.save_app(&app).expect("save app");

        let loaded = db.get_app(app.id).expect("get app").expect("app exists");
        assert_eq!(
            loaded.services[0].cloudflare_domains,
            vec!["app.example.com".to_string()]
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn grants_created_by_the_upgrade_can_be_read() {
        let (db, dir) = open_temp_db();
        let mut app = seed_app(&db);
        app.services[0].domains = vec!["app.example.com".to_string()];
        app.services[0].cloudflare_domains =
            vec!["app.example.com".to_string()];
        db.save_app(&app).expect("save app");

        // the row writes of migration 008, then 011, over an existing service
        let run = |sql: &str, start: &str| {
            let statement = sql
                .lines()
                .filter(|line| !line.trim_start().starts_with("--"))
                .collect::<Vec<_>>()
                .join("\n")
                .split(';')
                .map(str::trim)
                .find(|statement| statement.starts_with(start))
                .expect("statement")
                .to_string();
            db.store
                .run(async {
                    sqlx::query(sqlx::AssertSqlSafe(statement))
                        .execute(&db.store.pool)
                        .await
                        .map_err(Error::from)?;
                    Ok(())
                })
                .expect("run migration statement");
        };
        run(
            include_str!("../migrations/008_cloudflare_domain_security.sql"),
            "insert or ignore into cloudflare_domain_grants",
        );
        assert!(
            db.cloudflare_domain_allowed(app.owner_id, "app.example.com")
                .is_err(),
            "008 alone leaves times the app cannot parse"
        );
        run(
            include_str!("../migrations/011_cloudflare_grant_timestamps.sql"),
            "update cloudflare_domain_grants",
        );
        assert!(db
            .cloudflare_domain_allowed(app.owner_id, "app.example.com")
            .expect("allowed"));

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn build_network_is_off_by_default_and_survives_a_save() {
        let (db, dir) = open_temp_db();
        let mut app = seed_app(&db);
        assert!(!app.services[0].build_network);

        app.services[0].build_network = true;
        db.save_app(&app).expect("save app");
        let loaded = db.get_app(app.id).expect("get app").expect("app exists");
        assert!(loaded.services[0].build_network);

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cloudflare_security_tables_enforce_suffixes_takeover_and_ownership() {
        let (db, dir) = open_temp_db();
        let app = seed_app(&db);
        let owner = app.owner_id;
        let grant = crate::models::CloudflareDomainGrant::new(
            owner,
            "example.com".to_string(),
            None,
        );
        db.save_cloudflare_domain_grant(&grant).expect("save grant");

        assert!(db
            .cloudflare_domain_allowed(owner, "example.com")
            .expect("apex"));
        assert!(db
            .cloudflare_domain_allowed(owner, "app.example.com")
            .expect("subdomain"));
        assert!(!db
            .cloudflare_domain_allowed(owner, "badexample.com")
            .expect("suffix confusion"));
        assert!(!db
            .cloudflare_domain_allowed(Uuid::new_v4(), "app.example.com")
            .expect("other owner"));

        let takeover = crate::models::CloudflareTakeoverGrant::new(
            owner,
            "app.example.com".to_string(),
            None,
        );
        db.save_cloudflare_takeover_grant(&takeover)
            .expect("save takeover");
        assert!(db
            .cloudflare_takeover_allowed(owner, "app.example.com")
            .expect("takeover"));
        assert!(!db
            .cloudflare_takeover_allowed(owner, "other.example.com")
            .expect("exact only"));
        db.consume_cloudflare_takeover_grant(owner, "app.example.com")
            .expect("consume");
        assert!(!db
            .cloudflare_takeover_allowed(owner, "app.example.com")
            .expect("consumed"));

        let ownership = crate::models::CloudflareDnsRecordOwnership::new(
            "app.example.com".to_string(),
            "zone-1".to_string(),
            "record-1".to_string(),
            app.services[0].id,
            owner,
        );
        db.save_cloudflare_dns_record_ownership(&ownership)
            .expect("save ownership");
        assert!(db
            .cloudflare_dns_record_owned(
                "app.example.com",
                "zone-1",
                "record-1"
            )
            .expect("owned"));
        assert!(!db
            .cloudflare_dns_record_owned(
                "app.example.com",
                "zone-1",
                "record-2"
            )
            .expect("wrong id"));
        db.delete_cloudflare_dns_record_ownership(
            "app.example.com",
            "record-1",
        )
        .expect("delete ownership");
        assert!(db
            .list_cloudflare_dns_record_ownerships("app.example.com")
            .expect("list ownership")
            .is_empty());

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn deploy_webhook_tokens_are_hashed_and_rotate_off_database() {
        let (db, dir) = open_temp_db();
        let mut app = seed_app(&db);
        assert!(app
            .deploy_webhook_token
            .as_deref()
            .expect("stored hash")
            .starts_with(crate::models::DEPLOY_WEBHOOK_HASH_PREFIX));

        let secret = app.rotate_deploy_webhook_token();
        let stored = app
            .deploy_webhook_token
            .as_deref()
            .expect("rotated hash")
            .to_string();
        assert_ne!(stored, secret);
        assert!(crate::models::deploy_webhook_hashes_equal(
            &crate::models::hash_deploy_webhook_token(&secret),
            &stored
        ));
        db.save_app(&app).expect("save rotated app");
        let loaded = db.get_app(app.id).expect("load").expect("app");
        assert_eq!(
            loaded.deploy_webhook_token.as_deref(),
            Some(stored.as_str())
        );

        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn backup_to_writes_readable_snapshot() {
        let (db, dir) = open_temp_db();
        let app = seed_app(&db);
        let backup_path = dir.join("backup.sqlite3");
        db.backup_to(&backup_path).expect("backup");

        let restored = Database::open(&DatabaseConfig {
            path: backup_path.to_string_lossy().into_owned(),
        })
        .expect("open backup");
        assert!(restored.get_app(app.id).expect("get app").is_some());

        let _ = std::fs::remove_dir_all(dir);
    }
}
