//! Modal dialogs for the Containers page: Run a new container and Rename an existing one.

use innovate_core::docker::{MountPoint, PortMapping, RunSpec};
use innovate_core::{DockerCommand, OpId};
use rune::{El, TextEdit, col, el, icon, row, text};
use rune_kit::{
    Button, ButtonVariant, Callout, CalloutVariant, Checkbox, ControlSize, Dialog, Field, IconButton, IconButtonVariant, Kit, Select,
    SelectAppearance, SelectOption, TextInput,
};

use crate::app::App;
use crate::icons;
use crate::ui::Ui;
use crate::ui::widgets;

// Validation helpers

/// Docker container names start with an alphanumeric character and use `[a-zA-Z0-9_.-]`.
pub fn validate_container_name(name: &str) -> Result<(), String> {
    let trimmed = name.trim();
    if trimmed.is_empty() {
        return Err("Enter a container name.".into());
    }
    let mut chars = trimmed.chars();
    let Some(first) = chars.next() else {
        return Err("Enter a container name.".into());
    };
    if !first.is_ascii_alphanumeric() {
        return Err("Names must start with a letter or number.".into());
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        return Err("Use only letters, numbers, hyphens, dots, or underscores.".into());
    }
    Ok(())
}

/// Splits a shell-like command line into arguments, supporting `'...'`, `"..."`, and `\` escapes.
pub fn split_command(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        match quote {
            Some('\'') => {
                if c == '\'' {
                    quote = None;
                } else {
                    current.push(c);
                }
            }
            Some('"') => {
                if c == '"' {
                    quote = None;
                } else if c == '\\' {
                    if let Some(&next) = chars.peek()
                        && matches!(next, '"' | '\\' | '$' | '`')
                    {
                        chars.next();
                        current.push(next);
                    } else {
                        current.push('\\');
                    }
                } else {
                    current.push(c);
                }
            }
            Some(_) => {}
            None => match c {
                '\'' | '"' => {
                    quote = Some(c);
                    in_token = true;
                }
                '\\' => {
                    in_token = true;
                    if let Some(next) = chars.next() {
                        current.push(next);
                    } else {
                        return Err("Command ends with a trailing backslash.".into());
                    }
                }
                c if c.is_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                _ => {
                    in_token = true;
                    current.push(c);
                }
            },
        }
    }

    if let Some(q) = quote {
        return Err(format!("Unclosed {q} quote in command."));
    }
    if in_token {
        args.push(current);
    }
    Ok(args)
}

fn parse_port(raw: &str) -> Result<u16, String> {
    let trimmed = raw.trim();
    let port: u16 = trimmed.parse().map_err(|_| "Enter a port between 1 and 65535.".to_owned())?;
    if port == 0 {
        return Err("Enter a port between 1 and 65535.".into());
    }
    Ok(port)
}

// Run dialog state

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OpenPicker {
    PortProtocol(u64),
    MountKind(u64),
    Network,
    RestartPolicy,
}

pub struct PortRow {
    pub id: u64,
    pub host: TextEdit,
    pub container: TextEdit,
    pub protocol: String,
}

impl PortRow {
    pub fn new(id: u64) -> Self {
        Self { id, host: TextEdit::new(""), container: TextEdit::new(""), protocol: "tcp".into() }
    }

    pub fn is_empty(&self) -> bool {
        self.host.text.trim().is_empty() && self.container.text.trim().is_empty()
    }
}

pub struct EnvRow {
    pub id: u64,
    pub key: TextEdit,
    pub value: TextEdit,
}

impl EnvRow {
    pub fn new(id: u64) -> Self {
        Self { id, key: TextEdit::new(""), value: TextEdit::new("") }
    }

    pub fn is_empty(&self) -> bool {
        self.key.text.trim().is_empty() && self.value.text.trim().is_empty()
    }
}

pub struct MountRow {
    pub id: u64,
    pub kind: String,
    pub source: TextEdit,
    pub target: TextEdit,
    pub read_only: bool,
}

impl MountRow {
    pub fn new(id: u64) -> Self {
        Self { id, kind: "volume".into(), source: TextEdit::new(""), target: TextEdit::new(""), read_only: false }
    }

    pub fn is_empty(&self) -> bool {
        self.source.text.trim().is_empty() && self.target.text.trim().is_empty()
    }
}

#[derive(Default, Debug, PartialEq, Eq)]
pub struct RunValidation {
    pub image: Option<String>,
    pub name: Option<String>,
    pub command: Option<String>,
    pub ports: Vec<Option<String>>,
    pub env: Vec<Option<String>>,
    pub mounts: Vec<Option<String>>,
    pub restart: Option<String>,
}

impl RunValidation {
    pub fn has_errors(&self) -> bool {
        self.image.is_some()
            || self.name.is_some()
            || self.command.is_some()
            || self.restart.is_some()
            || self.ports.iter().any(Option::is_some)
            || self.env.iter().any(Option::is_some)
            || self.mounts.iter().any(Option::is_some)
    }
}

pub struct RunState {
    pub image: TextEdit,
    pub name: TextEdit,
    pub command: TextEdit,
    pub ports: Vec<PortRow>,
    pub env: Vec<EnvRow>,
    pub mounts: Vec<MountRow>,
    pub network: String,
    pub restart_policy: String,
    pub auto_remove: bool,
    pub picker: Option<OpenPicker>,
    pub show_errors: bool,
    pub running_op: Option<OpId>,
    pub submit_error: Option<String>,
    next_row_id: u64,
}

impl RunState {
    pub fn new(image: Option<String>) -> Self {
        Self {
            image: TextEdit::new(image.as_deref().unwrap_or("")),
            name: TextEdit::new(""),
            command: TextEdit::new(""),
            ports: Vec::new(),
            env: Vec::new(),
            mounts: Vec::new(),
            network: String::new(),
            restart_policy: "no".into(),
            auto_remove: false,
            picker: None,
            show_errors: false,
            running_op: None,
            submit_error: None,
            next_row_id: 1,
        }
    }

    fn alloc_id(&mut self) -> u64 {
        let id = self.next_row_id;
        self.next_row_id += 1;
        id
    }

    pub fn add_port(&mut self) {
        let id = self.alloc_id();
        self.ports.push(PortRow::new(id));
    }

    pub fn add_env(&mut self) {
        let id = self.alloc_id();
        self.env.push(EnvRow::new(id));
    }

    pub fn add_mount(&mut self) {
        let id = self.alloc_id();
        self.mounts.push(MountRow::new(id));
    }

    pub fn validate(&self) -> RunValidation {
        let mut out = RunValidation::default();

        let img = self.image.text.trim();
        if img.is_empty() {
            out.image = Some("Enter an image name, such as redis:8.2 or nginx:alpine.".into());
        } else if img.chars().any(char::is_whitespace) {
            out.image = Some("Image names can't contain spaces.".into());
        }

        let name = self.name.text.trim();
        if !name.is_empty()
            && let Err(err) = validate_container_name(name)
        {
            out.name = Some(err);
        }

        let cmd = self.command.text.trim();
        if !cmd.is_empty()
            && let Err(err) = split_command(cmd)
        {
            out.command = Some(err);
        }

        out.ports = self
            .ports
            .iter()
            .map(|p| {
                if p.is_empty() {
                    return None;
                }
                if p.container.text.trim().is_empty() {
                    return Some("Enter a container port.".into());
                }
                if let Err(err) = parse_port(&p.container.text) {
                    return Some(format!("Container port: {err}"));
                }
                if !p.host.text.trim().is_empty()
                    && let Err(err) = parse_port(&p.host.text)
                {
                    return Some(format!("Host port: {err}"));
                }
                None
            })
            .collect();

        out.env = self
            .env
            .iter()
            .map(|e| {
                if e.is_empty() {
                    return None;
                }
                let k = e.key.text.trim();
                if k.is_empty() {
                    return Some("Enter a variable name.".into());
                }
                if k.contains('=') || k.chars().any(char::is_whitespace) {
                    return Some("Variable names can't contain '=' or spaces.".into());
                }
                None
            })
            .collect();

        out.mounts = self
            .mounts
            .iter()
            .map(|m| {
                if m.is_empty() {
                    return None;
                }
                let src = m.source.text.trim();
                let dst = m.target.text.trim();
                if src.is_empty() {
                    return Some(if m.kind == "bind" { "Enter a host path.".into() } else { "Enter a volume name.".into() });
                }
                if dst.is_empty() {
                    return Some("Enter a container target path.".into());
                }
                if !dst.starts_with('/') {
                    return Some("Target path must start with '/'.".into());
                }
                None
            })
            .collect();

        if self.auto_remove && self.restart_policy != "no" {
            out.restart = Some("Auto-remove can't be combined with a restart policy.".into());
        }

        out
    }

    pub fn build_spec(&self) -> Result<RunSpec, Box<RunValidation>> {
        let validation = self.validate();
        if validation.has_errors() {
            return Err(Box::new(validation));
        }
        let command = if self.command.text.trim().is_empty() { Vec::new() } else { split_command(&self.command.text).unwrap_or_default() };
        let ports = self
            .ports
            .iter()
            .filter(|p| !p.is_empty())
            .filter_map(|p| {
                let container_port = parse_port(&p.container.text).ok()?;
                let host_port = if p.host.text.trim().is_empty() { None } else { parse_port(&p.host.text).ok() };
                Some(PortMapping { container_port, host_port, host_ip: None, protocol: p.protocol.clone() })
            })
            .collect();
        let env = self.env.iter().filter(|e| !e.is_empty()).map(|e| (e.key.text.trim().to_owned(), e.value.text.clone())).collect();
        let mounts = self
            .mounts
            .iter()
            .filter(|m| !m.is_empty())
            .map(|m| MountPoint {
                kind: m.kind.clone(),
                source: m.source.text.trim().to_owned(),
                target: m.target.text.trim().to_owned(),
                read_only: m.read_only,
            })
            .collect();

        Ok(RunSpec {
            image: self.image.text.trim().to_owned(),
            name: self.name.text.trim().to_owned(),
            command,
            env,
            ports,
            mounts,
            network: (!self.network.is_empty()).then(|| self.network.clone()),
            restart_policy: self.restart_policy.clone(),
            auto_remove: self.auto_remove,
        })
    }
}

pub fn submit_run(app: &mut App) {
    let spec = {
        let Some(run) = app.pages.containers.run.as_mut() else { return };
        if run.running_op.is_some() {
            return;
        }
        run.show_errors = true;
        run.submit_error = None;
        match run.build_spec() {
            Ok(spec) => spec,
            Err(_) => return,
        }
    };

    let image = spec.image.clone();
    let title = format!("Running {image}");
    let key = format!("run:{image}");
    let op_id = app.start(key, title, |op| DockerCommand::Run { op, spec: Box::new(spec) });
    if let Some(run) = app.pages.containers.run.as_mut() {
        run.running_op = Some(op_id);
    }
}

pub fn run_finished(app: &mut App, op: OpId, result: &Result<Option<String>, String>) -> bool {
    let Some(run) = app.pages.containers.run.as_mut() else {
        return false;
    };
    if run.running_op != Some(op) {
        return false;
    }
    run.running_op = None;
    match result {
        Ok(_) => {
            app.pages.containers.run = None;
            false
        }
        Err(error) => {
            run.submit_error = Some(error.clone());
            true
        }
    }
}

// Rename dialog state

pub struct RenameState {
    pub id: String,
    pub original: String,
    pub name: TextEdit,
    pub show_errors: bool,
}

impl RenameState {
    pub fn new(id: String, original: String) -> Self {
        let name = TextEdit::new(&original);
        Self { id, original, name, show_errors: false }
    }

    pub fn error(&self) -> Option<String> {
        let trimmed = self.name.text.trim();
        if let Err(err) = validate_container_name(trimmed) {
            return Some(err);
        }
        if trimmed == self.original {
            return Some("Enter a different name.".into());
        }
        None
    }
}

pub fn submit_rename(app: &mut App) {
    let Some((id, original, next_name)) = ({
        let Some(rename) = app.pages.containers.rename.as_mut() else { return };
        rename.show_errors = true;
        if rename.error().is_some() {
            return;
        }
        Some((rename.id.clone(), rename.original.clone(), rename.name.text.trim().to_owned()))
    }) else {
        return;
    };
    app.pages.containers.rename = None;
    app.start(id.clone(), format!("Renaming {original}"), |op| DockerCommand::Rename { op, id, name: next_name });
}

// Dialog views

pub fn render(app: &App, ui: &mut Ui) {
    render_run(app, ui);
    render_rename(app, ui);
}

fn render_run(app: &App, ui: &mut Ui) {
    let Some(run) = &app.pages.containers.run else { return };
    let k = ui.k;
    let validation = run.validate();
    let show = run.show_errors;
    let running = run.running_op.and_then(|id| app.ops.get(&id));
    let busy = running.is_some();

    // Collect Select overlays so they render above the Dialog surface in `ui.layer`.
    let mut select_overlays = Vec::new();
    let mut form = col().w_full().gap(14.0);

    if let Some(op) = running {
        let mut progress = col()
            .key("run-progress")
            .w_full()
            .px(12.0)
            .py(10.0)
            .gap(6.0)
            .radius(k.radius.md)
            .fill(k.c.layer_01)
            .border(1.0, k.c.border_weak)
            .child(
                row()
                    .w_full()
                    .gap(8.0)
                    .center_y()
                    .child(widgets::spinner(k))
                    .child(text(op.op.title.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().grow(1.0).min_w(0.0)),
            );
        if !op.message.is_empty() {
            progress = progress.child(text(op.message.clone()).font(k.ty.small).color(k.c.text_muted).wrap());
        }
        if let Some(fraction) = op.fraction {
            progress = progress.child(widgets::meter(k, fraction, k.c.text_accent));
        }
        form = form.child(progress);
    }

    if let Some(error) = &run.submit_error {
        form = form.child(
            Callout::new()
                .variant(CalloutVariant::Danger)
                .role("alert")
                .title("Couldn't start container")
                .description(error.clone())
                .build(k)
                .key("run-submit-error"),
        );
    }

    // 1. Image (required, autofocus)
    let img_err = show.then_some(validation.image.as_deref()).flatten();
    form = form.child(
        Field::new()
            .label("Image")
            .control(
                TextInput::new(&run.image)
                    .label("Image")
                    .placeholder("e.g. redis:8.2 or nginx:alpine")
                    .width(None)
                    .autofocus()
                    .disabled(busy)
                    .invalid(img_err.is_some())
                    .on_edit_opt(|s: &mut App| s.pages.containers.run.as_mut().map(|r| &mut r.image))
                    .on_submit(|s: &mut App, _| submit_run(s))
                    .build(k)
                    .key("run-image"),
            )
            .suffix("Pulled automatically if not already local.")
            .error_opt(img_err)
            .build(k),
    );

    // 2. Name + Command side by side (wraps cleanly inside 580px width)
    let name_err = show.then_some(validation.name.as_deref()).flatten();
    let cmd_err = show.then_some(validation.command.as_deref()).flatten();
    let name_field = Field::new()
        .label("Name")
        .control(
            TextInput::new(&run.name)
                .label("Container name")
                .placeholder("Optional")
                .width(None)
                .disabled(busy)
                .invalid(name_err.is_some())
                .on_edit_opt(|s: &mut App| s.pages.containers.run.as_mut().map(|r| &mut r.name))
                .on_submit(|s: &mut App, _| submit_run(s))
                .build(k)
                .key("run-name"),
        )
        .error_opt(name_err)
        .build(k);

    let cmd_field = Field::new()
        .label("Command")
        .control(
            TextInput::new(&run.command)
                .label("Command")
                .placeholder("Optional — image default")
                .width(None)
                .disabled(busy)
                .invalid(cmd_err.is_some())
                .on_edit_opt(|s: &mut App| s.pages.containers.run.as_mut().map(|r| &mut r.command))
                .on_submit(|s: &mut App, _| submit_run(s))
                .build(k)
                .key("run-command"),
        )
        .error_opt(cmd_err)
        .build(k);

    form = form.child(
        row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(col().grow(1.0).min_w(0.0).child(name_field))
            .child(col().grow(1.2).min_w(0.0).child(cmd_field)),
    );

    // 3. Ports
    form = form.child(ports_section(run, &validation, show, busy, k, &mut select_overlays));

    // 4. Environment
    form = form.child(env_section(run, &validation, show, busy, k));

    // 5. Mounts
    form = form.child(mounts_section(run, &validation, show, busy, k, &mut select_overlays));

    // 6. Network & Restart policy
    let mut net_options = vec![SelectOption::new("", "Default")];
    for net in &app.docker.networks {
        net_options.push(SelectOption::new(net.name.clone(), net.name.clone()));
    }
    let net_select = Select::options("run-network", net_options)
        .appearance(SelectAppearance::Field)
        .fill()
        .disabled(busy)
        .current(Some(run.network.as_str()))
        .open(run.picker == Some(OpenPicker::Network))
        .on_toggle(|s: &mut App| toggle_picker(s, OpenPicker::Network))
        .on_close(|s: &mut App| close_picker(s, OpenPicker::Network))
        .on_choose(|s: &mut App, value, _| {
            if let Some(r) = s.pages.containers.run.as_mut() {
                r.network = value.to_owned();
                r.picker = None;
            }
        })
        .build(k, &mut select_overlays);

    let restart_err = show.then_some(validation.restart.as_deref()).flatten();
    let restart_options = [
        SelectOption::new("no", "No"),
        SelectOption::new("unless-stopped", "Unless stopped"),
        SelectOption::new("always", "Always"),
        SelectOption::new("on-failure", "On failure"),
    ];
    let restart_select = Select::options("run-restart", restart_options)
        .appearance(SelectAppearance::Field)
        .fill()
        .disabled(busy)
        .invalid(restart_err.is_some())
        .current(Some(run.restart_policy.as_str()))
        .open(run.picker == Some(OpenPicker::RestartPolicy))
        .on_toggle(|s: &mut App| toggle_picker(s, OpenPicker::RestartPolicy))
        .on_close(|s: &mut App| close_picker(s, OpenPicker::RestartPolicy))
        .on_choose(|s: &mut App, value, _| {
            if let Some(r) = s.pages.containers.run.as_mut() {
                r.restart_policy = value.to_owned();
                r.picker = None;
            }
        })
        .build(k, &mut select_overlays);

    form = form.child(
        row()
            .w_full()
            .gap(12.0)
            .items_start()
            .child(col().grow(1.0).min_w(0.0).child(Field::new().label("Network").control(net_select).build(k)))
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(Field::new().label("Restart policy").control(restart_select).error_opt(restart_err).build(k)),
            ),
    );

    // 7. Auto-remove
    form = form.child(
        Checkbox::new(run.auto_remove)
            .label("Remove container automatically when it exits")
            .disabled(busy)
            .on_toggle(|s: &mut App| {
                if let Some(r) = s.pages.containers.run.as_mut() {
                    r.auto_remove = !r.auto_remove;
                }
            })
            .build(k)
            .key("run-auto-remove"),
    );

    let cancel_label = if busy { "Close" } else { "Cancel" };
    let run_label = if busy { "Running…" } else { "Run container" };
    let footer = row()
        .gap(8.0)
        .child(
            Button::new(cancel_label)
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut App| s.pages.containers.run = None)
                .build(k)
                .key("run-cancel"),
        )
        .child(
            Button::new(run_label)
                .variant(ButtonVariant::Contrast)
                .disabled(busy)
                .on_press(|s: &mut App| submit_run(s))
                .build(k)
                .key("run-submit"),
        );

    Dialog::new("run-container", "Run container")
        .description("Create and start a container from an image.")
        .width(560.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .open(true)
        .on_close(|s: &mut App| s.pages.containers.run = None)
        .child(form)
        .footer(footer)
        .build(k, &mut ui.layer);

    ui.layer.extend(select_overlays);
}

fn ports_section(run: &RunState, validation: &RunValidation, show: bool, busy: bool, k: &Kit, select_overlays: &mut Vec<El>) -> El {
    let head = row().w_full().center_y().gap(8.0).child(widgets::heading(k, "Ports")).child(el().grow(1.0)).child(
        Button::new("Add port")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(busy)
            .leading_with(|ink| icon(&icons::PLUS, 13.0).color(ink))
            .on_press(|s: &mut App| {
                if let Some(r) = s.pages.containers.run.as_mut() {
                    r.add_port();
                }
            })
            .build(k)
            .key("run-add-port"),
    );

    let mut body = col().w_full().gap(6.0);
    if run.ports.is_empty() {
        body = body.child(widgets::muted(k, "No published ports"));
    } else {
        for (idx, p) in run.ports.iter().enumerate() {
            let row_id = p.id;
            let err = show.then(|| validation.ports.get(idx).and_then(Option::as_deref)).flatten();
            let proto =
                Select::options(format!("run-port-proto-{row_id}"), [SelectOption::new("tcp", "TCP"), SelectOption::new("udp", "UDP")])
                    .appearance(SelectAppearance::Field)
                    .width(74.0)
                    .disabled(busy)
                    .current(Some(p.protocol.as_str()))
                    .open(run.picker == Some(OpenPicker::PortProtocol(row_id)))
                    .on_toggle(move |s: &mut App| toggle_picker(s, OpenPicker::PortProtocol(row_id)))
                    .on_close(move |s: &mut App| close_picker(s, OpenPicker::PortProtocol(row_id)))
                    .on_choose(move |s: &mut App, value, _| {
                        if let Some(r) = s.pages.containers.run.as_mut() {
                            if let Some(row) = r.ports.iter_mut().find(|x| x.id == row_id) {
                                row.protocol = value.to_owned();
                            }
                            r.picker = None;
                        }
                    })
                    .build(k, select_overlays);

            let line = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    TextInput::new(&p.host)
                        .label("Host port")
                        .placeholder("Host (optional)")
                        .width(None)
                        .disabled(busy)
                        .invalid(err.is_some())
                        .on_edit_opt(move |s: &mut App| {
                            s.pages.containers.run.as_mut()?.ports.iter_mut().find(|x| x.id == row_id).map(|x| &mut x.host)
                        })
                        .build(k)
                        .key(format!("run-port-host-{row_id}"))
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(text("→").font(k.ty.mono).color(k.c.text_muted))
                .child(
                    TextInput::new(&p.container)
                        .label("Container port")
                        .placeholder("Container")
                        .width(None)
                        .disabled(busy)
                        .invalid(err.is_some())
                        .on_edit_opt(move |s: &mut App| {
                            s.pages.containers.run.as_mut()?.ports.iter_mut().find(|x| x.id == row_id).map(|x| &mut x.container)
                        })
                        .build(k)
                        .key(format!("run-port-container-{row_id}"))
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(proto)
                .child(
                    IconButton::new(&icons::CLOSE)
                        .variant(IconButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .label("Remove port")
                        .help("Remove port")
                        .disabled(busy)
                        .on_press(move |s: &mut App| {
                            if let Some(r) = s.pages.containers.run.as_mut() {
                                r.ports.retain(|x| x.id != row_id);
                            }
                        })
                        .build(k)
                        .key(format!("run-port-remove-{row_id}")),
                );

            let mut item = col().key(format!("run-port-{row_id}")).w_full().gap(4.0).child(line);
            if let Some(msg) = err {
                item = item.child(inline_error(k, msg));
            }
            body = body.child(item);
        }
    }

    col().key("run-ports-section").w_full().gap(6.0).child(head).child(body)
}

fn env_section(run: &RunState, validation: &RunValidation, show: bool, busy: bool, k: &Kit) -> El {
    let head = row().w_full().center_y().gap(8.0).child(widgets::heading(k, "Environment")).child(el().grow(1.0)).child(
        Button::new("Add variable")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(busy)
            .leading_with(|ink| icon(&icons::PLUS, 13.0).color(ink))
            .on_press(|s: &mut App| {
                if let Some(r) = s.pages.containers.run.as_mut() {
                    r.add_env();
                }
            })
            .build(k)
            .key("run-add-env"),
    );

    let mut body = col().w_full().gap(6.0);
    if run.env.is_empty() {
        body = body.child(widgets::muted(k, "No environment variables"));
    } else {
        for (idx, e) in run.env.iter().enumerate() {
            let row_id = e.id;
            let err = show.then(|| validation.env.get(idx).and_then(Option::as_deref)).flatten();
            let line = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(
                    TextInput::new(&e.key)
                        .label("Variable name")
                        .placeholder("KEY")
                        .width(None)
                        .disabled(busy)
                        .invalid(err.is_some())
                        .on_edit_opt(move |s: &mut App| {
                            s.pages.containers.run.as_mut()?.env.iter_mut().find(|x| x.id == row_id).map(|x| &mut x.key)
                        })
                        .build(k)
                        .key(format!("run-env-key-{row_id}"))
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(text("=").font(k.ty.mono).color(k.c.text_muted))
                .child(
                    TextInput::new(&e.value)
                        .label("Variable value")
                        .placeholder("value")
                        .width(None)
                        .disabled(busy)
                        .on_edit_opt(move |s: &mut App| {
                            s.pages.containers.run.as_mut()?.env.iter_mut().find(|x| x.id == row_id).map(|x| &mut x.value)
                        })
                        .build(k)
                        .key(format!("run-env-val-{row_id}"))
                        .grow(1.3)
                        .min_w(0.0),
                )
                .child(
                    IconButton::new(&icons::CLOSE)
                        .variant(IconButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .label("Remove variable")
                        .help("Remove variable")
                        .disabled(busy)
                        .on_press(move |s: &mut App| {
                            if let Some(r) = s.pages.containers.run.as_mut() {
                                r.env.retain(|x| x.id != row_id);
                            }
                        })
                        .build(k)
                        .key(format!("run-env-remove-{row_id}")),
                );
            let mut item = col().key(format!("run-env-{row_id}")).w_full().gap(4.0).child(line);
            if let Some(msg) = err {
                item = item.child(inline_error(k, msg));
            }
            body = body.child(item);
        }
    }

    col().key("run-env-section").w_full().gap(6.0).child(head).child(body)
}

fn mounts_section(run: &RunState, validation: &RunValidation, show: bool, busy: bool, k: &Kit, select_overlays: &mut Vec<El>) -> El {
    let head = row().w_full().center_y().gap(8.0).child(widgets::heading(k, "Mounts")).child(el().grow(1.0)).child(
        Button::new("Add mount")
            .variant(ButtonVariant::Ghost)
            .control_size(ControlSize::Small)
            .disabled(busy)
            .leading_with(|ink| icon(&icons::PLUS, 13.0).color(ink))
            .on_press(|s: &mut App| {
                if let Some(r) = s.pages.containers.run.as_mut() {
                    r.add_mount();
                }
            })
            .build(k)
            .key("run-add-mount"),
    );

    let mut body = col().w_full().gap(8.0);
    if run.mounts.is_empty() {
        body = body.child(widgets::muted(k, "No volumes or bind mounts"));
    } else {
        for (idx, m) in run.mounts.iter().enumerate() {
            let row_id = m.id;
            let err = show.then(|| validation.mounts.get(idx).and_then(Option::as_deref)).flatten();
            let kind = Select::options(
                format!("run-mount-kind-{row_id}"),
                [SelectOption::new("volume", "Volume"), SelectOption::new("bind", "Bind")],
            )
            .appearance(SelectAppearance::Field)
            .width(92.0)
            .disabled(busy)
            .current(Some(m.kind.as_str()))
            .open(run.picker == Some(OpenPicker::MountKind(row_id)))
            .on_toggle(move |s: &mut App| toggle_picker(s, OpenPicker::MountKind(row_id)))
            .on_close(move |s: &mut App| close_picker(s, OpenPicker::MountKind(row_id)))
            .on_choose(move |s: &mut App, value, _| {
                if let Some(r) = s.pages.containers.run.as_mut() {
                    if let Some(row) = r.mounts.iter_mut().find(|x| x.id == row_id) {
                        row.kind = value.to_owned();
                    }
                    r.picker = None;
                }
            })
            .build(k, select_overlays);

            let src_placeholder = if m.kind == "bind" { "/host/path" } else { "volume-name" };
            let fields = row()
                .w_full()
                .gap(6.0)
                .center_y()
                .child(kind)
                .child(
                    TextInput::new(&m.source)
                        .label("Mount source")
                        .placeholder(src_placeholder)
                        .width(None)
                        .disabled(busy)
                        .invalid(err.is_some())
                        .on_edit_opt(move |s: &mut App| {
                            s.pages.containers.run.as_mut()?.mounts.iter_mut().find(|x| x.id == row_id).map(|x| &mut x.source)
                        })
                        .build(k)
                        .key(format!("run-mount-src-{row_id}"))
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    TextInput::new(&m.target)
                        .label("Container target")
                        .placeholder("/container/path")
                        .width(None)
                        .disabled(busy)
                        .invalid(err.is_some())
                        .on_edit_opt(move |s: &mut App| {
                            s.pages.containers.run.as_mut()?.mounts.iter_mut().find(|x| x.id == row_id).map(|x| &mut x.target)
                        })
                        .build(k)
                        .key(format!("run-mount-dst-{row_id}"))
                        .grow(1.0)
                        .min_w(0.0),
                )
                .child(
                    IconButton::new(&icons::CLOSE)
                        .variant(IconButtonVariant::GhostMuted)
                        .control_size(ControlSize::Small)
                        .label("Remove mount")
                        .help("Remove mount")
                        .disabled(busy)
                        .on_press(move |s: &mut App| {
                            if let Some(r) = s.pages.containers.run.as_mut() {
                                r.mounts.retain(|x| x.id != row_id);
                            }
                        })
                        .build(k)
                        .key(format!("run-mount-remove-{row_id}")),
                );

            let ro = Checkbox::new(m.read_only)
                .label("Read only")
                .disabled(busy)
                .on_toggle(move |s: &mut App| {
                    if let Some(row) = s.pages.containers.run.as_mut().and_then(|r| r.mounts.iter_mut().find(|x| x.id == row_id)) {
                        row.read_only = !row.read_only;
                    }
                })
                .build(k)
                .key(format!("run-mount-ro-{row_id}"));

            let mut item = col().key(format!("run-mount-{row_id}")).w_full().gap(4.0).child(fields).child(ro);
            if let Some(msg) = err {
                item = item.child(inline_error(k, msg));
            }
            body = body.child(item);
        }
    }

    col().key("run-mounts-section").w_full().gap(6.0).child(head).child(body)
}

fn render_rename(app: &App, ui: &mut Ui) {
    let Some(rename) = &app.pages.containers.rename else { return };
    let k = ui.k;
    let err = rename.show_errors.then(|| rename.error()).flatten();

    let field = Field::new()
        .label("New name")
        .control(
            TextInput::new(&rename.name)
                .label("Container name")
                .placeholder("Container name")
                .width(None)
                .autofocus()
                .invalid(err.is_some())
                .on_edit_opt(|s: &mut App| s.pages.containers.rename.as_mut().map(|r| &mut r.name))
                .on_submit(|s: &mut App, _| submit_rename(s))
                .build(k)
                .key("rename-input"),
        )
        .suffix("Letters, numbers, hyphens, dots, or underscores.")
        .error_opt(err.as_deref())
        .build(k);

    let footer = row()
        .gap(8.0)
        .child(
            Button::new("Cancel")
                .variant(ButtonVariant::Ghost)
                .on_press(|s: &mut App| s.pages.containers.rename = None)
                .build(k)
                .key("rename-cancel"),
        )
        .child(
            Button::new("Rename").variant(ButtonVariant::Contrast).on_press(|s: &mut App| submit_rename(s)).build(k).key("rename-submit"),
        );

    Dialog::new("rename-container", format!("Rename {}", rename.original))
        .width(420.0)
        .fit()
        .body_padded(true)
        .open(true)
        .on_close(|s: &mut App| s.pages.containers.rename = None)
        .child(field)
        .footer(footer)
        .build(k, &mut ui.layer);
}

fn inline_error(k: &Kit, message: &str) -> El {
    text(message.to_owned()).font(k.ty.small_medium).color(k.c.danger.fg).wrap()
}

fn toggle_picker(app: &mut App, picker: OpenPicker) {
    if let Some(r) = app.pages.containers.run.as_mut() {
        r.picker = if r.picker.as_ref() == Some(&picker) { None } else { Some(picker) };
    }
}

fn close_picker(app: &mut App, picker: OpenPicker) {
    if let Some(r) = app.pages.containers.run.as_mut()
        && r.picker.as_ref() == Some(&picker)
    {
        r.picker = None;
    }
}
