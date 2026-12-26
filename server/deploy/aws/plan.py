"""Build or verify the two EC2 configuration and IAM pairs offline."""

import json
import os
from pathlib import Path
import re
import stat
import sys

# Load only the launcher next to this verified script under Python -I.
if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import launch

ACCESS_KEYS = {"secrets_endpoint", "s3_endpoint", "owner_user", "owner_secret_arn"}
ENDPOINT_ID = r"vpce-(?:[a-f0-9]{8}|[a-f0-9]{17})"
POLICY_VERSION = "2012-10-17"


def load(path):
    flags = os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK | os.O_NOCTTY
    with os.fdopen(os.open(path, flags), "rb") as stream:
        launch.require(stat.S_ISREG(os.fstat(stream.fileno()).st_mode))
        data = stream.read(launch.MAX_CONFIG_BYTES + 1)
        launch.require(len(data) <= launch.MAX_CONFIG_BYTES)
        return launch.decode(data)


def statement(action, resource, region, endpoint, **conditions):
    return {
        "Effect": "Allow",
        "Action": action,
        "Resource": resource,
        "Condition": {
            "StringEquals": {
                "aws:RequestedRegion": region,
                "aws:SourceVpce": endpoint,
                **conditions,
            }
        },
    }


def policy(cfg, access, serving):
    region = cfg["region"]
    bucket = "arn:aws:s3:::" + cfg["bucket"]
    endpoint = access["s3_endpoint"]
    statements = [
        statement(
            "secretsmanager:GetSecretValue",
            cfg["secret_arn"],
            region,
            access["secrets_endpoint"],
            **{"secretsmanager:VersionStage": launch.SECRET_STAGE},
        ),
        statement("s3:GetBucketLocation", bucket, region, endpoint),
    ]
    for name in (launch.CA, launch.PUBLISHER) if serving else (launch.CA,):
        statements.append(
            statement(
                "s3:GetObjectVersion",
                f"{bucket}/{name}",
                region,
                endpoint,
                **{"s3:VersionId": cfg[name]["version"]},
            )
        )
    return {"Version": POLICY_VERSION, "Statement": statements}


def documents(runtime, access):
    launch.validate(runtime, serving=True)
    launch.require(runtime["bucket"] != "replace-with-private-trust-bucket")
    launch.require(
        not runtime["database_url"].startswith("postgresql://example.abcdefghijkl.")
    )
    launch.require(set(access) == ACCESS_KEYS)
    for key in ("secrets_endpoint", "s3_endpoint"):
        launch.require(re.fullmatch(ENDPOINT_ID, access[key]))
    launch.require(access["secrets_endpoint"] != access["s3_endpoint"])
    launch.require(runtime["secret_arn"] != access["owner_secret_arn"])
    for key in launch.LIMITS:
        launch.require(runtime[key]["version"] != "REPLACE_WITH_VERSION")
    owner = dict(
        runtime,
        database_user=access["owner_user"],
        secret_arn=access["owner_secret_arn"],
    )
    owner.pop(launch.CREDIT_SETTING, None)
    launch.validate(owner, serving=False)
    return {
        "serve.json": runtime,
        "serve-policy.json": policy(runtime, access, True),
        "maintenance.json": owner,
        "maintenance-policy.json": policy(owner, access, False),
    }


def render(doc):
    return (json.dumps(doc, sort_keys=True, indent=2) + "\n").encode()


def main(args):
    if len(args) != 4 or args[0] not in ("build", "check"):
        sys.exit("Usage: plan.py build|check EC2_JSON ACCESS_JSON PLAN_DIRECTORY")
    mode, config, access, directory = args
    target = Path(directory)
    step = "serving configuration"
    try:
        runtime = load(config)
        step = "EC2 settings, owner login, endpoint IDs or S3 pins"
        files = documents(runtime, load(access))
        step = "private plan directory"
        if mode == "build":
            target.mkdir(mode=0o700)
        launch.checked(target, os.geteuid(), {0o700}, directory=True)
        for name, expected in files.items():
            step = name
            path = target / name
            if mode == "build":
                with path.open("xb") as stream:
                    stream.write(render(expected))
            launch.checked(path, os.geteuid(), {0o600})
            launch.require(render(load(path)) == render(expected))
        step = "unexpected plan files"
        launch.require(set(item.name for item in target.iterdir()) == set(files))
    except Exception:
        sys.exit(
            f"Plan rejected at {step}. Check the inputs and use a fresh directory for build."
        )
    print("PASS Two local configuration and IAM pairs match. No AWS calls made.")


if __name__ == "__main__":
    os.umask(0o077)
    main(sys.argv[1:])
