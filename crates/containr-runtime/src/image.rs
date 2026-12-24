//! image management
//!
//! high-level api for container image operations using bollard.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use bollard::query_parameters::{
    BuildImageOptions, CreateImageOptions, ListImagesOptions,
    RemoveImageOptions,
};
use bollard::{auth::DockerCredentials, body_try_stream, Docker};
use futures::StreamExt;
use tracing::{info, warn};

use crate::error::{ClientError, Result};

/// image information
#[derive(Debug, Clone)]
pub struct ImageInfo {
    pub name: String,
    pub digest: String,
    pub size: u64,
}

/// credentials for a private image registry
#[derive(Debug, Clone)]
pub struct RegistryCredentials {
    pub server: Option<String>,
    pub username: String,
    pub password: String,
}

/// docker image build configuration
#[derive(Debug, Clone, Default)]
pub struct ImageBuildConfig {
    pub context_path: String,
    pub dockerfile: Option<String>,
    pub target: Option<String>,
    /// let `RUN` steps use docker's default network instead of none
    pub network: bool,
    /// non-secret build arguments. secret-marked arguments are never put
    /// here because classic docker build-args persist in image metadata.
    pub build_args: HashMap<String, String>,
    /// names of secret arguments that were intentionally withheld. the
    /// docker build api used here does not support buildkit secret mounts.
    pub unsupported_secret_args: Vec<String>,
}

/// manages container image operations
#[derive(Clone)]
pub struct ImageManager {
    docker: Option<Arc<Docker>>,
    stub_mode: bool,
}

impl ImageManager {
    /// creates a new image manager
    /// panics if unable to connect to docker socket
    pub fn new() -> Self {
        match Docker::connect_with_socket_defaults() {
            Ok(docker) => {
                info!("image manager connected to docker socket");
                Self {
                    docker: Some(Arc::new(docker)),
                    stub_mode: false,
                }
            }
            Err(e) => {
                panic!("failed to connect to docker socket: {}", e);
            }
        }
    }

    /// creates a new image manager in stub mode (for development)
    pub fn new_stub() -> Self {
        warn!("image manager running in stub mode");
        Self {
            docker: None,
            stub_mode: true,
        }
    }

    /// creates a new image manager with no client but NOT in stub mode
    /// useful for testing build/pull commands that use external binaries
    pub fn new_headless() -> Self {
        match Docker::connect_with_socket_defaults() {
            Ok(docker) => Self {
                docker: Some(Arc::new(docker)),
                stub_mode: false,
            },
            Err(e) => {
                panic!("failed to connect to docker socket: {}", e);
            }
        }
    }

    /// returns true if running in stub mode
    pub fn is_stub(&self) -> bool {
        self.stub_mode
    }

    /// gets the docker client
    fn client(&self) -> &Docker {
        self.docker
            .as_ref()
            .expect("docker client not available in stub mode")
    }

    /// pulls an image from a registry
    pub async fn pull_image(&self, name: &str) -> Result<ImageInfo> {
        self.pull_image_with_credentials(name, None).await
    }

    /// pulls an image from a registry with optional credentials
    pub async fn pull_image_with_credentials(
        &self,
        name: &str,
        credentials: Option<&RegistryCredentials>,
    ) -> Result<ImageInfo> {
        info!(name = %name, "pulling image");

        if self.stub_mode {
            return Ok(ImageInfo {
                name: name.to_string(),
                digest: "sha256:stub".to_string(),
                size: 0,
            });
        }

        // without a tag docker pulls every tag of the repository
        let options = CreateImageOptions {
            from_image: Some(normalize_image_reference(name)),
            ..Default::default()
        };

        let registry_credentials =
            credentials.map(|credentials| DockerCredentials {
                username: Some(credentials.username.clone()),
                password: Some(credentials.password.clone()),
                serveraddress: Some(resolve_registry_server(
                    name,
                    credentials.server.as_deref(),
                )),
                ..Default::default()
            });

        let mut stream = self.client().create_image(
            Some(options),
            None,
            registry_credentials,
        );

        while let Some(result) = stream.next().await {
            match result {
                Ok(info) => {
                    // log progress if available
                    if let Some(status) = info.status {
                        if status.contains("Digest")
                            || status.contains("Downloaded")
                        {
                            info!(name = %name, status = %status, "pull progress");
                        }
                    }
                }
                Err(e) => {
                    // a registry outage or rate limit should not stop a
                    // redeploy of an image that is already on this host
                    if matches!(self.image_exists(name).await, Ok(true)) {
                        warn!(
                            name = %name,
                            error = %e,
                            "pull failed, using the local image"
                        );
                        return Ok(ImageInfo {
                            name: name.to_string(),
                            digest: "unknown".to_string(),
                            size: 0,
                        });
                    }
                    return Err(ClientError::Operation(format!(
                        "pull failed: {}",
                        e
                    )));
                }
            }
        }

        info!(name = %name, "image pulled successfully");
        Ok(ImageInfo {
            name: name.to_string(),
            digest: "unknown".to_string(),
            size: 0,
        })
    }

    /// builds an image from a Dockerfile or Containerfile
    ///
    /// The dockerfile parameter can specify either "Dockerfile" or "Containerfile".
    /// If not provided, it will auto-detect which one exists in the context path,
    /// with Containerfile taking precedence if both exist.
    pub async fn build_image(
        &self,
        name: &str,
        context_path: &str,
        dockerfile: Option<&str>,
    ) -> Result<ImageInfo> {
        let config = ImageBuildConfig {
            context_path: context_path.to_string(),
            dockerfile: dockerfile.map(|value| value.to_string()),
            target: None,
            network: false,
            build_args: HashMap::new(),
            unsupported_secret_args: Vec::new(),
        };
        self.build_image_config_with_logs(name, &config, |_| {})
            .await
    }

    /// builds an image and streams log output to a callback
    pub async fn build_image_with_logs<F>(
        &self,
        name: &str,
        context_path: &str,
        dockerfile: Option<&str>,
        log_line: F,
    ) -> Result<ImageInfo>
    where
        F: FnMut(&str),
    {
        let config = ImageBuildConfig {
            context_path: context_path.to_string(),
            dockerfile: dockerfile.map(|value| value.to_string()),
            target: None,
            network: false,
            build_args: HashMap::new(),
            unsupported_secret_args: Vec::new(),
        };
        self.build_image_config_with_logs(name, &config, log_line)
            .await
    }

    /// builds an image from an explicit build configuration
    pub async fn build_image_config_with_logs<F>(
        &self,
        name: &str,
        config: &ImageBuildConfig,
        mut log_line: F,
    ) -> Result<ImageInfo>
    where
        F: FnMut(&str),
    {
        info!(name = %name, context = %config.context_path, "building image");

        if self.stub_mode {
            log_line("[stub] build skipped (docker not available)");
            return Ok(ImageInfo {
                name: name.to_string(),
                digest: "sha256:stub-build".to_string(),
                size: 0,
            });
        }

        // determine which containerfile to use
        let containerfile = match config.dockerfile.as_deref() {
            Some(f) => f.to_string(),
            None => {
                // auto-detect: prefer Containerfile over Dockerfile
                let containerfile_path =
                    Path::new(&config.context_path).join("Containerfile");
                let dockerfile_path =
                    Path::new(&config.context_path).join("Dockerfile");

                if containerfile_path.exists() {
                    info!(name = %name, "auto-detected Containerfile");
                    "Containerfile".to_string()
                } else if dockerfile_path.exists() {
                    info!(name = %name, "auto-detected Dockerfile");
                    "Dockerfile".to_string()
                } else {
                    // default to Dockerfile for backward compatibility
                    warn!(name = %name, "no Containerfile or Dockerfile found, defaulting to Dockerfile");
                    "Dockerfile".to_string()
                }
            }
        };

        info!(
            name = %name,
            context = %config.context_path,
            containerfile = %containerfile,
            target = %config.target.clone().unwrap_or_default(),
            "building image with containerfile"
        );

        if !config.network {
            log_line(
                "build steps have no network access; turn on network access for builds in the service settings if they download packages",
            );
        }

        if !config.unsupported_secret_args.is_empty() {
            log_line(
                "secret build arguments were not passed: this docker build                  api does not support buildkit secrets",
            );
        }

        // tar the context through a temp file and stream it to the
        // daemon: a large context buffered in memory (the old Vec<u8>
        // approach) can take the worker down
        let context_archive = tempfile::NamedTempFile::new()
            .and_then(|file| {
                create_tar_archive(
                    file.as_file().try_clone()?,
                    &config.context_path,
                )
                .map(|_| file)
            })
            .map_err(|e| {
                ClientError::Operation(format!(
                    "failed to create tar archive: {}",
                    e
                ))
            })?;
        let context_file = context_archive.reopen().map_err(|e| {
            ClientError::Operation(format!(
                "failed to reopen tar archive: {}",
                e
            ))
        })?;
        let context_stream = tar_chunk_stream(context_file);

        let options = BuildImageOptions {
            dockerfile: containerfile,
            t: Some(name.to_string()),
            buildargs: if config.build_args.is_empty() {
                None
            } else {
                Some(config.build_args.clone())
            },
            target: config.target.clone().unwrap_or_default(),
            networkmode: build_network_mode(config.network),
            rm: true,
            ..Default::default()
        };

        let mut stream = self.client().build_image(
            options,
            None,
            Some(body_try_stream(context_stream)),
        );

        while let Some(result) = stream.next().await {
            match result {
                Ok(info) => {
                    // log build output
                    if let Some(stream_output) = info.stream {
                        let trimmed = stream_output.trim();
                        if !trimmed.is_empty() {
                            info!(name = %name, output = %trimmed, "build");
                            log_line(trimmed);
                        }
                    }
                    if let Some(error_detail) = info.error_detail {
                        if let Some(msg) = error_detail.message {
                            log_line(&format!("build error: {}", msg));
                            return Err(ClientError::Operation(format!(
                                "build failed: {}",
                                msg
                            )));
                        }
                    }
                }
                Err(e) => {
                    log_line(&format!("build error: {}", e));
                    return Err(ClientError::Operation(format!(
                        "build failed: {}",
                        e
                    )));
                }
            }
        }

        info!(name = %name, "image built successfully");

        Ok(ImageInfo {
            name: name.to_string(),
            digest: "local".to_string(),
            size: 0,
        })
    }

    /// checks if an image exists locally
    pub async fn image_exists(&self, name: &str) -> Result<bool> {
        if self.stub_mode {
            return Ok(true);
        }

        match self.client().inspect_image(name).await {
            Ok(_) => Ok(true),
            Err(_) => Ok(false),
        }
    }

    /// lists all images
    pub async fn list_images(&self) -> Result<Vec<ImageInfo>> {
        if self.stub_mode {
            return Ok(vec![]);
        }

        let options = ListImagesOptions {
            all: false,
            ..Default::default()
        };

        let images =
            self.client()
                .list_images(Some(options))
                .await
                .map_err(|e| {
                    ClientError::Operation(format!(
                        "docker images failed: {}",
                        e
                    ))
                })?;

        let infos: Vec<ImageInfo> = images
            .into_iter()
            .map(|img| {
                let name = img
                    .repo_tags
                    .first()
                    .cloned()
                    .unwrap_or_else(|| "<none>".to_string());
                let digest = img.id.clone();
                let size = img.size as u64;

                ImageInfo { name, digest, size }
            })
            .collect();

        Ok(infos)
    }

    /// removes an image
    pub async fn remove_image(&self, name: &str) -> Result<()> {
        info!(name = %name, "removing image");

        if self.stub_mode {
            return Ok(());
        }

        let options = RemoveImageOptions {
            force: true,
            ..Default::default()
        };

        match self.client().remove_image(name, Some(options), None).await {
            Ok(_) => Ok(()),
            Err(e) => {
                let err_str = e.to_string();
                Err(ClientError::Operation(format!(
                    "remove failed: {}",
                    err_str
                )))
            }
        }
    }
}

/// creates a tar archive of the given directory, writing to `writer`
fn create_tar_archive<W: std::io::Write>(
    writer: W,
    path: &str,
) -> std::io::Result<()> {
    let mut archive = tar::Builder::new(writer);
    // keep symlinks as links so they can't pull host files into the context
    archive.follow_symlinks(false);
    archive.append_dir_all(".", path)?;
    archive.into_inner().map(|_| ())
}

/// reads `file` in chunks as a fallible byte stream for the docker
/// `/build` request body, so the context never sits whole in memory
fn tar_chunk_stream(
    file: std::fs::File,
) -> impl futures::Stream<Item = std::result::Result<bytes::Bytes, std::io::Error>>
       + Send
       + 'static {
    let file = tokio::fs::File::from_std(file);
    futures::stream::try_unfold(
        (file, vec![0u8; 64 * 1024]),
        |(mut file, mut buffer)| async move {
            use tokio::io::AsyncReadExt;
            match file.read(&mut buffer).await {
                Ok(0) => Ok(None),
                Ok(read) => Ok(Some((
                    bytes::Bytes::copy_from_slice(&buffer[..read]),
                    (file, buffer),
                ))),
                Err(error) => Err(error),
            }
        },
    )
}

impl Default for ImageManager {
    fn default() -> Self {
        Self::new()
    }
}

/// appends `:latest` when an image reference has neither a tag nor a digest.
/// a `:` in the registry host (e.g. `localhost:5000/img`) is not a tag.
pub fn normalize_image_reference(name: &str) -> String {
    let name = name.trim();
    if name.contains('@') {
        return name.to_string();
    }
    let last_segment = name.rsplit('/').next().unwrap_or(name);
    if last_segment.contains(':') {
        name.to_string()
    } else {
        format!("{}:latest", name)
    }
}

pub fn resolve_registry_server(
    name: &str,
    configured_server: Option<&str>,
) -> String {
    if let Some(server) = configured_server.and_then(|server| {
        let trimmed = server.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }) {
        return server;
    }

    let Some((first_segment, _)) = name.split_once('/') else {
        return "https://index.docker.io/v1/".to_string();
    };

    if first_segment.contains('.')
        || first_segment.contains(':')
        || first_segment == "localhost"
    {
        first_segment.to_string()
    } else {
        "https://index.docker.io/v1/".to_string()
    }
}

/// docker network mode for build steps. none leaves docker's default
/// network in place; "none" cuts `RUN` steps off from any network.
fn build_network_mode(network: bool) -> Option<String> {
    if network {
        None
    } else {
        Some("none".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::{
        build_network_mode, normalize_image_reference, resolve_registry_server,
        ImageBuildConfig,
    };

    #[test]
    fn builds_are_isolated_unless_network_is_turned_on() {
        assert!(!ImageBuildConfig::default().network);
        assert_eq!(build_network_mode(false).as_deref(), Some("none"));
        assert_eq!(build_network_mode(true), None);
    }

    #[test]
    fn build_config_defaults_carry_no_secret_names() {
        let config = ImageBuildConfig::default();
        assert!(config.build_args.is_empty());
        assert!(config.unsupported_secret_args.is_empty());
    }

    #[test]
    fn normalize_image_reference_defaults_to_latest() {
        assert_eq!(normalize_image_reference("redis"), "redis:latest");
        assert_eq!(normalize_image_reference("redis:7"), "redis:7");
        assert_eq!(
            normalize_image_reference("ghcr.io/demo/app"),
            "ghcr.io/demo/app:latest"
        );
        assert_eq!(
            normalize_image_reference("localhost:5000/img"),
            "localhost:5000/img:latest"
        );
        assert_eq!(
            normalize_image_reference("localhost:5000/img:v1"),
            "localhost:5000/img:v1"
        );
        assert_eq!(
            normalize_image_reference("redis@sha256:abc"),
            "redis@sha256:abc"
        );
        assert_eq!(
            normalize_image_reference("localhost:5000/img:v1@sha256:abc"),
            "localhost:5000/img:v1@sha256:abc"
        );
    }

    #[test]
    fn resolve_registry_server_defaults_to_docker_hub() {
        assert_eq!(
            resolve_registry_server("redis:7", None),
            "https://index.docker.io/v1/"
        );
    }

    #[test]
    fn resolve_registry_server_uses_registry_prefix() {
        assert_eq!(
            resolve_registry_server("ghcr.io/demo/private:1", None),
            "ghcr.io"
        );
    }

    #[test]
    fn resolve_registry_server_prefers_explicit_override() {
        assert_eq!(
            resolve_registry_server(
                "ghcr.io/demo/private:1",
                Some("registry.example.com")
            ),
            "registry.example.com"
        );
    }
}
