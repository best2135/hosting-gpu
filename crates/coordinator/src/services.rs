//! Always-on services: the desired state the coordinator stores, and what it serves.

use protocol::{
    CreateService, HostId, HostSpec, HostStatus, Service, ServiceAssignment, ServiceId,
    ServiceReport, ServiceSpec, ServiceState, UnixMs, UserLogin,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::jobs::{safe_relative, validate_constraints, validate_image};

/// Room left in an agent message for the rest of a host's services.
const MAX_ASSIGNMENT_BYTES: usize = 32 * 1024;

/// What someone asked a service to be. Stored as JSON.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ServiceRecord {
    pub id: ServiceId,
    pub name: String,
    pub owner: UserLogin,
    pub host: HostId,
    pub spec: ServiceSpec,
    pub running: bool,
    pub revision: u32,
    pub created_at: UnixMs,
    pub updated_at: UnixMs,
}

/// A change someone asked for through the API.
#[derive(Debug)]
pub enum ServiceChange {
    Create(CreateService),
    Redeploy(ServiceId, CreateService),
    Act(ServiceId, ServiceAction),
    Delete(ServiceId),
}

#[derive(Debug)]
pub enum ServiceError {
    NotFound,
    /// Only the service's creator and its host's owner may change it.
    Forbidden,
    Invalid(String),
    Internal(anyhow::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceAction {
    Start,
    Stop,
    /// Replaces the container, keeping its `/data` volume.
    Restart,
}

impl ServiceRecord {
    pub fn new(request: CreateService, owner: UserLogin, now: UnixMs) -> Result<Self, String> {
        let record = ServiceRecord {
            id: ServiceId(Uuid::new_v4()),
            name: request.name.trim().to_owned(),
            owner,
            host: request.host,
            spec: request.spec,
            running: true,
            revision: 1,
            created_at: now,
            updated_at: now,
        };
        record.validate()?;
        Ok(record)
    }

    /// A redeploy: the new name, host and spec, running, in a new container.
    pub fn redeploy(&self, request: CreateService, now: UnixMs) -> Result<Self, String> {
        let record = ServiceRecord {
            name: request.name.trim().to_owned(),
            host: request.host,
            spec: request.spec,
            running: true,
            revision: self.revision + 1,
            updated_at: now,
            ..self.clone()
        };
        record.validate()?;
        Ok(record)
    }

    pub fn act(&self, action: ServiceAction, now: UnixMs) -> Self {
        let (running, revision) = match action {
            ServiceAction::Start => (true, self.revision),
            ServiceAction::Stop => (false, self.revision),
            ServiceAction::Restart => (true, self.revision + 1),
        };
        ServiceRecord {
            running,
            revision,
            updated_at: now,
            ..self.clone()
        }
    }

    fn validate(&self) -> Result<(), String> {
        if self.name.is_empty() || self.name.chars().count() > 80 {
            return Err("name must be 1 to 80 characters".into());
        }
        validate_image(&self.spec.image)?;
        validate_constraints(&self.spec.env, None)?;
        if let Some(input) = self
            .spec
            .inputs
            .iter()
            .find(|input| !safe_relative(&input.rel_path))
        {
            return Err(format!("unsafe input path {:?}", input.rel_path));
        }
        let size = serde_json::to_vec(&self.assignment()).map_or(usize::MAX, |json| json.len());
        if size > MAX_ASSIGNMENT_BYTES {
            return Err(format!(
                "service is {size} bytes, over the {MAX_ASSIGNMENT_BYTES}-byte limit; upload fewer files or shorter env"
            ));
        }
        Ok(())
    }

    /// Whether `host` can run this service at all.
    pub fn check_host(&self, host: &HostSpec) -> Result<(), String> {
        if !host.capabilities.docker {
            return Err(format!("{} has no Docker", host.hostname));
        }
        if self.spec.use_gpu && !host.capabilities.docker_gpu {
            return Err(format!("Docker on {} cannot use GPUs", host.hostname));
        }
        Ok(())
    }

    pub fn assignment(&self) -> ServiceAssignment {
        ServiceAssignment {
            id: self.id,
            revision: self.revision,
            name: self.name.clone(),
            spec: self.spec.clone(),
            running: self.running,
        }
    }

    /// Only a report about this revision describes the container it wants.
    pub fn view(&self, host: HostStatus, report: Option<&ServiceReport>) -> Service {
        let report = report.filter(|r| r.revision == self.revision);
        let state = match (host, report) {
            (HostStatus::Offline, _) => ServiceState::HostOffline,
            (HostStatus::Paused, _) => ServiceState::HostPaused,
            (_, Some(report)) => report.state,
            (_, None) if self.running => ServiceState::Starting,
            (_, None) => ServiceState::Stopped,
        };
        Service {
            id: self.id,
            name: self.name.clone(),
            owner: self.owner.clone(),
            host: self.host,
            spec: self.spec.clone(),
            running: self.running,
            revision: self.revision,
            created_at: self.created_at,
            updated_at: self.updated_at,
            state,
            restart_count: report.map_or(0, |r| r.restart_count),
            exit_code: report.and_then(|r| r.exit_code),
            started_at: report.and_then(|r| r.started_at),
            error: report.and_then(|r| r.error.clone()),
        }
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use protocol::{EnvVar, HostId};

    use super::*;
    use crate::registry::tests::{alice, spec};

    pub fn request(host: HostId) -> CreateService {
        CreateService {
            name: "Jinx".into(),
            host,
            spec: ServiceSpec {
                image: "node:22-alpine".into(),
                command: vec!["node".into(), "bot.js".into()],
                env: vec![EnvVar {
                    key: "DISCORD_TOKEN".into(),
                    value: "abc".into(),
                }],
                inputs: vec![],
                use_gpu: false,
                persist_data: true,
            },
        }
    }

    #[test]
    fn records_validate_and_actions_bump_revisions_only_to_replace_containers() {
        let host = HostId(Uuid::from_u128(1));
        let record = ServiceRecord::new(request(host), alice(), 10).unwrap();
        assert_eq!((record.running, record.revision), (true, 1));

        let mut bad = request(host);
        bad.spec.image = "two words".into();
        assert!(ServiceRecord::new(bad, alice(), 10).is_err());
        let mut bad = request(host);
        bad.name = "  ".into();
        assert!(ServiceRecord::new(bad, alice(), 10).is_err());

        let stopped = record.act(ServiceAction::Stop, 20);
        assert_eq!((stopped.running, stopped.revision), (false, 1));
        let started = stopped.act(ServiceAction::Start, 30);
        assert_eq!((started.running, started.revision), (true, 1));
        let restarted = started.act(ServiceAction::Restart, 40);
        assert_eq!((restarted.running, restarted.revision), (true, 2));
        let redeployed = stopped.redeploy(request(host), 50).unwrap();
        assert_eq!((redeployed.running, redeployed.revision), (true, 2));
        assert_eq!(redeployed.created_at, 10);
    }

    #[test]
    fn hosts_without_docker_or_gpu_passthrough_are_refused() {
        let host = HostId(Uuid::from_u128(1));
        let mut record = ServiceRecord::new(request(host), alice(), 0).unwrap();
        let mut box_spec = spec("laptop");
        assert!(record.check_host(&box_spec).is_err());
        box_spec.capabilities.docker = true;
        assert!(
            record.check_host(&box_spec).is_ok(),
            "a CPU-only host is fine"
        );
        record.spec.use_gpu = true;
        assert!(record.check_host(&box_spec).is_err());
    }

    #[test]
    fn the_view_follows_the_host_then_the_report_for_this_revision() {
        let host = HostId(Uuid::from_u128(1));
        let record = ServiceRecord::new(request(host), alice(), 0).unwrap();
        let report = ServiceReport {
            id: record.id,
            revision: 1,
            state: ServiceState::Restarting,
            restart_count: 3,
            exit_code: Some(1),
            started_at: Some(5),
            error: None,
        };
        let view = record.view(HostStatus::Idle, Some(&report));
        assert_eq!(
            (view.state, view.restart_count),
            (ServiceState::Restarting, 3)
        );
        assert_eq!(
            record.view(HostStatus::Offline, Some(&report)).state,
            ServiceState::HostOffline
        );
        assert_eq!(
            record.view(HostStatus::Paused, Some(&report)).state,
            ServiceState::HostPaused
        );
        let old = ServiceReport {
            revision: 0,
            ..report
        };
        assert_eq!(
            record.view(HostStatus::Idle, Some(&old)).state,
            ServiceState::Starting
        );
        assert_eq!(
            record
                .act(ServiceAction::Stop, 1)
                .view(HostStatus::Busy, None)
                .state,
            ServiceState::Stopped
        );
    }
}
