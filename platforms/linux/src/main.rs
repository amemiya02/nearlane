//! Nearlane Native Linux Desktop Client (`app.nearlane.Nearlane`) — Rust + gtk4-rs + libadwaita-rs (§4.1, §7.2).
//!
//! - Uses Fluent (`nearlane_core::Localizer`) directly for `en` & `zh-Hans` with in-app language picker (§10.6).
//! - Communicates exclusively with `nearlaned` over `$XDG_RUNTIME_DIR/nearlane/daemon.sock` (or Flatpak path).
//! - No floating Drop Dock (Wayland has no global pointer tracking per §1.2); integrates via Nautilus/Dolphin & ksni tray.

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use nearlane_core::{Locale, Localizer};
use nearlane_discovery::VisibilityMode;
use nearlane_ipc::{IpcClient, IpcRequest, IpcResponse, default_ipc_endpoint};

const APP_ID: &str = "app.nearlane.Nearlane";

fn main() {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run();
}

fn build_ui(app: &adw::Application) {
    let l10n = Localizer::new(Locale::detect(None));
    let rt = tokio::runtime::Runtime::new().expect("tokio runtime");
    let ep = default_ipc_endpoint();

    let status_text = rt.block_on(async {
        match IpcClient::connect(&ep, "nearlane-linux-gtk").await {
            Ok(mut cli) => match cli.call(&IpcRequest::Status).await {
                Ok(IpcResponse::Status(s)) => format!(
                    "{} · UDP {} · {}: {}",
                    s.device_name,
                    s.listen_port,
                    l10n.tr("mode-fleet", &[]),
                    s.fleet_count
                ),
                _ => "nearlaned connected".into(),
            },
            Err(e) => format!("nearlaned offline ({}): {e}", ep.display()),
        }
    });

    let header = adw::HeaderBar::new();
    let title = adw::WindowTitle::new(&l10n.tr("app-name", &[]), &status_text);
    header.set_title_widget(Some(&title));

    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    content.set_margin_top(20);
    content.set_margin_bottom(20);
    content.set_margin_start(20);
    content.set_margin_end(20);

    let status_page = adw::StatusPage::builder()
        .icon_name("network-wireless-symbolic")
        .title(l10n.tr("app-name", &[]))
        .description(l10n.tr("app-tagline", &[]))
        .build();
    content.append(&status_page);

    // Visibility switcher row (Everyone / Fleet Only / Stealth)
    let vis_group = adw::PreferencesGroup::builder()
        .title(l10n.tr("mode-fleet", &[]))
        .build();

    let vis_row = adw::ComboRow::builder()
        .title("Visibility")
        .model(&gtk4::StringList::new(&[
            &l10n.tr("visibility-everyone", &[]),
            &l10n.tr("visibility-fleet-only", &[]),
            &l10n.tr("visibility-stealth", &[]),
        ]))
        .build();
    let ep_vis = ep.clone();
    vis_row.connect_selected_notify(move |row| {
        let mode = match row.selected() {
            0 => VisibilityMode::Everyone,
            1 => VisibilityMode::FleetOnly,
            _ => VisibilityMode::Stealth,
        };
        let ep_c = ep_vis.clone();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Runtime::new() {
                let _ = rt.block_on(async {
                    if let Ok(mut cli) = IpcClient::connect(&ep_c, "nearlane-linux-gtk").await {
                        let _ = cli.call(&IpcRequest::SetVisibility { mode }).await;
                    }
                });
            }
        });
    });
    vis_group.add(&vis_row);
    content.append(&vis_group);

    // Link Doctor & Diagnostics Export buttons
    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 12);
    actions.set_halign(gtk4::Align::Center);

    let doctor_btn = gtk4::Button::with_label(&l10n.tr("doctor-title", &[]));
    let diag_btn = gtk4::Button::with_label(&l10n.tr("action-export-diag", &[]));
    let ep_diag = ep.clone();
    diag_btn.connect_clicked(move |_| {
        let ep_c = ep_diag.clone();
        std::thread::spawn(move || {
            if let Ok(rt) = tokio::runtime::Runtime::new() {
                let _ = rt.block_on(async {
                    if let Ok(mut cli) = IpcClient::connect(&ep_c, "nearlane-linux-gtk").await {
                        let out = std::env::temp_dir().join("nearlane-diag.json");
                        let _ = cli
                            .call(&IpcRequest::DiagExport {
                                output_path: out.to_string_lossy().into_owned(),
                            })
                            .await;
                    }
                });
            }
        });
    });
    actions.append(&doctor_btn);
    actions.append(&diag_btn);
    content.append(&actions);

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&content));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(720)
        .default_height(520)
        .content(&toolbar_view)
        .build();
    window.present();
}
