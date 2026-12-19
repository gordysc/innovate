# Releases

Innovate releases are built and published automatically by `.github/workflows/release.yml` when a version tag is pushed.

## Cutting a release

1. Update `[workspace.package].version` in the root `Cargo.toml` (for example, `0.2.0`).
2. Run the [standard checks](/contributing/testing#standard-checks-before-pushing), open a pull request, and merge it into `main`.
3. Create and push a matching `v`-prefixed tag:

   ```sh
   git tag v0.2.0
   git push origin v0.2.0
   ```

The workflow checks that the tag matches `Cargo.toml` (`v<version>`), builds release bundles, generates `SHA256SUMS`, signs build provenance attestations with `actions/attest-build-provenance`, and publishes the GitHub Release with generated release notes.

## What gets built

Tag pushes build Linux packages on Ubuntu 22.04 so the binaries run on any distribution with **glibc 2.35 or newer**:

| Target | Runner | Formats |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` (`x64`) | `ubuntu-22.04` | `.deb`, `.AppImage`, `.tar.gz` |
| `aarch64-unknown-linux-gnu` (`arm64`) | `ubuntu-22.04-arm` | `.deb`, `.AppImage`, `.tar.gz` |

Each package is bundled with `rune-cli` installed from the exact Rune commit pinned in `Cargo.toml`, using `[package.metadata.rune.bundle]` in `crates/innovate/Cargo.toml`.

### Manual builds for macOS and Windows

Tag pushes do not build macOS or Windows packages because macOS and Windows GitHub Actions runners cost significantly more than Linux runners, and nobody has tested Innovate on macOS or Windows yet.

To opt in to macOS and Windows packages on demand, the repository owner can run the **Release** workflow manually via **Actions → Release → Run workflow**:

- Leave **`macos_and_windows`** unchecked to build the Linux packages as workflow artifacts without publishing a GitHub Release.
- Check **`macos_and_windows`** to build macOS and Windows packages **instead of Linux** (uploaded as workflow artifacts, not published as a release):

| Target | Runner | Formats | Notes |
| --- | --- | --- | --- |
| `aarch64-apple-darwin` | `macos-latest` | `.dmg`, `.zip` (`app-zip`) | Ad-hoc signed (`APPLE_SIGN_IDENTITY=-`), minimum macOS 13.0 |
| `x86_64-apple-darwin` | `macos-latest` | `.dmg`, `.zip` (`app-zip`) | Ad-hoc signed (`APPLE_SIGN_IDENTITY=-`), minimum macOS 13.0 |
| `x86_64-pc-windows-msvc` | `windows-latest` | `.exe` (`win-setup`), `.zip` (`win-zip`) | Unsigned |

## Documentation site deployment

The documentation workflow (`.github/workflows/docs.yml`) runs on `ubuntu-latest`:

- On pull requests touching `docs/**` or the workflow itself, it runs `npm ci && npm run build` to check for build errors and dead links.
- On pushes to `main` touching those paths (or manual dispatch), it builds the VitePress site and deploys it to GitHub Pages at `https://gordysc.github.io/innovate/`.
