//! Modal dialogs for the AppHosts page: new project, add integration, and discovered picker.

use std::collections::BTreeMap;

use innovate_core::aspire::{Integration, REQUIRED_DOTNET_MAJOR, TEMPLATES};
use innovate_core::{AspireCommand, NoticeLevel};
use rune::{Cursor, FileDialogOptions, Tx, col, el, row, text};
use rune_kit::{Button, ButtonVariant, Checkbox, ControlSize, Dialog, Field, TextInput};

use super::validate_project_name;
use crate::app::{App, app_host_name};
use crate::icons;
use crate::ui::{Ui, widgets};

pub fn render(app: &App, ui: &mut Ui) {
    new_project_dialog(app, ui);
    integration_dialog(app, ui);
    discover_dialog(app, ui);
}

// New project dialog

fn new_project_dialog(app: &App, ui: &mut Ui) {
    if !app.pages.projects.new_project_open {
        return;
    }
    let dialog = &app.pages.projects.new_project;
    let k = ui.k;
    let name_error = if dialog.touched || !dialog.name.text.is_empty() { validate_project_name(&dialog.name.text) } else { None };
    let folder_trimmed = dialog.folder.text.trim();
    let can_submit = validate_project_name(&dialog.name.text).is_none() && !folder_trimmed.is_empty();

    let template_cards = TEMPLATES.iter().enumerate().fold(col().w_full().gap(6.0), |list, (i, tpl)| {
        let picked = dialog.template == i;
        let border = if picked { k.c.border_focus } else { k.c.border_weak };
        let fill = if picked { k.c.text_accent.alpha(0.12) } else { k.c.layer_01 };
        let radio = row()
            .size(16.0, 16.0)
            .radius(8.0)
            .center()
            .border(1.5, if picked { k.c.text_accent } else { k.c.border_base })
            .child(if picked { el().size(8.0, 8.0).radius(4.0).fill(k.c.text_accent) } else { el() });
        let card = row()
            .key(tpl.id)
            .w_full()
            .px(12.0)
            .py(10.0)
            .gap(10.0)
            .center_y()
            .radius(k.radius.md)
            .fill(fill)
            .border(1.0, border)
            .hover_fill(if picked { fill } else { k.c.hover })
            .cursor(Cursor::Pointer)
            .role("radio")
            .label(tpl.title)
            .on_press(move |s: &mut App| {
                s.pages.projects.new_project.template = i;
            })
            .child(radio)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(text(tpl.title).font(k.ty.ui_medium).color(k.c.text_base))
                    .child(text(tpl.summary).font(k.ty.small).color(k.c.text_muted).wrap()),
            );
        list.child(card)
    });

    let name_field = Field::new()
        .label("Project name")
        .control(
            TextInput::new(&dialog.name)
                .label("Project name")
                .placeholder("Shop")
                .width(None)
                .invalid(name_error.is_some())
                .on_edit(|s: &mut App| &mut s.pages.projects.new_project.name)
                .on_change(|s: &mut App, _| s.pages.projects.new_project.touched = true)
                .on_submit(|s: &mut App, _| submit_new_project(s))
                .build(k),
        )
        .suffix(format!("Creates a .NET {REQUIRED_DOTNET_MAJOR} solution in a subfolder with this name."))
        .error_opt(name_error)
        .build(k);

    let browse = Button::new("Choose…")
        .variant(ButtonVariant::Neutral)
        .control_size(ControlSize::Regular)
        .on_press(|_: &mut App, tx: &mut Tx| {
            let options = FileDialogOptions { title: "Choose parent folder".into(), ..Default::default() };
            tx.open_folder(options, |s: &mut App, result, _| match result {
                Ok(Some(path)) => s.pages.projects.new_project.folder.replace_text_recorded(path.to_string_lossy().into_owned()),
                Ok(None) => {}
                Err(error) => s.notify(NoticeLevel::Error, "Couldn't open folder picker", Some(error.to_string())),
            });
        })
        .build(k)
        .key("new-project-browse");

    let folder_control = row()
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            TextInput::new(&dialog.folder)
                .label("Folder")
                .placeholder("/home/dev/src")
                .width(None)
                .on_edit(|s: &mut App| &mut s.pages.projects.new_project.folder)
                .on_submit(|s: &mut App, _| submit_new_project(s))
                .build(k)
                .grow(1.0)
                .min_w(0.0),
        )
        .child(browse);

    let preview = if can_submit {
        let trimmed = dialog.name.text.trim();
        let sep = if folder_trimmed.ends_with(['/', '\\']) { "" } else { "/" };
        format!("Will create {folder_trimmed}{sep}{trimmed}")
    } else {
        "Choose where to place the new project folder.".to_owned()
    };

    let folder_field = Field::new().label("Folder").control(folder_control).suffix(preview).build(k);

    let form = col()
        .w_full()
        .px(16.0)
        .pt(4.0)
        .pb(4.0)
        .gap(14.0)
        .child(col().w_full().gap(6.0).child(widgets::heading(k, "Template")).child(template_cards))
        .child(name_field)
        .child(folder_field);

    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.projects.new_project_open = false)
        .build(k)
        .key("new-project-cancel");
    let create = Button::new("Create project")
        .variant(ButtonVariant::Contrast)
        .disabled(!can_submit)
        .on_press(|s: &mut App| submit_new_project(s))
        .build(k)
        .key("new-project-submit");

    Dialog::new("new-project", "New Aspire project")
        .description(format!("Scaffold a starter AppHost targeting .NET {REQUIRED_DOTNET_MAJOR}."))
        .width(480.0)
        .fit()
        .open(true)
        .on_close(|s: &mut App| s.pages.projects.new_project_open = false)
        .body_scrollable(true)
        .child(form)
        .footer(row().w_full().gap(8.0).justify_end().child(cancel).child(create))
        .build(k, &mut ui.layer);
}

fn submit_new_project(app: &mut App) {
    if !app.pages.projects.new_project_open {
        return;
    }
    app.pages.projects.new_project.touched = true;
    let name = app.pages.projects.new_project.name.text.trim().to_owned();
    let folder = app.pages.projects.new_project.folder.text.trim().to_owned();
    if validate_project_name(&name).is_some() || folder.is_empty() {
        return;
    }
    let template = TEMPLATES.get(app.pages.projects.new_project.template).unwrap_or(&TEMPLATES[0]).id.to_owned();
    app.pages.projects.new_project_open = false;
    app.start(format!("new:{name}"), format!("Creating {name}"), |op| AspireCommand::NewProject { op, template, name, folder });
}

// Add integration dialog

/// Groups catalog entries by package so packages with multiple versions offer a version choice.
pub fn group_integrations<'a>(integrations: &'a [Integration], query: &str) -> Vec<GroupedIntegration<'a>> {
    let q = query.trim().to_lowercase();
    let mut by_pkg: BTreeMap<&'a str, GroupedIntegration<'a>> = BTreeMap::new();
    let mut order: Vec<&'a str> = Vec::new();
    for item in integrations {
        if !q.is_empty() && !item.name.to_lowercase().contains(&q) && !item.package.to_lowercase().contains(&q) {
            continue;
        }
        if let Some(entry) = by_pkg.get_mut(item.package.as_str()) {
            if !entry.versions.contains(&item.version.as_str()) {
                entry.versions.push(item.version.as_str());
            }
        } else {
            order.push(item.package.as_str());
            by_pkg.insert(
                item.package.as_str(),
                GroupedIntegration { name: item.name.as_str(), package: item.package.as_str(), versions: vec![item.version.as_str()] },
            );
        }
    }
    order.into_iter().filter_map(|pkg| by_pkg.remove(pkg)).collect()
}

#[derive(Debug, PartialEq, Eq)]
pub struct GroupedIntegration<'a> {
    pub name: &'a str,
    pub package: &'a str,
    pub versions: Vec<&'a str>,
}

fn integration_dialog(app: &App, ui: &mut Ui) {
    if !app.pages.projects.integration_open {
        return;
    }
    let dialog = &app.pages.projects.add_integration;
    let k = ui.k;
    let host_name = app_host_name(&dialog.host_path);
    let grouped = group_integrations(&app.aspire.integrations, &dialog.query.text);
    let selected_group = dialog.selected_package.as_deref().and_then(|pkg| grouped.iter().find(|g| g.package == pkg));

    let search = TextInput::new(&dialog.query)
        .label("Search integrations")
        .placeholder("Search integrations (Redis, Postgres, RabbitMQ…)")
        .leading_icon(&icons::SEARCH)
        .width(None)
        .on_edit(|s: &mut App| &mut s.pages.projects.add_integration.query)
        .build(k);

    let list_body = if app.aspire.integrations.is_empty() {
        col().w_full().h(200.0).center().child(widgets::busy(k, "Loading available integrations…"))
    } else if grouped.is_empty() {
        col().w_full().h(200.0).center().child(text("No integrations match that search.").font(k.ty.ui).color(k.c.text_muted))
    } else {
        let rows = grouped.iter().fold(col().w_full().gap(4.0).padding(6.0), |list, item| {
            let picked = dialog.selected_package.as_deref() == Some(item.package);
            let pkg = item.package.to_owned();
            let default_ver = item.versions.first().copied().unwrap_or_default().to_owned();
            let row_el = row()
                .key(item.package)
                .w_full()
                .px(10.0)
                .py(8.0)
                .gap(10.0)
                .center_y()
                .radius(k.radius.md)
                .fill(if picked { k.c.text_accent.alpha(0.12) } else { rune::Color::TRANSPARENT })
                .hover_fill(if picked { k.c.text_accent.alpha(0.16) } else { k.c.hover })
                .cursor(Cursor::Pointer)
                .role("option")
                .label(item.name)
                .on_press(move |s: &mut App| {
                    s.pages.projects.add_integration.selected_package = Some(pkg.clone());
                    s.pages.projects.add_integration.version.replace_text_recorded(&default_ver);
                })
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(text(item.name).font(k.ty.ui_medium).color(k.c.text_base).truncate())
                        .child(text(item.package).font(k.ty.mono).color(k.c.text_muted).truncate()),
                )
                .child(text(item.versions.first().copied().unwrap_or_default()).font(k.ty.mono).color(if picked {
                    k.c.text_accent
                } else {
                    k.c.text_muted
                }));
            list.child(row_el)
        });
        el().w_full()
            .h(220.0)
            .radius(k.radius.md)
            .border(1.0, k.c.border_weak)
            .fill(k.c.layer_01)
            .clip_rounded(k.radius.md)
            .child(widgets::scroll(k, "integrations-list", rows))
    };

    let mut version_box = col().w_full().gap(6.0);
    if let Some(group) = selected_group
        && group.versions.len() > 1
    {
        let pills = group.versions.iter().fold(row().gap(6.0).flex_wrap(), |r, &ver| {
            let active = dialog.version.text.trim() == ver;
            let ver_owned = ver.to_owned();
            r.child(
                Button::new(ver)
                    .variant(if active { ButtonVariant::Contrast } else { ButtonVariant::Neutral })
                    .control_size(ControlSize::Small)
                    .on_press(move |s: &mut App| {
                        s.pages.projects.add_integration.version.replace_text_recorded(&ver_owned);
                    })
                    .build(k)
                    .key(format!("ver-{ver}")),
            )
        });
        version_box = version_box.child(pills);
    }
    version_box = version_box.child(
        Field::new()
            .label("Version")
            .control(
                TextInput::new(&dialog.version)
                    .label("Version")
                    .placeholder("13.6.0")
                    .width(None)
                    .on_edit(|s: &mut App| &mut s.pages.projects.add_integration.version)
                    .on_submit(|s: &mut App, _| submit_integration(s))
                    .build(k),
            )
            .suffix(match &dialog.selected_package {
                Some(pkg) => format!("Will add {pkg} to {host_name}."),
                None => "Choose an integration above.".to_owned(),
            })
            .build(k),
    );

    let can_add = dialog.selected_package.is_some() && !dialog.version.text.trim().is_empty();
    let body = col().w_full().px(16.0).pt(4.0).pb(4.0).gap(12.0).child(search).child(list_body).child(version_box);
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.projects.integration_open = false)
        .build(k)
        .key("integration-cancel");
    let add = Button::new("Add integration")
        .variant(ButtonVariant::Contrast)
        .disabled(!can_add)
        .on_press(|s: &mut App| submit_integration(s))
        .build(k)
        .key("integration-submit");

    Dialog::new("add-integration", format!("Add integration to {host_name}"))
        .description("Search Aspire hosting packages and choose the version to install.")
        .width(500.0)
        .fit()
        .open(true)
        .on_close(|s: &mut App| s.pages.projects.integration_open = false)
        .body_scrollable(true)
        .child(body)
        .footer(row().w_full().gap(8.0).justify_end().child(cancel).child(add))
        .build(k, &mut ui.layer);
}

fn submit_integration(app: &mut App) {
    if !app.pages.projects.integration_open {
        return;
    }
    let Some(package) = app.pages.projects.add_integration.selected_package.clone() else { return };
    let version = app.pages.projects.add_integration.version.text.trim().to_owned();
    if version.is_empty() {
        return;
    }
    let path = app.pages.projects.add_integration.host_path.clone();
    let short = package.rsplit('.').next().unwrap_or(&package).to_owned();
    app.pages.projects.integration_open = false;
    app.start(format!("integration:{path}:{package}"), format!("Adding {short}"), |op| AspireCommand::AddIntegration {
        op,
        path,
        package,
        version,
    });
}

// Discovered AppHosts picker dialog

fn discover_dialog(app: &App, ui: &mut Ui) {
    let Some(dialog) = &app.pages.projects.discover else { return };
    let k = ui.k;
    let selected_count = dialog.chosen.iter().filter(|&&c| c).count();

    let items = dialog.paths.iter().enumerate().fold(col().w_full().gap(6.0).padding(6.0), |list, (i, path)| {
        let checked = dialog.chosen.get(i).copied().unwrap_or(false);
        let name = app_host_name(path);
        let already = app.aspire.app_hosts.iter().any(|h| h.path == *path);
        let check = Checkbox::new(checked)
            .label(name.clone())
            .hide_label()
            .on_toggle(move |s: &mut App| {
                if let Some(d) = s.pages.projects.discover.as_mut()
                    && let Some(slot) = d.chosen.get_mut(i)
                {
                    *slot = !*slot;
                }
            })
            .build(k)
            .key(format!("discover-check-{i}"));
        let row_el = row()
            .key(path.clone())
            .w_full()
            .px(10.0)
            .py(8.0)
            .gap(10.0)
            .items_start()
            .radius(k.radius.md)
            .fill(if checked { k.c.text_accent.alpha(0.12) } else { rune::Color::TRANSPARENT })
            .child(check)
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        row()
                            .gap(6.0)
                            .center_y()
                            .child(text(name).font(k.ty.ui_medium).color(k.c.text_base).truncate())
                            .child(if already { widgets::badge(k, "Already added") } else { el() }),
                    )
                    .child(text(path.clone()).font(k.ty.mono).color(k.c.text_muted).truncate()),
            );
        list.child(row_el)
    });

    let list_h = (dialog.paths.len() as f32 * 58.0 + 16.0).clamp(76.0, 248.0);
    let list_box = el()
        .w_full()
        .h(list_h)
        .radius(k.radius.md)
        .border(1.0, k.c.border_weak)
        .fill(k.c.layer_01)
        .clip_rounded(k.radius.md)
        .child(widgets::scroll(k, "discover-list", items));

    let body = col().w_full().px(16.0).pt(4.0).pb(4.0).gap(8.0).child(list_box);
    let cancel = Button::new("Cancel")
        .variant(ButtonVariant::Ghost)
        .on_press(|s: &mut App| s.pages.projects.discover = None)
        .build(k)
        .key("discover-cancel");
    let add_label = if selected_count <= 1 { "Add AppHost".to_owned() } else { format!("Add {selected_count} AppHosts") };
    let add = Button::new(add_label)
        .variant(ButtonVariant::Contrast)
        .disabled(selected_count == 0)
        .on_press(|s: &mut App| {
            let Some(dialog) = s.pages.projects.discover.take() else { return };
            let picked: Vec<String> = dialog.paths.into_iter().zip(dialog.chosen).filter(|(_, c)| *c).map(|(p, _)| p).collect();
            for path in &picked {
                s.settings.remember(path);
            }
            s.send(AspireCommand::SetKnown(s.settings.app_hosts.clone()));
            if let Some(first) = picked.first() {
                s.select_app_host(Some(first.clone()));
            }
        })
        .build(k)
        .key("discover-submit");

    Dialog::new("discover-apphosts", "Choose AppHosts")
        .description(format!("Found {} AppHosts in {}. Pick the ones to add.", dialog.paths.len(), dialog.folder))
        .width(540.0)
        .fit()
        .open(true)
        .on_close(|s: &mut App| s.pages.projects.discover = None)
        .body_scrollable(true)
        .child(body)
        .footer(row().w_full().gap(8.0).justify_end().child(cancel).child(add))
        .build(k, &mut ui.layer);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn groups_integrations_by_package_and_filters_by_name_or_package() {
        let items = vec![
            Integration { name: "Redis".into(), package: "Aspire.Hosting.Redis".into(), version: "13.6.0".into() },
            Integration { name: "Redis".into(), package: "Aspire.Hosting.Redis".into(), version: "13.5.2".into() },
            Integration { name: "PostgreSQL".into(), package: "Aspire.Hosting.PostgreSQL".into(), version: "13.6.0".into() },
        ];
        let all = group_integrations(&items, "");
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].versions, vec!["13.6.0", "13.5.2"]);

        let filtered = group_integrations(&items, "postgre");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].package, "Aspire.Hosting.PostgreSQL");
    }
}
