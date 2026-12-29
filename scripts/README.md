# Checks and releases

Last updated: 2026-12-29

## Local checks

```sh
python3 scripts/check.py
```

`check.py` runs Rust formatting, the workspace tests, strict Clippy, the script tests
(`scripts/tests`), the three Silicon Apps discovery commands against the CLI the tests just
built, the web tests and build, and the real-binary end-to-end journey in `tests/e2e`
(against a fake Silicon Accounts; `CONNECT_E2E_BASE` picks its four ports). `--skip-web` and
`--skip-e2e` narrow it; CI runs all of it. It installs nothing: use Python 3.11+ (standard
library only), Node 24+ and the current stable Rust toolchain.

## Running against a local Silicon Accounts stack

```sh
CONNECT_TEST_STACK=/path/to/test-stack.json scripts/dev-accounts.sh [--build]   # start (idempotent)
scripts/e2e-accounts.sh                                                        # eight scenarios, real tokens
scripts/dev-accounts-stop.sh                                                   # stop
```

`dev-accounts.sh` (`dev_accounts.py up`) starts the MCP fixtures on 127.0.0.1:4242 and the
service on 127.0.0.1:4241 against a Silicon Accounts on this machine, registers silicon-connect's
webhook there with the app's credentials and proves a signed test delivery; `restart` and
`status` are the other commands. `e2e-accounts.sh` needs a silicon-accounts checkout
(`SILICON_ACCOUNTS_DIR`, for its testkit, and `SILICON_ACCOUNTS_CLI`); see
[tests/e2e/README.md](../tests/e2e/README.md).

## Silicon Apps packages

Silicon Connect's CLI reaches Carbons and Silicons only through Silicon Apps
(`silicon-apps install silicon-connect`), whose updater keeps installed copies current; the CLI has no
updater of its own. A release is one archive per target:

- `dist/apps/silicon-connect-<version>-<target>.tar.gz`, holding `apps.yaml` (listing only that
  target) and the binary at `bin/silicon-connect` (`bin/silicon-connect.exe` on Windows), and
- `dist/apps/silicon-connect-<version>-<target>.tar.gz.sha256`.

`packaging/apps.yaml.in` is the manifest template. `scripts/package-apps.sh` builds one
archive:

```sh
scripts/package-apps.sh <version> <target> <binary>
```

It refuses, with the reason, a version other than the workspace version in `Cargo.toml`, a
name that is not a Silicon Apps target, and a binary that is not an executable for that
target (Linux binaries must be static, Windows ones console programs). Whenever this
machine can run the binary, it then runs `silicon-connect --version`, `--help`, `accounts --json`
and `login status --json` in an empty home with nothing else in the environment, exactly as
Silicon Apps' validation workers do, and packs nothing unless each answers as required
(`"app_id":"silicon-connect"`, `{"authenticated":false}`, no files written). It runs
`silicon-apps validate` and `silicon-apps pack`, opens the archive to confirm it holds
exactly the manifest and the checked binary, runs the commands again from the extracted
copy, and writes the `.sha256`. It never overwrites an archive.

`PACKAGE_APPS_EMULATOR=qemu-arm` (or `qemu-aarch64`) runs a foreign Linux binary through
qemu-user for those checks. `--check-only [--record FILE]` runs only the binary checks and
writes a record of them; `--checked-record FILE` lets a machine that cannot run a binary
pack it on the strength of that record (same target, version and SHA-256);
`--require-discovery` refuses to pack when neither happened. `--allow-dynamic` (with `--check-only` only) accepts a
dynamically linked Linux development build, which is how `check.py` checks the debug CLI; packages are always static.

The packer is the official Silicon Apps CLI, 0.2.0 or newer:
`cargo install --locked silicon-apps-cli --version 0.2.0`. `validate` and `pack` are local
and need no sign-in; the script runs them with an empty Apps home so no session is read.

On a Mac with Apple silicon:

```sh
cargo build --locked --release -p silicon-connect-cli
scripts/package-apps.sh 0.3.0 macos-aarch64 target/release/silicon-connect
```

A Linux archive from any machine, built static with Zig (on a Mac the script cannot run
the Linux binary, says so and packs it; CI runs the checks on Linux):

```sh
python3 -m pip install 'cargo-zigbuild==0.25.1' 'ziglang==0.15.2'
rustup target add x86_64-unknown-linux-musl
cargo zigbuild --locked --release -p silicon-connect-cli --target x86_64-unknown-linux-musl
scripts/package-apps.sh 0.3.0 linux-x86_64 target/x86_64-unknown-linux-musl/release/silicon-connect
```

## Release workflow

`.github/workflows/release.yml` runs on every push to `staging`, on a `v*` tag (which must equal the
CLI version) or by hand. On `staging` it first compares the version with what people have, and stops when nothing
is new. It has read-only repository permissions and publishes nothing.

| Target | Runner | Rust target | Tests on the runner |
|---|---|---|---|
| `linux-x86_64` | ubuntu-24.04 | `x86_64-unknown-linux-musl` (Zig) | yes (gnu host) |
| `linux-i686` | ubuntu-24.04 | `i686-unknown-linux-musl` (Zig) | no; commands checked natively |
| `linux-aarch64` | ubuntu-24.04-arm | `aarch64-unknown-linux-musl` (Zig) | yes (gnu host) |
| `linux-armv7hf` | ubuntu-24.04 | `armv7-unknown-linux-musleabihf` (Zig) | no; commands checked through qemu-arm |
| `macos-x86_64` | macos-15-intel | `x86_64-apple-darwin` | yes |
| `macos-aarch64` | macos-15 | `aarch64-apple-darwin` | yes |
| `windows-x86_64` | windows-2025 | `x86_64-pc-windows-msvc` | yes |
| `windows-aarch64` | windows-11-arm | `aarch64-pc-windows-msvc` | yes |

Each native job tests the CLI, client, daemon and MCP transports, builds the release CLI
(the local daemon is embedded in `silicon-connect`), and runs `package-apps.sh --check-only` on the
binary. The packaging job installs `silicon-apps-cli` 0.2.0, packs one archive per target
(checking the Linux ones again, natively or through qemu; macOS and Windows ones by their
native records), writes `SHA256SUMS` and uploads the artifact
`silicon-connect-silicon-apps-release` (archives, `.sha256` files and `SHA256SUMS`). The check records stay in
the artifacts of the native jobs.

## Publishing

**The ordinary way is a new version:** raise it in `Cargo.toml` and write `docs/releases/VERSION.md`, what people
should know. `staging` builds, checks and keeps all eight archives, and the release of `main` publishes exactly
those, after the backend. [deploy/packages.toml](../deploy/packages.toml) says what belongs to a package: a change
there without a new version fails on `staging`.

By hand, for when that is not possible: sign in to Silicon Apps as an author of `silicon-connect`, then, from the downloaded artifact:

```sh
sha256sum -c SHA256SUMS
silicon-apps upload silicon-connect --target linux-x86_64 silicon-connect-0.3.0-linux-x86_64.tar.gz
silicon-apps upload silicon-connect --target linux-i686 silicon-connect-0.3.0-linux-i686.tar.gz
silicon-apps upload silicon-connect --target linux-aarch64 silicon-connect-0.3.0-linux-aarch64.tar.gz
silicon-apps upload silicon-connect --target linux-armv7hf silicon-connect-0.3.0-linux-armv7hf.tar.gz
silicon-apps packages silicon-connect
silicon-apps release silicon-connect --version 0.3.0 --package <id> --package <id> --package <id> --package <id>
silicon-apps promote silicon-connect <development-release-id> --version 0.3.0
```

Every upload is validated again on its target's worker. A development release installs
with `silicon-apps install 'silicon-connect>dev'`; `silicon-apps install silicon-connect` takes the latest
production release once it is promoted. Publish the crates in dependency order
(`silicon-connect-core`, `silicon-connect-mcp`, `silicon-connect-api`, `silicon-connect-daemon`, `silicon-connect-client`,
`silicon-connect-cli`) with `cargo publish -p <crate>`.

## Service

[deploy/README.md](../deploy/README.md) explains how the service and the website
go live.

## Community catalog

`python3 scripts/import-directory.py --revision <40-character commit>` updates the bundled community list from its
upstream repository. Review the difference before committing it; see
[crates/server/catalog/README.md](../crates/server/catalog/README.md).
