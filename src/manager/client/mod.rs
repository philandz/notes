//! Outbound gRPC: identity (org role, module switch).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use tonic::transport::Channel;
use tonic::Status;

use crate::pb::service::identity::identity_service_client::IdentityServiceClient;
use crate::pb::service::identity::{GetOrgRoleRequest, IsModuleEnabledRequest};
use crate::pb::shared::organization::OrgRole;

/// The caller's role in an org (ADR-0001 §4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    None,
    Owner,
    Admin,
    Member,
}

impl Role {
    pub fn is_member(self) -> bool {
        self != Role::None
    }
    /// Owner/Admin: edit any item, assign people, handle ownerless items.
    pub fn manages(self) -> bool {
        matches!(self, Role::Owner | Role::Admin)
    }
}

/// What planner needs to know about orgs. Identity implements it; tests use a fake.
#[async_trait]
pub trait OrgDirectory: Send + Sync {
    async fn role(&self, user_id: &str, org_id: &str) -> Result<Role, Status>;
    async fn module_enabled(&self, org_id: &str, module: &str) -> Result<bool, Status>;
}

const MODULE_CACHE_TTL: Duration = Duration::from_secs(30);

pub struct IdentityClient {
    inner: IdentityServiceClient<Channel>,
    modules: Mutex<HashMap<(String, String), (bool, Instant)>>,
}

impl IdentityClient {
    /// Lazy channel: identity may start after planner.
    pub fn connect_lazy(url: &str) -> anyhow::Result<Self> {
        let channel = Channel::from_shared(url.to_string())
            .map_err(|e| anyhow::anyhow!("invalid IDENTITY_GRPC_URL: {e}"))?
            .connect_lazy();
        Ok(Self {
            inner: IdentityServiceClient::new(channel),
            modules: Mutex::new(HashMap::new()),
        })
    }
}

#[async_trait]
impl OrgDirectory for IdentityClient {
    async fn role(&self, user_id: &str, org_id: &str) -> Result<Role, Status> {
        let resp = self
            .inner
            .clone()
            .get_org_role(GetOrgRoleRequest {
                user_id: user_id.to_string(),
                org_id: org_id.to_string(),
            })
            .await?
            .into_inner();
        Ok(
            match OrgRole::try_from(resp.role).unwrap_or(OrgRole::OrNone) {
                OrgRole::OrOwner => Role::Owner,
                OrgRole::OrAdmin => Role::Admin,
                OrgRole::OrMember => Role::Member,
                OrgRole::OrNone => Role::None,
            },
        )
    }

    async fn module_enabled(&self, org_id: &str, module: &str) -> Result<bool, Status> {
        let key = (org_id.to_string(), module.to_string());
        if let Some((on, at)) = self.modules.lock().expect("cache lock").get(&key) {
            if at.elapsed() < MODULE_CACHE_TTL {
                return Ok(*on);
            }
        }
        let on = self
            .inner
            .clone()
            .is_module_enabled(IsModuleEnabledRequest {
                org_id: org_id.to_string(),
                module_key: module.to_string(),
            })
            .await?
            .into_inner()
            .enabled;
        self.modules
            .lock()
            .expect("cache lock")
            .insert(key, (on, Instant::now()));
        Ok(on)
    }
}
