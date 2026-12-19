//! Known Aspire AppHosts: start, stop, discover, create new projects, and add integrations.

mod dialogs;

use std::path::Path;

use innovate_core::aspire::{AppHost, AppHostState, ToolStatus};
use innovate_core::{AspireCommand, NoticeLevel, format};
use rune::{El, FileDialogOptions, TextEdit, Tx, col, el, icon, row, text};
use rune_kit::{Badge, Button, ButtonVariant, Callout, ControlSize, Kit, Link};

use crate::app::{App, Route, export_op_key};
use crate::icons;
use crate::theme;
use crate::ui::dialogs::Confirm;
use crate::ui::{PageView, Ui, widgets};

pub const ASPIRE_CLI_URL: &str = "https://aspire.dev/get-started/install-cli/";
pub const DOTNET_11_URL: &str = "https://dotnet.microsoft.com/download/dotnet/11.0";

pub struct NewProjectDialog {
    pub template: usize,
    pub name: TextEdit,
    pub folder: TextEdit,
    /// Show validation errors immediately once the user edits or tries to create.
    pub touched: bool,
}

impl Default for NewProjectDialog {
    fn default() -> Self {
        Self { template: 0, name: TextEdit::new(""), folder: TextEdit::new(""), touched: false }
    }
}

pub struct IntegrationDialog {
    /// AppHost project path receiving the integration.
    pub host_path: String,
    pub query: TextEdit,
    pub selected_package: Option<String>,
    pub version: TextEdit,
}

impl IntegrationDialog {
    pub fn new(host_path: String) -> Self {
        Self { host_path, query: TextEdit::new(""), selected_package: None, version: TextEdit::new("") }
    }
}

impl Default for IntegrationDialog {
    fn default() -> Self {
        Self::new(String::new())
    }
}

pub struct DiscoverDialog {
    pub folder: String,
    pub paths: Vec<String>,
    pub chosen: Vec<bool>,
}

#[derive(Default)]
pub struct State {
    pub new_project_open: bool,
    pub new_project: NewProjectDialog,
    pub integration_open: bool,
    pub add_integration: IntegrationDialog,
    pub discover: Option<DiscoverDialog>,
}

pub fn sync(app: &mut App) {
    // Keep the integration dialog's selection in sync when the catalog arrives.
    if app.pages.projects.integration_open
        && app.pages.projects.add_integration.selected_package.is_none()
        && let Some(first) = app.aspire.integrations.first()
    {
        app.pages.projects.add_integration.selected_package = Some(first.package.clone());
        app.pages.projects.add_integration.version.replace_text_recorded(&first.version);
    }
}

/// A search of `folder` found these AppHosts.
pub fn discovered(app: &mut App, folder: String, paths: Vec<String>) {
    app.aspire.discovered.insert(folder.clone(), paths.clone());
    match paths.as_slice() {
        [] => {
            app.notify(NoticeLevel::Warning, "No AppHosts found", Some(format!("No Aspire AppHost project was found in {folder}.")));
        }
        [only] => {
            let path = only.clone();
            app.open_app_host(&path);
            app.notify(NoticeLevel::Success, format!("Added {}", crate::app::app_host_name(&path)), Some(path));
        }
        many => {
            let chosen = vec![true; many.len()];
            app.pages.projects.discover = Some(DiscoverDialog { folder, paths: many.to_vec(), chosen });
        }
    }
}

pub fn open_new_project(app: &mut App) {
    let default_folder = default_projects_folder(app);
    let mut dialog = NewProjectDialog::default();
    if let Some(folder) = default_folder {
        dialog.folder.replace_text_recorded(&folder);
    }
    app.pages.projects.new_project = dialog;
    app.pages.projects.new_project_open = true;
}

pub fn open_add_integration(app: &mut App, host_path: &str) {
    let mut dialog = IntegrationDialog::new(host_path.to_owned());
    if let Some(first) = app.aspire.integrations.first() {
        dialog.selected_package = Some(first.package.clone());
        dialog.version.replace_text_recorded(&first.version);
    }
    app.pages.projects.add_integration = dialog;
    app.pages.projects.integration_open = true;
    app.send(AspireCommand::LoadIntegrations { path: host_path.to_owned() });
}

fn default_projects_folder(app: &App) -> Option<String> {
    let first = app.aspire.app_hosts.first()?;
    let project_dir = Path::new(&first.path).parent()?;
    let solution_dir = project_dir.parent().unwrap_or(project_dir);
    let root = if project_dir.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.ends_with(".AppHost")) {
        solution_dir.parent().unwrap_or(solution_dir)
    } else {
        solution_dir
    };
    Some(root.to_string_lossy().into_owned())
}

/// Validates a new Aspire project name. Returns an actionable message when invalid.
pub fn validate_project_name(raw: &str) -> Option<&'static str> {
    let name = raw.trim();
    if name.is_empty() {
        return Some("Enter a project name.");
    }
    if name.len() > 100 {
        return Some("Use 100 characters or fewer.");
    }
    let first = name.chars().next()?;
    if !(first.is_ascii_alphabetic() || first == '_') {
        return Some("Start with a letter or underscore.");
    }
    if name.ends_with('.') || name.contains("..") {
        return Some("Don't end with a dot or use consecutive dots.");
    }
    if !name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
        return Some("Use only letters, numbers, dots, hyphens or underscores.");
    }
    let stem = name.split('.').next().unwrap_or(name).to_ascii_uppercase();
    let reserved = matches!(
        stem.as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    );
    if reserved {
        return Some("That name is reserved by the operating system.");
    }
    None
}

fn pick_folder_to_discover(tx: &mut Tx) {
    let options = FileDialogOptions { title: "Open AppHost folder".into(), ..Default::default() };
    tx.open_folder(options, |s: &mut App, result, _| match result {
        Ok(Some(path)) => {
            let folder = path.to_string_lossy().into_owned();
            let label = path.file_name().and_then(|n| n.to_str()).unwrap_or(&folder).to_owned();
            s.start(format!("discover:{folder}"), format!("Searching {label}"), |op| AspireCommand::Discover { op, folder });
        }
        Ok(None) => {}
        Err(error) => {
            s.notify(NoticeLevel::Error, "Couldn't open folder picker", Some(error.to_string()));
        }
    });
}

fn open_host_folder(app: &mut App, path: &str, tx: &mut Tx) {
    let folder = Path::new(path).parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or_else(|| Path::new(path));
    if let Err(error) = tx.open_path(folder) {
        app.notify(NoticeLevel::Error, "Couldn't open the folder", Some(error.to_string()));
    }
}

fn ask_remove_host(app: &mut App, path: String, name: String) {
    let confirm = Confirm::new(
        format!("Remove {name} from AppHosts?"),
        "This only removes it from Innovate's list. The files on disk aren't touched.",
        "Remove",
        move |s, _| s.forget_app_host(&path),
    );
    app.ask(confirm);
}

pub fn state_label(state: AppHostState) -> &'static str {
    match state {
        AppHostState::Running => "Running",
        AppHostState::Starting => "Starting…",
        AppHostState::Stopping => "Stopping…",
        AppHostState::Stopped => "Stopped",
        AppHostState::Failed => "Failed",
    }
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    dialogs::render(app, ui);

    let tools_missing = matches!(app.aspire.tools, ToolStatus::Missing { .. });
    let open_folder = widgets::secondary(k, "Open folder…", &icons::FOLDER_OPEN, |_: &mut App, tx: &mut Tx| {
        pick_folder_to_discover(tx);
    })
    .key("open-folder");
    let new_project = Button::new("New project")
        .variant(ButtonVariant::Contrast)
        .control_size(ControlSize::Regular)
        .disabled(tools_missing)
        .leading_with(|c| icon(&icons::PLUS, 14.0).color(c))
        .on_press(|s: &mut App| open_new_project(s))
        .build(k)
        .key("new-project");

    let subtitle = page_subtitle(app);
    let body = page_body(app, k);

    PageView::new(Route::Projects.title(), body).subtitle(subtitle).action(open_folder).action(new_project)
}

fn page_subtitle(app: &App) -> String {
    let count = app.aspire.app_hosts.len();
    let running = app.aspire.app_hosts.iter().filter(|h| h.state == AppHostState::Running).count();
    let summary = if count == 0 {
        String::new()
    } else if running > 0 {
        format!("{running} running of {count}")
    } else {
        format::count(count, "project")
    };
    match &app.aspire.tools {
        ToolStatus::Checking => {
            if summary.is_empty() {
                "Checking tools…".to_owned()
            } else {
                format!("{summary} · Checking tools…")
            }
        }
        ToolStatus::Ready { cli_version, sdk_version } => {
            if summary.is_empty() {
                format!("Aspire {cli_version} · .NET {sdk_version}")
            } else {
                format!("{summary} · Aspire {cli_version} · .NET {sdk_version}")
            }
        }
        ToolStatus::Missing { .. } => {
            if summary.is_empty() {
                "Tools required".to_owned()
            } else {
                format!("{summary} · Tools required")
            }
        }
    }
}

fn page_body(app: &App, k: &Kit) -> El {
    if !app.aspire.loaded {
        return widgets::loading(k, "Looking for AppHosts…");
    }

    if let ToolStatus::Missing { missing, help } = &app.aspire.tools
        && app.aspire.app_hosts.is_empty()
    {
        return missing_tools_full(k, missing, help);
    }

    if app.aspire.app_hosts.is_empty() {
        let actions = row()
            .gap(8.0)
            .child(widgets::secondary(k, "Open folder…", &icons::FOLDER_OPEN, |_: &mut App, tx: &mut Tx| {
                pick_folder_to_discover(tx);
            }))
            .child(widgets::primary(k, "New project", &icons::PLUS, |s: &mut App| open_new_project(s)));
        return widgets::empty(
            k,
            &icons::PROJECTS,
            "No AppHosts yet",
            "Open a folder with an Aspire AppHost, or create a new .NET 11 project from a template.",
            Some(actions),
        );
    }

    let mut content = col().w_full().padding(16.0).gap(12.0);
    if let ToolStatus::Missing { missing, help } = &app.aspire.tools {
        content = content.child(missing_tools_callout(k, missing, help));
    }
    for host in &app.aspire.app_hosts {
        content = content.child(host_card(app, host, k));
    }
    widgets::scroll(k, "projects-list", content)
}

fn missing_tools_full(k: &Kit, missing: &str, help: &str) -> El {
    let card = col()
        .max_w(520.0)
        .w_full()
        .gap(16.0)
        .child(
            col()
                .gap(6.0)
                .items_center()
                .child(
                    row()
                        .size(44.0, 44.0)
                        .mb(4.0)
                        .radius(12.0)
                        .center()
                        .fill(k.c.warning.bg)
                        .child(icon(&icons::ALERT, 20.0).color(k.c.warning.icon)),
                )
                .child(text(format!("Install {missing}")).font(k.ty.body_medium).color(k.c.text_base))
                .child(
                    text("Innovate runs Aspire projects on .NET 11 and the Aspire CLI.")
                        .font(k.ty.ui)
                        .color(k.c.text_muted)
                        .wrap()
                        .align(rune::Align::Center),
                ),
        )
        .child(missing_tools_callout(k, missing, help));
    col().key("missing-tools").w_full().h_full().center().padding(24.0).child(card)
}

fn missing_tools_callout(k: &Kit, missing: &str, help: &str) -> El {
    let detail =
        if help.trim().is_empty() { "Install the Aspire CLI and .NET 11 SDK, then check again.".to_owned() } else { help.to_owned() };
    let aspire_link = Link::new("Install Aspire CLI")
        .trailing_icon(&icons::EXTERNAL)
        .on_press(|s: &mut App, tx: &mut Tx| s.open_url(ASPIRE_CLI_URL, tx))
        .build(k)
        .key("install-aspire-link");
    let dotnet_link = Link::new("Download .NET 11 SDK")
        .trailing_icon(&icons::EXTERNAL)
        .on_press(|s: &mut App, tx: &mut Tx| s.open_url(DOTNET_11_URL, tx))
        .build(k)
        .key("install-dotnet-link");
    let recheck = Button::new("Check again")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Small)
        .leading_with(|c| icon(&icons::RESTART, 13.0).color(c))
        .on_press(|s: &mut App| s.send(AspireCommand::Refresh))
        .build(k)
        .key("recheck-tools");

    Callout::warning()
        .title(format!("Required tools missing: {missing}"))
        .description(detail)
        .action(aspire_link)
        .action(dotnet_link)
        .action(recheck)
        .build(k)
        .key("missing-tools-callout")
}

fn host_card(app: &App, host: &AppHost, k: &Kit) -> El {
    let selected = app.aspire.selected.as_deref() == Some(host.path.as_str());
    let tools_missing = matches!(app.aspire.tools, ToolStatus::Missing { .. });
    let busy = app.busy(&host.path);
    let is_busy = busy.is_some();

    let name = host.name().to_owned();
    let status = match busy {
        Some(op) => {
            let label = if op.message.is_empty() { op.op.title.clone() } else { format!("{} — {}", op.op.title, op.message) };
            widgets::busy(k, label)
        }
        None if host.state == AppHostState::Starting => widgets::busy(k, "Starting…"),
        None if host.state == AppHostState::Stopping => widgets::busy(k, "Stopping…"),
        None => widgets::status(k, host.state.into(), state_label(host.state)),
    };

    let mut title_row = row()
        .gap(8.0)
        .center_y()
        .min_w(0.0)
        .grow(1.0)
        .child(text(name.clone()).font(k.ty.body_medium).color(k.c.text_base).truncate().shrink().min_w(0.0));
    if selected {
        let hue = theme::tokens(k).aspire;
        title_row = title_row.child(Badge::new("Selected").colors(hue.alpha(0.14), hue, None).build(k));
    }
    title_row = title_row.child(status);

    let lifecycle = lifecycle_buttons(host, is_busy, tools_missing, k);
    let header = row().w_full().gap(12.0).center_y().child(title_row).child(lifecycle);

    let mut meta_parts = Vec::new();
    if let Some(sdk) = &host.sdk_version {
        meta_parts.push(format!("Aspire {sdk}"));
    }
    if host.state == AppHostState::Running
        && let Some(pid) = host.pid
    {
        meta_parts.push(format!("PID {pid}"));
    }
    let mut info =
        col().w_full().gap(3.0).child(text(host.path.clone()).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true));
    if !meta_parts.is_empty() {
        info = info.child(text(meta_parts.join(" · ")).font(k.ty.small).color(k.c.text_muted));
    }

    let mut card = widgets::card(k).key(format!("host-{}", host.path)).w_full().padding(14.0).gap(10.0);
    if selected {
        card = card.border(1.0, k.c.border_focus.alpha(0.55));
    }
    card = card.child(header).child(info);

    if let Some(error) = host.error.as_deref().filter(|e| !e.trim().is_empty()) {
        let error_owned = error.to_owned();
        let copy_btn = Button::new("Copy error")
            .variant(ButtonVariant::Neutral)
            .control_size(ControlSize::Small)
            .leading_with(|c| icon(&icons::COPY, 13.0).color(c))
            .on_press(move |s: &mut App, tx: &mut Tx| s.copy(error_owned.clone(), "error", tx))
            .build(k)
            .key("copy-error");
        let callout = Callout::danger()
            .role("alert")
            .title("Failed to start")
            .description(error)
            .description_font(k.ty.mono)
            .wrap_anywhere()
            .action(copy_btn)
            .build(k)
            .key("host-error");
        card = card.child(callout);
    }

    card = card.child(secondary_actions(app, host, selected, is_busy, tools_missing, k));
    card
}

fn lifecycle_buttons(host: &AppHost, is_busy: bool, tools_missing: bool, k: &Kit) -> El {
    let mut group = row().gap(6.0).center_y();
    match host.state {
        AppHostState::Stopped | AppHostState::Failed => {
            let path = host.path.clone();
            let label = if host.state == AppHostState::Failed { "Retry" } else { "Start" };
            let start = Button::new(label)
                .variant(ButtonVariant::Contrast)
                .control_size(ControlSize::Small)
                .disabled(is_busy || tools_missing)
                .leading_with(|c| icon(&icons::PLAY, 13.0).color(c))
                .on_press(move |s: &mut App| s.start_app_host(&path))
                .build(k)
                .key("host-start");
            group = group.child(start);
        }
        AppHostState::Running => {
            let stop_path = host.path.clone();
            let restart_path = host.path.clone();
            let restart = Button::new("Restart")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(is_busy || tools_missing)
                .leading_with(|c| icon(&icons::RESTART, 13.0).color(c))
                .on_press(move |s: &mut App| s.restart_app_host(&restart_path))
                .build(k)
                .key("host-restart");
            let stop = Button::new("Stop")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(is_busy)
                .leading_with(|c| icon(&icons::STOP, 13.0).color(c))
                .on_press(move |s: &mut App| s.stop_app_host(&stop_path))
                .build(k)
                .key("host-stop");
            group = group.child(restart).child(stop);
        }
        AppHostState::Starting => {
            let stop_path = host.path.clone();
            let stop = Button::new("Stop")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Small)
                .disabled(is_busy)
                .leading_with(|c| icon(&icons::STOP, 13.0).color(c))
                .on_press(move |s: &mut App| s.stop_app_host(&stop_path))
                .build(k)
                .key("host-stop");
            group = group.child(stop);
        }
        AppHostState::Stopping => {}
    }
    group
}

fn secondary_actions(app: &App, host: &AppHost, selected: bool, is_busy: bool, tools_missing: bool, k: &Kit) -> El {
    let mut left = row().gap(6.0).center_y().flex_wrap().grow(1.0).min_w(0.0);

    if selected {
        left = left.child(
            Button::new("View resources")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .leading_with(|c| icon(&icons::RESOURCES, 13.0).color(c))
                .on_press(|s: &mut App| s.navigate(Route::Resources))
                .build(k)
                .key("host-resources"),
        );
    } else {
        let path = host.path.clone();
        left = left.child(
            Button::new("Select")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .leading_with(|c| icon(&icons::CHECK, 13.0).color(c))
                .on_press(move |s: &mut App| s.select_app_host(Some(path.clone())))
                .build(k)
                .key("host-select"),
        );
    }

    if let Some(url) = host.dashboard_url.clone() {
        left = left.child(
            Button::new("Dashboard")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .leading_with(|c| icon(&icons::EXTERNAL, 13.0).color(c))
                .on_press(move |s: &mut App, tx: &mut Tx| s.open_url(&url, tx))
                .build(k)
                .key("host-dashboard"),
        );
    }

    if host.state == AppHostState::Running {
        let exporting = app.busy(&export_op_key(&host.path)).is_some();
        let export_path = host.path.clone();
        left = left.child(
            Button::new(if exporting { "Exporting…" } else { "Export telemetry…" })
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(is_busy || exporting || tools_missing)
                .leading_with(|c| icon(&icons::DOWNLOAD, 13.0).color(c))
                .on_press(move |s: &mut App| s.ask_export_app_host(&export_path))
                .build(k)
                .key("host-export-telemetry"),
        );
    }

    let integration_path = host.path.clone();
    left = left.child(
        Button::new("Add integration")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(tools_missing)
            .leading_with(|c| icon(&icons::PACKAGE, 13.0).color(c))
            .on_press(move |s: &mut App| open_add_integration(s, &integration_path))
            .build(k)
            .key("host-add-integration"),
    );

    let folder_path = host.path.clone();
    left = left.child(
        Button::new("Open folder")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .leading_with(|c| icon(&icons::FOLDER_OPEN, 13.0).color(c))
            .on_press(move |s: &mut App, tx: &mut Tx| open_host_folder(s, &folder_path, tx))
            .build(k)
            .key("host-open-folder"),
    );

    let remove_path = host.path.clone();
    let remove_name = host.name().to_owned();
    let remove = widgets::icon_button(k, &icons::TRASH, "Remove from list", move |s: &mut App| {
        ask_remove_host(s, remove_path.clone(), remove_name.clone());
    })
    .key("host-remove");

    row()
        .w_full()
        .pt(8.0)
        .gap(8.0)
        .center_y()
        .border_sides([1.0, 0.0, 0.0, 0.0], k.c.border_weak)
        .child(left)
        .child(el().w(4.0))
        .child(remove)
}

#[cfg(test)]
mod tests {
    use innovate_core::aspire::{Integration, TEMPLATES};

    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn project_name_validation_accepts_valid_and_rejects_bad_names() {
        for ok in ["Shop", "My_App", "Acme.Shop.Web", "shop-api", "_internal2"] {
            assert_eq!(validate_project_name(ok), None, "{ok} should be valid");
        }
        for bad in ["", "   ", "123app", "bad name", "a/b", "a..b", "trailing.", "CON", "aux.app", &*"a".repeat(101)] {
            assert!(validate_project_name(bad).is_some(), "{bad} should be rejected");
        }
    }

    #[test]
    fn discovery_handles_empty_single_and_multiple_results() {
        let mut app = demo::app(Backend::Null);
        let before_toasts = app.toasts.len();
        discovered(&mut app, "/tmp/empty".into(), Vec::new());
        assert!(app.pages.projects.discover.is_none());
        assert_eq!(app.toasts.len(), before_toasts + 1);
        assert_eq!(app.toasts.last().map(|t| t.notice.title.as_str()), Some("No AppHosts found"));

        let single = "/tmp/one/One.AppHost/One.AppHost.csproj".to_owned();
        discovered(&mut app, "/tmp/one".into(), vec![single.clone()]);
        assert_eq!(app.aspire.selected.as_deref(), Some(single.as_str()));
        assert!(app.settings.app_hosts.contains(&single));
        assert!(app.pages.projects.discover.is_none());

        let many = vec!["/tmp/multi/A.AppHost/A.AppHost.csproj".into(), "/tmp/multi/B.AppHost/B.AppHost.csproj".into()];
        discovered(&mut app, "/tmp/multi".into(), many.clone());
        let dialog = app.pages.projects.discover.as_ref().expect("picker opens for multiple hosts");
        assert_eq!(dialog.paths, many);
        assert_eq!(dialog.chosen, vec![true, true]);
    }

    #[test]
    fn integration_dialog_preselects_first_entry_when_catalog_arrives() {
        let mut app = demo::app(Backend::Null);
        app.aspire.integrations.clear();
        open_add_integration(&mut app, demo::SHOP);
        assert!(app.pages.projects.integration_open);
        assert!(app.pages.projects.add_integration.selected_package.is_none());

        app.apply(innovate_core::Event::Integrations(vec![Integration {
            name: "Redis".into(),
            package: "Aspire.Hosting.Redis".into(),
            version: "13.6.0".into(),
        }]));
        app.navigate(Route::Projects);
        let dialog = &app.pages.projects.add_integration;
        assert_eq!(dialog.selected_package.as_deref(), Some("Aspire.Hosting.Redis"));
        assert_eq!(dialog.version.text, "13.6.0");
    }

    #[test]
    fn templates_are_non_empty() {
        assert!(!TEMPLATES.is_empty());
    }
}
