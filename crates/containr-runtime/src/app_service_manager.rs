use std::collections::HashMap;
use std::path::PathBuf;

use uuid::Uuid;

use crate::docker::{
    DockerBindMount, DockerContainerConfig, DockerContainerManager,
    DockerNetworkAttachment, HealthCheckCommand,
};
use crate::image::{ImageManager, RegistryCredentials};
use crate::service_support;
use containr_common::models::{
    App, ContainerService, Deployment, RestartPolicy,
};
use containr_common::Database;

pub struct AppServiceManager {
    docker_manager: DockerContainerManager,
    image_manager: ImageManager,
    work_dir: PathBuf,
    encryption_secret: Option<String>,
    db: Option<Database>,
}

impl AppServiceManager {
    pub async fn new(
        work_dir: PathBuf,
        encryption_secret: Option<String>,
    ) -> anyhow::Result<Self> {
        std::fs::create_dir_all(&work_dir)?;

        Ok(Self {
            docker_manager: DockerContainerManager::new(),
            image_manager: ImageManager::new_headless(),
            work_dir,
            encryption_secret,
            db: None,
        })
    }

    /// enables owner registry lookups for image pulls
    pub fn with_database(mut self, db: Database) -> Self {
        self.db = Some(db);
        self
    }

    pub async fn start_service_replica(
        &self,
        app: &App,
        service: &ContainerService,
        deployment: &Deployment,
        image: &str,
        replica_index: u32,
    ) -> anyhow::Result<String> {
        self.docker_manager
            .create_network(&app.network_name())
            .await?;

        let container_name =
            self.container_name(app, service, deployment, replica_index);
        let _ = self.docker_manager.stop_container(&container_name).await;
        let _ = self.docker_manager.remove_container(&container_name).await;

        if service_support::should_pull_service_image(service, image) {
            let credentials =
                self.resolve_service_registry_auth(app.owner_id, service)?;
            self.image_manager
                .pull_image_with_credentials(image, credentials.as_ref())
                .await?;
        }

        let config = DockerContainerConfig {
            id: container_name.clone(),
            image: image.to_string(),
            env_vars: self.build_env_vars(service, replica_index, app),
            port: service.port,
            additional_ports: service.additional_ports.clone(),
            port_mappings: service_support::service_port_mappings(
                service,
                replica_index,
            ),
            command: service.command.clone(),
            entrypoint: service.entrypoint.clone(),
            working_dir: service.working_dir.clone(),
            memory_limit: service.memory_limit,
            cpu_limit: service.cpu_limit,
            pids_limit: service.pids_limit,
            legacy_no_default_limits: service.legacy_no_default_limits,
            network: Some(DockerNetworkAttachment {
                name: app.network_name(),
                aliases: self
                    .service_network_aliases(&service.name, replica_index),
            }),
            mounts: self.build_service_mounts(app.id, service)?,
            additional_networks: Vec::new(),
            health_check: self.build_health_check(service),
            restart_policy: self.restart_policy(service.restart_policy),
        };

        self.docker_manager.create_container(config).await?;

        if service.health_check.is_some()
            && !self
                .docker_manager
                .wait_for_healthy(&container_name, 60)
                .await?
        {
            let _ = self.docker_manager.stop_container(&container_name).await;
            let _ = self.docker_manager.remove_container(&container_name).await;
            return Err(anyhow::anyhow!(
                "service {} replica {} failed health check",
                service.name,
                replica_index
            ));
        }

        Ok(container_name)
    }

    pub async fn stop_service_replica(
        &self,
        container_name: &str,
    ) -> anyhow::Result<()> {
        self.docker_manager.stop_container(container_name).await?;
        self.docker_manager.remove_container(container_name).await?;
        Ok(())
    }

    pub async fn get_service_logs(
        &self,
        container_name: &str,
        tail: usize,
    ) -> anyhow::Result<String> {
        self.docker_manager
            .get_logs(container_name, tail)
            .await
            .map_err(Into::into)
    }

    pub async fn list_cron_job_containers(
        &self,
        app: &App,
        service: &ContainerService,
    ) -> anyhow::Result<Vec<String>> {
        let prefix = self.cron_container_prefix(app, service);
        let containers = self.docker_manager.list_containers().await?;

        Ok(containers
            .into_iter()
            .filter(|container| container.id.starts_with(&prefix))
            .map(|container| container.id)
            .collect())
    }

    fn build_env_vars(
        &self,
        service: &ContainerService,
        replica_index: u32,
        app: &App,
    ) -> HashMap<String, String> {
        let mut env_vars = HashMap::new();
        for env_var in &app.env_vars {
            env_vars.insert(env_var.key.clone(), env_var.value.clone());
        }
        env_vars.insert("SERVICE_NAME".to_string(), service.name.clone());
        env_vars.insert("REPLICA_INDEX".to_string(), replica_index.to_string());
        if service.port > 0 {
            env_vars.insert("PORT".to_string(), service.port.to_string());
        }
        for env_var in &service.env_vars {
            env_vars.insert(env_var.key.clone(), env_var.value.clone());
        }
        env_vars
    }

    fn build_health_check(
        &self,
        service: &ContainerService,
    ) -> Option<HealthCheckCommand> {
        let health_check = service.health_check.as_ref()?;
        if service.port == 0 {
            return None;
        }

        Some(HealthCheckCommand {
            cmd: vec![
                "curl".to_string(),
                "-f".to_string(),
                format!(
                    "http://localhost:{}{}",
                    service.port, health_check.path
                ),
            ],
            interval_secs: health_check.interval_secs,
            timeout_secs: health_check.timeout_secs,
            retries: health_check.retries,
        })
    }

    fn restart_policy(&self, restart_policy: RestartPolicy) -> String {
        match restart_policy {
            RestartPolicy::Never => "no".to_string(),
            RestartPolicy::Always => "always".to_string(),
            RestartPolicy::OnFailure => "on-failure".to_string(),
            RestartPolicy::UnlessStopped => "unless-stopped".to_string(),
        }
    }

    fn build_service_mounts(
        &self,
        app_id: Uuid,
        service: &ContainerService,
    ) -> anyhow::Result<Vec<DockerBindMount>> {
        service_support::build_service_mounts(&self.work_dir, app_id, service)
    }

    fn resolve_service_registry_auth(
        &self,
        owner_id: Uuid,
        service: &ContainerService,
    ) -> anyhow::Result<Option<RegistryCredentials>> {
        service_support::resolve_registry_credentials(
            self.db.as_ref(),
            owner_id,
            service,
            &service.image,
            self.encryption_secret.as_deref(),
        )
    }

    fn container_name(
        &self,
        app: &App,
        service: &ContainerService,
        deployment: &Deployment,
        replica_index: u32,
    ) -> String {
        format!(
            "containr-{}-{}-{}-{}",
            app.id,
            service.name,
            replica_index,
            self.short_id(&deployment.id.to_string())
        )
    }

    fn service_network_aliases(
        &self,
        service_name: &str,
        replica_index: u32,
    ) -> Vec<String> {
        vec![
            service_name.to_string(),
            format!("{}-{}", service_name, replica_index),
        ]
    }

    fn cron_container_prefix(
        &self,
        app: &App,
        service: &ContainerService,
    ) -> String {
        format!(
            "containr-cron-{}-{}-",
            self.short_id(&app.id.to_string()),
            self.truncate_name(&self.sanitize_name(&service.name), 12)
        )
    }

    fn sanitize_name(&self, value: &str) -> String {
        let sanitized = value
            .chars()
            .map(|ch| {
                if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' {
                    ch
                } else {
                    '-'
                }
            })
            .collect::<String>();

        if sanitized.is_empty() {
            "job".to_string()
        } else {
            sanitized
        }
    }

    fn truncate_name(&self, value: &str, max_len: usize) -> String {
        if value.len() <= max_len {
            return value.to_string();
        }

        value.chars().take(max_len).collect()
    }

    fn short_id(&self, value: &str) -> String {
        value
            .split('-')
            .next()
            .map(ToOwned::to_owned)
            .unwrap_or_else(|| "0".to_string())
    }
}
