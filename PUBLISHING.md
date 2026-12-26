# Publish CoreKarma

The root repository contains `server`, `client`, `server-ui`, and `client-ui`.
See [installation](START-HERE.md) for how to deploy the components.

## Review the commit

Use the Git author name and public email you want attached to the project.
Review the [Apache-2.0 license](LICENSE) and component notices. Run the
full-history credential and private-path scan from the root with Gitleaks
installed.

```sh
python3 -B server/scripts/check-release-secrets.py
```

The **Publication security** workflow runs the same checks on pushes and pull
requests. Keep deployment credentials and directories outside the source tree.

## Push to GitHub

The destination for this release is `Akamad007/corekarma`. From this checkout,
confirm that `origin` points there and push `main`.

```sh
git remote get-url origin
git push -u origin main
```

Verify that `main` shows all four component directories. The repository
visibility setting determines access to source. The push does not deploy a
server or expose a running pool.

## Qualify installers

Use the [server release checks](server/docs/release-readiness.md) and
[client installer checks](client/docs/desktop-checks.md) on the exact source
commit and packages. Use the [verification guide](server/docs/verification.md)
to confirm supported platforms. Publish signed packages, checksums, and
license notices for the qualified builds.
