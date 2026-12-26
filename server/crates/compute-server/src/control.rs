use crate::{App, api, db, operator_access, pki, transport};
use anyhow::{Context, Result, ensure};
use clap::{Parser, Subcommand, ValueEnum};
use compute_protocol::{crypto, domain::digest};
use rand::RngCore;
use sqlx::postgres::PgPoolOptions;
use std::{
    fs,
    io::{IsTerminal, Read},
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::net::{TcpListener, TcpStream};
use tokio_rustls::TlsAcceptor;
use uuid::Uuid;

#[derive(Parser)]
pub struct Args {
    #[command(flatten)]
    database: crate::postgres::Database,
    #[command(subcommand)]
    action: Cmd,
}
#[derive(Subcommand)]
enum Cmd {
    /// Prepare the dedicated Docker database and exit. Never bind a listener.
    ContainerMigrate {
        #[arg(long)]
        pki: PathBuf,
        #[arg(long, env = "POOL_EXPECTED_CA_SHA256")]
        expected_ca_sha256: Option<String>,
    },
    /// Apply embedded PostgreSQL migrations and exit without starting the server.
    Migrate {
        /// Read history only. Exit nonzero for pending or incompatible migrations.
        #[arg(long)]
        check: bool,
        /// Also grant DML to the existing pool_runtime role in external mode.
        #[arg(long, conflicts_with = "check")]
        grant_runtime: bool,
    },
    /// Check the listener and database without changing either.
    HealthCheck {
        #[arg(long, default_value = "127.0.0.1:9443")]
        address: SocketAddr,
        /// Check HTTPS /ready on loopback using this pool CA.
        #[arg(long)]
        ca: Option<PathBuf>,
        /// Certificate name for the HTTPS check. The TCP destination stays on loopback.
        #[arg(long, env = "POOL_TLS_HOST", default_value = "localhost")]
        tls_host: String,
    },
    InitPki {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long, default_value = "localhost")]
        host: String,
    },
    /// Issue a fresh server leaf under the existing CA and server key.
    RenewServerCert {
        #[arg(long)]
        dir: PathBuf,
        #[arg(long)]
        host: String,
    },
    MapOidc {
        account: Uuid,
        issuer: String,
        subject: String,
    },
    /// Remove this mapping and revoke its scoped API tokens and browser sessions.
    UnmapOidc {
        account: Uuid,
        issuer: String,
        subject: String,
    },
    /// Check contribution balances, active holds, and settlement journals without writing to PostgreSQL.
    ReconcileCredits,
    /// Check test payment balances, reservations, and ledger provenance without calling Stripe.
    AuditPaymentLedger,
    PoolMember {
        /// Withdraw access and request termination of active exchange attempts.
        #[arg(long)]
        remove: bool,
        account: Uuid,
        pool: String,
    },
    AccountAccess {
        account: Uuid,
        #[arg(value_enum)]
        access: AccountAccess,
        /// Emergency suspension only. Permit disabling the last browser administrator.
        #[arg(long)]
        allow_adminless: bool,
    },
    Account {
        #[arg(long)]
        name: String,
    },
    /// Set an existing account's browser password and role. Invalidates its password sessions.
    ConsolePassword {
        #[arg(long)]
        account: Uuid,
        /// Read the password from an owner-only regular file.
        #[arg(
            long,
            required_unless_present = "password_stdin",
            conflicts_with = "password_stdin"
        )]
        password_file: Option<PathBuf>,
        /// Read the password from a pipe or redirected stdin, up to 1024 UTF-8 bytes plus a line ending.
        #[arg(long)]
        password_stdin: bool,
        /// Assign or retain administrator access. Required for administrator resets.
        #[arg(long, conflicts_with = "demote")]
        admin: bool,
        /// Explicitly change an administrator to a customer during password reset.
        #[arg(long)]
        demote: bool,
    },
    Token {
        #[arg(long)]
        account: Uuid,
        #[arg(long, value_enum)]
        scope: Scope,
        #[arg(long)]
        out: PathBuf,
    },
    /// Pin the verified Ed25519 public key of an enrolled machine's supervisor.
    TrustSupervisor {
        node: Uuid,
        #[arg(
            required_unless_present = "public_key_stdin",
            conflicts_with = "public_key_stdin"
        )]
        public_key_file: Option<PathBuf>,
        /// Read one 64-character hexadecimal public key from redirected stdin.
        #[arg(long)]
        public_key_stdin: bool,
    },
    RevokeNode {
        node: Uuid,
    },
    Serve {
        #[arg(long)]
        pki: PathBuf,
        #[arg(long)]
        publisher: PathBuf,
        #[arg(long, default_value = "127.0.0.1:9443")]
        bind: SocketAddr,
        /// Initialize a new PKI at first start using this certificate name.
        #[arg(long)]
        init_host: Option<String>,
        /// Require this existing pool CA's SHA-256 fingerprint (DER) before accessing the database.
        #[arg(long, env = "POOL_EXPECTED_CA_SHA256")]
        expected_ca_sha256: Option<String>,
        /// Enable contribution-credit execution on approved CPU providers.
        #[arg(long, env = "POOL_ENABLE_CONTRIBUTION_CREDITS", default_value_t = false, action = clap::ArgAction::Set)]
        contribution_credits: bool,
        /// Also permit credit-funded verified vector results on explicitly approved GPUs.
        #[arg(long, env = "POOL_ENABLE_GPU_RESULTS", default_value_t = false, action = clap::ArgAction::Set)]
        gpu_results: bool,
        /// Permit owner-only NVIDIA jobs on a qualified node and physical GPU.
        /// Repeat NODE_UUID=GPU-UUID for each approved pair. Disabled by default.
        #[arg(
            long,
            env = "POOL_OWNER_GPUS",
            value_delimiter = ',',
            value_name = "NODE_UUID=GPU-UUID"
        )]
        owner_gpu: Vec<crate::dispatch_profiles::OwnerGpu>,
    },
}
#[derive(Clone, ValueEnum)]
enum AccountAccess {
    Enabled,
    Disabled,
}

#[derive(Clone, ValueEnum)]
enum Scope {
    /// Submit and manage jobs for one hour.
    Consumer,
    /// Monitor jobs and usage for one hour without write access.
    ConsumerRead,
    Catalog,
    Metrics,
    Audit,
    Enroll,
}
async fn issue_operator_token(
    pg: &sqlx::PgPool,
    account: Uuid,
    scope: Scope,
    out: &Path,
) -> Result<()> {
    let mut secret = [0; 32];
    rand::rngs::OsRng.fill_bytes(&mut secret);
    let secret = hex::encode(secret);
    let (scope, minutes) = match scope {
        Scope::Enroll => ("enroll", 10),
        Scope::Consumer => ("consumer", 60),
        Scope::ConsumerRead => ("consumer_read", 60),
        Scope::Catalog => ("catalog", 30),
        Scope::Metrics => ("metrics", 1440),
        Scope::Audit => ("audit", 30),
    };
    let mut tx = pg.begin().await?;
    let active = sqlx::query("SELECT id FROM accounts WHERE id=$1 AND NOT disabled FOR UPDATE")
        .bind(account)
        .fetch_optional(&mut *tx)
        .await?;
    ensure!(active.is_some(), "account unavailable");
    if crate::consumer_tokens::READ_SCOPES.contains(&scope) {
        crate::consumer_tokens::reserve_slot(&mut tx, account).await?;
    } else if scope == "enroll" {
        db::check_enrollment_quota(&mut tx, account).await?;
    }
    let token_id: Uuid = sqlx::query_scalar(
        "INSERT INTO tokens(digest,account,scope,expires)
                 VALUES($1,$2,$3,clock_timestamp()+make_interval(mins=>$4)) RETURNING management_id",
    )
    .bind(digest(secret.as_bytes()))
    .bind(account)
    .bind(scope)
    .bind(minutes)
    .fetch_one(&mut *tx)
    .await?;
    operator_access::record(
        &mut tx,
        "tokens",
        "token.issued",
        account,
        serde_json::json!({"token_id":token_id,"scope":scope,"lifetime_minutes":minutes}),
    )
    .await?;
    pki::private(out, secret)?;
    tx.commit().await?;
    Ok(())
}

pub async fn run() -> Result<()> {
    let args = Args::parse();
    let serving = matches!(&args.action, Cmd::Serve { .. });
    match run_command(args).await {
        Err(error) if serving => Err(startup_failure(&error)),
        result => result.map_err(operator_failure),
    }
}

// Discard the source chain before returning to main. Driver messages, URLs and
// third-party error contexts can contain credentials even in their Debug form.
fn connection_failure(error: sqlx::Error) -> anyhow::Error {
    if error.to_string().contains("does not support TLS") {
        anyhow::anyhow!("PostgreSQL does not support TLS. Enable TLS on the database server.")
    } else if matches!(error, sqlx::Error::Tls(_))
        || matches!(&error, sqlx::Error::Io(source) if source.kind() == std::io::ErrorKind::InvalidData)
    {
        anyhow::anyhow!("PostgreSQL TLS failed. Check the certificate chain and database hostname.")
    } else {
        anyhow::anyhow!("PostgreSQL connection failed. Check network, TLS, database and login.")
    }
}

// The CLI can run under systemd too. A PostgreSQL DETAIL or trigger error
// can include a submitted value or an entire row. Keep typed remedies only.
fn operator_failure(error: anyhow::Error) -> anyhow::Error {
    if error.is::<sqlx::migrate::MigrateError>() {
        return anyhow::anyhow!(
            "PostgreSQL migration failed. Run migrate --check and review schema ownership."
        );
    }
    let Some(driver) = error.downcast_ref::<sqlx::Error>() else {
        return error;
    };
    if let Some(context) = error.downcast_ref::<&'static str>() {
        return anyhow::Error::msg(*context);
    }
    match driver {
        sqlx::Error::Database(db) if db.is_unique_violation() => {
            anyhow::anyhow!(
                "A matching record already exists. Check the existing record before retrying."
            )
        }
        sqlx::Error::Database(db) if db.is_foreign_key_violation() => {
            anyhow::anyhow!("PostgreSQL rejected a reference. Check the IDs and related records.")
        }
        sqlx::Error::PoolTimedOut => {
            anyhow::anyhow!(
                "PostgreSQL pool timed out. Check database availability and connection limits."
            )
        }
        _ => anyhow::anyhow!(
            "PostgreSQL operation failed. Check role grants and run migrate --check."
        ),
    }
}

fn startup_failure(error: &anyhow::Error) -> anyhow::Error {
    if let Some(message) = error.downcast_ref::<&'static str>() {
        return anyhow::Error::msg(*message);
    }
    if error.is::<sqlx::Error>() || error.is::<sqlx::migrate::MigrateError>() {
        return anyhow::anyhow!(
            "PostgreSQL startup failed. Check role grants and migration status."
        );
    }
    anyhow::anyhow!("Coordinator startup failed. Check configuration and run migrate --check.")
}

async fn run_command(args: Args) -> Result<()> {
    if let Cmd::InitPki { dir, host } = args.action {
        return pki::init(&dir, &host);
    }
    if let Cmd::RenewServerCert { dir, host } = args.action {
        return pki::renew_server(&dir, &host);
    }
    if let Cmd::HealthCheck {
        address,
        ca: Some(ca),
        tls_host,
    } = &args.action
    {
        return tokio::time::timeout(
            Duration::from_secs(3),
            crate::readiness::check_https(*address, ca, tls_host),
        )
        .await
        .context("HTTPS readiness check timed out")?;
    }
    // On an established installation the CA is an input to startup. Validate
    // it before migrations and keep that exact trust store for the listener.
    let pinned_tls = match &args.action {
        Cmd::Serve {
            pki,
            expected_ca_sha256: Some(expected),
            ..
        }
        | Cmd::ContainerMigrate {
            pki,
            expected_ca_sha256: Some(expected),
        } => Some(pki::pinned_tls(pki, expected)?),
        _ => None,
    };
    let database = &args.database;
    let options = database.options()?;
    let external = database.external_postgres;
    // The managed role always gets the same checks as the dedicated Docker
    // login. Other external logins retain the single-owner installation path.
    let restricted = options.get_username() == "pool_runtime";
    ensure!(
        !database.require_runtime_role || restricted,
        "Expected restricted pool_runtime login. Switch both the login and password source."
    );
    let runtime_login = database.require_runtime_role || (external && restricted);
    ensure!(
        !external || !matches!(args.action, Cmd::ContainerMigrate { .. }),
        "Use migrate with external PostgreSQL"
    );
    if let Cmd::HealthCheck { address, .. } = args.action {
        return tokio::time::timeout(Duration::from_secs(3), async {
            TcpStream::connect(address).await?;
            let pg = PgPoolOptions::new()
                .max_connections(1)
                .connect_with(options)
                .await
                .map_err(connection_failure)?;
            if runtime_login {
                crate::migrations::require_runtime(&pg, external).await?;
            }
            crate::readiness::require_writer(&pg).await
        })
        .await
        .context("readiness check timed out")?;
    }
    let pg = PgPoolOptions::new()
        .max_connections(12)
        .connect_with(options)
        .await
        .map_err(connection_failure)?;
    if runtime_login {
        crate::migrations::require_runtime(&pg, external).await?;
    }
    if matches!(&args.action, Cmd::Serve { .. }) {
        crate::readiness::require_writer(&pg).await?;
    }
    if matches!(&args.action, Cmd::ContainerMigrate { .. }) {
        ensure!(
            !runtime_login,
            "Use the schema owner or the dedicated migrate service"
        );
        return crate::migrations::prepare_container(&pg).await;
    }
    let payment_audit = match &args.action {
        Cmd::ReconcileCredits => Some((
            "Contribution credit reconciliation",
            crate::billing::reconcile_credits(&pg).await?,
        )),
        Cmd::AuditPaymentLedger => Some((
            "Test payment ledger audit",
            crate::billing::audit_payment_ledger(&pg).await?,
        )),
        _ => None,
    };
    if let Some((audit, findings)) = payment_audit {
        for (reason, record, _) in &findings {
            eprintln!("{reason} {record}");
        }
        if let Some((_, _, count)) = findings.first() {
            anyhow::bail!("{audit} found {count} discrepancies");
        }
        println!("{audit} passed");
        return Ok(());
    }
    if let Cmd::Migrate {
        check,
        grant_runtime,
    } = args.action
    {
        ensure!(
            !grant_runtime || external,
            "--grant-runtime requires external PostgreSQL"
        );
        ensure!(
            check || !runtime_login,
            "Use the schema owner or the dedicated migrate service"
        );
        if !check {
            crate::migrations::apply(&pg).await?;
        }
        crate::migrations::check(&pg).await?;
        if grant_runtime {
            crate::migrations::grant_runtime(&pg).await?;
        }
        return Ok(());
    }
    if external || runtime_login {
        crate::migrations::require_current(&pg).await?;
    } else {
        crate::migrations::apply(&pg).await?;
    }
    match args.action {
        Cmd::MapOidc {
            account,
            issuer,
            subject,
        } => {
            crate::oidc::map(&pg, account, &issuer, &subject).await?;
        }
        Cmd::UnmapOidc {
            account,
            issuer,
            subject,
        } => {
            anyhow::ensure!(
                crate::oidc::unmap(&pg, account, &issuer, &subject).await?,
                "no matching OIDC identity mapping"
            );
        }
        Cmd::ReconcileCredits
        | Cmd::AuditPaymentLedger
        | Cmd::Migrate { .. }
        | Cmd::ContainerMigrate { .. } => {
            unreachable!("handled before startup")
        }
        Cmd::PoolMember {
            account,
            pool,
            remove,
        } => {
            operator_access::pool_member(&pg, account, &pool, !remove).await?;
        }
        Cmd::AccountAccess {
            account,
            access,
            allow_adminless,
        } => {
            crate::operator_access::set_disabled(
                &pg,
                account,
                matches!(access, AccountAccess::Disabled),
                allow_adminless,
            )
            .await?;
        }
        Cmd::Account { name } => {
            println!("{}", operator_access::create_account(&pg, &name).await?);
        }
        Cmd::ConsolePassword {
            account,
            password_file,
            password_stdin,
            admin,
            demote,
        } => {
            let stdin = std::io::stdin();
            ensure!(
                !password_stdin || !stdin.is_terminal(),
                "redirect the password from a file or pipe with --password-stdin"
            );
            let password = console_password_input(password_file.as_deref(), stdin.lock())?;
            use crate::operator_access::PasswordRole;
            let role = if admin {
                PasswordRole::Admin
            } else if demote {
                PasswordRole::Demote
            } else {
                PasswordRole::Customer
            };
            crate::console_password::configure(&pg, account, password, role).await?;
        }
        Cmd::Token {
            account,
            scope,
            out,
        } => {
            issue_operator_token(&pg, account, scope, &out).await?;
        }
        Cmd::TrustSupervisor {
            node,
            public_key_file,
            public_key_stdin,
        } => {
            let stdin = std::io::stdin();
            ensure!(
                !public_key_stdin || !stdin.is_terminal(),
                "redirect a verified public key file or pipe with --public-key-stdin"
            );
            let public = match public_key_file {
                Some(path) => supervisor_public(fs::File::open(path)?)?,
                None => supervisor_public(stdin.lock())?,
            };
            operator_access::trust_supervisor(&pg, node, &public).await?;
        }
        Cmd::RevokeNode { node } => operator_access::revoke_node(&pg, node).await?,
        Cmd::Serve {
            pki: dir,
            publisher,
            bind,
            init_host,
            contribution_credits,
            gpu_results,
            owner_gpu,
            ..
        } => {
            let publisher = crypto::verifying(
                &fs::read_to_string(publisher).context("open workload publisher key")?,
            )
            .context("check workload publisher key")?;
            let tls = match pinned_tls {
                Some(config) => config,
                None => {
                    if let Some(host) = init_host
                        && !dir.try_exists()?
                    {
                        pki::init(&dir, &host)?;
                    }
                    pki::tls(&dir).context("check coordinator certificates and private key")?
                }
            };
            let tls = TlsAcceptor::from(Arc::new(tls));
            let recovery_s = std::env::var("POOL_RECOVERY_SECONDS")
                .unwrap_or_else(|_| "180".into())
                .parse::<u16>()
                .context("check POOL_RECOVERY_SECONDS")?;
            ensure!(
                (120..=300).contains(&recovery_s),
                "recovery grace must be 120 to 300 seconds"
            );
            let a = App {
                scheduler: Default::default(),
                oidc: crate::oidc::Oidc::configured().context("check OIDC configuration")?,
                payment: crate::payments::configured().context("check payment configuration")?,
                #[cfg(test)]
                exchange_fixture: false,
                contribution_credits,
                gpu_results,
                owner_gpus: crate::dispatch_profiles::OwnerGpus::new(owner_gpu)?,
                recovery_s,
                pg,
                signer: Arc::new(pki::signing(&dir).context("check coordinator signing key")?),
                publisher,
                dir,
            };
            let mut background = tokio::task::JoinSet::new();
            background.spawn(crate::scheduler::expire(a.clone()));
            background.spawn(crate::scheduler::run(a.clone()));
            let credentials = a.pg.clone();
            background.spawn(async move {
                loop {
                    match db::prune_expired_node_certificates(&credentials).await {
                        Ok(0) => {}
                        Ok(removed) => {
                            tracing::debug!(removed, "pruned expired provider certificates")
                        }
                        Err(_) => tracing::warn!("expired provider certificate cleanup failed"),
                    }
                    tokio::time::sleep(Duration::from_secs(15)).await;
                }
            });
            let payments = a.clone();
            background.spawn(async move {
                loop {
                    if crate::payment_operations::reconcile(&payments)
                        .await
                        .is_err()
                    {
                        tracing::warn!("financial operation pending reconciliation")
                    }
                    if crate::payments::reconcile(&payments).await.is_err() {
                        tracing::warn!("payment reconciliation pending")
                    }
                    tokio::time::sleep(Duration::from_secs(5)).await;
                }
            });
            let router = api::routes(a)
                .layer(axum::middleware::from_fn_with_state(
                    crate::limits::Limits::default(),
                    crate::limits::check,
                ))
                .layer(axum::middleware::from_fn(crate::observability::trace_http));
            let listener = TcpListener::bind(bind)
                .await
                .context("check listener address, port and permissions")?;
            tracing::info!(%bind,"listening");
            // A dead background worker must never leave a healthy-looking API behind.
            tokio::select! {
                result = transport::serve(listener, tls, router) => result?,
                _ = background.join_next() => anyhow::bail!("coordinator background worker exited"),
            }
            background.shutdown().await;
        }
        Cmd::InitPki { .. } | Cmd::RenewServerCert { .. } | Cmd::HealthCheck { .. } => {
            unreachable!()
        }
    }
    Ok(())
}

fn supervisor_public(input: impl Read) -> Result<String> {
    // One hex-encoded 32-byte key, optionally followed by LF or CRLF.
    let text = pki::read_bounded_text(input, 66)?;
    let value = text
        .strip_suffix("\r\n")
        .or_else(|| text.strip_suffix('\n'))
        .unwrap_or(&text);
    ensure!(
        value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()),
        "expected one 64-character hexadecimal public key"
    );
    let key = crypto::verifying(value)?;
    ensure!(!key.is_weak(), "weak supervisor public key");
    Ok(hex::encode(key.to_bytes()))
}

fn console_password_input(path: Option<&Path>, stdin: impl Read) -> Result<String> {
    // The account validator accepts 1024 UTF-8 bytes, plus an optional CRLF here.
    const MAX_INPUT: u64 = 1026;
    let mut password = match path {
        Some(path) => pki::read_private(path, MAX_INPUT)?,
        None => pki::read_bounded_text(stdin, MAX_INPUT)?,
    };
    if password.ends_with('\n') {
        password.pop();
        if password.ends_with('\r') {
            password.pop();
        }
    }
    Ok(password)
}

#[cfg(test)]
mod credential_input_tests {
    use super::*;
    use clap::error::ErrorKind;
    use std::{io::Cursor, os::unix::fs::PermissionsExt};

    #[test]
    fn startup_discards_transport_details_and_preserves_safe_remedies() {
        let marker = "private-value";
        let source =
            anyhow::anyhow!("driver rejected {marker}").context("open pinned coordinator CA");
        assert_eq!(
            startup_failure(&source).to_string(),
            "open pinned coordinator CA"
        );
        let pin = anyhow::anyhow!("coordinator CA differs from the saved fingerprint");
        assert_eq!(startup_failure(&pin).to_string(), pin.to_string());
        for error in [
            source,
            anyhow::anyhow!("https://user:{marker}@localhost"),
            connection_failure(sqlx::Error::Protocol(marker.into())),
            connection_failure(sqlx::Error::Tls(std::io::Error::other(marker).into())),
        ] {
            let safe = startup_failure(&error);
            assert!(!format!("{safe:?}").contains(marker));
            assert_eq!(safe.chain().count(), 1);
        }
    }

    #[test]
    fn operator_errors_remove_database_details_without_losing_remedies() {
        let private = "private-row-marker";
        let driver = || anyhow::Error::from(sqlx::Error::Protocol(private.into()));
        for error in [
            driver(),
            driver().context("check runtime grants"),
            anyhow::Error::from(sqlx::migrate::MigrateError::Execute(sqlx::Error::Protocol(
                private.into(),
            ))),
        ] {
            let safe = operator_failure(error);
            assert!(!format!("{safe:?}").contains(private));
            assert_eq!(safe.chain().count(), 1);
        }
        assert_eq!(
            operator_failure(driver().context("check runtime grants")).to_string(),
            "check runtime grants"
        );
        let pending = anyhow::anyhow!("Pending PostgreSQL migrations {}", 75);
        assert_eq!(
            operator_failure(pending).to_string(),
            "Pending PostgreSQL migrations 75"
        );
    }

    #[test]
    fn requires_one_explicit_supervisor_key_source() {
        let parse = |flags: &[&str]| {
            Args::try_parse_from(
                [
                    "compute-server",
                    "trust-supervisor",
                    "00000000-0000-0000-0000-000000000001",
                ]
                .into_iter()
                .chain(flags.iter().copied()),
            )
        };
        assert!(parse(&["supervisor.pub"]).is_ok());
        assert!(parse(&["--public-key-stdin"]).is_ok());
        assert_eq!(
            parse(&[]).err().unwrap().kind(),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            parse(&["supervisor.pub", "--public-key-stdin"])
                .err()
                .unwrap()
                .kind(),
            ErrorKind::ArgumentConflict
        );
    }

    #[test]
    fn supervisor_key_is_single_bounded_and_strong() {
        let key = hex::encode(
            ed25519_dalek::SigningKey::from_bytes(&[3; 32])
                .verifying_key()
                .to_bytes(),
        );
        for ending in ["", "\n", "\r\n"] {
            let input = format!("{}{ending}", key.to_uppercase());
            assert_eq!(supervisor_public(input.as_bytes()).unwrap(), key);
        }
        for invalid in [
            String::new(),
            "0".repeat(64),
            "z".repeat(64),
            format!(" {key}"),
            format!("{key}\n\n"),
            key.repeat(2),
        ] {
            assert!(supervisor_public(invalid.as_bytes()).is_err());
        }
        let mut stream = Cursor::new([b'a'; 1024]);
        assert!(supervisor_public(&mut stream).is_err());
        assert_eq!(stream.position(), 67);
    }

    #[test]
    fn requires_one_explicit_password_source() {
        let parse = |flags: &[&str]| {
            Args::try_parse_from(
                [
                    "compute-server",
                    "console-password",
                    "--account",
                    "00000000-0000-0000-0000-000000000001",
                ]
                .into_iter()
                .chain(flags.iter().copied()),
            )
        };
        assert!(parse(&["--password-file", "secret"]).is_ok());
        assert!(parse(&["--password-stdin", "--admin"]).is_ok());
        assert!(parse(&["--password-stdin", "--demote"]).is_ok());
        assert_eq!(
            parse(&["--password-stdin", "--admin", "--demote"])
                .err()
                .unwrap()
                .kind(),
            ErrorKind::ArgumentConflict
        );
        assert_eq!(
            parse(&[]).err().unwrap().kind(),
            ErrorKind::MissingRequiredArgument
        );
        assert_eq!(
            parse(&["--password-file", "secret", "--password-stdin"])
                .err()
                .unwrap()
                .kind(),
            ErrorKind::ArgumentConflict
        );
    }

    #[test]
    fn removes_at_most_one_line_ending_and_bounds_stdin_reads() {
        let sample = "  correct horse 🐴  ";
        for ending in ["", "\n", "\r\n"] {
            let input = format!("{sample}{ending}");
            assert_eq!(
                console_password_input(None, input.as_bytes()).unwrap(),
                sample
            );
        }
        // Preserve internal controls for the shared account validator to reject.
        assert_eq!(
            console_password_input(None, b"first\nsecond\n\n".as_slice()).unwrap(),
            "first\nsecond\n"
        );
        let max = "a".repeat(1024);
        assert_eq!(
            console_password_input(None, format!("{max}\r\n").as_bytes()).unwrap(),
            max
        );
        let mut excess = Cursor::new(vec![b'a'; 4096]);
        assert!(console_password_input(None, &mut excess).is_err());
        assert_eq!(excess.position(), 1027);
        assert!(console_password_input(None, [0xff].as_slice()).is_err());
    }

    #[test]
    fn file_input_keeps_owner_only_check_and_leaves_stdin_alone() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("password");
        pki::private(&path, b"sample credential\r\n").unwrap();
        let mut stdin = Cursor::new(b"unused");
        assert_eq!(
            console_password_input(Some(&path), &mut stdin).unwrap(),
            "sample credential"
        );
        fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(console_password_input(Some(&path), &mut stdin).is_err());
        assert_eq!(stdin.position(), 0);
    }
}

#[cfg(test)]
mod operator_token_tests {
    use super::*;
    use sqlx::Executor;

    #[tokio::test]
    #[ignore = "uses a disposable PostgreSQL schema in DATABASE_URL"]
    async fn operator_tokens_obey_client_quota_scope_and_suspension() -> Result<()> {
        let (primary, schema, app, _) = crate::qualification::test_database().await?;
        let pg = &app.pg;
        let account = Uuid::new_v4();
        sqlx::query("INSERT INTO accounts(id,name) VALUES($1,$2)")
            .bind(account)
            .bind(account.to_string())
            .execute(pg)
            .await?;
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("monitor");
        issue_operator_token(pg, account, Scope::ConsumerRead, &file).await?;
        let secret = fs::read_to_string(&file)?;
        let mut headers = axum::http::HeaderMap::new();
        headers.insert("authorization", format!("Bearer {secret}").parse()?);
        assert!(api::user(&app, &headers, "consumer").await.is_err());
        assert!(api::user(&app, &headers, "consumer_read").await.is_ok());
        assert!(
            issue_operator_token(pg, account, Scope::Consumer, &file)
                .await
                .is_err()
        );
        for i in 1..7 {
            issue_operator_token(
                pg,
                account,
                Scope::Consumer,
                &dir.path().join(i.to_string()),
            )
            .await?;
        }
        let first = dir.path().join("first");
        let second = dir.path().join("second");
        let (a, b) = tokio::join!(
            issue_operator_token(pg, account, Scope::Consumer, &first),
            issue_operator_token(pg, account, Scope::ConsumerRead, &second)
        );
        assert_ne!(a.is_ok(), b.is_ok());
        assert_eq!(a.is_ok(), first.exists());
        assert_eq!(b.is_ok(), second.exists());
        let count:i64=sqlx::query_scalar("SELECT count(*) FROM tokens WHERE account=$1
            AND expires BETWEEN clock_timestamp()+interval '58 minutes' AND clock_timestamp()+interval '1 hour'")
            .bind(account).fetch_one(pg).await?;
        assert_eq!(count, 8);
        let events: i64 = sqlx::query_scalar(
            "SELECT count(*) FROM outbox WHERE entity=$1 AND kind='token.issued'",
        )
        .bind(account)
        .fetch_one(pg)
        .await?;
        assert_eq!(events, 8);
        for i in 0..5 {
            issue_operator_token(
                pg,
                account,
                Scope::Enroll,
                &dir.path().join(format!("enroll-{i}")),
            )
            .await?;
        }
        let extra = dir.path().join("next-enrollment");
        let failure = issue_operator_token(pg, account, Scope::Enroll, &extra)
            .await
            .unwrap_err();
        assert_eq!(
            failure.downcast_ref::<api::Denial>().unwrap().0,
            axum::http::StatusCode::TOO_MANY_REQUESTS
        );
        assert!(!extra.exists());
        sqlx::query("UPDATE tokens SET consumed=true WHERE digest=$1")
            .bind(digest(&fs::read(dir.path().join("enroll-0"))?))
            .execute(pg)
            .await?;
        issue_operator_token(pg, account, Scope::Enroll, &extra).await?;

        sqlx::query("UPDATE accounts SET disabled=true WHERE id=$1")
            .bind(account)
            .execute(pg)
            .await?;
        assert!(api::user(&app, &headers, "consumer_read").await.is_err());
        let refused = dir.path().join("suspended");
        for scope in [
            Scope::Enroll,
            Scope::Metrics,
            Scope::Catalog,
            Scope::Audit,
            Scope::Consumer,
            Scope::ConsumerRead,
        ] {
            assert!(
                issue_operator_token(pg, account, scope, &refused)
                    .await
                    .is_err()
            );
            assert!(!refused.exists());
        }
        pg.close().await;
        primary
            .execute(format!("DROP SCHEMA {schema} CASCADE").as_str())
            .await?;
        Ok(())
    }
}
