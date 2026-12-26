"""systemd entrypoint. Only the fixed native binary can consume the staged files."""

from contextlib import contextmanager
import hashlib
import ipaddress
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import sys
import time
from urllib.parse import urlsplit
from uuid import UUID

AWS = "/usr/local/bin/aws"
SERVER = "/opt/corekarma/bin/compute-server"
CONFIG = Path("/etc/corekarma/ec2.json")
PKI = Path("/var/lib/corekarma/pki")
RUNTIME = Path("/run/corekarma-serve")
RUNTIME_USER = "pool_runtime"
RDS_PORT = 5432
RDS_ENGINE = "postgres"
CA = "rds-ca.pem"
PUBLISHER = "publisher.pub"
PASSWORD = "password"
CONFIG_PIN = "config.sha256"
SECRET_STAGE = "AWSCURRENT"
LIMITS = {CA: 2 * 1024 * 1024, PUBLISHER: 65}
DIGEST = r"[a-f0-9]{64}"
DEFAULT_LOG_LEVEL = "info"
CREDIT_SETTING = "contribution_credits"
LOG_LEVELS = frozenset({"error", "warn", DEFAULT_LOG_LEVEL, "debug"})
MAX_PASSWORD_BYTES = 1024
MAX_CONFIG_BYTES = 16 * 1024
CLI_TIMEOUT_SECONDS = 25
ACTIONS = {
    "serve": ["serve"],
    "check": ["migrate", "--check"],
    "apply": ["migrate", "--grant-runtime"],
}


def require(condition):
    if not condition:
        raise ValueError("invalid input")


def decode(data):
    """Reject duplicate object keys, nonstandard numbers and ambiguous text."""

    def unique(pairs):
        result = dict(pairs)
        require(len(result) == len(pairs))
        return result

    def invalid(_):
        raise ValueError("invalid number")

    value = json.loads(
        data.decode("utf-8"), object_pairs_hook=unique, parse_constant=invalid
    )
    require(isinstance(value, dict))
    return value


def checked(path, owner, modes, directory=False):
    info = path.lstat()
    require(info.st_uid == owner and stat.S_IMODE(info.st_mode) in modes)
    if directory:
        require(stat.S_ISDIR(info.st_mode))
    else:
        require(stat.S_ISREG(info.st_mode) and info.st_nlink == 1)
    return info.st_size


def validate(cfg, serving):
    require(isinstance(cfg.get(CREDIT_SETTING, False), bool))
    require(serving or not cfg.get(CREDIT_SETTING))
    require(cfg.get("log_level", DEFAULT_LOG_LEVEL) in LOG_LEVELS)
    require(
        set(cfg) - {"log_level", CREDIT_SETTING}
        == {
            "region",
            "account",
            "bucket",
            "database_url",
            "database_user",
            "secret_arn",
            "bind",
            "pool_ca_sha256",
            *LIMITS,
        }
    )
    region, account, bucket = cfg["region"], cfg["account"], cfg["bucket"]
    require(re.fullmatch(r"[a-z]{2}-[a-z]+-[0-9]+", region))
    require(re.fullmatch(r"[0-9]{12}", account))
    require(re.fullmatch(r"[a-z0-9][a-z0-9-]{1,61}[a-z0-9]", bucket))
    require(
        re.fullmatch(
            rf"arn:aws:secretsmanager:{region}:{account}:secret:[\w/+=.@-]+-[A-Za-z0-9]{{6}}",
            cfg["secret_arn"],
            re.ASCII,
        )
    )
    require(re.fullmatch(r"[a-z_][a-z0-9_]{0,62}", cfg["database_user"]))
    require((cfg["database_user"] == RUNTIME_USER) == serving)
    require(
        re.fullmatch(
            rf"postgresql://[a-z0-9-]+\.[a-z0-9-]+\.{region}\.rds\.amazonaws\.com:{RDS_PORT}/[a-z][a-z0-9_]{{0,62}}",
            cfg["database_url"],
        )
    )
    address, port = cfg["bind"].split(":")
    require(
        port == "9443"
        and any(
            ipaddress.IPv4Address(address) in ipaddress.ip_network(net)
            for net in ("10.0.0.0/8", "172.16.0.0/12", "192.168.0.0/16")
        )
    )
    require(re.fullmatch(DIGEST, cfg["pool_ca_sha256"]))
    for key in LIMITS:
        pin = cfg[key]
        require(set(pin) == {"version", "sha256"})
        require(
            pin["version"] != "null"
            and re.fullmatch(r"[a-zA-Z0-9+./_=-]{1,1024}", pin["version"])
        )
        require(re.fullmatch(DIGEST, pin["sha256"]))


def cli(region, *args):
    # No inherited profiles, proxy, endpoint overrides, pager, static keys or history.
    env = {
        "PATH": "/usr/bin:/bin",
        "HOME": "/nonexistent",
        "LC_ALL": "C.UTF-8",
        "AWS_CONFIG_FILE": "/dev/null",
        "AWS_SHARED_CREDENTIALS_FILE": "/dev/null",
        "AWS_IGNORE_CONFIGURED_ENDPOINT_URLS": "true",
        "AWS_EC2_METADATA_V1_DISABLED": "true",
        "AWS_MAX_ATTEMPTS": "1",
        "AWS_DEFAULT_REGION": region,
    }
    return subprocess.run(
        [AWS, *args],
        env=env,
        stdin=subprocess.DEVNULL,
        stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL,
        check=True,
        timeout=CLI_TIMEOUT_SECONDS,
    ).stdout


def request(cfg, service, operation, *args):
    region = cfg["region"]
    host = "s3" if service == "s3api" else "secretsmanager"
    data = cli(
        region,
        "--no-cli-pager",
        "--output",
        "json",
        "--region",
        region,
        "--endpoint-url",
        f"https://{host}.{region}.amazonaws.com",
        "--cli-connect-timeout",
        "5",
        "--cli-read-timeout",
        "10",
        service,
        operation,
        *args,
    )
    return decode(data)


def s3(cfg, operation, *args):
    return request(
        cfg,
        "s3api",
        operation,
        "--bucket",
        cfg["bucket"],
        "--expected-bucket-owner",
        cfg["account"],
        *args,
    )


def fetch_object(cfg, directory, name):
    target = directory / name
    pin, limit = cfg[name], LIMITS[name]
    result = s3(
        cfg,
        "get-object",
        "--key",
        name,
        "--version-id=" + pin["version"],
        "--range",
        f"bytes=0-{limit - 1}",
        str(target),
    )
    size = checked(target, os.geteuid(), {0o600})
    require(0 < size <= limit and result["ContentLength"] == size)
    require(result["ContentRange"] == f"bytes 0-{size - 1}/{size}")
    require(result["VersionId"] == pin["version"])
    data = target.read_bytes()
    require(hashlib.sha256(data).hexdigest() == pin["sha256"])
    if name == PUBLISHER:
        require(re.fullmatch(rb"[a-f0-9]{64}\n?", data))
    else:
        require(
            data.startswith(b"-----BEGIN CERTIFICATE-----")
            and b"PRIVATE KEY" not in data
        )


def fetch_password(cfg, directory):
    arn = cfg["secret_arn"]
    result = request(
        cfg,
        "secretsmanager",
        "get-secret-value",
        "--secret-id",
        arn,
        "--version-stage",
        SECRET_STAGE,
    )
    require(result["ARN"] == arn and "SecretBinary" not in result)
    require(
        isinstance(result["VersionStages"], list)
        and SECRET_STAGE in result["VersionStages"]
    )
    fields = decode(result["SecretString"].encode("utf-8"))
    # Use only the configured writer. Any metadata on the current secret
    # must agree before the password reaches the staging directory.
    endpoint = urlsplit(cfg["database_url"])
    expected = {
        "engine": RDS_ENGINE,
        "username": cfg["database_user"],
        "host": endpoint.hostname,
        "dbname": endpoint.path.removeprefix("/"),
    }
    require(all(fields.get(key, value) == value for key, value in expected.items()))
    require(str(fields.get("port", RDS_PORT)) == str(endpoint.port))
    value = fields.get("password")
    require(
        isinstance(value, str) and 0 < len(value.encode("utf-8")) <= MAX_PASSWORD_BYTES
    )
    require(not any(ch in value for ch in "\r\n\0"))
    with (directory / PASSWORD).open("xb") as file:
        file.write(value.encode("utf-8"))
    checked(directory / PASSWORD, os.geteuid(), {0o600})


def config_pin(cfg):
    canonical = json.dumps(cfg, sort_keys=True, separators=(",", ":"))
    return hashlib.sha256(canonical.encode()).digest()


def pin_config(cfg, directory):
    with (directory / CONFIG_PIN).open("xb") as file:
        file.write(config_pin(cfg))


class StagingError(ValueError):
    """Only static stage labels may reach the service log."""


@contextmanager
def check_stage(debug, phase, remedy):
    """Report only fixed phase names and monotonic durations to stderr."""
    started = time.monotonic_ns()
    outcome = "failed"
    try:
        yield
        outcome = "passed"
    except Exception:
        # AWS errors and response parsing exceptions can contain credentials.
        raise StagingError(remedy) from None
    finally:
        if debug:
            elapsed_ms = (time.monotonic_ns() - started) // 1_000_000
            print(
                f"aws.staging phase={phase} outcome={outcome} duration_ms={elapsed_ms}",
                file=sys.stderr,
                flush=True,
            )


def stage(cfg, directory, serving):
    debug = cfg.get("log_level") == "debug"
    with check_stage(debug, "cli", "AWS CLI v2 installation"):
        require(cli(cfg["region"], "--version").startswith(b"aws-cli/2."))
    with check_stage(debug, "bucket", "S3 bucket location, region and endpoint access"):
        location = s3(cfg, "get-bucket-location")["LocationConstraint"]
        require(
            {None: "us-east-1", "EU": "eu-west-1"}.get(location, location)
            == cfg["region"]
        )
    with check_stage(debug, "database_ca", "S3 RDS CA version, digest and access"):
        fetch_object(cfg, directory, CA)
    if serving:
        with check_stage(
            debug, "publisher", "S3 publisher key version, digest and access"
        ):
            fetch_object(cfg, directory, PUBLISHER)
    with check_stage(
        debug,
        "database_login",
        "Secrets Manager access, current version and database identity",
    ):
        fetch_password(cfg, directory)
    if serving:
        with check_stage(debug, "config_pin", "service configuration pin"):
            pin_config(cfg, directory)
    return database_env(cfg, directory)


def database_env(cfg, directory):
    return {
        "POOL_EXTERNAL_POSTGRES": "true",
        "DATABASE_URL": cfg["database_url"],
        "POOL_DATABASE_USER": cfg["database_user"],
        "POOL_DATABASE_PASSWORD_FILE": str(directory / PASSWORD),
        "POOL_DATABASE_CA_FILE": str(directory / CA),
        "RUST_LOG": "compute_server=" + cfg.get("log_level", DEFAULT_LOG_LEVEL),
    }


def prepare(mode):
    serving = mode == "serve"
    runtime = RUNTIME if serving else Path(f"/run/corekarma-{mode}")
    require(os.geteuid() != 0 and mode in ACTIONS)
    checked(CONFIG.parent, 0, {0o750, 0o755}, directory=True)
    require(checked(CONFIG, 0, {0o640}) <= MAX_CONFIG_BYTES)
    cfg = decode(CONFIG.read_bytes())
    validate(cfg, serving)
    checked(runtime, os.geteuid(), {0o700}, directory=True)
    require(
        subprocess.check_output(["/usr/bin/stat", "-f", "-c", "%T", str(runtime)])
        == b"tmpfs\n"
    )
    args = [SERVER, *ACTIONS[mode]]
    if serving:
        if cfg.get(CREDIT_SETTING, False):
            args.append("--contribution-credits=true")
        checked(PKI, os.geteuid(), {0o700}, directory=True)
        for name in (
            "ca.pem",
            "ca.key",
            "server.pem",
            "server.key",
            "dispatch.key",
            "dispatch.pub",
        ):
            checked(PKI / name, os.geteuid(), {0o600})
        args += [
            "--pki",
            str(PKI),
            "--publisher",
            str(runtime / "inputs" / PUBLISHER),
            "--bind",
            cfg["bind"],
            "--expected-ca-sha256",
            cfg["pool_ca_sha256"],
        ]
    return cfg, runtime, args


def validate_operator(args):
    """Only allow the documented commands. All key and password input uses stdin."""
    if args in (["migrate", "--check"], ["reconcile-credits"]):
        return
    if len(args) == 3 and args[:2] == ["account", "--name"]:
        require(args[2] and not args[2].startswith("-"))
        return
    if len(args) == 5 and args[:2] == ["console-password", "--account"]:
        require(args[3:] == ["--password-stdin", "--admin"])
        identifier = args[2]
    elif args[:1] == ["account-access"]:
        require(
            args[2:] in (["enabled"], ["disabled"], ["disabled", "--allow-adminless"])
        )
        identifier = args[1]
    else:
        require(
            (len(args) == 2 and args[0] == "revoke-node")
            or (
                len(args) == 3
                and args[0] == "trust-supervisor"
                and args[2] == "--public-key-stdin"
            )
        )
        identifier = args[1]
    require(str(UUID(identifier)) == identifier)


def operator(args):
    validate_operator(args)
    # Operators already have service-level host access. Reuse only the live
    # service files. Never stage a new release or fetch owner credentials here.
    cfg, runtime, _ = prepare("serve")
    directory = runtime / "inputs"
    checked(directory, os.geteuid(), {0o700}, directory=True)
    # Hold this directory across exec. A concurrent service restart can
    # remove its files, but cannot redirect this command to new credentials.
    previous = Path.cwd()
    os.chdir(directory)
    try:
        for name in (PASSWORD, CA, CONFIG_PIN):
            checked(Path(name), os.geteuid(), {0o600})
        require(Path(CONFIG_PIN).read_bytes() == config_pin(cfg))
        require(hashlib.sha256(Path(CA).read_bytes()).hexdigest() == cfg[CA]["sha256"])
        os.execve(SERVER, [SERVER, *args], database_env(cfg, Path(".")))
    finally:
        os.chdir(previous)


def main(mode):
    os.umask(0o077)
    stage_name = "configuration, credentials directory or PKI"
    try:
        if mode == "operator":
            stage_name = "operator arguments or stale service inputs"
            operator(sys.argv[2:])
            return
        cfg, runtime, args = prepare(mode)
        # systemd removes the entire private RuntimeDirectory on stop or failed startup.
        directory = runtime / "inputs"
        directory.mkdir(mode=0o700)
        stage_name = "AWS CLI, trust pins or database login"
        env = stage(cfg, directory, mode == "serve")
        stage_name = "coordinator executable"
        os.execve(SERVER, args, env)
    except StagingError as error:
        sys.exit(f"CoreKarma could not start. Check {error}.")
    except Exception:
        # CLI stderr, subprocess output and exceptions can contain secret material.
        sys.exit(f"CoreKarma could not start. Check {stage_name}.")


if __name__ == "__main__":
    main(sys.argv[1] if len(sys.argv) >= 2 else "")
