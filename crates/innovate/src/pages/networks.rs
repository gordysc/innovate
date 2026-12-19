//! Every Docker network: table, create and prune flows, and an inspector with members and connect.

use std::borrow::Cow;
use std::cmp::Ordering;
use std::collections::BTreeMap;
use std::net::IpAddr;

use innovate_core::docker::{Container, Network, NetworkMember, short_id};
use innovate_core::{DockerCommand, format};
use rune::{El, PointerPress, TextEdit, Tx, col, el, row, text};
use rune_kit::{
    Button, ButtonVariant, Callout, Cell, Checkbox, ControlSize, Dialog, Field, IconButton, IconButtonVariant, Kit, Link, MenuItem,
    SegmentedControl, Select, SelectAppearance, SelectOption, SelectState, SortDir, Table, TableColumn, TableState, TextInput,
    context_menu, natural_cmp,
};

use crate::app::{App, Route};
use crate::icons;
use crate::pages::containers;
use crate::theme::{self, Tone};
use crate::ui::dialogs::Confirm;
use crate::ui::widgets::{self, Inspector};
use crate::ui::{PageView, Ui};

const DRIVERS: [&str; 4] = ["bridge", "overlay", "macvlan", "ipvlan"];
const DRIVER_LABELS: [&str; 4] = ["Bridge", "Overlay", "Macvlan", "IPvlan"];
const BUILTIN_REASON: &str = "Docker creates bridge, host and none automatically and doesn't allow removing them.";

pub struct CreateDialog {
    pub open: bool,
    pub name: TextEdit,
    pub driver_index: usize,
    pub subnet: TextEdit,
    pub internal: bool,
    pub attachable: bool,
    pub name_error: Option<String>,
    pub subnet_error: Option<String>,
}

impl Default for CreateDialog {
    fn default() -> Self {
        Self {
            open: false,
            name: TextEdit::new(""),
            driver_index: 0,
            subnet: TextEdit::new(""),
            internal: false,
            attachable: false,
            name_error: None,
            subnet_error: None,
        }
    }
}

impl CreateDialog {
    fn reset(&mut self) {
        self.name.replace_text_recorded("");
        self.driver_index = 0;
        self.subnet.replace_text_recorded("");
        self.internal = false;
        self.attachable = false;
        self.name_error = None;
        self.subnet_error = None;
    }

    fn driver(&self) -> &'static str {
        DRIVERS.get(self.driver_index).copied().unwrap_or("bridge")
    }
}

pub struct State {
    pub table: TableState,
    pub query: TextEdit,
    /// The network ID whose inspector is open.
    pub open: Option<String>,
    pub create: CreateDialog,
    /// Container chosen in the inspector's Connect picker.
    pub connect_container: Option<String>,
    pub connect_picker: SelectState,
    menu: Option<(String, PointerPress)>,
    /// Indexes into `docker.networks`, filtered and sorted.
    rows: Vec<usize>,
}

impl Default for State {
    fn default() -> Self {
        let mut table = TableState::new();
        table.set_sort("name", SortDir::Ascending);
        Self {
            table,
            query: TextEdit::new(""),
            open: None,
            create: CreateDialog::default(),
            connect_container: None,
            connect_picker: SelectState::default(),
            menu: None,
            rows: Vec::new(),
        }
    }
}

pub fn sync(app: &mut App) {
    let docker = &app.docker;
    let page = &mut app.pages.networks;
    let query = page.query.text.trim().to_lowercase();
    page.rows = (0..docker.networks.len())
        .filter(|&i| {
            let n = &docker.networks[i];
            query.is_empty() || matches_query(n, &query)
        })
        .collect();
    if let Some((column, dir)) = page.table.sort() {
        page.rows.sort_by(|&a, &b| {
            let (a, b) = (&docker.networks[a], &docker.networks[b]);
            dir.apply(compare(a, b, column)).then_with(|| natural_cmp(&a.name, &b.name)).then_with(|| a.id.cmp(&b.id))
        });
    }
    if page.open.as_ref().is_some_and(|id| docker.loaded && network_by_id(docker, id).is_none()) {
        page.open = None;
        page.connect_container = None;
    }
    if let Some(selected_container) = page.connect_container.as_deref() {
        let still_connectable = page
            .open
            .as_deref()
            .and_then(|id| network_by_id(docker, id))
            .is_some_and(|n| connectable_containers(docker, n).iter().any(|c| c.id == selected_container));
        if !still_connectable {
            page.connect_container = None;
        }
    }
}

/// Opens a network's details from anywhere in the app, matching by ID or name.
pub fn show(app: &mut App, id_or_name: &str) {
    let resolved = app
        .docker
        .networks
        .iter()
        .find(|n| n.id == id_or_name || short_id(&n.id) == id_or_name || n.name == id_or_name)
        .map_or_else(|| id_or_name.to_owned(), |n| n.id.clone());
    let page = &mut app.pages.networks;
    page.open = Some(resolved.clone());
    page.connect_container = None;
    page.query.replace_text_recorded("");
    page.table.select(resolved);
    app.navigate(Route::Networks);
}

pub fn open_create(app: &mut App) {
    app.pages.networks.create.reset();
    app.pages.networks.create.open = true;
    app.changed();
}

fn network_by_id<'a>(docker: &'a crate::app::Docker, id: &str) -> Option<&'a Network> {
    docker.networks.iter().find(|n| n.id == id)
}

fn primary_subnet(n: &Network) -> &str {
    n.subnets.first().map_or("", |s| s.subnet.as_str())
}

fn matches_query(n: &Network, query: &str) -> bool {
    if n.name.to_lowercase().contains(query)
        || n.driver.to_lowercase().contains(query)
        || n.scope.to_lowercase().contains(query)
        || n.id.to_lowercase().contains(query)
    {
        return true;
    }
    if n.is_builtin() && "built-in".contains(query) {
        return true;
    }
    n.subnets.iter().any(|s| s.subnet.to_lowercase().contains(query) || s.gateway.to_lowercase().contains(query))
        || n.containers.iter().any(|m| m.name.to_lowercase().contains(query) || m.ipv4.to_lowercase().contains(query))
}

fn compare(a: &Network, b: &Network, column: &str) -> Ordering {
    match column {
        "driver" => natural_cmp(&a.driver, &b.driver),
        "subnet" => natural_cmp(primary_subnet(a), primary_subnet(b)),
        "containers" => a.containers.len().cmp(&b.containers.len()),
        "scope" => natural_cmp(&a.scope, &b.scope),
        _ => natural_cmp(&a.name, &b.name),
    }
}

/// Containers that aren't already attached to `network`.
pub fn connectable_containers<'a>(docker: &'a crate::app::Docker, network: &Network) -> Vec<&'a Container> {
    let mut list: Vec<&Container> = docker.containers.iter().filter(|c| !network.containers.iter().any(|m| m.id == c.id)).collect();
    list.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    list
}

/// Validates a new Docker network name.
pub fn validate_network_name(input: &str, existing: &[Network]) -> Result<String, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Err("Enter a network name, such as app-net.".into());
    }
    let Some(first) = trimmed.chars().next() else {
        return Err("Enter a network name.".into());
    };
    if !first.is_ascii_alphanumeric() {
        return Err("Network names must start with a letter or digit.".into());
    }
    if !trimmed.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-')) {
        return Err("Network names can use letters, digits, '_', '.' and '-'.".into());
    }
    if existing.iter().any(|n| n.name == trimmed) {
        return Err(format!("A network named '{trimmed}' already exists."));
    }
    Ok(trimmed.to_owned())
}

/// Validates an optional CIDR block such as `172.28.0.0/16` or `fd00::/64`.
pub fn validate_cidr(input: &str) -> Result<Option<String>, String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return Ok(None);
    }
    if trimmed.chars().any(char::is_whitespace) {
        return Err("Spaces aren't allowed in a CIDR subnet.".into());
    }
    let Some((addr_part, prefix_part)) = trimmed.split_once('/') else {
        return Err("Include a prefix length, such as 172.28.0.0/16.".into());
    };
    if prefix_part.contains('/') {
        return Err("Enter a single CIDR block, such as 172.28.0.0/16.".into());
    }
    let addr: IpAddr = addr_part.parse().map_err(|_| "Enter a valid IPv4 or IPv6 address before '/'.".to_owned())?;
    let max_prefix: u8 = match addr {
        IpAddr::V4(_) => 32,
        IpAddr::V6(_) => 128,
    };
    let prefix: u8 = prefix_part.parse().map_err(|_| format!("Prefix length must be a number from 1 to {max_prefix}."))?;
    if prefix == 0 || prefix > max_prefix {
        let family = match addr {
            IpAddr::V4(_) => "IPv4",
            IpAddr::V6(_) => "IPv6",
        };
        return Err(format!("{family} prefix length must be between 1 and {max_prefix}."));
    }
    Ok(Some(trimmed.to_owned()))
}

/// Unused custom networks that `PruneNetworks` would remove.
pub fn prunable_networks(networks: &[Network]) -> Vec<&Network> {
    networks.iter().filter(|n| !n.is_builtin() && n.containers.is_empty()).collect()
}

fn ask_remove(app: &mut App, id: &str) {
    let Some(n) = network_by_id(&app.docker, id) else { return };
    if n.is_builtin() {
        return;
    }
    let name = n.name.clone();
    let net_id = n.id.clone();
    let body = if n.containers.is_empty() {
        "Containers won't be able to join this network anymore.".to_owned()
    } else {
        let members: Vec<&str> = n.containers.iter().take(3).map(|m| m.name.as_str()).collect();
        let list =
            if n.containers.len() > 3 { format!("{} and {} more", members.join(", "), n.containers.len() - 3) } else { members.join(", ") };
        format!(
            "{} still connected ({list}). Disconnect them first — Docker refuses to remove a network with active containers.",
            format::count(n.containers.len(), "container")
        )
    };
    let confirm = Confirm::new(format!("Remove network {name}?"), body, "Remove network", move |s, _| {
        let id = net_id.clone();
        s.start(id.clone(), format!("Removing {name}"), |op| DockerCommand::RemoveNetwork { op, id });
    });
    app.ask(confirm);
}

fn ask_prune(app: &mut App) {
    let unused = prunable_networks(&app.docker.networks);
    let body = if unused.is_empty() {
        "No custom networks appear unused right now. Built-in networks (bridge, host, none) are never pruned. Ask Docker to prune any unused custom networks anyway?"
            .to_owned()
    } else {
        let names: Vec<&str> = unused.iter().take(6).map(|n| n.name.as_str()).collect();
        let suffix = if unused.len() > 6 { format!(", and {} more", unused.len() - 6) } else { String::new() };
        format!(
            "Removes {}: {}{suffix}. Built-in networks are never touched.",
            format::count(unused.len(), "unused custom network"),
            names.join(", ")
        )
    };
    let confirm = Confirm::new("Prune unused networks?", body, "Prune networks", |s, _| {
        s.start("prune-networks", "Pruning networks", |op| DockerCommand::PruneNetworks { op });
    });
    app.ask(confirm);
}

fn connect_selected(app: &mut App, network_id: &str) {
    let Some(container_id) = app.pages.networks.connect_container.take() else { return };
    let container_name = app.docker.container(&container_id).map_or_else(|| short_id(&container_id).to_owned(), |c| c.name.clone());
    let network = network_id.to_owned();
    app.start(network.clone(), format!("Connecting {container_name}"), |op| DockerCommand::Connect {
        op,
        network,
        container: container_id,
    });
}

fn disconnect_member(app: &mut App, network_id: &str, member: &NetworkMember) {
    let network = network_id.to_owned();
    let container = member.id.clone();
    let name = member.name.clone();
    let from = network_by_id(&app.docker, network_id).map_or("this network", |n| &n.name);
    let confirm = Confirm::new(
        format!("Disconnect {name}?"),
        format!("It loses its connections on {from} straight away. You can connect it again later."),
        "Disconnect",
        move |s, _| {
            let (network, container) = (network.clone(), container.clone());
            s.start(network.clone(), format!("Disconnecting {name}"), |op| DockerCommand::Disconnect { op, network, container });
        },
    );
    app.ask(confirm);
}

fn submit_create(app: &mut App) {
    if !app.pages.networks.create.open {
        return;
    }
    let name_res = validate_network_name(&app.pages.networks.create.name.text, &app.docker.networks);
    let subnet_res = validate_cidr(&app.pages.networks.create.subnet.text);
    match (name_res, subnet_res) {
        (Ok(name), Ok(subnet)) => {
            let driver = app.pages.networks.create.driver().to_owned();
            let internal = app.pages.networks.create.internal;
            let attachable = app.pages.networks.create.attachable;
            app.pages.networks.create.open = false;
            app.pages.networks.create.name_error = None;
            app.pages.networks.create.subnet_error = None;
            app.start(name.clone(), format!("Creating network {name}"), |op| DockerCommand::CreateNetwork {
                op,
                name,
                driver,
                subnet,
                internal,
                attachable,
            });
        }
        (name_res, subnet_res) => {
            app.pages.networks.create.name_error = name_res.err();
            app.pages.networks.create.subnet_error = subnet_res.err();
        }
    }
}

// View

pub fn view(app: &App, ui: &mut Ui) -> PageView {
    let k = ui.k;
    let page = &app.pages.networks;
    let connected = app.docker.engine.is_connected() && app.docker.loaded;
    let room = ui.room(app, page.open.is_some());
    let custom_count = app.docker.networks.iter().filter(|n| !n.is_builtin()).count();
    let subtitle = if app.docker.networks.is_empty() {
        "0 networks".to_owned()
    } else {
        format!("{} · {custom_count} custom", format::count(app.docker.networks.len(), "network"))
    };

    let filters = if room < 360.0 {
        narrow_search(k, &page.query, "Filter networks", |s| &mut s.pages.networks.query)
    } else {
        row().gap(8.0).center_y().child(widgets::search(k, &page.query, "Filter networks", |s| &mut s.pages.networks.query))
    };

    let body = widgets::docker_gate(app, k).unwrap_or_else(|| {
        if app.docker.networks.is_empty() {
            let create = widgets::primary(k, "Create network", &icons::PLUS, open_create);
            widgets::empty(
                k,
                &icons::NETWORKS,
                "No networks yet",
                "Create a network to isolate containers or let them reach each other by name.",
                Some(create),
            )
        } else if page.rows.is_empty() {
            widgets::empty(k, &icons::SEARCH, "Nothing matches", "Try another network name, driver, subnet or container.", None)
        } else {
            table(app, ui)
        }
    });

    let insp = inspector(app, ui);
    create_dialog(app, ui);

    let mut view = PageView::new(Route::Networks.title(), body).inspector(insp);
    if connected {
        view = view.filters(filters);
        if room >= 420.0 {
            view = view.subtitle(subtitle);
        }
        if room < 360.0 {
            if !app.docker.networks.is_empty() {
                view = view.action(widgets::icon_button(k, &icons::BROOM, "Prune unused networks", ask_prune).key("networks-prune"));
            }
            view = view.action(widgets::icon_button(k, &icons::PLUS, "Create network", open_create).key("networks-create"));
        } else {
            if !app.docker.networks.is_empty() {
                view = view.action(widgets::secondary(k, "Prune…", &icons::BROOM, ask_prune).key("networks-prune"));
            }
            view = view.action(widgets::primary(k, "Create network", &icons::PLUS, open_create).key("networks-create"));
        }
    }
    view
}

fn narrow_search(
    k: &Kit,
    edit: &TextEdit,
    placeholder: &str,
    access: impl for<'a> Fn(&'a mut App) -> &'a mut TextEdit + Copy + 'static,
) -> El {
    let field = TextInput::new(edit);
    let field = if edit.text.is_empty() { field } else { field.clear_button() };
    field
        .label(placeholder)
        .placeholder(placeholder)
        .leading_icon(&icons::SEARCH)
        .width(None)
        .on_edit(access)
        .on_change(|s: &mut App, _| s.changed())
        .on_key(move |s: &mut App, event, _| {
            let clear = event.key == rune::Key::Escape && !access(s).text.is_empty();
            if clear {
                access(s).replace_text_recorded("");
                s.changed();
            }
            clear
        })
        .build(k)
        .key("search")
}

fn table(app: &App, ui: &mut Ui) -> El {
    let k = ui.k;
    let cells = k.clone();
    let room = ui.room(app, app.pages.networks.open.is_some());
    let table = Table::new(
        |s: &App| &s.pages.networks.table,
        |s: &mut App| &mut s.pages.networks.table,
        |s: &App| s.pages.networks.rows.len(),
        |s: &App, i| Cow::Borrowed(at(s, i).map_or("", |n| n.id.as_str())),
    )
    .name("Networks")
    .column(TableColumn::new("name", "Name").flex(2.1).min(120.0).sortable());
    let table = if room >= 500.0 { table.column(TableColumn::new("driver", "Driver").width(86.0).min(66.0).sortable()) } else { table };
    let table = if room >= 640.0 { table.column(TableColumn::new("subnet", "Subnet").flex(1.2).min(115.0).sortable()) } else { table };
    let table =
        if room >= 310.0 { table.column(TableColumn::new("containers", "Containers").width(114.0).min(86.0).sortable()) } else { table };
    let table = if room >= 780.0 { table.column(TableColumn::new("scope", "Scope").width(76.0).min(60.0).sortable()) } else { table };
    let table = table
        .cell(move |s: &App, i, column| at(s, i).map_or_else(|| Cell::text(""), |n| cell(s, n, column, &cells)))
        .row(|s: &App, i, el| {
            let Some(id) = at(s, i).map(|n| n.id.clone()) else { return el };
            el.on_secondary_press(move |s: &mut App, press, _| {
                s.pages.networks.table.select(id.clone());
                s.pages.networks.menu = Some((id.clone(), press));
            })
        })
        .on_sort(|s: &mut App, _, _, _| s.changed())
        .on_select(|s: &mut App, id, _| {
            if s.pages.networks.open.as_deref() != Some(id) {
                s.pages.networks.connect_container = None;
            }
            s.pages.networks.open = Some(id.to_owned());
            s.changed();
        })
        .build(app, k);
    row_menu(app, ui, table)
}

fn at(app: &App, row: usize) -> Option<&Network> {
    app.docker.networks.get(*app.pages.networks.rows.get(row)?)
}

fn cell(app: &App, n: &Network, column: &str, k: &Kit) -> Cell {
    match column {
        "name" => {
            let mut line = row()
                .gap(6.0)
                .center_y()
                .min_w(0.0)
                .child(text(n.name.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().shrink().min_w(0.0));
            if n.is_builtin() {
                line = line.child(widgets::badge(k, "Built-in"));
            }
            if n.internal {
                line = line.child(widgets::badge(k, "Internal"));
            }
            Cell::el(line)
        }
        "driver" => Cell::text(n.driver.clone()).muted(),
        "subnet" => {
            if n.subnets.is_empty() {
                Cell::text("—").muted()
            } else if n.subnets.len() == 1 {
                Cell::text(n.subnets[0].subnet.clone()).mono().muted()
            } else {
                Cell::text(format!("{} (+{})", n.subnets[0].subnet, n.subnets.len() - 1)).mono().muted()
            }
        }
        "containers" => Cell::el(match app.busy(&n.id) {
            Some(op) => widgets::busy(k, op.op.title.split(' ').next().unwrap_or_default()),
            None if n.containers.is_empty() => widgets::status(k, Tone::Idle, "None"),
            None => widgets::status(k, Tone::Good, format::count(n.containers.len(), "container")),
        }),
        _ => Cell::text(n.scope.clone()).muted(),
    }
}

fn row_menu(app: &App, ui: &mut Ui, table: El) -> El {
    let target = app.pages.networks.menu.as_ref();
    let net = target.and_then(|(id, _)| network_by_id(&app.docker, id));
    let mut menu =
        context_menu("network-menu", table, target.map(|(_, press)| *press)).on_close(|s: &mut App| s.pages.networks.menu = None);
    if let Some(n) = net {
        let id = n.id.clone();
        let name = n.name.clone();
        menu = menu
            .item(MenuItem::new("Copy name").icon(&icons::COPY).on_select_tx(move |s: &mut App, tx| {
                s.pages.networks.menu = None;
                s.copy(name.clone(), "network name", tx);
            }))
            .item(MenuItem::new("Copy ID").icon(&icons::COPY).on_select_tx({
                let id = id.clone();
                move |s: &mut App, tx| {
                    s.pages.networks.menu = None;
                    s.copy(id.clone(), "network ID", tx);
                }
            }))
            .separator();
        if n.is_builtin() {
            menu = menu.item(
                MenuItem::new("Remove…")
                    .icon(&icons::TRASH)
                    .description("Built-in networks can't be removed")
                    .help(BUILTIN_REASON)
                    .aria_disabled(true),
            );
        } else {
            menu = menu.item(MenuItem::new("Remove…").icon(&icons::TRASH).danger(true).on_select(move |s: &mut App| {
                s.pages.networks.menu = None;
                ask_remove(s, &id);
            }));
        }
    }
    menu.build(ui.k, &mut ui.layer)
}

// Inspector

fn inspector(app: &App, ui: &mut Ui) -> Option<El> {
    let k = ui.k;
    let page = &app.pages.networks;
    let n = network_by_id(&app.docker, page.open.as_deref()?)?;
    let subtitle = format!("{} driver · {} scope", n.driver, n.scope);
    let status = match app.busy(&n.id) {
        Some(op) => widgets::busy(k, op.op.title.clone()),
        None if n.is_builtin() => widgets::status(k, Tone::Idle, "Built-in network"),
        None if !n.containers.is_empty() => widgets::status(k, Tone::Good, format::count(n.containers.len(), "container")),
        None => widgets::status(k, Tone::Idle, "No containers"),
    };

    let copy_id = n.id.clone();
    let remove_id = n.id.clone();
    let remove_btn = if n.is_builtin() {
        IconButton::new(&icons::TRASH)
            .variant(IconButtonVariant::GhostMuted)
            .label("Remove network (unavailable)")
            .help(BUILTIN_REASON)
            .aria_disabled(true)
            .build(k)
            .key("network-remove-disabled")
    } else {
        widgets::icon_button(k, &icons::TRASH, "Remove network", move |s: &mut App| ask_remove(s, &remove_id)).key("network-remove")
    };
    let actions = vec![
        widgets::icon_button(k, &icons::COPY, "Copy network ID", move |s: &mut App, tx: &mut Tx| {
            s.copy(copy_id.clone(), "network ID", tx);
        })
        .key("network-copy"),
        remove_btn,
    ];

    let body = inspector_details(app, n, ui);
    let inspector = Inspector { title: n.name.clone(), subtitle, status, actions, tabs: None, body };
    Some(inspector.build(k, |s: &mut App, _: &mut Tx| {
        s.pages.networks.open = None;
        s.pages.networks.connect_container = None;
        s.changed();
    }))
}

fn inspector_details(app: &App, n: &Network, ui: &mut Ui) -> El {
    let k = ui.k;
    let mut sections = Vec::new();

    if n.is_builtin() {
        sections.push(Callout::neutral().title("Built-in network").description(BUILTIN_REASON).build(k).key("network-builtin-note"));
    }

    sections.push(widgets::section(
        k,
        "Network",
        widgets::facts(
            k,
            [
                ("ID", short_id(&n.id).to_owned()),
                ("Driver", n.driver.clone()),
                ("Scope", n.scope.clone()),
                ("Created", n.created.map(|at| format::ago(at, app.now)).unwrap_or_default()),
                ("Internal", if n.internal { "Yes (no external access)".into() } else { "No".into() }),
                ("Attachable", if n.attachable { "Yes".into() } else { "No".into() }),
                ("IPv6", if n.ipv6 { "Enabled".into() } else { "Disabled".into() }),
            ],
        ),
    ));

    if !n.subnets.is_empty() {
        let list = n.subnets.iter().fold(col().w_full().gap(6.0), |list, s| {
            let mut line =
                row().w_full().gap(10.0).center_y().child(text(s.subnet.clone()).font(k.ty.mono).color(k.c.text_base).selectable(true));
            if !s.gateway.is_empty() {
                line = line
                    .child(el().grow(1.0))
                    .child(text(format!("Gateway {}", s.gateway)).font(k.ty.mono).color(k.c.text_muted).selectable(true));
            }
            list.child(line)
        });
        sections.push(widgets::section(k, "Subnets", list));
    }

    let can_attach = !matches!(n.name.as_str(), "host" | "none");
    let mut members_col = col().w_full().gap(8.0);
    if n.containers.is_empty() {
        members_col = members_col.child(widgets::muted(k, "No containers are connected to this network."));
    } else {
        for member in &n.containers {
            members_col = members_col.child(member_card(app, n, member, can_attach, k));
        }
    }

    if can_attach {
        let connectable = connectable_containers(&app.docker, n);
        if !connectable.is_empty() {
            let options: Vec<SelectOption> =
                connectable.iter().map(|c| SelectOption::new(c.id.clone(), c.name.clone()).detail(theme::container_label(c))).collect();
            let picker = Select::options("network-connect-select", options)
                .appearance(SelectAppearance::Field)
                .fill()
                .placeholder("Choose a container…")
                .label("Container to connect")
                .current(app.pages.networks.connect_container.as_deref())
                .open_state(&app.pages.networks.connect_picker, |s: &mut App| &mut s.pages.networks.connect_picker)
                .on_choose(|s: &mut App, id, _| {
                    s.pages.networks.connect_container = Some(id.to_owned());
                })
                .build(k, &mut ui.layer)
                .grow(1.0)
                .min_w(0.0);
            let net_id = n.id.clone();
            let connect_btn = Button::new("Connect")
                .variant(ButtonVariant::Neutral)
                .control_size(ControlSize::Regular)
                .leading_with(|c| rune::icon(&icons::LINK, 14.0).color(c))
                .disabled(app.pages.networks.connect_container.is_none() || app.busy(&n.id).is_some())
                .on_press(move |s: &mut App| connect_selected(s, &net_id))
                .build(k)
                .key("network-connect-btn");
            members_col = members_col.child(
                col()
                    .w_full()
                    .pt(4.0)
                    .gap(6.0)
                    .child(text("Connect a container").font(k.ty.small_medium).color(k.c.text_muted))
                    .child(row().w_full().gap(8.0).center_y().child(picker).child(connect_btn)),
            );
        } else if !app.docker.containers.is_empty() {
            members_col = members_col.child(widgets::muted(k, "All containers are already connected."));
        }
    }
    sections.push(widgets::section(k, "Connected containers", members_col));

    if !n.labels.is_empty() {
        sections.push(widgets::section(k, "Labels", kv_list(k, &n.labels)));
    }

    widgets::inspector_body(k, "network-details", sections)
}

fn member_card(app: &App, n: &Network, m: &NetworkMember, can_disconnect: bool, k: &Kit) -> El {
    let live = app.docker.container(&m.id);
    let tone = live.map_or(Tone::Good, theme::container_tone);
    let cid = m.id.clone();
    let title_el = if live.is_some() {
        Link::new(m.name.clone())
            .font(k.ty.text_small_medium)
            .truncate()
            .on_press(move |s: &mut App| containers::show(s, &cid, containers::Tab::Details))
            .build(k)
            .shrink()
            .min_w(0.0)
    } else {
        text(m.name.clone()).font(k.ty.text_small_medium).color(k.c.text_base).truncate().shrink().min_w(0.0)
    };

    let mut head = row().w_full().gap(7.0).center_y().child(widgets::dot(k, tone)).child(title_el).child(el().grow(1.0));
    if can_disconnect {
        let net_id = n.id.clone();
        let member = m.clone();
        head = head.child(
            IconButton::new(&icons::UNPLUG)
                .variant(IconButtonVariant::GhostMuted)
                .label(format!("Disconnect {}", m.name))
                .help("Disconnect from network")
                .disabled(app.busy(&n.id).is_some())
                .on_press(move |s: &mut App| disconnect_member(s, &net_id, &member))
                .build(k)
                .key(format!("disconnect-{}", m.id)),
        );
    }

    let mut addresses = Vec::new();
    if !m.ipv4.is_empty() {
        addresses.push(m.ipv4.clone());
    }
    if !m.ipv6.is_empty() {
        addresses.push(m.ipv6.clone());
    }
    if !m.mac.is_empty() {
        addresses.push(m.mac.clone());
    }

    let mut card = widgets::card(k).key(format!("member-{}", m.id)).w_full().padding(10.0).gap(4.0).child(head);
    if !addresses.is_empty() {
        card = card.child(text(addresses.join(" · ")).font(k.ty.mono).color(k.c.text_muted).wrap_anywhere().selectable(true));
    }
    card
}

fn kv_list(k: &Kit, map: &BTreeMap<String, String>) -> El {
    map.iter().fold(col().w_full().gap(8.0), |list, (key, val)| {
        list.child(
            col()
                .w_full()
                .gap(2.0)
                .child(text(key.clone()).font(k.ty.mono).color(k.c.text_base).wrap_anywhere().selectable(true))
                .child(text(val.clone()).font(k.ty.text_small).color(k.c.text_muted).wrap_anywhere().selectable(true)),
        )
    })
}

// Dialogs

fn create_dialog(app: &App, ui: &mut Ui) {
    let dialog = &app.pages.networks.create;
    if !dialog.open {
        return;
    }
    let k = ui.k;

    let name_field = Field::new()
        .label("Name")
        .error_opt(dialog.name_error.as_deref())
        .control(
            TextInput::new(&dialog.name)
                .label("Network name")
                .placeholder("e.g. app-net")
                .width(None)
                .invalid(dialog.name_error.is_some())
                .on_edit(|s: &mut App| &mut s.pages.networks.create.name)
                .on_change(|s: &mut App, _| s.pages.networks.create.name_error = None)
                .on_submit(|s: &mut App, _| submit_create(s))
                .build(k),
        )
        .build(k);

    let driver_field = Field::new()
        .label("Driver")
        .control(
            SegmentedControl::new(&DRIVER_LABELS, Some(dialog.driver_index))
                .label("Network driver")
                .width(None)
                .on_pick(|s: &mut App, i, _| s.pages.networks.create.driver_index = i)
                .build(k),
        )
        .build(k);

    let subnet_field = Field::new()
        .label("Subnet (optional)")
        .suffix("Leave empty to let Docker assign a subnet automatically.")
        .error_opt(dialog.subnet_error.as_deref())
        .control(
            TextInput::new(&dialog.subnet)
                .label("Subnet CIDR")
                .placeholder("e.g. 172.28.0.0/16 or fd00::/64")
                .width(None)
                .invalid(dialog.subnet_error.is_some())
                .on_edit(|s: &mut App| &mut s.pages.networks.create.subnet)
                .on_change(|s: &mut App, _| s.pages.networks.create.subnet_error = None)
                .on_submit(|s: &mut App, _| submit_create(s))
                .build(k),
        )
        .build(k);

    let options = col()
        .w_full()
        .gap(8.0)
        .child(
            Checkbox::new(dialog.internal)
                .label("Internal (restrict external access)")
                .on_toggle(|s: &mut App| s.pages.networks.create.internal = !s.pages.networks.create.internal)
                .build(k)
                .key("network-create-internal"),
        )
        .child(
            Checkbox::new(dialog.attachable)
                .label("Attachable (allow standalone containers to connect)")
                .on_toggle(|s: &mut App| s.pages.networks.create.attachable = !s.pages.networks.create.attachable)
                .build(k)
                .key("network-create-attachable"),
        );

    let body = col().w_full().gap(14.0).child(name_field).child(driver_field).child(subnet_field).child(options);

    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.networks.create.open = false)
        .build(k)
        .key("create-net-cancel");
    let submit = Button::new("Create network")
        .variant(ButtonVariant::Contrast)
        .disabled(dialog.name.text.trim().is_empty())
        .on_press(submit_create)
        .build(k)
        .key("create-net-submit");

    Dialog::new("create-network", "Create network")
        .description("Create a user-defined Docker network.")
        .width(460.0)
        .fit()
        .body_padded(true)
        .body_scrollable(true)
        .open(true)
        .on_close(|s: &mut App| s.pages.networks.create.open = false)
        .child(body)
        .footer(row().w_full().gap(8.0).justify_end().child(cancel).child(submit))
        .build(k, &mut ui.layer);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::backend::Backend;
    use crate::demo;

    #[test]
    fn validates_cidr_subnets() {
        assert_eq!(validate_cidr("").expect("empty"), None);
        assert_eq!(validate_cidr("  ").expect("blank"), None);
        assert_eq!(validate_cidr("172.28.0.0/16").expect("ipv4"), Some("172.28.0.0/16".into()));
        assert_eq!(validate_cidr("10.0.0.0/8").expect("ipv4"), Some("10.0.0.0/8".into()));
        assert_eq!(validate_cidr("fd00:1::/64").expect("ipv6"), Some("fd00:1::/64".into()));

        for bad in
            ["172.28.0.0", "172.28.0.0/", "172.28.0.0/0", "172.28.0.0/33", "fd00::/129", "999.1.1.1/24", "10.0.0.0/8/16", "10.0.0.0 /24"]
        {
            assert!(validate_cidr(bad).is_err(), "{bad} should be rejected");
        }
    }

    #[test]
    fn validates_network_names() {
        let existing = vec![Network { name: "bridge".into(), ..Network::default() }];
        assert!(validate_network_name("app-net_1.0", &existing).is_ok());
        assert!(validate_network_name("", &existing).is_err());
        assert!(validate_network_name("-bad", &existing).is_err());
        assert!(validate_network_name("has space", &existing).is_err());
        assert!(validate_network_name("bridge", &existing).is_err());
    }

    #[test]
    fn builtin_networks_are_never_removed_or_pruned() {
        let mut app = demo::app(Backend::Null);
        let bridge_id = app.docker.networks.iter().find(|n| n.name == "bridge").expect("demo has bridge").id.clone();
        ask_remove(&mut app, &bridge_id);
        assert!(app.confirm.is_none(), "built-in network must never trigger remove confirm");
        assert!(prunable_networks(&app.docker.networks).iter().all(|n| !n.is_builtin()));
    }

    #[test]
    fn connectable_containers_excludes_current_members() {
        let app = demo::app(Backend::Null);
        let shop = app.docker.networks.iter().find(|n| n.name == "aspire-session-network-Shop").expect("demo has shop network");
        let connectable = connectable_containers(&app.docker, shop);
        assert!(!connectable.is_empty());
        assert!(connectable.iter().all(|c| !shop.containers.iter().any(|m| m.id == c.id)));
        assert_eq!(connectable.len() + shop.containers.len(), app.docker.containers.len());
    }

    #[test]
    fn show_resolves_by_name_or_id() {
        let mut app = demo::app(Backend::Null);
        let shop_id = app.docker.networks.iter().find(|n| n.name == "aspire-session-network-Shop").expect("shop").id.clone();
        show(&mut app, "aspire-session-network-Shop");
        assert_eq!(app.route, Route::Networks);
        assert_eq!(app.pages.networks.open.as_deref(), Some(shop_id.as_str()));
    }
}
