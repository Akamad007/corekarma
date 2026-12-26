# Contribute to CoreKarma Hub UI

Help customers understand what their jobs are doing and help operators see why
work is waiting. A clearer label, a keyboard fix, or a sample-data screenshot
that shows a confusing state is a good first contribution.

## Pick a first change

- Navigate **Customers** and **Fleet** with the keyboard. Report where focus
  gets lost after opening and closing a record, or after filtering a list.
- Inspect an empty job list, an unavailable runtime, or a stale provider.
  Improve the message if it leaves people unsure what to do next.
- Test a narrow viewport with synthetic records. Include the screen size and
  the steps that show a clipped control or hard-to-read column.

## Check and share your change

Follow [Develop](README.md#develop) for the pinned Node version and checks.
Use the [backend workflow](README.md#run-with-the-backend) to test the exported
console through the Rust server. Include before and after screenshots for a
visual change and describe any keyboard or responsive checks you ran. Update
[FEATURES.md](FEATURES.md) when users can do something different.

Keep authorization, billing, and policy decisions in Rust. Use sample accounts
and redact secrets and customer content. For security concerns, contact the
deployment maintainer privately or use the hosting repository's private
reporting feature if enabled. This repository uses [Apache-2.0](LICENSE).
