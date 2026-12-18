# Contributing

Bug reports and pull requests are welcome. For anything larger than a fix,
open an issue first so we can agree on the approach before you write it.

## Building

`./install.sh` builds and installs the app. The README's "Build and run"
section has the commands for running a debug build, the environment variables
debug builds read, and how to try fan control against a fake helper without
touching the real fans.

The workbench lives in its own workspace (`workbench/`) and needs
[utilify-codecs](https://github.com/imran-vz/utilify-codecs) checked out next
to this repository:

```sh
git clone https://github.com/imran-vz/utilify-codecs ../utilify-codecs
```

Everything else builds without it.

## Before you open a pull request

Run the checks from the repository root:

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

If you changed the workbench, run `cargo test --workspace` inside
`workbench/` as well.

Keep a pull request to one change, and write the commit subject as a short
sentence saying what it does ("Add parallel downloads with presets").

## Fans

Changes to `utilify-fanhelper` or the fan controller need extra care: the
helper runs as root and a mistake can leave a Mac's fans at the wrong speed.
Test against the fake helper first (`--fake`, see the README), and say in the
pull request what you tested on real hardware.

## Security

Report vulnerabilities privately. See [SECURITY.md](SECURITY.md).
