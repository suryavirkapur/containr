//! storage buckets api handlers (s3-compatible via rustfs)

use axum::{
    extract::{Path, State},
    http::{HeaderMap, StatusCode},
    Json,
};
use base64::Engine;
use rand::RngExt;
use serde::{Deserialize, Serialize};
use utoipa::ToSchema;
use uuid::Uuid;

use crate::auth::{extract_bearer_token, validate_token};
use crate::handlers::auth::ErrorResponse;
use crate::security::{
    decrypt_value, encrypt_value, resolve_encryption_secret,
};
use crate::state::AppState;
use containr_common::config::StorageConfig;
use containr_common::managed_services::StorageBucket;
use containr_runtime::{RustfsAdminClient, StorageManager};

/// bucket creation request
#[derive(Debug, Deserialize, ToSchema)]
pub struct CreateBucketRequest {
    /// bucket name
    pub name: String,
}

/// bucket response
#[derive(Debug, Serialize, ToSchema)]
pub struct BucketResponse {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    pub internal_endpoint: String,
    pub public_endpoint: Option<String>,
    pub internal_host: String,
    pub port: u16,
    pub publicly_exposed: bool,
    pub size_bytes: u64,
    pub managed_by_server: bool,
    pub created_at: String,
}

/// per-bucket s3 connection details
#[derive(Debug, Serialize, ToSchema)]
pub struct BucketConnectionResponse {
    pub bucket_name: String,
    pub endpoint: String,
    pub internal_endpoint: String,
    pub public_endpoint: Option<String>,
    pub internal_host: String,
    pub port: u16,
    pub access_key: String,
    pub secret_key: String,
    pub uses_shared_credentials: bool,
    pub note: String,
}

fn bucket_response(
    bucket: &StorageBucket,
    storage: &StorageConfig,
) -> BucketResponse {
    let internal_endpoint = storage.internal_endpoint();
    let public_endpoint = storage.public_endpoint();

    BucketResponse {
        id: bucket.id.to_string(),
        name: bucket.name.clone(),
        endpoint: public_endpoint
            .clone()
            .unwrap_or_else(|| internal_endpoint.clone()),
        internal_endpoint,
        public_endpoint: public_endpoint.clone(),
        internal_host: storage.rustfs_internal_host.clone(),
        port: storage.rustfs_port,
        publicly_exposed: public_endpoint.is_some(),
        size_bytes: bucket.size_bytes,
        managed_by_server: true,
        created_at: bucket.created_at.to_rfc3339(),
    }
}

fn bucket_connection_response(
    bucket: &StorageBucket,
    storage: &StorageConfig,
    access_key: String,
    secret_key: String,
) -> BucketConnectionResponse {
    let internal_endpoint = storage.internal_endpoint();
    let public_endpoint = storage.public_endpoint();

    BucketConnectionResponse {
        bucket_name: bucket.name.clone(),
        endpoint: public_endpoint
            .clone()
            .unwrap_or_else(|| internal_endpoint.clone()),
        internal_endpoint,
        public_endpoint,
        internal_host: storage.rustfs_internal_host.clone(),
        port: storage.rustfs_port,
        access_key,
        secret_key,
        uses_shared_credentials: false,
        note: "uses iam credentials scoped to this bucket only".to_string(),
    }
}

fn scoped_access_key(bucket_id: Uuid) -> String {
    format!("ctrb{}", bucket_id.simple())
}

fn generate_scoped_secret() -> String {
    let mut bytes = [0u8; 32];
    rand::rng().fill(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

fn encrypt_scoped_secret(
    config: &containr_common::Config,
    secret: &str,
) -> String {
    if resolve_encryption_secret(config).is_some() {
        encrypt_value(config, secret).unwrap_or_else(|_| secret.to_string())
    } else {
        secret.to_string()
    }
}

fn decrypt_scoped_secret(
    config: &containr_common::Config,
    stored: &str,
) -> std::result::Result<String, String> {
    if stored.starts_with("enc:") {
        decrypt_value(config, stored)
    } else {
        Ok(stored.to_string())
    }
}

fn admin_client(
    storage: &StorageConfig,
) -> Result<RustfsAdminClient, (StatusCode, Json<ErrorResponse>)> {
    if storage.rustfs_access_key.is_empty()
        || storage.rustfs_secret_key.is_empty()
    {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "storage service credentials are not configured"
                    .to_string(),
            }),
        ));
    }
    RustfsAdminClient::new(
        storage.management_endpoint(),
        &storage.rustfs_access_key,
        &storage.rustfs_secret_key,
    )
    .map_err(internal_error)
}

async fn provision_scoped_credentials(
    config: &containr_common::Config,
    bucket: &StorageBucket,
) -> Result<(String, String), (StatusCode, Json<ErrorResponse>)> {
    let access_key = if bucket.access_key.trim().is_empty() {
        scoped_access_key(bucket.id)
    } else {
        bucket.access_key.clone()
    };
    let secret_key = if bucket.secret_key.is_empty() {
        generate_scoped_secret()
    } else {
        decrypt_scoped_secret(config, &bucket.secret_key).map_err(|error| {
            tracing::error!(error = %error, "failed to decrypt bucket credential");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "bucket credential cannot be decrypted".to_string(),
                }),
            )
        })?
    };

    let admin = admin_client(&config.storage)?;
    admin
        .ensure_scoped_bucket_credentials(
            &bucket.name,
            &access_key,
            &secret_key,
        )
        .await
        .map_err(|e| {
            tracing::error!(error = %e, "failed to provision scoped bucket credentials");
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: "storage iam service unavailable".to_string(),
                }),
            )
        })?;
    Ok((access_key, secret_key))
}

fn persist_scoped_credentials(
    state: &AppState,
    config: &containr_common::Config,
    bucket: &mut StorageBucket,
    access_key: &str,
    secret_key: &str,
) -> Result<(), (StatusCode, Json<ErrorResponse>)> {
    bucket.access_key = access_key.to_string();
    bucket.secret_key = encrypt_scoped_secret(config, secret_key);
    state.db.save_storage_bucket(bucket).map_err(internal_error)
}

/// extracts user id from authorization header
fn get_user_id(
    headers: &HeaderMap,
    jwt_secret: &str,
) -> Result<Uuid, (StatusCode, Json<ErrorResponse>)> {
    let auth_header = headers
        .get("authorization")
        .and_then(|h| h.to_str().ok())
        .ok_or_else(|| {
            (
                StatusCode::UNAUTHORIZED,
                Json(ErrorResponse {
                    error: "missing authorization header".to_string(),
                }),
            )
        })?;

    let token = extract_bearer_token(auth_header).ok_or_else(|| {
        (
            StatusCode::UNAUTHORIZED,
            Json(ErrorResponse {
                error: "invalid authorization header".to_string(),
            }),
        )
    })?;

    let claims = validate_token(token, jwt_secret).map_err(|e| {
        (
            StatusCode::UNAUTHORIZED,
            Json(ErrorResponse {
                error: e.to_string(),
            }),
        )
    })?;

    Ok(claims.sub)
}

/// helper for internal errors
fn internal_error<E: std::fmt::Display>(
    e: E,
) -> (StatusCode, Json<ErrorResponse>) {
    tracing::error!("internal error: {}", e);
    (
        StatusCode::INTERNAL_SERVER_ERROR,
        Json(ErrorResponse {
            error: "internal server error".to_string(),
        }),
    )
}

async fn storage_manager_from_parts(
    endpoint: &str,
    access_key: &str,
    secret_key: &str,
) -> Result<StorageManager, (StatusCode, Json<ErrorResponse>)> {
    if access_key.is_empty() || secret_key.is_empty() {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "storage service credentials are not configured"
                    .to_string(),
            }),
        ));
    }

    StorageManager::new(endpoint, access_key, secret_key)
        .await
        .map_err(|e| {
            tracing::error!("failed to connect to rustfs: {}", e);
            (
                StatusCode::INTERNAL_SERVER_ERROR,
                Json(ErrorResponse {
                    error: format!("storage service unavailable: {}", e),
                }),
            )
        })
}

async fn maybe_refresh_bucket_sizes(
    state: &AppState,
    buckets: &mut [StorageBucket],
    storage: &StorageConfig,
) {
    if storage.rustfs_access_key.is_empty()
        || storage.rustfs_secret_key.is_empty()
    {
        return;
    }

    let storage_mgr = match StorageManager::new(
        storage.management_endpoint(),
        &storage.rustfs_access_key,
        &storage.rustfs_secret_key,
    )
    .await
    {
        Ok(manager) => manager,
        Err(error) => {
            tracing::warn!(error = %error, "failed to refresh bucket sizes");
            return;
        }
    };

    for bucket in buckets {
        match storage_mgr.get_bucket_size(&bucket.name).await {
            Ok(size_bytes) if size_bytes != bucket.size_bytes => {
                bucket.size_bytes = size_bytes;
                if let Err(error) = state.db.save_storage_bucket(bucket) {
                    tracing::warn!(
                        bucket = %bucket.name,
                        error = %error,
                        "failed to persist refreshed bucket size"
                    );
                }
            }
            Ok(_) => {}
            Err(error) => {
                tracing::warn!(
                    bucket = %bucket.name,
                    error = %error,
                    "failed to refresh bucket size"
                );
            }
        }
    }
}

/// list all buckets for the authenticated user
#[utoipa::path(
    get,
    path = "/api/buckets",
    tag = "storage",
    security(("bearer" = [])),
    responses(
        (status = 200, description = "list of buckets", body = Vec<BucketResponse>),
        (status = 401, description = "unauthorized", body = ErrorResponse)
    )
)]
pub async fn list_buckets(
    State(state): State<AppState>,
    headers: HeaderMap,
) -> Result<Json<Vec<BucketResponse>>, (StatusCode, Json<ErrorResponse>)> {
    let config = state.config.read().await.clone();
    let user_id = get_user_id(&headers, &config.auth.jwt_secret)?;

    let mut buckets = state
        .db
        .list_storage_buckets_by_owner(user_id)
        .map_err(internal_error)?;
    let storage = config.storage.clone();
    drop(config);

    maybe_refresh_bucket_sizes(&state, &mut buckets, &storage).await;

    let responses: Vec<BucketResponse> = buckets
        .iter()
        .map(|bucket| bucket_response(bucket, &storage))
        .collect();
    Ok(Json(responses))
}

/// create a new storage bucket
#[utoipa::path(
    post,
    path = "/api/buckets",
    tag = "storage",
    security(("bearer" = [])),
    request_body = CreateBucketRequest,
    responses(
        (status = 201, description = "bucket created", body = BucketResponse),
        (status = 400, description = "invalid request", body = ErrorResponse),
        (status = 401, description = "unauthorized", body = ErrorResponse)
    )
)]
pub async fn create_bucket(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(req): Json<CreateBucketRequest>,
) -> Result<(StatusCode, Json<BucketResponse>), (StatusCode, Json<ErrorResponse>)>
{
    let config = state.config.read().await.clone();
    let user_id = get_user_id(&headers, &config.auth.jwt_secret)?;

    // validate name (s3 bucket naming rules)
    if req.name.is_empty() || req.name.len() > 63 {
        return Err((
            StatusCode::BAD_REQUEST,
            Json(ErrorResponse {
                error: "bucket name must be 1-63 characters".to_string(),
            }),
        ));
    }
    if state
        .db
        .get_storage_bucket_by_name(&req.name)
        .map_err(internal_error)?
        .is_some()
    {
        return Err((
            StatusCode::CONFLICT,
            Json(ErrorResponse {
                error: "a bucket with this name already exists".to_string(),
            }),
        ));
    }

    // get endpoint from config
    let management_endpoint = config.storage.management_endpoint().to_string();
    let access_key = config.storage.rustfs_access_key.clone();
    let secret_key = config.storage.rustfs_secret_key.clone();
    let storage = config.storage.clone();
    let storage_mgr = storage_manager_from_parts(
        &management_endpoint,
        &access_key,
        &secret_key,
    )
    .await?;

    let bucket = StorageBucket::new(
        user_id,
        req.name.clone(),
        storage.internal_endpoint(),
    );

    storage_mgr.create_bucket(&bucket).await.map_err(|e| {
        tracing::error!("failed to create bucket: {}", e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: format!("failed to create bucket: {}", e),
            }),
        )
    })?;

    let mut bucket = bucket;
    let credentials = provision_scoped_credentials(&config, &bucket).await;
    let (access_key, secret_key) = match credentials {
        Ok(credentials) => credentials,
        Err(error) => {
            if let Err(cleanup) = storage_mgr.delete_bucket(&bucket.name).await
            {
                tracing::warn!(error = %cleanup, "failed to roll back bucket");
            }
            return Err(error);
        }
    };
    persist_scoped_credentials(
        &state,
        &config,
        &mut bucket,
        &access_key,
        &secret_key,
    )?;

    Ok((
        StatusCode::CREATED,
        Json(bucket_response(&bucket, &storage)),
    ))
}

/// get a single bucket by id
#[utoipa::path(
    get,
    path = "/api/buckets/{id}",
    tag = "storage",
    params(("id" = Uuid, Path, description = "bucket id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "bucket details", body = BucketResponse),
        (status = 401, description = "unauthorized", body = ErrorResponse),
        (status = 403, description = "forbidden", body = ErrorResponse),
        (status = 404, description = "not found", body = ErrorResponse)
    )
)]
pub async fn get_bucket(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<BucketResponse>, (StatusCode, Json<ErrorResponse>)> {
    let config = state.config.read().await.clone();
    let user_id = get_user_id(&headers, &config.auth.jwt_secret)?;
    let mut bucket = state
        .db
        .get_storage_bucket(id)
        .map_err(internal_error)?
        .ok_or_else(|| {
        (
            StatusCode::NOT_FOUND,
            Json(ErrorResponse {
                error: "bucket not found".to_string(),
            }),
        )
    })?;

    if bucket.owner_id != user_id {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "access denied".to_string(),
            }),
        ));
    }

    let storage = config.storage.clone();
    drop(config);
    maybe_refresh_bucket_sizes(
        &state,
        std::slice::from_mut(&mut bucket),
        &storage,
    )
    .await;

    Ok(Json(bucket_response(&bucket, &storage)))
}

/// get s3 connection details for a bucket
#[utoipa::path(
    get,
    path = "/api/buckets/{id}/connection",
    tag = "storage",
    params(("id" = Uuid, Path, description = "bucket id")),
    security(("bearer" = [])),
    responses(
        (status = 200, description = "bucket connection details", body = BucketConnectionResponse),
        (status = 401, description = "unauthorized", body = ErrorResponse),
        (status = 403, description = "forbidden", body = ErrorResponse),
        (status = 404, description = "not found", body = ErrorResponse)
    )
)]
pub async fn get_bucket_connection(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<Json<BucketConnectionResponse>, (StatusCode, Json<ErrorResponse>)> {
    let config = state.config.read().await.clone();
    let user_id = get_user_id(&headers, &config.auth.jwt_secret)?;

    let bucket = state
        .db
        .get_storage_bucket(id)
        .map_err(internal_error)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "bucket not found".to_string(),
                }),
            )
        })?;

    if bucket.owner_id != user_id {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "access denied".to_string(),
            }),
        ));
    }

    if config.storage.rustfs_access_key.is_empty()
        || config.storage.rustfs_secret_key.is_empty()
    {
        return Err((
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: "storage service credentials are not configured"
                    .to_string(),
            }),
        ));
    }

    let mut bucket = bucket;
    let (access_key, secret_key) =
        provision_scoped_credentials(&config, &bucket).await?;
    if bucket.access_key != access_key || bucket.secret_key.is_empty() {
        persist_scoped_credentials(
            &state,
            &config,
            &mut bucket,
            &access_key,
            &secret_key,
        )?;
    }

    Ok(Json(bucket_connection_response(
        &bucket,
        &config.storage,
        access_key,
        secret_key,
    )))
}

/// delete a storage bucket
#[utoipa::path(
    delete,
    path = "/api/buckets/{id}",
    tag = "storage",
    params(("id" = Uuid, Path, description = "bucket id")),
    security(("bearer" = [])),
    responses(
        (status = 204, description = "bucket deleted"),
        (status = 401, description = "unauthorized", body = ErrorResponse),
        (status = 403, description = "forbidden", body = ErrorResponse),
        (status = 404, description = "not found", body = ErrorResponse)
    )
)]
pub async fn delete_bucket(
    State(state): State<AppState>,
    headers: HeaderMap,
    Path(id): Path<Uuid>,
) -> Result<StatusCode, (StatusCode, Json<ErrorResponse>)> {
    let config = state.config.read().await.clone();
    let user_id = get_user_id(&headers, &config.auth.jwt_secret)?;

    let bucket = state
        .db
        .get_storage_bucket(id)
        .map_err(internal_error)?
        .ok_or_else(|| {
            (
                StatusCode::NOT_FOUND,
                Json(ErrorResponse {
                    error: "bucket not found".to_string(),
                }),
            )
        })?;

    if bucket.owner_id != user_id {
        return Err((
            StatusCode::FORBIDDEN,
            Json(ErrorResponse {
                error: "access denied".to_string(),
            }),
        ));
    }

    let management_endpoint = config.storage.management_endpoint().to_string();
    let access_key = config.storage.rustfs_access_key.clone();
    let secret_key = config.storage.rustfs_secret_key.clone();
    let storage_mgr = storage_manager_from_parts(
        &management_endpoint,
        &access_key,
        &secret_key,
    )
    .await?;

    if !bucket.access_key.is_empty() {
        match admin_client(&config.storage) {
            Ok(admin) => {
                if let Err(error) = admin
                    .remove_scoped_bucket_credentials(
                        &bucket.name,
                        &bucket.access_key,
                    )
                    .await
                {
                    tracing::warn!(error = %error, "failed to remove scoped bucket credentials");
                }
            }
            Err(_) => {
                tracing::warn!("storage admin credentials unavailable during bucket cleanup");
            }
        }
    }

    storage_mgr.delete_bucket(&bucket.name).await.map_err(|e| {
        tracing::error!("failed to delete bucket: {}", e);
        (
            StatusCode::INTERNAL_SERVER_ERROR,
            Json(ErrorResponse {
                error: format!("failed to delete bucket: {}", e),
            }),
        )
    })?;

    state.db.delete_storage_bucket(id).map_err(internal_error)?;

    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scoped_access_keys_are_deterministic_and_safe() {
        let id = Uuid::new_v4();
        let key = scoped_access_key(id);
        assert_eq!(key, scoped_access_key(id));
        assert!(key.starts_with("ctrb"));
        assert!(key.len() <= 64);
        assert!(key.chars().all(|c| c.is_ascii_alphanumeric()));
    }

    #[test]
    fn scoped_connection_never_uses_shared_credentials() {
        let bucket = StorageBucket::new(
            Uuid::new_v4(),
            "tenant-data".to_string(),
            "http://containr-storage:9000".to_string(),
        );
        let storage = StorageConfig::default();
        let response = bucket_connection_response(
            &bucket,
            &storage,
            "scoped-access".to_string(),
            "scoped-secret".to_string(),
        );
        assert!(!response.uses_shared_credentials);
        assert_eq!(response.access_key, "scoped-access");
        assert_eq!(response.secret_key, "scoped-secret");
    }
}
