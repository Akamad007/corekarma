use crate::clock::UtcInstant;
use schemars::JsonSchema;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineSearch {
    /// Match part of an owned machine's display name or ID, ignoring case.
    pub q: Option<String>,
    /// Continue with next_after from the previous response and the same query.
    pub after: Option<Uuid>,
    /// Select exactly one owned machine by UUID, without search or pagination.
    pub id: Option<Uuid>,
}

#[derive(Debug, Deserialize, Serialize, JsonSchema)]
#[serde(deny_unknown_fields)]
pub struct MachineName {
    /// Supply a display name of up to 64 characters, or an empty string to clear it.
    pub label: String,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct Machine {
    pub id: Uuid,
    pub label: Option<String>,
    pub last_seen: Option<UtcInstant>,
    pub online: bool,
    pub revoked: bool,
    pub draining: bool,
}

#[derive(Debug, Deserialize, Serialize)]
pub struct MachinePage {
    pub machines: Vec<Machine>,
    pub next_after: Option<Uuid>,
    pub can_rename: bool,
}
