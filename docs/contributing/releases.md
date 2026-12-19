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

Tag pushes build Linux packages on `ubuntu-22.04` (for broad glibc compatibility across older distributions):

| Target | Runner | Formats |
| --- | --- | --- |
| `x86_64-unknown-linux-gnu` | `ubuntu-22.04` | `.deb`, `.AppImage`, `.tar.gz` |
| `aarch64-unknown-linux-gnu` | `ubuntu-22.04-arm` | `.deb`, `.AppImage`, `.tar.gz` |

Each package is bundled with `rune-cli` installed from the exact Rune commit pinned in `Cargo.toml`.

### Manual test builds and macOS / Windows

You can also trigger the Release workflow manually via **workflow_dispatch** to build packages as workflow artifacts without publishing a GitHub Release. Setting the optional `macos_and_windows` input builds `macos-arm64` / `macos-x64` (`.dmg`, `.zip`, ad-hoc signed) and `windows-x64` (`.exe`, `.zip`) on demand.

## Documentation site deployment

The documentation workflow (`.github/workflows/docs.yml`) runs on `ubuntu-latest`:

- On pull requests touching `docs/**` or the workflow itself, it runs `npm ci && npm run build` to check for build errors and dead links.
- On pushes to `main` touching those paths (or manual dispatch), it builds the VitePress site and deploys it to GitHub Pages at `https://gordysc.github.io/innovate/`.
