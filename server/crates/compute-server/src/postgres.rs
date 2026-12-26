//! External deployments keep endpoint, login and secret separate. The legacy
//! URL path still supports local Unix sockets and per-test search paths.
use anyhow::{Context, Result, ensure};
use rustls::pki_types::{CertificateDer, pem::PemObject};
use sqlx::postgres::{PgConnectOptions, PgSslMode};
use std::{
    fs,
    io::Read,
    os::unix::fs::OpenOptionsExt,
    path::{Path, PathBuf},
};

const POSTGRES_PORT: u16 = 5432;
const MAX_IDENTIFIER_BYTES: usize = 63;
const MAX_PASSWORD_BYTES: usize = 1024;
const MAX_CA_BYTES: u64 = 2 * 1024 * 1024;
const PASSWORD_ENV: &str = "POOL_DATABASE_PASSWORD";
const DATABASE_APPLICATION: &str = "compute-server";

// SQLx appends to inherited startup options and has no setter to clear
// client credentials. Reject these before reading any external secret.
const EXTERNAL_CONFLICTS: [(&str, &str); 3] = [
    ("PGOPTIONS", "Unset PGOPTIONS for external PostgreSQL"),
    ("PGSSLCERT", "Unset PGSSLCERT for external PostgreSQL"),
    ("PGSSLKEY", "Unset PGSSLKEY for external PostgreSQL"),
];

#[derive(clap::Args)]
pub(super) struct Database {
    #[arg(long, env = "DATABASE_URL", hide_env_values = true)]
    database_url: Option<String>,
    #[arg(long, env = "POOL_DATABASE_PASSWORD_FILE")]
    database_password_file: Option<PathBuf>,
    /// Use a separately managed database with verified TLS and explicit migrations.
    #[arg(long, env = "POOL_EXTERNAL_POSTGRES")]
    pub external_postgres: bool,
    #[arg(long, env = "POOL_DATABASE_USER", hide_env_values = true)]
    database_user: Option<String>,
    #[arg(long, env = "POOL_DATABASE_CA_FILE")]
    database_ca_file: Option<PathBuf>,
    /// Require the restricted pool_runtime login and a current schema.
    #[arg(long, env = "POOL_REQUIRE_RUNTIME_ROLE")]
    pub require_runtime_role: bool,
}

impl Database {
    pub fn options(&self) -> Result<PgConnectOptions> {
        let url = self
            .database_url
            .as_deref()
            .context("DATABASE_URL is required")?;
        if self.external_postgres {
            for (name, reason) in EXTERNAL_CONFLICTS {
                ensure!(std::env::var_os(name).is_none(), reason);
            }
        }
        // Read only from the environment, never from process arguments.
        let secret = std::env::var_os(PASSWORD_ENV)
            .map(|value| {
                value
                    .into_string()
                    .map_err(|_| anyhow::anyhow!("Invalid database password encoding"))
            })
            .transpose()?;
        if self.external_postgres {
            let user = self
                .database_user
                .as_deref()
                .context("Set POOL_DATABASE_USER")?;
            let ca = self
                .database_ca_file
                .as_deref()
                .context("Set POOL_DATABASE_CA_FILE to the database CA bundle")?;
            let password = match (&self.database_password_file, secret) {
                (Some(path), None) => {
                    let value = crate::pki::read_private(path, MAX_PASSWORD_BYTES as u64 + 1)
                        .context("Open the owner-only PostgreSQL password file")?;
                    value.strip_suffix('\n').unwrap_or(&value).to_owned()
                }
                (None, Some(value)) => value,
                _ => anyhow::bail!(
                    "Supply exactly one of POOL_DATABASE_PASSWORD_FILE or POOL_DATABASE_PASSWORD"
                ),
            };
            return external_options(url, user, &password, ca);
        }
        ensure!(
            secret.is_none() && self.database_user.is_none() && self.database_ca_file.is_none(),
            "Set POOL_EXTERNAL_POSTGRES=true to use a separate database login, password or CA"
        );
        let options: PgConnectOptions = url.parse()?;
        let Some(path) = self.database_password_file.as_deref() else {
            return Ok(options);
        };
        let parsed = reqwest::Url::parse(url)?;
        ensure!(
            parsed.password().is_none()
                && !parsed
                    .query_pairs()
                    .any(|(name, _)| name.eq_ignore_ascii_case("password")),
            "DATABASE_URL must omit the password when a password file is supplied"
        );
        Ok(options.password(&password_file(path)?))
    }
}

fn external_options(url: &str, user: &str, password: &str, ca: &Path) -> Result<PgConnectOptions> {
    let endpoint = reqwest::Url::parse(url).context("Use postgresql://host:port/database")?;
    let host = endpoint.host_str().context("Missing PostgreSQL host")?;
    let db = endpoint.path().strip_prefix('/').unwrap_or_default();
    ensure!(
        endpoint.as_str() == url
            && matches!(endpoint.scheme(), "postgresql" | "postgres")
            && endpoint.username().is_empty()
            && endpoint.password().is_none()
            && endpoint.query().is_none()
            && endpoint.fragment().is_none()
            && !host.contains('%')
            && endpoint.port() != Some(0)
            && !db.is_empty()
            && !db.contains(['/', '%'])
            && db.len() <= MAX_IDENTIFIER_BYTES,
        "Use postgresql://host:port/database without credentials, options or escapes"
    );
    ensure!(
        !user.trim().is_empty()
            && user.len() <= MAX_IDENTIFIER_BYTES
            && !user.chars().any(char::is_control),
        "Invalid POOL_DATABASE_USER"
    );
    validate_password(password)?;
    let mut pem = Vec::new();
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(ca)
        .context("Open PostgreSQL CA bundle")?;
    ensure!(
        file.metadata()?.is_file(),
        "Expected a regular PostgreSQL CA bundle"
    );
    file.take(MAX_CA_BYTES + 1).read_to_end(&mut pem)?;
    ensure!(
        pem.len() as u64 <= MAX_CA_BYTES,
        "PostgreSQL CA bundle exceeds 2 MiB"
    );
    let mut roots = rustls::RootCertStore::empty();
    for cert in CertificateDer::pem_slice_iter(&pem) {
        roots.add(cert?)?;
    }
    ensure!(
        !roots.is_empty(),
        "Expected PostgreSQL CA certificates in PEM format"
    );
    Ok(PgConnectOptions::new_without_pgpass()
        .application_name(DATABASE_APPLICATION)
        .host(host.trim_matches(['[', ']']))
        .port(endpoint.port().unwrap_or(POSTGRES_PORT))
        .database(db)
        .username(user)
        .password(password)
        .ssl_mode(PgSslMode::VerifyFull)
        .ssl_root_cert_from_pem(pem)
        .options([("search_path", "public")]))
}

fn validate_password(password: &str) -> Result<()> {
    ensure!(
        !password.is_empty()
            && password.len() <= MAX_PASSWORD_BYTES
            && !password.contains(['\r', '\n', '\0']),
        "Invalid PostgreSQL password, expected one line up to {MAX_PASSWORD_BYTES} bytes"
    );
    Ok(())
}

fn password_file(path: &Path) -> Result<String> {
    let file = fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK | libc::O_NOCTTY)
        .open(path)
        .context("open PostgreSQL password file")?;
    ensure!(
        file.metadata()?.is_file(),
        "expected a regular PostgreSQL password file"
    );
    let mut password = crate::pki::read_bounded_text(file, MAX_PASSWORD_BYTES as u64 + 1)?;
    if password.ends_with('\n') {
        password.pop();
    }
    validate_password(&password)?;
    Ok(password)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn external_endpoint_is_data_only_and_tls_is_mandatory() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let pki = dir.path().join("pki");
        crate::pki::init(&pki, "localhost")?;
        let ca = pki.join("ca.pem");
        let connect = |url| external_options(url, "worker", "p@ss:/#%", &ca);
        let options = connect("postgresql://db.internal:5544/pool")?;
        assert_eq!(options.get_host(), "db.internal");
        assert_eq!(options.get_port(), 5544);
        assert_eq!(options.get_database(), Some("pool"));
        assert_eq!(options.get_username(), "worker");
        assert_eq!(options.get_application_name(), Some(DATABASE_APPLICATION));
        assert!(matches!(options.get_ssl_mode(), PgSslMode::VerifyFull));
        for url in [
            "postgres://db/pool?sslmode=disable",
            "postgresql://db/pool?host=other",
            "postgresql://user:private@db/pool",
            "postgresql://%2Ftmp/pool",
            "postgresql://db/",
            "postgresql://db/pool/path",
            "postgresql://db/other/../pool",
            "postgresql://db/%2e/pool",
            "postgresql://db/po\nol",
            "postgresql://@db/pool",
            "https://db/pool",
        ] {
            let err = connect(url).unwrap_err().to_string();
            assert!(!err.contains("private"));
        }
        fs::write(&ca, "invalid")?;
        assert!(connect("postgres://db/pool").is_err());
        Ok(())
    }

    #[test]
    fn passwords_preserve_spaces_and_reject_ambiguous_inputs() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let file = dir.path().join("secret");
        fs::write(&file, " a@b/c:1 \n")?;
        assert_eq!(password_file(&file)?, " a@b/c:1 ");
        for bad in [
            "",
            "\n",
            "a\nb",
            "a\0b",
            &"a".repeat(MAX_PASSWORD_BYTES + 1),
        ] {
            fs::write(&file, bad)?;
            assert!(password_file(&file).is_err());
        }
        Ok(())
    }
}
