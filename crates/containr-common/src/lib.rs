//! containr-common: shared types and database models for the containr paas platform

pub mod access_gate;
pub mod config;
pub mod db;
pub mod encryption;
pub mod error;
pub mod git_url;
pub mod managed_services;
pub mod models;
pub mod resource_limits;
pub mod scrub;
pub mod service_inventory;

pub use config::{Config, DatabaseConfig, LoggingConfig};
pub use db::Database;
pub use encryption::{
    decrypt, derive_key, encrypt, generate_secret, is_weak_secret,
};
pub use error::{Error, Result};
pub use managed_services::{
    DatabaseType, ManagedDatabase, ServiceStatus, StorageBucket,
};
pub use models::HttpRequestLog;
pub use service_inventory::{
    ServiceInventoryItem, ServiceResourceKind, ServiceRuntimeStatus,
};
