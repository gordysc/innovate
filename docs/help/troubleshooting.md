# Troubleshooting

Use this page when Innovate cannot reach Docker, cannot find the .NET 11 SDK or Aspire CLI, or cannot read Aspire telemetry.

You can also open [Settings](/guides/settings) (<kbd>Ctrl</kbd>+<kbd>,</kbd> or <kbd>Cmd</kbd>+<kbd>,</kbd>) to inspect the detected Docker endpoint, .NET SDK version, Aspire CLI version, and `aspire doctor` results.

## Docker is not found or not running

Innovate shows **Docker isn't available** in the sidebar footer and on Docker pages when it cannot connect to an engine.

1. **Start your container engine.**
   - On Linux: run `sudo systemctl start docker` (or start Docker Desktop, Colima, Rancher Desktop, or Podman).
   - On macOS: start Docker Desktop, OrbStack, or Colima.
   - On Windows: start Docker Desktop and wait until the engine finishes starting.
2. **Check `DOCKER_HOST` and `DOCKER_CONTEXT`.** If `DOCKER_HOST` is set, Innovate tries only that endpoint and does not fall back to default sockets. If `DOCKER_CONTEXT` names a context that does not exist, Innovate reports that context as missing. Run `docker context ls` to verify your active context.
3. **Reconnect.** Innovate retries automatically with exponential backoff up to 30 seconds. Press <kbd>Ctrl</kbd>+<kbd>R</kbd> (<kbd>Cmd</kbd>+<kbd>R</kbd> on macOS) or click **Try again** to probe immediately.

## Permission denied connecting to Docker

On Linux, Docker's socket `/var/run/docker.sock` is typically owned by `root:docker`. If your user is not in the `docker` group, Innovate reports permission denied.

1. Add your user to the `docker` group:

   ```sh
   sudo usermod -aG docker "$USER"
   ```

2. Sign out and sign back in so the new group membership takes effect.
3. Alternatively, use rootless Docker or rootless Podman; Innovate checks `$XDG_RUNTIME_DIR/docker.sock` and `$XDG_RUNTIME_DIR/podman/podman.sock` automatically.

On Windows, add your user to the `docker-users` group and sign back in, or restart Docker Desktop.

On macOS, check permissions on the Docker socket or restart Docker Desktop.

## Compose `Up` is disabled or fails

- **`Up` is disabled in the UI:** Docker did not report the project's `com.docker.compose.project.config_files` label, or the Compose files are not available. `Stop`, `Restart`, and `Down` still work by project name even when the Compose files are gone.
- **`docker` CLI not found:** Compose actions run the `docker compose` CLI rather than the Engine API. Install the Docker CLI and make sure `docker` is on `PATH`.

## Aspire CLI or .NET 11 SDK is missing

Innovate requires **both** a .NET 11+ SDK and the Aspire CLI. Older .NET SDK versions are ignored.

1. Install the [.NET 11 SDK](https://dotnet.microsoft.com/download/dotnet/11.0) or newer. Verify it with:

   ```sh
   dotnet --list-sdks
   ```

   At least one listed version must have major version `11` or higher.
2. Install or update the Aspire CLI:

   ```sh
   dotnet tool install -g Aspire.Cli
   ```

   If the CLI was already installed but fails to run:

   ```sh
   dotnet tool update -g Aspire.Cli
   ```

3. Click **Check again** on the [AppHosts](/guides/apphosts) or [Settings](/guides/settings) page, or press <kbd>Ctrl</kbd>+<kbd>R</kbd> (<kbd>Cmd</kbd>+<kbd>R</kbd> on macOS).

When launched from a desktop menu without shell startup files, Innovate still checks `~/.dotnet`, `~/.aspire/bin`, `~/.dotnet/tools`, and standard platform installation paths (`/usr/share/dotnet`, `/usr/local/share/dotnet`, `/opt/dotnet`, `/opt/homebrew/opt/dotnet/libexec`, `C:\Program Files\dotnet`). If your SDK lives elsewhere, set `DOTNET_ROOT` in your login environment.

## Structured logs, traces, or metrics are unavailable

Structured logs, traces, and metrics come from the running AppHost's dashboard—not from the Aspire CLI directly.

1. **Wait for the AppHost to finish starting.** Telemetry starts after `aspire describe --include-hidden` reports the hidden `aspire-dashboard` resource with its URL and API key.
2. **Check HTTPS development certificates.** Run **Aspire Doctor** in [Settings](/guides/settings) and follow any fix hints for `dev-certs` (such as trusting the HTTPS dev certificate). Note that Innovate accepts self-signed certificates for loopback dashboard addresses (`localhost`, `*.localhost`, `127.0.0.0/8`, `::1`), but non-loopback dashboard URLs require a trusted certificate.
3. **Metrics show "No metrics yet" or a schema error.** Metrics are read from `~/.aspire/dashboard/runs/<RunId>/dashboard.db`. Make sure the selected AppHost is running and has emitted at least one metric point. If an Aspire update changes how metrics are stored, the page says so and names the schema version. Logs and traces still work; look for an Innovate update.
4. **Telemetry stopped after an AppHost restart.** Innovate resets console lines, structured logs, traces, and metrics whenever an AppHost restarts with a new PID or dashboard URL. If the stream stays blank, press <kbd>Ctrl</kbd>+<kbd>R</kbd> (<kbd>Cmd</kbd>+<kbd>R</kbd> on macOS) to reload Aspire state.

## Diagnostics and debug logs

By default, Innovate logs at `warn,innovate=info`. To see detailed logs when filing a bug report, run Innovate from a terminal with `INNOVATE_LOG`:

```sh
INNOVATE_LOG=info,innovate=debug,innovate_docker=debug,innovate_aspire=debug innovate
```

Logs go to stderr. Tokens, API keys, and passwords are redacted before logging, but always review terminal output before sharing it publicly.
