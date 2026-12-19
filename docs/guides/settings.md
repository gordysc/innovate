# Settings

Open Settings from the sidebar footer or by pressing <kbd>Ctrl</kbd>+<kbd>,</kbd> (<kbd>Cmd</kbd>+<kbd>,</kbd> on macOS). Settings brings together app preferences, detected Docker and .NET 11 / Aspire environment details, Aspire Doctor diagnostics, keyboard shortcuts, and version information.

<AppScreenshot
  name="settings"
  alt="Settings page showing Preferences toggles, connected Docker 29.1.0 and .NET 11.0.101 / Aspire 13.6.0 environment cards, and the aspire doctor section"
  caption="Preferences save immediately to settings.json; Environment and Environment checks help diagnose setup issues."
/>

## Preferences

Every change saves immediately to your platform's `settings.json` (see [Where settings live](/start/first-run#where-settings-live)):

| Preference | Default | Effect |
| --- | --- | --- |
| **Appearance** | `System` | Follow your operating system theme, or stay in **Light** or **Dark** mode. |
| **Confirm destructive actions** | On | Ask for confirmation before removing containers, images, volumes, networks, Compose stacks, AppHost list entries, pruning the build cache, or running destructive Aspire resource commands. Image and Volume **Prune…** dialogs still open so you can choose what scope to prune. |
| **Wrap log lines** | Off | Wrap long lines in [Console](/guides/logs#console-output) and container logs instead of scrolling horizontally. |
| **Show Aspire parameters** | Off | Include parameters, secrets and connection strings on [Resources](/guides/resources) and in the Overview's counts. Ones that need a value always show. |
| **Show hidden Aspire resources** | Off | Include internal Aspire resources such as `aspire-dashboard` and rebuilders on [Resources](/guides/resources) and in the command palette. |
| **Show anonymous volumes** | On | Show Docker's unnamed 64-character volumes on [Volumes](/guides/volumes-and-networks#volumes) and in the command palette. |

Innovate also saves your window size to `settings.json` when you close the app and restores it on the next launch (clamped to the `860×520` minimum size). Demo mode (`--demo`) never reads or writes `settings.json`.

## Environment

Two side-by-side cards report what Innovate detected, each with a refresh button:

- **Docker**: engine version, API version, sanitized endpoint URI, host OS and architecture, kernel version, CPU and memory capacity, storage driver, and Docker root directory—or an actionable hint if unavailable.
- **.NET & Aspire**: Aspire CLI version, detected .NET 11+ SDK version, required target (`.NET 11 or newer`), and count of known AppHost projects—or install instructions if tools are missing.

## Environment checks (`aspire doctor`)

Click **Run checks** (or **Run again**) to execute `aspire doctor --format Json`. Each check displays its status (**Pass**, **Warning**, or **Failed**), category badge, description, details, and—when Aspire suggests a fix—a copyable fix bar (extracting any backticked command automatically) and documentation link.

## Keyboard shortcuts and About

Below the diagnostics card, Settings lists the main [keyboard shortcuts](/guides/overview#keyboard-shortcuts), followed by the **About** card containing the installed version, MIT license badge, links to the GitHub repository, issue tracker, and Aspire documentation, and an expandable **Third-party notices** section covering Geist (OFL 1.1), Lucide (ISC), and Rune (MIT).
