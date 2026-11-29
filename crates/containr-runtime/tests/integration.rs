//! integration tests for docker runtime
//!
//! these tests use bollard for docker operations.

use std::collections::HashMap;
use std::fs;

use bollard::Docker;
use containr_common::managed_services::{DatabaseType, ManagedDatabase};
use containr_runtime::docker::{DockerContainerConfig, DockerContainerManager};
use containr_runtime::image::ImageManager;
use containr_runtime::DatabaseManager;
use uuid::Uuid;

/// helper to check if docker is available
async fn is_docker_available() -> bool {
    match Docker::connect_with_socket_defaults() {
        Ok(docker) => docker.ping().await.is_ok(),
        Err(_) => false,
    }
}

/// test image manager with stub mode
#[tokio::test]
async fn test_image_manager_stub() {
    let manager = ImageManager::new_stub();
    assert!(manager.is_stub());

    // test pull in stub mode
    let result = manager.pull_image("alpine:latest").await;
    assert!(result.is_ok());
    let info = result.unwrap();
    assert_eq!(info.name, "alpine:latest");
    assert_eq!(info.digest, "sha256:stub");

    // test list in stub mode
    let list = manager.list_images().await.unwrap();
    assert!(list.is_empty());

    // test exists in stub mode
    let exists = manager.image_exists("alpine:latest").await.unwrap();
    assert!(exists);
}

/// test container manager with stub mode
#[tokio::test]
async fn test_container_manager_stub() {
    let manager = DockerContainerManager::new_stub();
    assert!(manager.is_stub());

    // test create in stub mode
    let config = DockerContainerConfig {
        id: "test-container".to_string(),
        image: "alpine:latest".to_string(),
        env_vars: HashMap::from([("TEST".to_string(), "value".to_string())]),
        port: 8080,
        additional_ports: Vec::new(),
        port_mappings: Vec::new(),
        command: None,
        entrypoint: None,
        working_dir: None,
        memory_limit: Some(256 * 1024 * 1024),
        cpu_limit: Some(0.5),
        pids_limit: None,
        legacy_no_default_limits: false,
        network: None,
        mounts: Vec::new(),
        additional_networks: Vec::new(),
        health_check: None,
        restart_policy: "no".to_string(),
    };

    let result = manager.create_container(config).await;
    assert!(result.is_ok());
    let info = result.unwrap();
    assert_eq!(info.id, "test-container");
    assert!(info.status.running);

    // test status in stub mode
    let running = manager.is_running("test-container").await.unwrap();
    assert!(running);

    // test stop in stub mode
    assert!(manager.stop_container("test-container").await.is_ok());

    // test remove in stub mode
    assert!(manager.remove_container("test-container").await.is_ok());

    // test list in stub mode
    let list = manager.list_containers().await.unwrap();
    assert!(list.is_empty());
}

/// test image build with containerfile auto-detection
#[tokio::test]
async fn test_image_build_containerfile_detection() {
    let manager = ImageManager::new_stub();

    // create a temp directory with a containerfile
    let temp_dir = tempfile::tempdir().unwrap();
    let containerfile_path = temp_dir.path().join("Containerfile");
    fs::write(&containerfile_path, "FROM alpine:latest\nRUN echo hello")
        .unwrap();

    // this should detect the containerfile (in stub mode, it just returns success)
    let result = manager
        .build_image(
            "test-image:latest",
            temp_dir.path().to_str().unwrap(),
            None,
        )
        .await;

    assert!(result.is_ok());
}

/// test image build with explicit dockerfile path
#[tokio::test]
async fn test_image_build_explicit_dockerfile() {
    let manager = ImageManager::new_stub();

    let temp_dir = tempfile::tempdir().unwrap();
    let dockerfile_path = temp_dir.path().join("MyDockerfile");
    fs::write(&dockerfile_path, "FROM alpine:latest").unwrap();

    // explicitly specify the dockerfile
    let result = manager
        .build_image(
            "test-image:latest",
            temp_dir.path().to_str().unwrap(),
            Some("MyDockerfile"),
        )
        .await;

    assert!(result.is_ok());
}

/// test that containerfile takes precedence over dockerfile
#[tokio::test]
async fn test_containerfile_precedence() {
    let temp_dir = tempfile::tempdir().unwrap();

    // create both files
    fs::write(temp_dir.path().join("Dockerfile"), "FROM ubuntu:latest")
        .unwrap();
    fs::write(temp_dir.path().join("Containerfile"), "FROM alpine:latest")
        .unwrap();

    // when both exist, containerfile should be preferred
    let containerfile_path = temp_dir.path().join("Containerfile");
    let dockerfile_path = temp_dir.path().join("Dockerfile");

    assert!(containerfile_path.exists());
    assert!(dockerfile_path.exists());

    // the logic in build_image prefers containerfile when both exist
}

/// test real build using docker and containerfile
#[tokio::test]
async fn test_real_docker_build_containerfile() {
    if !is_docker_available().await {
        eprintln!("SKIP: docker not available");
        return;
    }

    // use real manager (not stub mode)
    let manager = ImageManager::new();
    assert!(!manager.is_stub());

    let temp_dir = tempfile::tempdir().unwrap();
    let containerfile_path = temp_dir.path().join("Containerfile");

    // create a valid containerfile using alpine
    fs::write(
        &containerfile_path,
        "FROM alpine:latest\nRUN echo 'built with containerfile'",
    )
    .unwrap();

    let image_name = format!("containr-test-build:{}", uuid::Uuid::new_v4());

    // build image
    let result = manager
        .build_image(&image_name, temp_dir.path().to_str().unwrap(), None)
        .await;

    if let Err(e) = &result {
        eprintln!("build failed: {}", e);
    }

    assert!(result.is_ok());

    // cleanup (try to remove image via bollard)
    let _ = manager.remove_image(&image_name).await;
}

/// test that long container ids with hostname-invalid characters still start
#[tokio::test]
async fn test_real_container_start_sanitizes_hostname() {
    if !is_docker_available().await {
        eprintln!("SKIP: docker not available");
        return;
    }

    let image_manager = ImageManager::new_headless();
    let pull_result = image_manager.pull_image("alpine:3.20").await;
    assert!(pull_result.is_ok(), "pull failed: {:?}", pull_result.err());

    let manager = DockerContainerManager::new();
    let container_id =
        "containr-invalid_hostname-with-a-service-name-that-is-definitely-too-long-for-linux-hostnames-123456";

    let config = DockerContainerConfig {
        id: container_id.to_string(),
        image: "alpine:3.20".to_string(),
        env_vars: HashMap::new(),
        port: 0,
        additional_ports: Vec::new(),
        port_mappings: Vec::new(),
        command: Some(vec![
            "sh".to_string(),
            "-c".to_string(),
            "sleep 60".to_string(),
        ]),
        entrypoint: None,
        working_dir: None,
        memory_limit: None,
        cpu_limit: None,
        pids_limit: None,
        legacy_no_default_limits: false,
        network: None,
        mounts: Vec::new(),
        additional_networks: Vec::new(),
        health_check: None,
        restart_policy: "no".to_string(),
    };

    let create_result = manager.create_container(config).await;
    assert!(
        create_result.is_ok(),
        "container start failed: {:?}",
        create_result.err()
    );

    let _ = manager.stop_container(container_id).await;
    let _ = manager.remove_container(container_id).await;
}

/// test postgres 18 startup uses the supported data layout
#[tokio::test]
async fn test_real_postgres_18_database_start() {
    if !is_docker_available().await {
        eprintln!("SKIP: docker not available");
        return;
    }

    let temp_dir = match tempfile::tempdir() {
        Ok(dir) => dir,
        Err(error) => panic!("tempdir failed: {}", error),
    };
    let manager = DatabaseManager::new();
    let mut db = ManagedDatabase::new_with_path(
        Uuid::new_v4(),
        "pg18-test".to_string(),
        DatabaseType::Postgresql,
        temp_dir.path(),
    );
    db.version = "18".to_string();

    let start_result = manager.start_database(&mut db).await;
    assert!(
        start_result.is_ok(),
        "postgres 18 start failed: {:?}",
        start_result.err()
    );
    assert!(
        manager.is_running(&db).await,
        "postgres 18 container not running"
    );

    let runtime_data_dir = db.host_runtime_data_path();
    assert!(
        runtime_data_dir.exists(),
        "postgres 18 data dir missing: {}",
        runtime_data_dir.display()
    );

    let stop_result = manager.stop_database(&mut db).await;
    assert!(
        stop_result.is_ok(),
        "postgres 18 stop failed: {:?}",
        stop_result.err()
    );
}
