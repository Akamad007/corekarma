"""Validate disposable Docker containers without printing credentials or mounts."""

import json
import sys


def require(condition, message):
    if not condition:
        raise SystemExit(f"Container check failed: {message}")


def verify(server, database, migrator, internal):
    require(server["State"]["Health"]["Status"] == "healthy", "server is unhealthy")
    require(internal is True, "database network is not internal")
    ports = database["NetworkSettings"]["Ports"] or {}
    require(not any(ports.values()), "PostgreSQL has a published port")
    require(server["Config"]["User"] == "10001:10001", "unexpected server UID or GID")
    host = server["HostConfig"]
    require(host["ReadonlyRootfs"] is True, "server root filesystem is writable")
    require(host["Init"] is True, "server init is disabled")

    mounts = {item["Destination"]: item for item in server["Mounts"]}
    if "/tmp" in mounts:
        require(mounts.pop("/tmp")["Type"] == "tmpfs", "unexpected /tmp mount")
    secrets = {"/run/secrets/workload_publisher", "/run/secrets/runtime_password"}
    require(set(mounts) == secrets | {"/state"}, "unexpected or missing server mounts")
    require(mounts["/state"]["Type"] == "volume", "expected a server state volume")
    require(all(mounts[path]["RW"] is False for path in secrets), "writable server secret")

    state = migrator["State"]
    require(state["Status"] == "exited" and state["ExitCode"] == 0, "migration failed")
    require(migrator["Image"] == server["Image"], "migration and server images differ")


if __name__ == "__main__":
    server, database, migrator = json.load(sys.stdin)
    verify(server, database, migrator, json.loads(sys.argv[1]))
    print("PASS server isolation, private PostgreSQL ports and migration image")
