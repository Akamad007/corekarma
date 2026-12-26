# Workload executables

## Inspect offline

Run `ls -l bin` and compare the files with [the release contents](FEATURES.md).
The text statistics and audio conversion executables use the CoreKarma
workload protocol. They read bounded bytes from standard input and
produce encrypted output. They do not expose a standalone CLI.

Use each executable only through its reviewed workload image. An operator
must approve the pinned image and isolation profile before dispatch.
Installation of an executable does not publish or approve a workload.
