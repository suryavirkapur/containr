//! shared resource-limit resolution for app and managed containers

use serde::{Deserialize, Serialize};

use crate::config::RuntimeConfig;

/// where an effective container limit came from
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ResourceLimitSource {
    /// explicitly configured on the service
    Explicit,
    /// containr's configurable fallback for services created after the upgrade
    Fallback,
    /// no limit is applied
    None,
    /// no limit is applied because the service predates fallback limits
    LegacyNone,
}

impl ResourceLimitSource {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Explicit => "explicit",
            Self::Fallback => "fallback",
            Self::None => "none",
            Self::LegacyNone => "legacy_none",
        }
    }
}

/// effective docker resource limits and their provenance
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResourceLimitResolution {
    pub memory_limit_bytes: Option<u64>,
    pub cpu_limit: Option<f64>,
    pub pids_limit: Option<i64>,
    pub memory_source: ResourceLimitSource,
    pub cpu_source: ResourceLimitSource,
    pub pids_source: ResourceLimitSource,
}

fn resolve_one<T: Copy>(
    explicit: Option<T>,
    fallback: Option<T>,
    fallback_allowed: bool,
    legacy_no_default_limits: bool,
) -> (Option<T>, ResourceLimitSource) {
    if explicit.is_some() {
        return (explicit, ResourceLimitSource::Explicit);
    }
    if fallback_allowed {
        if fallback.is_some() {
            return (fallback, ResourceLimitSource::Fallback);
        }
        return (None, ResourceLimitSource::None);
    }
    if legacy_no_default_limits {
        return (None, ResourceLimitSource::LegacyNone);
    }
    (None, ResourceLimitSource::None)
}

/// resolves explicit service limits against the configurable fallback.
/// explicit values always win. legacy services receive no fallback. managed
/// databases pass `include_pids_fallback = false` because postgres forks one
/// process per connection; an explicit service pids limit still applies.
pub fn resolve_resource_limits(
    memory_limit_bytes: Option<u64>,
    cpu_limit: Option<f64>,
    pids_limit: Option<i64>,
    legacy_no_default_limits: bool,
    defaults: &RuntimeConfig,
    include_pids_fallback: bool,
) -> ResourceLimitResolution {
    let fallback_allowed =
        defaults.fallback_limits_enabled && !legacy_no_default_limits;
    let (memory_limit_bytes, memory_source) = resolve_one(
        memory_limit_bytes,
        Some(defaults.default_memory_limit_mb * 1024 * 1024),
        fallback_allowed,
        legacy_no_default_limits,
    );
    let (cpu_limit, cpu_source) = resolve_one(
        cpu_limit,
        Some(defaults.default_cpu_limit),
        fallback_allowed,
        legacy_no_default_limits,
    );
    let pids_fallback = include_pids_fallback.then_some(defaults.pids_limit);
    let (pids_limit, pids_source) = resolve_one(
        pids_limit,
        pids_fallback,
        fallback_allowed,
        legacy_no_default_limits,
    );

    ResourceLimitResolution {
        memory_limit_bytes,
        cpu_limit,
        pids_limit,
        memory_source,
        cpu_source,
        pids_source,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_service_gets_fallback_defaults() {
        let resolved = resolve_resource_limits(
            None,
            None,
            None,
            false,
            &RuntimeConfig::default(),
            true,
        );

        assert_eq!(resolved.memory_limit_bytes, Some(2048 * 1024 * 1024));
        assert_eq!(resolved.cpu_limit, Some(2.0));
        assert_eq!(resolved.pids_limit, Some(512));
        assert_eq!(resolved.memory_source, ResourceLimitSource::Fallback);
        assert_eq!(resolved.cpu_source, ResourceLimitSource::Fallback);
        assert_eq!(resolved.pids_source, ResourceLimitSource::Fallback);
    }

    #[test]
    fn legacy_uncapped_service_stays_uncapped() {
        let resolved = resolve_resource_limits(
            None,
            None,
            None,
            true,
            &RuntimeConfig::default(),
            true,
        );

        assert_eq!(resolved.memory_limit_bytes, None);
        assert_eq!(resolved.cpu_limit, None);
        assert_eq!(resolved.pids_limit, None);
        assert_eq!(resolved.memory_source, ResourceLimitSource::LegacyNone);
        assert_eq!(resolved.cpu_source, ResourceLimitSource::LegacyNone);
        assert_eq!(resolved.pids_source, ResourceLimitSource::LegacyNone);
    }

    #[test]
    fn explicit_limits_always_win() {
        let resolved = resolve_resource_limits(
            Some(256 * 1024 * 1024),
            Some(0.5),
            Some(128),
            true,
            &RuntimeConfig::default(),
            true,
        );

        assert_eq!(resolved.memory_limit_bytes, Some(256 * 1024 * 1024));
        assert_eq!(resolved.cpu_limit, Some(0.5));
        assert_eq!(resolved.pids_limit, Some(128));
        assert_eq!(resolved.memory_source, ResourceLimitSource::Explicit);
        assert_eq!(resolved.cpu_source, ResourceLimitSource::Explicit);
        assert_eq!(resolved.pids_source, ResourceLimitSource::Explicit);
    }

    #[test]
    fn config_switch_disables_fallback_defaults() {
        let config = RuntimeConfig {
            fallback_limits_enabled: false,
            ..RuntimeConfig::default()
        };
        let resolved =
            resolve_resource_limits(None, None, None, false, &config, true);

        assert_eq!(resolved.memory_limit_bytes, None);
        assert_eq!(resolved.cpu_limit, None);
        assert_eq!(resolved.pids_limit, None);
        assert_eq!(resolved.memory_source, ResourceLimitSource::None);
        assert_eq!(resolved.cpu_source, ResourceLimitSource::None);
        assert_eq!(resolved.pids_source, ResourceLimitSource::None);
    }

    #[test]
    fn managed_database_pids_fallback_is_not_applied() {
        let resolved = resolve_resource_limits(
            None,
            None,
            None,
            false,
            &RuntimeConfig::default(),
            false,
        );

        assert_eq!(resolved.memory_limit_bytes, Some(2048 * 1024 * 1024));
        assert_eq!(resolved.cpu_limit, Some(2.0));
        assert_eq!(resolved.pids_limit, None);
        assert_eq!(resolved.pids_source, ResourceLimitSource::None);

        let explicit = resolve_resource_limits(
            None,
            None,
            Some(1024),
            false,
            &RuntimeConfig::default(),
            false,
        );
        assert_eq!(explicit.pids_limit, Some(1024));
        assert_eq!(explicit.pids_source, ResourceLimitSource::Explicit);
    }
}
