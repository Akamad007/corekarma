mod account_capacity;
mod api;
mod batches;
mod catalog;
mod console;
mod console_admin;
mod console_catalog;
mod console_database;
mod console_password;
mod console_sessions;
mod consumer_tokens;
pub mod control;
mod database_tables;
mod db;
mod dispatch_profiles;
mod http_body;
mod machines;
mod migrations;
mod oidc;
mod operator_access;
pub mod payments;
mod peers;
mod pki;
mod postgres;
mod provider_capacity;
mod readiness;
mod registration;
mod scheduler;
mod transport;
mod usage_statement;
use std::{path::PathBuf, sync::Arc};
#[derive(Clone)]
pub(crate) struct App {
    oidc: Option<Arc<oidc::Oidc>>,
    payment: Option<Arc<dyn payments::PaymentProvider>>,
    #[cfg(test)]
    exchange_fixture: bool,
    contribution_credits: bool,
    gpu_results: bool,
    owner_gpus: dispatch_profiles::OwnerGpus,
    recovery_s: u16,
    scheduler: Arc<scheduler::Health>,
    pg: sqlx::PgPool,
    signer: Arc<ed25519_dalek::SigningKey>,
    publisher: ed25519_dalek::VerifyingKey,
    dir: PathBuf,
}
mod billing;
mod gpu_memory;

mod limits;
mod observability;
mod payment_operations;
#[cfg(test)]
mod qualification;
#[cfg(test)]
mod result_billing_tests;
