#!/usr/bin/env python3
"""Check source launcher image selection on a local Docker Engine with offline scratch images."""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from uuid import uuid4

ROOT = Path(__file__).resolve().parents[1]


def check(client):
    spec = importlib.util.spec_from_file_location("server_launcher", ROOT / "start-container.py")
    launcher = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(launcher)
    endpoint = launcher.local_endpoint(os.environ)
    env = {**os.environ, "DOCKER_HOST": endpoint, "BUILDX_BUILDER": "default"}
    env.pop("DOCKER_CONTEXT", None)
    env.pop("BUILDKIT_HOST", None)
    # This test never needs the operator's Compose project, topology or peer settings.
    env = {k: v for k, v in env.items() if not k.startswith(("COMPOSE_", "POOL_"))}
    docker = ["docker", "--host", endpoint]

    with tempfile.TemporaryDirectory(prefix="compute-pool-source-check-") as name:
        work = Path(name)
        context = work / "context"
        context.mkdir()
        launcher.ROOT = context
        (context / "Dockerfile").write_text('FROM scratch AS desktop\nCOPY marker /marker\n'
                                            'CMD ["/marker"]\nFROM desktop AS provider\n')

        def run(*command, cwd=work):
            return subprocess.check_output(command, cwd=cwd, env=env, text=True).strip()

        for role in (("server", "desktop", "provider") if client else ("server",)):
            project = "pool-image-check-" + uuid4().hex
            tag = "localhost/compute-pool-source-check:" + project
            keep = tag + "-original"
            compose = [*docker, "compose", "--project-name", project, "--env-file", os.devnull,
                       "-f", str(work / "compose.json")]
            create_attempted = False
            try:
                (context / "marker").write_text(role)
                if role == "server":
                    image = launcher.build_server_image(docker, env, tag)
                else:
                    image = run("sh", "-ec", '. "$1"; local_build_image_id "$2" "$3"',
                                "check-source", str(client / "docker-local.sh"), role, tag, cwd=context)
                # Retain the original so a store that garbage-collects untagged images can create it.
                run(*docker, "image", "tag", image, keep)
                (context / "marker").write_text("replacement")
                run(*docker, "buildx", "build", "--builder", "default", "--load", "--network", "none",
                    "--tag", tag, ".", cwd=context)
                if image == run(*docker, "image", "inspect", "--format", "{{.Id}}", tag):
                    raise ValueError("The fixture did not replace the tag.")
                service = {"image": image, "network_mode": "none", "read_only": True,
                           "cap_drop": ["ALL"], "pull_policy": "never"}
                (work / "compose.json").write_text(json.dumps({"services": {"probe": service}}))
                create_attempted = True
                run(*compose, "create", "--no-build", "--pull", "never")
                container = run(*compose, "ps", "-aq", "probe")
                if run(*docker, "inspect", "--format", "{{.Image}}", container) != image:
                    raise ValueError(f"Compose selected another {role} image.")
                marker = work / f"{role}.marker"
                run(*docker, "cp", container + ":/marker", str(marker))
                if marker.read_text() != role:
                    raise ValueError(f"Compose selected the replacement {role} filesystem.")
                print(f"{role}: original build verified after tag replacement", flush=True)
            finally:
                # Compose may have created its container even when the client call failed.
                verification_error = sys.exception()
                cleanup_commands = []
                if create_attempted:
                    cleanup_commands.append([*compose, "down"])
                for ref in (keep, tag):
                    if subprocess.run([*docker, "image", "inspect", ref], env=env,
                                      stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL).returncode == 0:
                        cleanup_commands.append([*docker, "image", "rm", ref])
                failures = []
                for command in cleanup_commands:
                    if subprocess.run(command, cwd=work, env=env, stdout=subprocess.DEVNULL).returncode:
                        failures.append(command[-1])
                if failures:
                    message = f"Could not clean up disposable Docker fixture {project}: {', '.join(failures)}"
                    if verification_error:
                        verification_error.add_note(message)
                    else:
                        raise RuntimeError(message)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--client", type=Path, help="also exercise an adjacent trusted client checkout")
    args = parser.parse_args()
    check(args.client.resolve(strict=True) if args.client else None)
