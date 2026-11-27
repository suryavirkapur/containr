//! deployment types and helpers shared by service handlers

use axum::{http::StatusCode, Json};
use chrono::Utc;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::deployment_source::resolve_app_deployment_source;
use crate::github::DeploymentJob;
use crate::handlers::auth::ErrorResponse;
use crate::state::AppState;
use containr_common::models::{
    App, Deployment, DeploymentChannel, DeploymentSource, DeploymentStatus,
    RolloutStrategy,
};

/// deployment response
#[derive(Debug, Serialize, ToSchema)]
pub struct DeploymentResponse {
    pub id: Uuid,
    pub app_id: Uuid,
    pub commit_sha: String,
    pub commit_message: Option<String>,
    pub image_id: Option<String>,
    #[schema(value_type = String)]
    pub status: DeploymentStatus,
    /// what queued the deployment: manual, api, mcp, webhook, github or
    /// system
    #[schema(value_type = String)]
    pub triggered_via: DeploymentChannel,
    pub container_id: Option<String>,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
}

/// deployment response after waiting for it to reach a terminal state
#[derive(Debug, Serialize, ToSchema)]
pub struct DeploymentWaitResponse {
    #[serde(flatten)]
    pub deployment: DeploymentResponse,
    /// true when the wait timed out before the deployment finished
    pub timed_out: bool,
}

/// deployment trigger request (optional)
#[derive(Debug, Deserialize, ToSchema)]
pub struct DeploymentTriggerRequest {
    /// branch to deploy
    pub branch: Option<String>,
    /// commit sha to record
    pub commit_sha: Option<String>,
    /// commit message to record
    pub commit_message: Option<String>,
    /// rollout strategy override (stop_first or start_first)
    pub rollout_strategy: Option<String>,
    /// wait up to this many seconds for the deployment to finish before
    /// responding (max 600); the response then shows the final status
    pub timeout_secs: Option<u64>,
}

/// rollback request
#[derive(Debug, Deserialize, ToSchema)]
pub struct RollbackRequest {
    /// rollout strategy override (stop_first or start_first)
    pub rollout_strategy: Option<String>,
    /// wait up to this many seconds for the deployment to finish before
    /// responding (max 600); the response then shows the final status
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Deserialize, ToSchema)]
pub struct LogsQuery {
    pub limit: Option<usize>,
    pub offset: Option<usize>,
}

/// how long to wait for a deployment to reach a terminal state
#[derive(Debug, Deserialize, ToSchema)]
pub struct WaitQuery {
    /// seconds to wait (default 60, max 600); 0 returns the current
    /// status immediately
    pub timeout_secs: Option<u64>,
}

impl From<&Deployment> for DeploymentResponse {
    fn from(d: &Deployment) -> Self {
        Self {
            id: d.id,
            app_id: d.app_id,
            commit_sha: d.commit_sha.clone(),
            commit_message: d.commit_message.clone(),
            image_id: d.image_id.clone(),
            status: d.status,
            triggered_via: d.triggered_via,
            container_id: d.container_id.clone(),
            created_at: d.created_at.to_rfc3339(),
            started_at: d.started_at.map(|t| t.to_rfc3339()),
            finished_at: d.finished_at.map(|t| t.to_rfc3339()),
        }
    }
}

fn deployment_source_url(source: &DeploymentSource) -> String {
    match source {
        DeploymentSource::RemoteGit { url, .. } => url.clone(),
        DeploymentSource::LocalPath { path } => path.clone(),
        DeploymentSource::None => String::new(),
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_and_queue_deployment(
    state: &AppState,
    owner_id: Uuid,
    app: &App,
    commit_sha: String,
    commit_message: Option<String>,
    branch: String,
    rollout_strategy: RolloutStrategy,
    rollback_from_deployment_id: Option<Uuid>,
    source_override: Option<DeploymentSource>,
    cleanup_stale_deployments: bool,
    triggered_via: DeploymentChannel,
) -> Result<Deployment, (StatusCode, Json<ErrorResponse>)> {
    queue_deployment(
        state,
        owner_id,
        app,
        commit_sha,
        commit_message,
        branch,
        rollout_strategy,
        rollback_from_deployment_id,
        source_override,
        cleanup_stale_deployments,
        None,
        triggered_via,
    )
    .await
}

/// queues a deployment that builds only `service_id` from a local source
/// directory (uploaded archive or inline dockerfile)
#[allow(clippy::too_many_arguments)]
pub(crate) async fn create_and_queue_local_build_deployment(
    state: &AppState,
    owner_id: Uuid,
    app: &App,
    service_id: Uuid,
    source_path: String,
    commit_sha: String,
    commit_message: String,
    triggered_via: DeploymentChannel,
) -> Result<Deployment, (StatusCode, Json<ErrorResponse>)> {
    queue_deployment(
        state,
        owner_id,
        app,
        commit_sha,
        Some(commit_message),
        app.branch.clone(),
        app.rollout_strategy,
        None,
        Some(DeploymentSource::LocalPath { path: source_path }),
        false,
        Some(service_id),
        triggered_via,
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn queue_deployment(
    state: &AppState,
    owner_id: Uuid,
    app: &App,
    commit_sha: String,
    commit_message: Option<String>,
    branch: String,
    rollout_strategy: RolloutStrategy,
    rollback_from_deployment_id: Option<Uuid>,
    source_override: Option<DeploymentSource>,
    cleanup_stale_deployments: bool,
    local_build_service_id: Option<Uuid>,
    triggered_via: DeploymentChannel,
) -> Result<Deployment, (StatusCode, Json<ErrorResponse>)> {
    let source = match source_override {
        Some(source) => source,
        None => resolve_app_deployment_source(state, owner_id, app).await?,
    };

    let mut deployment = Deployment::new(app.id, commit_sha.clone());
    deployment.commit_message = commit_message.clone();
    deployment.branch = branch.clone();
    let source_url = deployment_source_url(&source);
    deployment.source_url = if source_url.is_empty() {
        None
    } else {
        Some(source_url)
    };
    deployment.rollout_strategy = rollout_strategy;
    deployment.rollback_from_deployment_id = rollback_from_deployment_id;
    deployment.triggered_via = triggered_via;
    deployment.app_snapshot = Some(app.clone());
    state
        .db
        .save_deployment(&deployment)
        .map_err(internal_error)?;

    let job = DeploymentJob {
        deployment_id: deployment.id,
        app_id: app.id,
        commit_sha,
        commit_message,
        branch,
        source,
        rollout_strategy,
        rollback_from_deployment_id,
        local_build_service_id,
    };

    state.deployment_tx.send(job).await.map_err(|error| {
        let _ = state.db.delete_deployment(deployment.id);
        internal_error(format!("failed to queue deployment: {}", error))
    })?;

    // only supersede once the replacement is actually queued
    if cleanup_stale_deployments {
        if let Err((_, error)) =
            supersede_stale_deployments(state, app.id, deployment.id)
        {
            tracing::warn!(
                app_id = %app.id,
                deployment_id = %deployment.id,
                error = %error.error,
                "failed to supersede stale deployments"
            );
        }
    }

    Ok(deployment)
}

pub(crate) fn supersede_stale_deployments(
    state: &AppState,
    app_id: Uuid,
    replacement_deployment_id: Uuid,
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    let deployments = state
        .db
        .list_deployments_by_app(app_id)
        .map_err(internal_error)?;

    for mut deployment in deployments.into_iter().filter(|deployment| {
        deployment.id != replacement_deployment_id
            && matches!(
                deployment.status,
                DeploymentStatus::Pending
                    | DeploymentStatus::Cloning
                    | DeploymentStatus::Building
                    | DeploymentStatus::Pushing
                    | DeploymentStatus::Starting
            )
    }) {
        deployment.status = DeploymentStatus::Stopped;
        deployment.finished_at = Some(Utc::now());
        for service_deployment in &mut deployment.service_deployments {
            if matches!(
                service_deployment.status,
                DeploymentStatus::Pending
                    | DeploymentStatus::Cloning
                    | DeploymentStatus::Building
                    | DeploymentStatus::Pushing
                    | DeploymentStatus::Starting
            ) {
                service_deployment.status = DeploymentStatus::Stopped;
                service_deployment.finished_at = Some(Utc::now());
                service_deployment.container_id = None;
            }
        }

        state
            .db
            .append_deployment_log(
                deployment.id,
                &format!(
                    "deployment superseded by {}",
                    replacement_deployment_id
                ),
            )
            .map_err(internal_error)?;
        state
            .db
            .save_deployment(&deployment)
            .map_err(internal_error)?;
        for service_deployment in &deployment.service_deployments {
            state
                .db
                .save_service_deployment(service_deployment)
                .map_err(internal_error)?;
        }
    }

    Ok(())
}

pub(crate) fn can_rollback_to_deployment(
    app: &App,
    target: &Deployment,
) -> bool {
    if target.image_id.is_some() {
        return true;
    }

    let service_images = target
        .service_deployments
        .iter()
        .filter_map(|deployment| {
            deployment
                .image_id
                .as_ref()
                .map(|image_id| (deployment.service_id, image_id))
        })
        .collect::<std::collections::HashMap<_, _>>();

    app.services.iter().all(|service| {
        service_images.contains_key(&service.id) || !service.image.is_empty()
    })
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

#[cfg(test)]
#[path = "deployments_test.rs"]
mod deployments_test;
