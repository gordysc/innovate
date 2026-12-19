# AppHosts

The AppHosts page lists every Aspire AppHost project Innovate knows about—both running projects discovered via `aspire ps` and saved projects you opened earlier.

<AppScreenshot
  name="projects"
  alt="AppHosts page showing the running Shop project with Restart and Stop buttons, the stopped Billing project with Start, and the failed lab project with a red compiler error callout"
  caption="Each AppHost card shows its state, path, SDK version, PID, lifecycle controls, and any startup error."
/>

## Discover existing AppHosts

Click **Open folder…** in the toolbar to scan any directory recursively for Aspire AppHosts. Innovate detects:

- `*.AppHost.csproj` files
- Any `.csproj` containing `<IsAspireHost>true</IsAspireHost>`, `Aspire.AppHost.Sdk`, or `Aspire.Hosting.AppHost`
- Single-file `apphost.cs` files (when no `.csproj` is present in the same directory)

Discovery skips `bin`, `obj`, `node_modules`, and `.git`, and avoids symlink loops. If one AppHost is found, Innovate adds and selects it immediately. If multiple AppHosts are found, a picker dialog lets you choose which ones to add.

## Start, stop, and restart

Each AppHost card provides lifecycle controls:

- **Start** (or **Retry** after a failure): restores packages (`dotnet restore`), builds the project (`dotnet build --no-restore`), and launches it in the background with `aspire start`. Progress updates appear on the card and in the sidebar activity card.
- **Restart**: stops the running AppHost and starts it again.
- **Stop**: stops the running AppHost via `aspire stop`.
- **Select** / **View resources**: selects this AppHost as the active project for [Resources](/guides/resources), [Console](/guides/logs#console-output), [Structured logs](/guides/logs#structured-logs), [Traces](/guides/traces), and [Metrics](/guides/metrics).
- **Dashboard**: opens the AppHost's web dashboard in your default browser (when running).
- **Export telemetry…**: saves resources, console output, structured logs, traces, and metrics for a running AppHost to a `.zip` archive via `aspire export` (also available from the command palette). Innovate shows a warning dialog first—because the archive includes logs and environment details that may contain secrets or connection strings—then **Choose file…** opens your native save dialog.
- **Open folder**: opens the AppHost's directory in your system file manager.

If restore, build, or launch fails, the card displays a danger callout with the extracted compiler, MSBuild, NuGet, or CLI error and a **Copy error** button.

## Create a new .NET 11 project

Click **New project** to scaffold a starter AppHost from one of three templates:

- **Blazor starter** (`aspire-starter`): ASP.NET Core API with a Blazor front end.
- **React starter** (`aspire-ts-cs-starter`): ASP.NET Core API with a React front end.
- **Empty AppHost** (`aspire-empty`): just the AppHost project.

Enter a project name and choose a parent folder. Innovate runs `aspire new` and retargets all generated project files, `apphost.cs` files, and `global.json` to `net11.0` and your installed .NET 11+ SDK, then discovers and adds the new AppHost automatically.

## Add hosting integrations

Click **Add integration** on any AppHost card to browse hosting packages returned by `aspire integration list` (such as Redis, PostgreSQL, or RabbitMQ). Search by display name or package ID, pick a version (or type a specific version), and click **Add integration** to run `aspire add`.

## Destructive actions

- **Remove from list** (trash icon on a card): removes the AppHost from Innovate's remembered list in `settings.json` and clears its selection if active. **Files on disk are never deleted.** Innovate asks for confirmation before removing it from the list (unless **Confirm destructive actions** is turned off in [Settings](/guides/settings)).
