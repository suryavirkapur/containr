//! deployment worker
//!
//! processes deployment jobs from the queue, cloning repos,
//! building images, and starting containers.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use base64::Engine;
use tokio::sync::mpsc;
use tracing::{error, info, warn};
use uuid::Uuid;

use crate::docker::{
    DockerBindMount, DockerContainerConfig, DockerContainerManager,
    DockerNetworkAttachment,
};
use crate::image::{ImageBuildConfig, ImageManager};
use crate::route_updates::ProxyRouteUpdate;
use crate::service_support;
use containr_common::models::{
    ContainerService, Deployment, DeploymentSource, DeploymentStatus,
    RolloutStrategy,
};
use containr_common::Database;

/// directory under the work dir holding uploaded/dockerfile sources
pub const UPLOADS_DIR_NAME: &str = "uploads";

/// set while containr installs an update. the worker holds queued jobs
/// instead of starting them; they stay pending in the database and the
/// restarted process replays them.
static DEPLOYMENTS_PAUSED: AtomicBool = AtomicBool::new(false);
/// whether the worker is processing a job right now
static DEPLOYMENT_RUNNING: AtomicBool = AtomicBool::new(false);
const PAUSE_POLL: std::time::Duration = std::time::Duration::from_millis(500);

/// stops the worker from starting new deployments
pub fn pause_deployments() {
    DEPLOYMENTS_PAUSED.store(true, Ordering::SeqCst);
}

/// lets the worker start deployments again
pub fn resume_deployments() {
    DEPLOYMENTS_PAUSED.store(false, Ordering::SeqCst);
}

/// whether a deployment is being processed. after `pause_deployments`,
/// false means none will start until `resume_deployments`.
pub fn deployment_running() -> bool {
    DEPLOYMENT_RUNNING.load(Ordering::SeqCst)
}

/// blocks until deployments aren't paused, then marks one as running. the
/// flag is set before re-checking the pause so a pauser that sees
/// `deployment_running() == false` can't race a job that's starting.
async fn begin_deployment() {
    loop {
        DEPLOYMENT_RUNNING.store(true, Ordering::SeqCst);
        if !DEPLOYMENTS_PAUSED.load(Ordering::SeqCst) {
            return;
        }
        DEPLOYMENT_RUNNING.store(false, Ordering::SeqCst);
        tokio::time::sleep(PAUSE_POLL).await;
    }
}

// use shared type from common
use containr_common::models::DeploymentJob;

/// deployment worker processes jobs from the queue
pub struct DeploymentWorker {
    db: Database,
    docker_manager: DockerContainerManager,
    image_manager: ImageManager,
    work_dir: PathBuf,
    encryption_secret: Option<String>,
    stub_mode: bool,
    proxy_updates: Option<mpsc::Sender<ProxyRouteUpdate>>,
}

impl DeploymentWorker {
    /// creates a new deployment worker using Docker for containers
    pub async fn new(
        db: Database,
        work_dir: PathBuf,
        encryption_secret: Option<String>,
        proxy_updates: Option<mpsc::Sender<ProxyRouteUpdate>>,
    ) -> anyhow::Result<Self> {
        // Use Docker for container management
        let docker_manager = DockerContainerManager::new();
        let image_manager = ImageManager::new_headless(); // Uses docker/buildah CLI

        let stub_mode = docker_manager.is_stub();

        if stub_mode {
            warn!("docker not available - running in stub mode");
        } else {
            info!("deployment worker using Docker runtime");
        }

        // ensure work directory exists
        std::fs::create_dir_all(&work_dir)?;

        Ok(Self {
            db,
            docker_manager,
            image_manager,
            work_dir,
            encryption_secret,
            stub_mode,
            proxy_updates,
        })
    }

    /// creates a worker in stub mode (for development without docker)
    pub fn new_stub(
        db: Database,
        work_dir: PathBuf,
        encryption_secret: Option<String>,
        proxy_updates: Option<mpsc::Sender<ProxyRouteUpdate>>,
    ) -> anyhow::Result<Self> {
        warn!("deployment worker starting in stub mode");

        // ensure work directory exists
        std::fs::create_dir_all(&work_dir)?;

        Ok(Self {
            db,
            docker_manager: DockerContainerManager::new_stub(),
            image_manager: ImageManager::new_stub(),
            work_dir,
            encryption_secret,
            stub_mode: true,
            proxy_updates,
        })
    }

    /// returns true if running in stub mode
    pub fn is_stub(&self) -> bool {
        self.stub_mode
    }

    /// runs the worker, processing jobs from the channel
    pub async fn run(self, mut rx: mpsc::Receiver<DeploymentJob>) {
        info!(stub_mode = %self.stub_mode, "deployment worker started");

        while let Some(job) = rx.recv().await {
            begin_deployment().await;
            info!(
                app_id = %job.app_id,
                deployment_id = %job.deployment_id,
                commit = %job.commit_sha,
                "processing deployment job"
            );

            let result = self.process_job(&job).await;
            self.cleanup_uploaded_source(&job).await;
            DEPLOYMENT_RUNNING.store(false, Ordering::SeqCst);

            if let Err(e) = result {
                error!(
                    app_id = %job.app_id,
                    error = %e,
                    "deployment failed"
                );

                // update deployment status to failed
                if let Ok(Some(mut deployment)) =
                    self.db.get_deployment(job.deployment_id)
                {
                    if deployment.status == DeploymentStatus::Stopped {
                        info!(
                            app_id = %job.app_id,
                            deployment_id = %job.deployment_id,
                            "deployment already superseded; skipping failure mark"
                        );
                        continue;
                    }
                    deployment.status = DeploymentStatus::Failed;
                    deployment.finished_at = Some(chrono::Utc::now());
                    let _ = self.db.append_deployment_log(
                        deployment.id,
                        &format!("error: {}", e),
                    );
                    let _ = self.db.save_deployment(&deployment);
                }
            }
        }

        info!("deployment worker stopped");
    }

    /// processes a single deployment job
    async fn process_job(&self, job: &DeploymentJob) -> anyhow::Result<()> {
        // get the deployment referenced by this job
        let deployment = self
            .db
            .get_deployment(job.deployment_id)?
            .ok_or_else(|| anyhow::anyhow!("deployment not found"))?;

        if deployment.app_id != job.app_id {
            return Err(anyhow::anyhow!("deployment app mismatch"));
        }
        if !self.should_continue_deployment(
            deployment.id,
            "deployment skipped: superseded before execution",
        )? {
            return Ok(());
        }

        // get the current app config
        let current_app = self
            .db
            .get_app(job.app_id)?
            .ok_or_else(|| anyhow::anyhow!("app not found"))?;

        let rollback_source = if let Some(source_deployment_id) =
            job.rollback_from_deployment_id
        {
            let source =
                self.db.get_deployment(source_deployment_id)?.ok_or_else(
                    || anyhow::anyhow!("rollback source deployment not found"),
                )?;

            if source.app_id != job.app_id {
                return Err(anyhow::anyhow!(
                    "rollback source does not belong to app"
                ));
            }

            Some(source)
        } else {
            None
        };
        let effective_app = self.resolve_deployment_app(
            &current_app,
            &deployment,
            rollback_source.as_ref(),
        );

        let service_images = if let Some(source) = rollback_source.as_ref() {
            let _ = self.db.append_deployment_log(
                deployment.id,
                &format!(
                    "rollback: using service snapshot from deployment {}",
                    source.id
                ),
            );
            self.resolve_rollback_service_images(&effective_app, source)?
        } else {
            let repo_path = match &job.source {
                DeploymentSource::None => None,
                _ => {
                    self.update_status(&deployment, DeploymentStatus::Cloning)?;
                    Some(self.clone_repo(job).await?)
                }
            };
            if !self.should_continue_deployment(
                deployment.id,
                "deployment skipped: superseded after source checkout",
            )? {
                if let Some(repo_path) = repo_path {
                    let _ = tokio::fs::remove_dir_all(repo_path).await;
                }
                return Ok(());
            }

            self.update_status(&deployment, DeploymentStatus::Building)?;
            let service_images = self
                .build_service_images(
                    &effective_app,
                    &deployment,
                    repo_path.as_deref(),
                    &job.commit_sha,
                    job.local_build_service_id,
                )
                .await?;

            if let Some(repo_path) = repo_path {
                let _ = tokio::fs::remove_dir_all(&repo_path).await;
            }
            if !self.should_continue_deployment(
                deployment.id,
                "deployment skipped: superseded after image build",
            )? {
                return Ok(());
            }
            service_images
        };

        // update status to starting
        self.update_status(&deployment, DeploymentStatus::Starting)?;
        if !self.should_continue_deployment(
            deployment.id,
            "deployment skipped: superseded before rollout",
        )? {
            return Ok(());
        }

        // prepare shared env vars (all services inherit these)
        let mut env_vars = HashMap::new();
        for env in &effective_app.env_vars {
            env_vars.insert(env.key.clone(), env.value.clone());
        }

        // create network for this app
        let network_name = effective_app.network_name();
        self.docker_manager.create_network(&network_name).await?;

        self.deploy_services(
            &effective_app,
            &deployment,
            &network_name,
            &service_images,
            &env_vars,
            job.rollout_strategy,
            rollback_source.is_some(),
        )
        .await?;

        info!(
            app_id = %job.app_id,
            deployment_id = %deployment.id,
            "deployment completed successfully"
        );

        Ok(())
    }

    /// deploys multi-container services with dependency ordering
    #[allow(clippy::too_many_arguments)]
    async fn deploy_services(
        &self,
        app: &containr_common::models::App,
        deployment: &Deployment,
        network_name: &str,
        service_images: &HashMap<Uuid, String>,
        shared_env_vars: &HashMap<String, String>,
        rollout_strategy: RolloutStrategy,
        restore_app_config: bool,
    ) -> anyhow::Result<()> {
        // topological sort services by dependencies
        let sorted_services = self.topological_sort_services(&app.services)?;
        let previous_running =
            self.get_previous_running_deployments(app.id, deployment.id)?;
        let mut old_containers: HashMap<(uuid::Uuid, u32), String> =
            HashMap::new();
        let mut all_old_containers: HashSet<String> = HashSet::new();
        for previous in &previous_running {
            for service_deployment in &previous.service_deployments {
                if let Some(container_id) =
                    service_deployment.container_id.clone()
                {
                    all_old_containers.insert(container_id.clone());
                    old_containers
                        .entry((
                            service_deployment.service_id,
                            service_deployment.replica_index,
                        ))
                        .or_insert(container_id);
                }
            }
        }

        let mut service_deployments = Vec::new();
        let mut new_container_ids = HashSet::new();
        let rollout = self
            .rollout_services(
                app,
                deployment,
                network_name,
                &sorted_services,
                service_images,
                shared_env_vars,
                rollout_strategy,
                &old_containers,
                &mut service_deployments,
                &mut new_container_ids,
            )
            .await;

        if let Err(error) = rollout {
            // don't leak containers created by this failed deployment
            for container_id in &new_container_ids {
                let _ =
                    self.docker_manager.remove_container(container_id).await;
            }
            let finished_at = chrono::Utc::now();
            for sd in &mut service_deployments {
                sd.status = DeploymentStatus::Failed;
                sd.finished_at = Some(finished_at);
                let _ = self.db.save_service_deployment(sd);
            }
            return Err(error);
        }

        if restore_app_config {
            // rollback restores the snapshot's service spec. recreate it
            // before saving service deployments so deleted services exist.
            self.restore_app_services(app)?;
        }

        // services may have been deleted while this deployment was running
        let existing_services = self
            .db
            .list_services_by_app(app.id)?
            .into_iter()
            .map(|service| service.id)
            .collect::<HashSet<_>>();
        service_deployments.retain(|sd| {
            let exists = existing_services.contains(&sd.service_id);
            if !exists {
                warn!(
                    deployment_id = %deployment.id,
                    service_id = %sd.service_id,
                    "service no longer exists; skipping service deployment record"
                );
            }
            exists
        });

        // update main deployment
        let mut updated_deployment = deployment.clone();
        updated_deployment.status =
            containr_common::models::DeploymentStatus::Running;
        updated_deployment.service_deployments = service_deployments;
        updated_deployment.image_id =
            self.primary_deployment_image_id(service_images);
        // record the spec that actually ran so routing and later rollbacks
        // see it (rollbacks deploy the source snapshot, not the queued one)
        updated_deployment.app_snapshot = Some(app.clone());
        updated_deployment.started_at = Some(chrono::Utc::now());
        updated_deployment.finished_at = Some(chrono::Utc::now());
        self.db.save_deployment(&updated_deployment)?;
        self.send_proxy_refresh(app.id).await;

        // remove every old container not part of the new rollout. this also
        // covers scaled-down replicas and removed services for stop-first.
        for old in &all_old_containers {
            if !new_container_ids.contains(old) {
                let _ = self.docker_manager.stop_container(old).await;
                let _ = self.docker_manager.remove_container(old).await;
            }
        }

        for previous in &previous_running {
            self.mark_deployment_stopped(previous)?;
        }

        Ok(())
    }

    /// creates containers for every service replica. created container names
    /// are pushed to `new_container_ids` before creation so callers can
    /// clean them up on failure.
    #[allow(clippy::too_many_arguments)]
    async fn rollout_services(
        &self,
        app: &containr_common::models::App,
        deployment: &Deployment,
        network_name: &str,
        sorted_services: &[ContainerService],
        service_images: &HashMap<Uuid, String>,
        shared_env_vars: &HashMap<String, String>,
        rollout_strategy: RolloutStrategy,
        old_containers: &HashMap<(Uuid, u32), String>,
        service_deployments: &mut Vec<
            containr_common::models::ServiceDeployment,
        >,
        new_container_ids: &mut HashSet<String>,
    ) -> anyhow::Result<()> {
        use containr_common::models::{RestartPolicy, ServiceDeployment};

        let short_id = short_deployment_id(deployment.id);

        for service in sorted_services {
            info!(
                service = %service.name,
                replicas = %service.replicas,
                "deploying service"
            );

            let service_image =
                service_images.get(&service.id).cloned().ok_or_else(|| {
                    anyhow::anyhow!(
                        "missing image for service {}",
                        service.name
                    )
                })?;

            if service.is_cron_job() {
                let _ = self.db.append_deployment_log(
                    deployment.id,
                    &format!(
                        "registered cron job {} on schedule {}",
                        service.name,
                        service.schedule.clone().unwrap_or_default()
                    ),
                );

                let mut sd =
                    ServiceDeployment::new(service.id, deployment.id, 0);
                sd.image_id = Some(service_image);
                sd.status = containr_common::models::DeploymentStatus::Stopped;
                self.save_service_deployment_best_effort(&sd);
                service_deployments.push(sd);
                continue;
            }

            // deploy each replica
            for replica_idx in 0..service.replicas {
                let container_id = format!(
                    "containr-{}-{}-{}-{}",
                    app.id, service.name, replica_idx, short_id
                );
                let old_container =
                    old_containers.get(&(service.id, replica_idx)).cloned();
                // published host ports can't be bound twice, so replicas
                // owning host ports are always replaced stop-first
                let binds_host_ports = !service_support::service_port_mappings(
                    service,
                    replica_idx,
                )
                .is_empty();
                if matches!(rollout_strategy, RolloutStrategy::StopFirst)
                    || binds_host_ports
                {
                    if let Some(old) = old_container.as_deref() {
                        let _ = self.docker_manager.stop_container(old).await;
                        let _ = self.docker_manager.remove_container(old).await;
                    }
                }

                // merge shared env vars with service-specific PORT
                let mut env_vars = shared_env_vars.clone();
                env_vars
                    .insert("SERVICE_NAME".to_string(), service.name.clone());
                env_vars.insert(
                    "REPLICA_INDEX".to_string(),
                    replica_idx.to_string(),
                );
                if service.port > 0 {
                    env_vars
                        .insert("PORT".to_string(), service.port.to_string());
                }
                for env_var in &service.env_vars {
                    env_vars.insert(env_var.key.clone(), env_var.value.clone());
                }

                // convert health check if configured
                let health_check =
                    service.health_check.as_ref().and_then(|hc| {
                        if service.port == 0 {
                            return None;
                        }

                        Some(crate::docker::HealthCheckCommand {
                            cmd: vec![
                                "curl".to_string(),
                                "-f".to_string(),
                                format!(
                                    "http://localhost:{}{}",
                                    service.port, hc.path
                                ),
                            ],
                            interval_secs: hc.interval_secs,
                            timeout_secs: hc.timeout_secs,
                            retries: hc.retries,
                        })
                    });

                // convert restart policy
                let restart_policy = match service.restart_policy {
                    RestartPolicy::Never => "no".to_string(),
                    RestartPolicy::Always => "always".to_string(),
                    RestartPolicy::OnFailure => "on-failure".to_string(),
                    RestartPolicy::UnlessStopped => {
                        "unless-stopped".to_string()
                    }
                };

                if service_support::should_pull_service_image(
                    service,
                    &service_image,
                ) {
                    let registry_credentials =
                        service_support::resolve_registry_credentials(
                            Some(&self.db),
                            app.owner_id,
                            service,
                            &service_image,
                            self.encryption_secret.as_deref(),
                        )?;
                    let _ = self.db.append_deployment_log(
                        deployment.id,
                        &format!("pulling service image {}", service_image),
                    );
                    self.image_manager
                        .pull_image_with_credentials(
                            &service_image,
                            registry_credentials.as_ref(),
                        )
                        .await?;
                }

                let config = DockerContainerConfig {
                    id: container_id.clone(),
                    image: service_image.clone(),
                    env_vars,
                    port: service.port,
                    additional_ports: service.additional_ports.clone(),
                    port_mappings: service_support::service_port_mappings(
                        service,
                        replica_idx,
                    ),
                    command: service.command.clone(),
                    entrypoint: service.entrypoint.clone(),
                    working_dir: service.working_dir.clone(),
                    memory_limit: service.memory_limit,
                    cpu_limit: service.cpu_limit,
                    pids_limit: service.pids_limit,
                    legacy_no_default_limits: service.legacy_no_default_limits,
                    network: Some(DockerNetworkAttachment {
                        name: network_name.to_string(),
                        aliases: self.service_network_aliases(
                            &service.name,
                            replica_idx,
                        ),
                    }),
                    mounts: self.build_service_mounts(app.id, service)?,
                    additional_networks: Vec::new(),
                    health_check,
                    restart_policy,
                };

                // track before create: a failed start leaves a container
                new_container_ids.insert(container_id.clone());
                let container_info =
                    self.docker_manager.create_container(config).await?;

                // wait for dependencies to be healthy before continuing
                if service.health_check.is_some()
                    && !self
                        .docker_manager
                        .wait_for_healthy(&container_id, 60)
                        .await?
                {
                    return Err(anyhow::anyhow!(
                        "service {} replica {} failed health check",
                        service.name,
                        replica_idx
                    ));
                }

                // create service deployment record
                let mut sd = ServiceDeployment::new(
                    service.id,
                    deployment.id,
                    replica_idx,
                );
                sd.container_id = Some(container_info.id);
                sd.image_id = Some(service_image.clone());
                sd.status = containr_common::models::DeploymentStatus::Running;
                sd.started_at = Some(chrono::Utc::now());

                self.save_service_deployment_best_effort(&sd);
                service_deployments.push(sd);
            }
        }

        Ok(())
    }

    /// saves a service deployment record without failing the rollout. the
    /// final save_deployment persists the full set again.
    fn save_service_deployment_best_effort(
        &self,
        sd: &containr_common::models::ServiceDeployment,
    ) {
        if let Err(error) = self.db.save_service_deployment(sd) {
            warn!(
                deployment_id = %sd.deployment_id,
                service_id = %sd.service_id,
                error = %error,
                "failed to save service deployment record"
            );
        }
    }

    /// persists the rolled-back service spec onto the current app row. other
    /// app-level settings (name, domains, webhook token, ...) are left as
    /// currently configured.
    fn restore_app_services(
        &self,
        snapshot: &containr_common::models::App,
    ) -> anyhow::Result<()> {
        let Some(mut current) = self.db.get_app(snapshot.id)? else {
            return Err(anyhow::anyhow!("app not found"));
        };
        current.services = snapshot.services.clone();
        current.env_vars = snapshot.env_vars.clone();
        current.updated_at = chrono::Utc::now();
        self.db.save_app(&current)?;
        Ok(())
    }

    async fn build_service_images(
        &self,
        app: &containr_common::models::App,
        deployment: &Deployment,
        repo_path: Option<&Path>,
        commit_sha: &str,
        local_build_service_id: Option<Uuid>,
    ) -> anyhow::Result<HashMap<Uuid, String>> {
        let commit_prefix = commit_tag_prefix(commit_sha);
        let short_id = short_deployment_id(deployment.id);
        let mut service_images = HashMap::new();
        let mut built_by_key: HashMap<String, String> = HashMap::new();

        if let Some(target_id) = local_build_service_id {
            if !app.services.iter().any(|service| service.id == target_id) {
                return Err(anyhow::anyhow!(
                    "target service {} is not part of the app",
                    target_id
                ));
            }
        }

        for service in &app.services {
            let is_local_target = local_build_service_id == Some(service.id);
            if local_build_service_id.is_some() && !is_local_target {
                // only the target service is built; siblings keep their
                // configured or previously built image
                let image = if service.image.is_empty() {
                    self.previous_service_image(app.id, deployment.id, service)?
                } else {
                    service.image.clone()
                };
                service_images.insert(service.id, image);
                continue;
            }
            if !is_local_target && !service.image.is_empty() {
                service_images.insert(service.id, service.image.clone());
                continue;
            }

            let repo_path = repo_path.ok_or_else(|| {
                anyhow::anyhow!(
                    "service {} requires source checkout but no source was provided",
                    service.name
                )
            })?;
            let build_config = if is_local_target {
                self.resolve_local_build_config(repo_path, service)?
            } else {
                self.resolve_service_build_config(repo_path, service)?
            };
            let build_key =
                self.service_build_cache_key(service, &build_config);
            if let Some(existing_image) = built_by_key.get(&build_key) {
                service_images.insert(service.id, existing_image.clone());
                continue;
            }

            // include the deployment id so repeated deploys of the same
            // commit (or "manual") don't overwrite tags used by rollbacks
            let mut tag = format!(
                "{}-{}-{}",
                commit_prefix,
                short_id,
                self.sanitize_image_suffix(&service.name)
            );
            tag.truncate(128);
            let image_name = format!("containr/{}:{}", app.id, tag);
            let _ = self.db.append_deployment_log(
                deployment.id,
                &format!("building image for service {}", service.name),
            );
            self.image_manager
                .build_image_config_with_logs(
                    &image_name,
                    &build_config,
                    |line| {
                        let _ =
                            self.db.append_deployment_log(deployment.id, line);
                    },
                )
                .await?;

            built_by_key.insert(build_key, image_name.clone());
            service_images.insert(service.id, image_name);
        }

        Ok(service_images)
    }

    fn resolve_service_build_config(
        &self,
        repo_path: &Path,
        service: &ContainerService,
    ) -> anyhow::Result<ImageBuildConfig> {
        let context_rel = service.build_context.as_deref().unwrap_or(".");
        let context_path = repo_path.join(context_rel);
        if !context_path.exists() {
            return Err(anyhow::anyhow!(
                "build context {} does not exist for service {}",
                context_rel,
                service.name
            ));
        }
        if !context_path.is_dir() {
            return Err(anyhow::anyhow!(
                "build context {} is not a directory for service {}",
                context_rel,
                service.name
            ));
        }
        // resolve `..` and symlinks so the context can't escape the checkout
        let repo_root = std::fs::canonicalize(repo_path)?;
        let context_path = std::fs::canonicalize(&context_path)?;
        if !context_path.starts_with(&repo_root) {
            return Err(anyhow::anyhow!(
                "build context {} escapes the repository for service {}",
                context_rel,
                service.name
            ));
        }

        let dockerfile = match service.dockerfile_path.as_deref() {
            Some(path) => {
                Some(self.resolve_context_dockerfile_path(context_rel, path)?)
            }
            None => None,
        };
        if let Some(ref dockerfile) = dockerfile {
            let dockerfile_path = context_path.join(dockerfile);
            if !dockerfile_path.exists() {
                return Err(anyhow::anyhow!(
                    "dockerfile {} does not exist for service {}",
                    dockerfile,
                    service.name
                ));
            }
        }

        let (build_args, unsupported_secret_args) =
            Self::split_image_build_args(&service.build_args);

        Ok(ImageBuildConfig {
            context_path: context_path.to_string_lossy().to_string(),
            dockerfile,
            target: service.build_target.clone(),
            network: service.build_network,
            build_args,
            unsupported_secret_args,
        })
    }

    /// splits build args into ordinary args and secret names. docker's
    /// classic build api stores build-args in image history, so secret
    /// values are withheld unless buildkit secret support is available.
    fn split_image_build_args(
        args: &[containr_common::models::BuildArg],
    ) -> (std::collections::HashMap<String, String>, Vec<String>) {
        let mut ordinary = std::collections::HashMap::new();
        let mut secret_names = Vec::new();
        for arg in args {
            if arg.secret {
                secret_names.push(arg.key.clone());
            } else {
                ordinary.insert(arg.key.clone(), arg.value.clone());
            }
        }
        (ordinary, secret_names)
    }

    /// build config for uploaded sources: the source root is the context
    /// and the dockerfile is `Dockerfile` unless the service's
    /// dockerfile_path exists in the source
    fn resolve_local_build_config(
        &self,
        source_root: &Path,
        service: &ContainerService,
    ) -> anyhow::Result<ImageBuildConfig> {
        let context_path = std::fs::canonicalize(source_root)?;
        let configured = service
            .dockerfile_path
            .as_deref()
            .map(str::trim)
            .filter(|path| !path.is_empty())
            .filter(|path| {
                let candidate = Path::new(path);
                !candidate.is_absolute()
                    && candidate.components().all(|component| {
                        matches!(
                            component,
                            std::path::Component::Normal(_)
                                | std::path::Component::CurDir
                        )
                    })
                    && context_path.join(candidate).is_file()
            })
            .map(ToOwned::to_owned);
        let dockerfile = match configured {
            Some(path) => path,
            None => {
                if !context_path.join("Dockerfile").is_file() {
                    return Err(anyhow::anyhow!(
                        "uploaded source for service {} has no Dockerfile",
                        service.name
                    ));
                }
                "Dockerfile".to_string()
            }
        };

        Ok(ImageBuildConfig {
            context_path: context_path.to_string_lossy().to_string(),
            dockerfile: Some(dockerfile),
            target: service.build_target.clone(),
            network: service.build_network,
            build_args: Self::split_image_build_args(&service.build_args).0,
            unsupported_secret_args: Self::split_image_build_args(
                &service.build_args,
            )
            .1,
        })
    }

    /// latest image previously deployed for a source-built service
    fn previous_service_image(
        &self,
        app_id: Uuid,
        current_deployment_id: Uuid,
        service: &ContainerService,
    ) -> anyhow::Result<String> {
        let mut deployments = self
            .db
            .list_deployments_by_app(app_id)?
            .into_iter()
            .filter(|deployment| deployment.id != current_deployment_id)
            .collect::<Vec<_>>();
        deployments.sort_by(|left, right| {
            let left_running = left.status == DeploymentStatus::Running;
            let right_running = right.status == DeploymentStatus::Running;
            right_running
                .cmp(&left_running)
                .then_with(|| right.created_at.cmp(&left.created_at))
        });

        deployments
            .iter()
            .flat_map(|deployment| deployment.service_deployments.iter())
            .find(|sd| sd.service_id == service.id && sd.image_id.is_some())
            .and_then(|sd| sd.image_id.clone())
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "service {} has no previously built image; deploy it \
                     from source first",
                    service.name
                )
            })
    }

    /// removes an uploaded source directory once its job is done
    async fn cleanup_uploaded_source(&self, job: &DeploymentJob) {
        let DeploymentSource::LocalPath { path } = &job.source else {
            return;
        };
        if is_uploaded_source(&self.work_dir, Path::new(path)) {
            if let Err(error) = tokio::fs::remove_dir_all(path).await {
                if error.kind() != std::io::ErrorKind::NotFound {
                    warn!(
                        path = %path,
                        error = %error,
                        "failed to remove uploaded source"
                    );
                }
            }
        }
    }

    fn resolve_context_dockerfile_path(
        &self,
        context_rel: &str,
        dockerfile_path: &str,
    ) -> anyhow::Result<String> {
        let dockerfile = Path::new(dockerfile_path);
        if context_rel == "." {
            return Ok(dockerfile_path.to_string());
        }

        let context_path = Path::new(context_rel);
        if let Ok(stripped) = dockerfile.strip_prefix(context_path) {
            return Ok(stripped.to_string_lossy().to_string());
        }

        if dockerfile.is_absolute() {
            return Err(anyhow::anyhow!("dockerfile path must be relative"));
        }

        Ok(dockerfile_path.to_string())
    }

    fn service_build_cache_key(
        &self,
        service: &ContainerService,
        build_config: &ImageBuildConfig,
    ) -> String {
        let mut build_args = service
            .build_args
            .iter()
            .map(|arg| format!("{}={}", arg.key, arg.value))
            .collect::<Vec<_>>();
        build_args.sort();

        format!(
            "{}|{}|{}|{}",
            build_config.context_path,
            build_config.dockerfile.clone().unwrap_or_default(),
            build_config.target.clone().unwrap_or_default(),
            build_args.join(";")
        )
    }

    fn sanitize_image_suffix(&self, value: &str) -> String {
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
            "service".to_string()
        } else {
            sanitized
        }
    }

    fn resolve_rollback_service_images(
        &self,
        app: &containr_common::models::App,
        source: &Deployment,
    ) -> anyhow::Result<HashMap<Uuid, String>> {
        let mut source_images = HashMap::new();
        for service_deployment in &source.service_deployments {
            if let Some(image_id) = &service_deployment.image_id {
                source_images
                    .entry(service_deployment.service_id)
                    .or_insert_with(|| image_id.clone());
            }
        }

        let mut service_images = HashMap::new();
        for service in &app.services {
            if let Some(image_id) = source_images.get(&service.id) {
                service_images.insert(service.id, image_id.clone());
                continue;
            }

            if !service.image.is_empty() {
                service_images.insert(service.id, service.image.clone());
                continue;
            }

            if let Some(image_id) = &source.image_id {
                service_images.insert(service.id, image_id.clone());
                continue;
            }

            return Err(anyhow::anyhow!(
                "rollback source missing image artifact for service {}",
                service.name
            ));
        }

        Ok(service_images)
    }

    fn resolve_deployment_app(
        &self,
        current_app: &containr_common::models::App,
        deployment: &Deployment,
        rollback_source: Option<&Deployment>,
    ) -> containr_common::models::App {
        rollback_source
            .and_then(|source| source.app_snapshot.clone())
            .or_else(|| deployment.app_snapshot.clone())
            .unwrap_or_else(|| current_app.clone())
    }

    fn primary_deployment_image_id(
        &self,
        service_images: &HashMap<Uuid, String>,
    ) -> Option<String> {
        let unique = service_images
            .values()
            .cloned()
            .collect::<HashSet<_>>()
            .into_iter()
            .collect::<Vec<_>>();

        if unique.len() == 1 {
            unique.into_iter().next()
        } else {
            None
        }
    }

    fn get_previous_running_deployments(
        &self,
        app_id: Uuid,
        current_deployment_id: Uuid,
    ) -> anyhow::Result<Vec<Deployment>> {
        let deployments = self.db.list_deployments_by_app(app_id)?;
        Ok(deployments
            .into_iter()
            .filter(|d| {
                d.id != current_deployment_id
                    && d.status == DeploymentStatus::Running
            })
            .collect())
    }

    fn mark_deployment_stopped(
        &self,
        deployment: &Deployment,
    ) -> anyhow::Result<()> {
        let finished_at = chrono::Utc::now();
        // reload: a rollback may have removed services (and cascaded their
        // service deployment rows) since this deployment was read
        let mut stopped = self
            .db
            .get_deployment(deployment.id)?
            .unwrap_or_else(|| deployment.clone());
        stopped.status = DeploymentStatus::Stopped;
        stopped.finished_at = Some(finished_at);

        for service_deployment in &mut stopped.service_deployments {
            service_deployment.status = DeploymentStatus::Stopped;
            if service_deployment.finished_at.is_none() {
                service_deployment.finished_at = Some(finished_at);
            }
        }

        self.db.save_deployment(&stopped)?;
        Ok(())
    }

    fn build_service_mounts(
        &self,
        app_id: Uuid,
        service: &containr_common::models::ContainerService,
    ) -> anyhow::Result<Vec<DockerBindMount>> {
        service_support::build_service_mounts(&self.work_dir, app_id, service)
    }

    #[cfg(test)]
    fn resolve_service_registry_auth(
        &self,
        service: &ContainerService,
    ) -> anyhow::Result<Option<crate::image::RegistryCredentials>> {
        service_support::resolve_registry_credentials(
            None,
            Uuid::nil(),
            service,
            &service.image,
            self.encryption_secret.as_deref(),
        )
    }

    /// topological sort services by dependencies
    fn topological_sort_services(
        &self,
        services: &[containr_common::models::ContainerService],
    ) -> anyhow::Result<Vec<containr_common::models::ContainerService>> {
        use std::collections::{HashSet, VecDeque};

        let name_to_service: HashMap<
            String,
            &containr_common::models::ContainerService,
        > = services.iter().map(|s| (s.name.clone(), s)).collect();

        let mut in_degree: HashMap<String, usize> = HashMap::new();
        let mut adj_list: HashMap<String, Vec<String>> = HashMap::new();

        // initialize
        for service in services {
            in_degree.insert(service.name.clone(), 0);
            adj_list.insert(service.name.clone(), Vec::new());
        }

        // build graph
        for service in services {
            for dep in &service.depends_on {
                // non-sibling names (e.g. managed databases) don't order
                // the rollout
                let Some(edges) = adj_list.get_mut(dep) else {
                    warn!(
                        service = %service.name,
                        dependency = %dep,
                        "ignoring unknown service dependency"
                    );
                    continue;
                };
                edges.push(service.name.clone());
                if let Some(degree) = in_degree.get_mut(&service.name) {
                    *degree += 1;
                }
            }
        }

        // kahn's algorithm
        let mut queue: VecDeque<String> = in_degree
            .iter()
            .filter(|(_, &degree)| degree == 0)
            .map(|(name, _)| name.clone())
            .collect();

        let mut sorted = Vec::new();
        let mut visited = HashSet::new();

        while let Some(name) = queue.pop_front() {
            if visited.contains(&name) {
                continue;
            }
            visited.insert(name.clone());

            if let Some(service) = name_to_service.get(&name) {
                sorted.push((*service).clone());
            }

            if let Some(neighbors) = adj_list.get(&name) {
                for neighbor in neighbors {
                    if let Some(degree) = in_degree.get_mut(neighbor) {
                        *degree -= 1;
                        if *degree == 0 {
                            queue.push_back(neighbor.clone());
                        }
                    }
                }
            }
        }

        if sorted.len() != services.len() {
            return Err(anyhow::anyhow!(
                "circular dependency detected in services"
            ));
        }

        Ok(sorted)
    }

    /// clones the git repository with the git cli
    async fn clone_repo(&self, job: &DeploymentJob) -> anyhow::Result<PathBuf> {
        let repo_path = self.work_dir.join(format!(
            "{}_{}_{}",
            job.app_id,
            commit_tag_prefix(&job.commit_sha),
            short_deployment_id(job.deployment_id)
        ));

        // remove if exists
        let _ = tokio::fs::remove_dir_all(&repo_path).await;

        let source = job.source.clone();
        // uploaded sources are already extracted plain directories, and
        // they are the only local paths a deployment may use
        if let DeploymentSource::LocalPath { path } = &source {
            let path = PathBuf::from(path);
            if is_uploaded_source(&self.work_dir, &path) {
                return Ok(path);
            }
            return Err(anyhow::anyhow!(
                "refusing to clone a local path outside the uploads dir"
            ));
        }
        let source_url = match &source {
            DeploymentSource::RemoteGit { url, .. } => url.clone(),
            DeploymentSource::LocalPath { .. } => unreachable!(),
            DeploymentSource::None => {
                return Err(anyhow::anyhow!(
                    "clone_repo called for deployment without source checkout"
                ));
            }
        };

        // revalidate before cloning: only https urls to public hosts may
        // reach git, so a stored url can't smuggle in file://, ssh or an
        // internal address
        let validated =
            containr_common::git_url::validate_git_source_url(&source_url)
                .map_err(|reason| {
                    anyhow::anyhow!("invalid repository url: {}", reason)
                })?;
        // a github token may only be attached when cloning from github
        let github_host = validated.is_github_host();
        let pinned =
            containr_common::git_url::resolve_and_pin_git_host(&validated)
                .await
                .map_err(|reason| {
                    anyhow::anyhow!(
                        "repository host failed egress policy: {}",
                        reason
                    )
                })?;
        let source_url = validated.url;

        info!(
            url = %source_url,
            branch = %job.branch,
            path = %repo_path.display(),
            "cloning repository"
        );

        // shallow clone with the system git, which brings its own tls
        let token = match &source {
            DeploymentSource::RemoteGit { token, .. } if github_host => {
                token.clone()
            }
            _ => None,
        };
        let git = Git::new(token, Some(pinned));
        let path = repo_path.to_string_lossy().to_string();
        git.run_transport(
            None,
            &[
                "clone",
                "--depth",
                "1",
                "--single-branch",
                "--branch",
                &job.branch,
                "--",
                &source_url,
                &path,
            ],
        )
        .await
        .map_err(|e| anyhow::anyhow!("git clone failed: {}", e))?;

        let commit_sha = job.commit_sha.trim().to_ascii_lowercase();
        if looks_like_commit_sha(&commit_sha) {
            if let Err(error) =
                checkout_commit(&git, &repo_path, &commit_sha).await
            {
                warn!(
                    commit = %commit_sha,
                    error = %error,
                    "could not check out requested commit; using branch tip"
                );
            }
        }

        Ok(repo_path)
    }

    /// updates deployment status
    fn update_status(
        &self,
        deployment: &Deployment,
        status: DeploymentStatus,
    ) -> anyhow::Result<()> {
        let mut updated = deployment.clone();
        updated.status = status;
        let _ = self.db.append_deployment_log(
            updated.id,
            &format!(
                "[{}] status: {:?}",
                chrono::Utc::now().format("%Y-%m-%d %H:%M:%S"),
                status
            ),
        );
        self.db.save_deployment(&updated)?;
        Ok(())
    }

    fn should_continue_deployment(
        &self,
        deployment_id: Uuid,
        message: &str,
    ) -> anyhow::Result<bool> {
        let Some(deployment) = self.db.get_deployment(deployment_id)? else {
            return Ok(false);
        };
        if deployment.status == DeploymentStatus::Stopped {
            let _ = self.db.append_deployment_log(deployment_id, message);
            return Ok(false);
        }
        Ok(true)
    }

    async fn send_proxy_refresh(&self, app_id: Uuid) {
        if let Some(sender) = &self.proxy_updates {
            let _ = sender.send(ProxyRouteUpdate::RefreshApp { app_id }).await;
        }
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
}

/// returns true when `path` is an uploaded source dir under the work dir
pub fn is_uploaded_source(work_dir: &Path, path: &Path) -> bool {
    let uploads = work_dir.join(UPLOADS_DIR_NAME);
    path.starts_with(&uploads)
        && path != uploads
        && path.components().all(|component| {
            !matches!(component, std::path::Component::ParentDir)
        })
}

/// first segment of the deployment uuid (8 hex chars)
fn short_deployment_id(deployment_id: Uuid) -> String {
    deployment_id.simple().to_string().chars().take(8).collect()
}

/// char-safe 8 char prefix of a commit reference limited to the docker tag
/// charset [A-Za-z0-9_.-] and not starting with '.' or '-'
fn commit_tag_prefix(commit_sha: &str) -> String {
    let prefix = commit_sha
        .chars()
        .filter(|ch| {
            ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '-')
        })
        .skip_while(|ch| matches!(ch, '.' | '-'))
        .take(8)
        .collect::<String>();
    if prefix.is_empty() {
        "source".to_string()
    } else {
        prefix
    }
}

fn looks_like_commit_sha(value: &str) -> bool {
    (7..=40).contains(&value.len())
        && value.chars().all(|ch| ch.is_ascii_hexdigit())
}

/// runs the system `git`. an access token is passed as an http header
/// through `GIT_CONFIG_*` env vars, so it never shows up in the process
/// list or the cloned repo's remote url.
struct Git {
    token: Option<String>,
    pinned: Option<containr_common::git_url::PinnedGitHost>,
}

impl Git {
    fn new(
        token: Option<String>,
        pinned: Option<containr_common::git_url::PinnedGitHost>,
    ) -> Self {
        Self { token, pinned }
    }

    async fn run(
        &self,
        dir: Option<&Path>,
        args: &[&str],
    ) -> anyhow::Result<String> {
        self.run_inner(dir, args, false).await
    }

    /// like `run`, but for commands that contact a remote (clone, fetch).
    /// restricts git to the https transport and tells git not to apply
    /// user-controlled protocol decisions — clone urls are validated to
    /// be https, this is defense in depth.
    async fn run_transport(
        &self,
        dir: Option<&Path>,
        args: &[&str],
    ) -> anyhow::Result<String> {
        self.run_inner(dir, args, true).await
    }

    async fn run_inner(
        &self,
        dir: Option<&Path>,
        args: &[&str],
        transport: bool,
    ) -> anyhow::Result<String> {
        let mut command = tokio::process::Command::new("git");
        if transport {
            command
                .args([
                    "-c",
                    "protocol.allow=never",
                    "-c",
                    "protocol.https.allow=always",
                    "-c",
                    "core.hooksPath=/dev/null",
                    "-c",
                    "http.followRedirects=false",
                ])
                // urls are validated https; this keeps git from applying
                // user-controlled protocol decisions at all
                .env("GIT_PROTOCOL_FROM_USER", "0");
        }
        if transport {
            if let Some(pinned) = &self.pinned {
                command.arg("-c").arg(format!(
                    "http.curloptResolve={}",
                    pinned.curl_resolve_entry()
                ));
            }
        }
        if let Some(dir) = dir {
            command.arg("-C").arg(dir);
        }
        command
            .args(args)
            .env("GIT_TERMINAL_PROMPT", "0")
            .env("GIT_ASKPASS", "true")
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        if let Some(token) = &self.token {
            let credentials = base64::engine::general_purpose::STANDARD
                .encode(format!("x-access-token:{}", token));
            command
                .env("GIT_CONFIG_COUNT", "1")
                .env("GIT_CONFIG_KEY_0", "http.extraHeader")
                .env(
                    "GIT_CONFIG_VALUE_0",
                    format!("Authorization: Basic {}", credentials),
                );
        }

        let output = command.output().await.map_err(|error| {
            if error.kind() == std::io::ErrorKind::NotFound {
                anyhow::anyhow!(
                    "git is not installed on this server. install git to \
                     deploy from repositories"
                )
            } else {
                anyhow::anyhow!("failed to run git: {}", error)
            }
        })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(anyhow::anyhow!(
                "{}",
                stderr.trim().lines().last().unwrap_or("git failed")
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
    }
}

/// checks out `sha` if the cloned branch tip isn't already at it. full shas
/// missing from the shallow clone are fetched directly from origin.
async fn checkout_commit(
    git: &Git,
    repo: &Path,
    sha: &str,
) -> anyhow::Result<()> {
    let head = git.run(Some(repo), &["rev-parse", "HEAD"]).await?;
    if head.starts_with(sha) {
        return Ok(());
    }

    let commit = format!("{}^{{commit}}", sha);
    let target = match git
        .run(Some(repo), &["rev-parse", "--verify", "--quiet", &commit])
        .await
    {
        Ok(full) => full,
        Err(_) => {
            if sha.len() != 40 {
                return Err(anyhow::anyhow!(
                    "short sha not present in shallow clone"
                ));
            }
            git.run_transport(
                Some(repo),
                &["fetch", "--depth", "1", "origin", sha],
            )
            .await?;
            sha.to_string()
        }
    };

    git.run(Some(repo), &["checkout", "--force", "--detach", &target])
        .await?;
    info!(commit = %target, "checked out requested commit");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use containr_common::models::ContainerService;
    use containr_common::{derive_key, encrypt, DatabaseConfig};

    fn make_worker() -> DeploymentWorker {
        let root = std::env::temp_dir()
            .join(format!("containr-test-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&root).unwrap();
        let db = Database::open(&DatabaseConfig {
            path: root.join("containr.sqlite3").to_string_lossy().to_string(),
        })
        .unwrap();
        let work_dir = root.join("work");
        DeploymentWorker::new_stub(
            db,
            work_dir,
            Some("test-secret".to_string()),
            None,
        )
        .unwrap()
    }

    #[test]
    fn topological_sort_orders_dependencies() {
        let worker = make_worker();
        let app_id = Uuid::new_v4();

        let web = ContainerService::new(
            app_id,
            "web".to_string(),
            "".to_string(),
            8080,
        );
        let mut api = ContainerService::new(
            app_id,
            "api".to_string(),
            "".to_string(),
            8081,
        );
        api.depends_on = vec!["web".to_string()];

        let sorted = worker
            .topological_sort_services(&[api.clone(), web.clone()])
            .unwrap();
        let names: Vec<String> = sorted.into_iter().map(|s| s.name).collect();

        assert_eq!(names, vec!["web".to_string(), "api".to_string()]);
    }

    #[test]
    fn topological_sort_ignores_unknown_dependencies() {
        let worker = make_worker();
        let app_id = Uuid::new_v4();

        let mut web = ContainerService::new(
            app_id,
            "web".to_string(),
            "".to_string(),
            8080,
        );
        web.depends_on = vec!["postgres".to_string()];

        let sorted = worker.topological_sort_services(&[web]).unwrap();
        assert_eq!(sorted.len(), 1);
    }

    #[test]
    fn uploaded_source_detection_is_scoped_to_uploads_dir() {
        let work_dir = Path::new("/data/builds");
        assert!(is_uploaded_source(
            work_dir,
            Path::new("/data/builds/uploads/abc")
        ));
        assert!(!is_uploaded_source(
            work_dir,
            Path::new("/data/builds/uploads")
        ));
        assert!(!is_uploaded_source(work_dir, Path::new("/srv/repo")));
        assert!(!is_uploaded_source(
            work_dir,
            Path::new("/data/builds/uploads/../../etc")
        ));
    }

    #[test]
    fn local_build_config_prefers_existing_dockerfile_path() {
        let worker = make_worker();
        let source = tempfile::tempdir().expect("tempdir");
        let mut service = ContainerService::new(
            Uuid::new_v4(),
            "web".to_string(),
            String::new(),
            80,
        );
        service.build_context = Some("ignored".to_string());

        assert!(worker
            .resolve_local_build_config(source.path(), &service)
            .is_err());

        std::fs::write(source.path().join("Dockerfile"), "FROM scratch")
            .expect("write dockerfile");
        let config = worker
            .resolve_local_build_config(source.path(), &service)
            .expect("config");
        assert_eq!(config.dockerfile.as_deref(), Some("Dockerfile"));

        service.dockerfile_path = Some("docker/Prod.Dockerfile".to_string());
        let config = worker
            .resolve_local_build_config(source.path(), &service)
            .expect("config");
        assert_eq!(config.dockerfile.as_deref(), Some("Dockerfile"));

        std::fs::create_dir_all(source.path().join("docker")).expect("mkdir");
        std::fs::write(
            source.path().join("docker/Prod.Dockerfile"),
            "FROM scratch",
        )
        .expect("write dockerfile");
        let config = worker
            .resolve_local_build_config(source.path(), &service)
            .expect("config");
        assert_eq!(
            config.dockerfile.as_deref(),
            Some("docker/Prod.Dockerfile")
        );
    }

    #[tokio::test]
    async fn paused_worker_holds_jobs_until_resumed() {
        pause_deployments();
        let started = tokio::spawn(begin_deployment());
        tokio::time::sleep(PAUSE_POLL * 3).await;
        assert!(!started.is_finished(), "job started while paused");
        assert!(!deployment_running());

        resume_deployments();
        tokio::time::timeout(PAUSE_POLL * 4, started)
            .await
            .expect("job starts after resume")
            .expect("task");
        assert!(deployment_running());
        DEPLOYMENT_RUNNING.store(false, Ordering::SeqCst);
    }

    #[tokio::test]
    async fn git_clone_checks_out_the_requested_commit() {
        let root = tempfile::tempdir().expect("tempdir");
        let origin = root.path().join("origin");
        let git = Git::new(None, None);
        let run = |dir: &Path, args: &[&str]| {
            let status = std::process::Command::new("git")
                .arg("-C")
                .arg(dir)
                .args(args)
                .env("GIT_AUTHOR_NAME", "t")
                .env("GIT_AUTHOR_EMAIL", "t@t")
                .env("GIT_COMMITTER_NAME", "t")
                .env("GIT_COMMITTER_EMAIL", "t@t")
                .status()
                .expect("run git");
            assert!(status.success(), "git {:?}", args);
        };
        std::fs::create_dir_all(&origin).expect("origin dir");
        run(&origin, &["init", "-q", "-b", "main"]);
        std::fs::write(origin.join("file"), "one").expect("write");
        run(&origin, &["add", "file"]);
        run(&origin, &["commit", "-q", "-m", "one"]);
        let first = git
            .run(Some(&origin), &["rev-parse", "HEAD"])
            .await
            .expect("first sha");
        std::fs::write(origin.join("file"), "two").expect("write");
        run(&origin, &["commit", "-q", "-am", "two"]);

        let clone = root.path().join("clone");
        let url = format!("file://{}", origin.display());
        let clone_path = clone.to_string_lossy().to_string();
        git.run(
            None,
            &[
                "clone",
                "--single-branch",
                "--branch",
                "main",
                "--",
                &url,
                &clone_path,
            ],
        )
        .await
        .expect("clone");
        assert_eq!(
            std::fs::read_to_string(clone.join("file")).unwrap_or_default(),
            "two"
        );

        checkout_commit(&git, &clone, &first[..12])
            .await
            .expect("checkout");
        assert_eq!(
            std::fs::read_to_string(clone.join("file")).unwrap_or_default(),
            "one"
        );

        let missing = git
            .run(
                None,
                &["clone", "--", "file:///nonexistent/repo", &clone_path],
            )
            .await;
        assert!(missing.is_err());
    }

    #[test]
    fn commit_tag_prefix_is_char_safe() {
        assert_eq!(commit_tag_prefix("abcdef0123456789"), "abcdef01");
        assert_eq!(commit_tag_prefix("abc"), "abc");
        assert_eq!(commit_tag_prefix("héllo wörld!"), "hllowrld");
        assert_eq!(commit_tag_prefix("../../etc"), "etc");
        assert_eq!(commit_tag_prefix("ééé"), "source");
        assert!(looks_like_commit_sha("abcdef0"));
        assert!(!looks_like_commit_sha("manual"));
    }

    #[test]
    fn topological_sort_detects_cycles() {
        let worker = make_worker();
        let app_id = Uuid::new_v4();

        let mut web = ContainerService::new(
            app_id,
            "web".to_string(),
            "".to_string(),
            8080,
        );
        let mut api = ContainerService::new(
            app_id,
            "api".to_string(),
            "".to_string(),
            8081,
        );
        web.depends_on = vec!["api".to_string()];
        api.depends_on = vec!["web".to_string()];

        let result = worker.topological_sort_services(&[api, web]);
        assert!(result.is_err());
    }

    #[test]
    fn secret_build_args_are_never_passed_as_build_args() {
        let args = vec![
            containr_common::models::BuildArg {
                key: "PUBLIC".to_string(),
                value: "visible".to_string(),
                secret: false,
            },
            containr_common::models::BuildArg {
                key: "TOKEN".to_string(),
                value: "hidden".to_string(),
                secret: true,
            },
        ];
        let (ordinary, secrets) =
            DeploymentWorker::split_image_build_args(&args);
        assert_eq!(ordinary.get("PUBLIC").map(String::as_str), Some("visible"));
        assert!(!ordinary.contains_key("TOKEN"));
        assert_eq!(secrets, vec!["TOKEN".to_string()]);
    }

    #[test]
    fn resolve_service_registry_auth_decrypts_encrypted_password() {
        let worker = make_worker();
        let app_id = Uuid::new_v4();
        let key = derive_key("test-secret");
        let encrypted_password = encrypt("super-secret", &key).unwrap();

        let mut service = ContainerService::new(
            app_id,
            "web".to_string(),
            "ghcr.io/demo/private:1".to_string(),
            8080,
        );
        service.registry_auth =
            Some(containr_common::models::ServiceRegistryAuth {
                server: Some("ghcr.io".to_string()),
                username: "demo-user".to_string(),
                password: format!("enc:{}", encrypted_password),
            });

        let registry_auth =
            worker.resolve_service_registry_auth(&service).unwrap();
        assert!(registry_auth.is_some());
        let registry_auth = registry_auth.unwrap();
        assert_eq!(registry_auth.username, "demo-user");
        assert_eq!(registry_auth.password, "super-secret");
    }

    #[test]
    fn resolve_deployment_app_prefers_rollback_snapshot() {
        let worker = make_worker();
        let owner_id = Uuid::new_v4();

        let mut current_app = containr_common::models::App::new(
            "svcgroup".to_string(),
            "".to_string(),
            owner_id,
        );
        current_app.services.push(
            containr_common::models::ContainerService::new(
                current_app.id,
                "web".to_string(),
                "nginx:latest".to_string(),
                8080,
            ),
        );
        current_app.services[0].command =
            Some(vec!["-text=current".to_string()]);

        let mut queued_deployment = containr_common::models::Deployment::new(
            current_app.id,
            "head".to_string(),
        );
        queued_deployment.app_snapshot = Some(current_app.clone());

        let mut rollback_app = current_app.clone();
        rollback_app.services[0].command =
            Some(vec!["-text=rollback".to_string()]);

        let mut rollback_source = containr_common::models::Deployment::new(
            current_app.id,
            "old".to_string(),
        );
        rollback_source.app_snapshot = Some(rollback_app.clone());

        let resolved = worker.resolve_deployment_app(
            &current_app,
            &queued_deployment,
            Some(&rollback_source),
        );

        assert_eq!(
            resolved.services[0].command,
            Some(vec!["-text=rollback".to_string()])
        );
    }
}
