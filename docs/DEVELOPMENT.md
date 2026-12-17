# Development

Commands below assume sibling `bobr` and `bobr-recipes` checkouts and are run
from their parent directory. Recipe builds require the environment described
in [Installation](./INSTALLATION.md#build-requirements).

## Build and check Bobr

Source builds require Rust/Cargo, a native C toolchain, and `rustfmt`/`clippy`.
The complete release gate also requires the `x86_64-unknown-linux-musl` Rust
target, `musl-gcc`, and packaging tools including `readelf`, `strip`, `tar`,
`xz`, and `sha256sum`. It runs on x86-64 Linux and requires the exact Rust
version selected by `RUST_TOOLCHAIN` in both CI and release workflows.

For an edit-compile-test cycle:

```sh
(cd bobr && cargo build --workspace --locked)
(cd bobr && cargo test --workspace --locked)
```

Additional tests gated by `integration-tests` require a working Linux sandbox
environment (user namespaces and mounts):

```sh
(cd bobr && cargo test --workspace --all-features --locked)
```

CI and the release gate do not currently enable these feature-gated tests.

These commands do not install binaries. Before acceptance testing, run the
complete release gate and install its verified archive:

```sh
bobr/tools/release-check-and-install.sh
```

The gate checks formatting, clippy, tests, rustdoc, the installer, and static
musl release packaging and smoke tests. It installs `bobr`, `bobr-config`,
`bobr-repo`, `bobr-fsobj-hash`, and `bobr-sandbox-launcher` after the checks pass.
The bundle launcher is checked but not installed.

A clean checkout is required by default. Use `--allow-dirty` while developing;
the installed `bobr --build-info` records the commit and dirty state.
The destination is `$CARGO_INSTALL_ROOT/bin`, then `$CARGO_HOME/bin`, then
`~/.cargo/bin`; `--bin-dir DIR` overrides it. Put that directory before other
Bobr installations on `PATH`.

## Check recipes

Run the standalone recipe check suite with `git`, `jq`, Nickel, `patch`,
Python 3, `rg`, `shellcheck`, `tar`, and `bobr-fsobj-hash` on `PATH`:

```sh
bobr-recipes/tools/check.sh
```

After editing local sources in the recipes checkout, refresh their adjacent
`*.fsobj-hash` locks:

```sh
bobr-recipes/bin/bobr-update-fsobj-hashes.sh
```

Use `bobr-recipes/bin/bobr-update-fsobj-hashes.sh --check` to verify the locks.
To lower a request using saved values and defaults, run from the store root:

```sh
bobr-config --generate ./bobr.ncl
```

## Acceptance builds

Set up a new store with [a configuration entry](./GETTING_STARTED.md#configure-a-request).
For a cold `world` build, set `build.providers` to `[]` or
select providers with `mappings = false`. A new store can reuse prebuilt
results if its providers supply mappings.

Set `build.goals` to `["world"]`, then generate and build:

```sh
bobr-config --generate ./bobr.ncl
bobr ./request.json
```

Set `build.goals` to `["test_all"]` and run the same commands to build the
acceptance recipes in that store.

`world` builds the shipped images and host bundles; `test_all` runs the separate
acceptance recipes and can reuse results from the preceding build. A cold
`world` build takes hours. See [Build logging](./LOGGING.md) for diagnostics.

## Documentation

Build or preview the user documentation with mdBook:

```sh
(cd bobr && mdbook build)
(cd bobr && mdbook serve)
```

The Documentation workflow builds the book for documentation changes on
pull requests and pushes to `master`. After publishing a GitHub Release,
the Release workflow deploys the book and installer from that tag to
GitHub Pages. The installer downloads the archive and `SHA256SUMS` from
the same release.

To redeploy an existing release, run the Documentation workflow from
`master` and enter its tag as `release_tag`. This replaces the live site
and installer with that release's versions.
