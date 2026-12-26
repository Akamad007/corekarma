"""Optional Linux/macOS wire check. Real AWS CLI v2 against loopback fixtures only."""

import hashlib
import json
import os
from pathlib import Path
import ssl
import subprocess
import tempfile
import threading
from http.server import BaseHTTPRequestHandler, HTTPServer
from unittest.mock import patch
from urllib.parse import parse_qs, urlsplit

import launch

REGION = "us-west-2"
FIXTURE_PASSWORD = "test-only:@/%#"
VERSION = "-2.A+B="
OBJECTS = {
    launch.PUBLISHER: b"01" * 32,
    launch.CA: b"-----BEGIN CERTIFICATE-----\nfixture",
}
CONFIG = json.loads(Path(__file__).with_name("ec2.example.json").read_text())


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def reply(self, status, body, mime, **headers):
        self.send_response(status)
        self.send_header("Content-Type", mime)
        self.send_header("Content-Length", str(len(body)))
        for key, value in headers.items():
            self.send_header(key, value)
        self.end_headers()
        self.wfile.write(body)

    def do_GET(self):
        url = urlsplit(self.path)
        launch.require(self.headers["x-amz-expected-bucket-owner"] == CONFIG["account"])
        if "location" in url.query:
            self.reply(
                200,
                b"<LocationConstraint>us-west-2</LocationConstraint>",
                "application/xml",
            )
            return
        name = url.path.rsplit("/", 1)[-1]
        launch.require(parse_qs(url.query)["versionId"] == [VERSION])
        launch.require(self.headers["Range"] == f"bytes=0-{launch.LIMITS[name] - 1}")
        data = OBJECTS[name]
        self.reply(
            206,
            data,
            "application/octet-stream",
            **{
                "Content-Range": f"bytes 0-{len(data) - 1}/{len(data)}",
                "x-amz-version-id": VERSION,
            },
        )

    def do_POST(self):
        launch.require(self.headers["X-Amz-Target"] == "secretsmanager.GetSecretValue")
        payload = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        launch.require(
            payload
            == {
                "SecretId": CONFIG["secret_arn"],
                "VersionStage": "AWSCURRENT",
            }
        )
        response = {
            "ARN": CONFIG["secret_arn"],
            "VersionStages": ["AWSCURRENT"],
            "SecretString": json.dumps(
                {
                    "engine": "postgres",
                    "host": "example.abcdefghijkl.us-west-2.rds.amazonaws.com",
                    "port": 5432,
                    "dbname": "pool",
                    "username": "pool_runtime",
                    "password": FIXTURE_PASSWORD,
                }
            ),
        }
        self.reply(200, json.dumps(response).encode(), "application/x-amz-json-1.1")


def check(directory):
    key, cert = directory / "key", directory / "tls.pem"
    subprocess.run(
        [
            "openssl",
            "req",
            "-x509",
            "-newkey",
            "rsa:2048",
            "-nodes",
            "-days",
            "1",
            "-subj",
            "/CN=localhost",
            "-addext",
            "subjectAltName=IP:127.0.0.1",
            "-keyout",
            key,
            "-out",
            cert,
        ],
        check=True,
        capture_output=True,
    )
    tls = ssl.SSLContext(ssl.PROTOCOL_TLS_SERVER)
    tls.load_cert_chain(cert, key)
    with HTTPServer(("127.0.0.1", 0), Handler) as mock:
        mock.socket = tls.wrap_socket(mock.socket, server_side=True)
        thread = threading.Thread(target=mock.serve_forever, daemon=True)
        thread.start()
        endpoint = f"https://127.0.0.1:{mock.server_port}"
        cli = launch.cli

        def loopback(region, *args):
            if args == ("--version",):
                return cli(region, *args)
            command = list(args)
            command[command.index("--endpoint-url") + 1] = endpoint
            return cli(region, "--no-sign-request", "--ca-bundle", str(cert), *command)

        run = subprocess.run

        def offline(command, **kwargs):
            # Some CLI builds initialize the credential provider chain even
            # before an unsigned operation. Do not probe instance metadata.
            kwargs["env"]["AWS_EC2_METADATA_DISABLED"] = "true"
            if "--version" not in command and (
                "--no-sign-request" not in command
                or command[command.index("--endpoint-url") + 1] != endpoint
            ):
                raise ValueError("Only unsigned loopback requests are allowed")
            return run(command, **kwargs)

        try:
            for name, data in OBJECTS.items():
                CONFIG[name] = {
                    "version": VERSION,
                    "sha256": hashlib.sha256(data).hexdigest(),
                }
            with (
                patch.object(launch, "cli", loopback),
                patch.object(subprocess, "run", offline),
            ):
                env = launch.stage(CONFIG, directory, serving=True)
            launch.require(
                (
                    Path(env["POOL_DATABASE_PASSWORD_FILE"]).read_text()
                    == FIXTURE_PASSWORD
                )
            )
            launch.require(FIXTURE_PASSWORD not in str(env))
        finally:
            mock.shutdown()
            thread.join()


if __name__ == "__main__":
    os.umask(0o077)
    with tempfile.TemporaryDirectory() as temp:
        check(Path(temp))
    print(
        "PASS AWS CLI v2 against synthetic loopback HTTPS S3 and Secrets Manager responses"
    )
