# Contribute to CoreKarma Node UI

Help someone submit their first job, recover an interrupted transfer, or tell at
a glance what their machine is sharing. You can improve these workflows with
sample inputs and CPU-only test data.

## Pick a first change

- Walk through **New job** or **Job batches** with the client repository's
  examples. Report a step where it is unclear which jobs were accepted or
  whether an unconfirmed request can be retried.
- Try the pairing and unlock flow using only the keyboard. Check that errors
  are announced and the next action is easy to find.
- Check the machine screen with CPU-only inventory or a disconnected agent.
  Make the readiness and local sharing controls easier to understand.

## Check and share your change

Follow [Develop](README.md#develop) for the pinned Node version and checks.
Use the [backend workflow](README.md#run-with-the-backend) to test the exported
UI through the Rust client. Include before and after screenshots for a visual
change and describe any keyboard or responsive checks you ran. Update
[FEATURES.md](FEATURES.md) when users can do something different.

Keep permissions, local machine controls, and transfer verification in Rust.
Use synthetic jobs and redact peer addresses, secrets, and customer content.
For security concerns, contact the deployment maintainer privately or use the
hosting repository's private reporting feature if enabled. This repository
uses [Apache-2.0](LICENSE).
