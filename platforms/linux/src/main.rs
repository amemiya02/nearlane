//! Nearlane Native Linux Desktop Client (`app.nearlane.Nearlane`) — Rust + gtk4-rs + libadwaita-rs (§4.1, §7.2).
//!
//! - Uses Fluent (`nearlane_core::Localizer`) directly for `en` & `zh-Hans` (§10.6).
//! - Communicates exclusively with `nearlaned` over `$XDG_RUNTIME_DIR/nearlane/daemon.sock` (or Flatpak path).
//! - Provides 4-category sending (Files / Folder / Text / Clipboard), staged selection queue,
//!   nearby mDNS peer list, received text/clipboard inbox with one-click copy, and manual update link.

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::time::Duration;

use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use nearlane_core::{Locale, Localizer, ReceivedTextItem};
use nearlane_discovery::{DiscoveredPeer, VisibilityMode};
use nearlane_ipc::{DaemonStatus, IpcClient, IpcRequest, IpcResponse, default_ipc_endpoint};

const APP_ID: &str = "app.nearlane.Nearlane";
const RELEASES_URL: &str = "https://github.com/amemiya02/nearlane/releases/latest";

#[derive(Debug, Clone)]
enum StagedKind {
    File(String),
    Folder(String),
    Text { body: String, is_clipboard: bool },
}

#[derive(Debug, Clone)]
struct StagedItem {
    id: u64,
    label: String,
    badge: String,
    kind: StagedKind,
}

enum UiUpdate {
    Snapshot {
        status: Option<DaemonStatus>,
        peers: Vec<DiscoveredPeer>,
        texts: Vec<ReceivedTextItem>,
        error: Option<String>,
    },
    Banner(String),
    SendFinished {
        ok: bool,
        message: String,
        sent_ids: Vec<u64>,
    },
}

fn tr(locale: Locale, en: &'static str, zh: &'static str) -> &'static str {
    match locale {
        Locale::ZhHans => zh,
        Locale::En => en,
    }
}

fn format_bytes(bytes: u64) -> String {
    let f = bytes as f64;
    if f >= 1024.0 * 1024.0 * 1024.0 {
        format!("{:.2} GiB", f / (1024.0 * 1024.0 * 1024.0))
    } else if f >= 1024.0 * 1024.0 {
        format!("{:.2} MiB", f / (1024.0 * 1024.0))
    } else if f >= 1024.0 {
        format!("{:.1} KiB", f / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn make_category_tile(icon_name: &str, label_text: &str) -> gtk4::Button {
    let inner = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    inner.set_halign(gtk4::Align::Center);
    inner.set_valign(gtk4::Align::Center);
    inner.set_margin_top(12);
    inner.set_margin_bottom(12);
    inner.set_margin_start(8);
    inner.set_margin_end(8);

    let icon = gtk4::Image::from_icon_name(icon_name);
    icon.set_pixel_size(24);
    let label = gtk4::Label::new(Some(label_text));
    label.add_css_class("heading");

    inner.append(&icon);
    inner.append(&label);

    let btn = gtk4::Button::new();
    btn.set_child(Some(&inner));
    btn.add_css_class("card");
    btn
}

fn trigger_refresh(ep: PathBuf, tx: mpsc::Sender<UiUpdate>) {
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Runtime::new() else {
            return;
        };
        let update = rt.block_on(async {
            match IpcClient::connect(&ep, "nearlane-linux-gtk").await {
                Ok(mut cli) => {
                    let status = match cli.call(&IpcRequest::Status).await {
                        Ok(IpcResponse::Status(s)) => Some(s),
                        _ => None,
                    };
                    let peers = match cli.call(&IpcRequest::ListPeers).await {
                        Ok(IpcResponse::Peers(p)) => p,
                        _ => Vec::new(),
                    };
                    let texts = match cli.call(&IpcRequest::RecentTexts).await {
                        Ok(IpcResponse::RecentTexts(t)) => t,
                        _ => Vec::new(),
                    };
                    UiUpdate::Snapshot {
                        status,
                        peers,
                        texts,
                        error: None,
                    }
                }
                Err(e) => UiUpdate::Snapshot {
                    status: None,
                    peers: Vec::new(),
                    texts: Vec::new(),
                    error: Some(format!("nearlaned offline ({}): {e}", ep.display())),
                },
            }
        });
        let _ = tx.send(update);
    });
}

fn send_staged_async(
    ep: PathBuf,
    target_addr: String,
    fleet_spki_hex: Option<String>,
    items: Vec<StagedItem>,
    locale: Locale,
    tx: mpsc::Sender<UiUpdate>,
) {
    if target_addr.trim().is_empty() || items.is_empty() {
        return;
    }
    let sent_ids: Vec<u64> = items.iter().map(|i| i.id).collect();
    std::thread::spawn(move || {
        let Ok(rt) = tokio::runtime::Runtime::new() else {
            return;
        };
        let res = rt.block_on(async {
            let mut cli = IpcClient::connect(&ep, "nearlane-linux-gtk")
                .await
                .map_err(|e| e.to_string())?;

            let mut file_paths = Vec::new();
            let mut text_items = Vec::new();
            for item in &items {
                match &item.kind {
                    StagedKind::File(p) | StagedKind::Folder(p) => file_paths.push(p.clone()),
                    StagedKind::Text { body, is_clipboard } => {
                        text_items.push((body.clone(), *is_clipboard));
                    }
                }
            }

            let mut committed = 0u64;
            let mut bytes_sent = 0u64;

            if !file_paths.is_empty() {
                let resp = cli
                    .call(&IpcRequest::SendFiles {
                        target_addr: target_addr.clone(),
                        fleet_spki_hex: fleet_spki_hex.clone(),
                        paths: file_paths,
                        follow_symlinks: false,
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                match resp {
                    IpcResponse::SendOutcome(out) => {
                        committed += out.committed_entries;
                        bytes_sent += out.bytes_sent;
                    }
                    IpcResponse::Error { message, .. } => return Err(message),
                    _ => {}
                }
            }

            for (body, is_clipboard) in text_items {
                let resp = cli
                    .call(&IpcRequest::SendText {
                        target_addr: target_addr.clone(),
                        fleet_spki_hex: fleet_spki_hex.clone(),
                        text: body,
                        is_clipboard,
                    })
                    .await
                    .map_err(|e| e.to_string())?;
                match resp {
                    IpcResponse::SendOutcome(out) => {
                        committed += 1;
                        bytes_sent += out.bytes_sent;
                    }
                    IpcResponse::Error { message, .. } => return Err(message),
                    _ => {}
                }
            }

            Ok((committed, bytes_sent))
        });

        match res {
            Ok((committed, bytes_sent)) => {
                let msg = match locale {
                    Locale::ZhHans => format!(
                        "发送完成：{committed} 项（{}）→ {target_addr}",
                        format_bytes(bytes_sent)
                    ),
                    Locale::En => format!(
                        "Sent {committed} item(s) ({}) to {target_addr}",
                        format_bytes(bytes_sent)
                    ),
                };
                let _ = tx.send(UiUpdate::SendFinished {
                    ok: true,
                    message: msg,
                    sent_ids,
                });
            }
            Err(err) => {
                let _ = tx.send(UiUpdate::SendFinished {
                    ok: false,
                    message: err,
                    sent_ids: Vec::new(),
                });
            }
        }
    });
}

fn main() {
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_activate(build_ui);
    app.run();
}

fn build_ui(app: &adw::Application) {
    let locale = Locale::detect(None);
    let l10n = Localizer::new(locale);
    let ep = default_ipc_endpoint();
    let (tx, rx) = mpsc::channel::<UiUpdate>();

    let staged: Rc<RefCell<Vec<StagedItem>>> = Rc::new(RefCell::new(Vec::new()));
    let next_id: Rc<RefCell<u64>> = Rc::new(RefCell::new(1));
    let peers_state: Rc<RefCell<Vec<DiscoveredPeer>>> = Rc::new(RefCell::new(Vec::new()));

    let header = adw::HeaderBar::new();
    let title = adw::WindowTitle::new(
        &l10n.tr("app-name", &[]),
        tr(locale, "Connecting to nearlaned…", "正在连接 nearlaned…"),
    );
    header.set_title_widget(Some(&title));

    let refresh_btn = gtk4::Button::from_icon_name("view-refresh-symbolic");
    refresh_btn.set_tooltip_text(Some(tr(locale, "Refresh", "刷新")));
    header.pack_end(&refresh_btn);

    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vexpand(true)
        .build();

    let clamp = adw::Clamp::builder().maximum_size(780).build();
    let content = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    content.set_margin_top(18);
    content.set_margin_bottom(24);
    content.set_margin_start(18);
    content.set_margin_end(18);

    // Feedback banner
    let banner_label = gtk4::Label::new(None);
    banner_label.set_wrap(true);
    banner_label.set_xalign(0.0);
    banner_label.set_visible(false);
    banner_label.add_css_class("caption");
    content.append(&banner_label);

    // 1. Received Text & Clipboard Inbox
    let inbox_frame = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    inbox_frame.set_visible(false);
    let inbox_heading = gtk4::Label::new(Some(tr(
        locale,
        "Received Text & Clipboard",
        "收到的文本与剪贴板",
    )));
    inbox_heading.set_xalign(0.0);
    inbox_heading.add_css_class("heading");
    let inbox_list = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    inbox_frame.append(&inbox_heading);
    inbox_frame.append(&inbox_list);
    content.append(&inbox_frame);

    // 2. 4-Category Send Tiles (Files / Folder / Text / Clipboard)
    let send_heading = gtk4::Label::new(Some(tr(
        locale,
        "Select Content to Send",
        "选择要发送的内容",
    )));
    send_heading.set_xalign(0.0);
    send_heading.add_css_class("heading");
    content.append(&send_heading);

    let tiles_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    tiles_row.set_homogeneous(true);
    let file_tile = make_category_tile("document-new-symbolic", tr(locale, "Files", "文件"));
    let folder_tile = make_category_tile("folder-symbolic", tr(locale, "Folder", "文件夹"));
    let text_tile = make_category_tile("format-justify-left-symbolic", tr(locale, "Text", "文本"));
    let clip_tile = make_category_tile("edit-paste-symbolic", tr(locale, "Clipboard", "剪贴板"));
    tiles_row.append(&file_tile);
    tiles_row.append(&folder_tile);
    tiles_row.append(&text_tile);
    tiles_row.append(&clip_tile);
    content.append(&tiles_row);

    // Staged Selection Queue
    let staged_section = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    staged_section.set_visible(false);
    let staged_header_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let staged_title = gtk4::Label::new(Some(tr(locale, "Selection", "待发送队列")));
    staged_title.set_xalign(0.0);
    staged_title.set_hexpand(true);
    staged_title.add_css_class("heading");
    let clear_staged_btn = gtk4::Button::with_label(tr(locale, "Clear", "清空"));
    clear_staged_btn.add_css_class("flat");
    staged_header_row.append(&staged_title);
    staged_header_row.append(&clear_staged_btn);
    let staged_list = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
    staged_section.append(&staged_header_row);
    staged_section.append(&staged_list);
    content.append(&staged_section);

    // Direct Target IP:Port Row
    let target_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let target_entry = gtk4::Entry::builder()
        .placeholder_text(tr(
            locale,
            "Target IP:Port (e.g. 192.168.40.214:53318) or click a peer below",
            "输入目标 IP:端口（如 192.168.40.214:53318）或点选下方设备",
        ))
        .hexpand(true)
        .build();
    let send_target_btn = gtk4::Button::with_label(tr(locale, "Send Queue", "发送队列"));
    send_target_btn.add_css_class("suggested-action");
    target_row.append(&target_entry);
    target_row.append(&send_target_btn);
    content.append(&target_row);

    // 3. Nearby Discovered Devices
    let peers_heading = gtk4::Label::new(Some(tr(
        locale,
        "Nearby Devices (LAN mDNS)",
        "附近发现的设备（局域网 mDNS）",
    )));
    peers_heading.set_xalign(0.0);
    peers_heading.add_css_class("heading");
    let peers_list = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    content.append(&peers_heading);
    content.append(&peers_list);

    // 4. Visibility switcher row (Everyone / Fleet Only / Stealth)
    let vis_group = adw::PreferencesGroup::builder()
        .title(l10n.tr("mode-fleet", &[]))
        .build();

    let vis_row = adw::ComboRow::builder()
        .title(tr(locale, "Visibility", "发现可见性"))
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

    // 5. Actions: Link Doctor, Diagnostics Export, Manual Update Check
    let actions = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    actions.set_halign(gtk4::Align::Center);
    let diag_btn = gtk4::Button::with_label(&l10n.tr("action-export-diag", &[]));
    let update_btn = gtk4::Button::with_label(&l10n.tr("action-check-updates", &[]));
    actions.append(&diag_btn);
    actions.append(&update_btn);
    content.append(&actions);

    clamp.set_child(Some(&content));
    scrolled.set_child(Some(&clamp));

    let toolbar_view = adw::ToolbarView::new();
    toolbar_view.add_top_bar(&header);
    toolbar_view.set_content(Some(&scrolled));

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .default_width(780)
        .default_height(640)
        .content(&toolbar_view)
        .build();

    // Helper: rebuild staged queue list UI
    let rebuild_staged: Rc<dyn Fn()> = {
        let staged = Rc::clone(&staged);
        let staged_section = staged_section.clone();
        let staged_title = staged_title.clone();
        let staged_list = staged_list.clone();
        Rc::new(move || {
            while let Some(child) = staged_list.first_child() {
                staged_list.remove(&child);
            }
            let items = staged.borrow().clone();
            staged_section.set_visible(!items.is_empty());
            staged_title.set_text(&match locale {
                Locale::ZhHans => format!("待发送队列（{} 项）", items.len()),
                Locale::En => format!("Selection ({})", items.len()),
            });
            for item in items {
                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
                row.set_margin_top(6);
                row.set_margin_bottom(6);
                row.set_margin_start(10);
                row.set_margin_end(10);
                row.add_css_class("card");

                let lbl = gtk4::Label::new(Some(&format!("[{}] {}", item.badge, item.label)));
                lbl.set_xalign(0.0);
                lbl.set_hexpand(true);
                lbl.set_ellipsize(gtk4::pango::EllipsizeMode::End);

                let rm_btn = gtk4::Button::from_icon_name("window-close-symbolic");
                rm_btn.add_css_class("flat");
                let staged_rm = Rc::clone(&staged);
                let staged_sec_rm = staged_section.clone();
                let staged_list_rm = staged_list.clone();
                let staged_title_rm = staged_title.clone();
                let row_ref = row.clone();
                let item_id = item.id;
                rm_btn.connect_clicked(move |_| {
                    staged_rm.borrow_mut().retain(|x| x.id != item_id);
                    staged_list_rm.remove(&row_ref);
                    let remaining = staged_rm.borrow().len();
                    staged_sec_rm.set_visible(remaining > 0);
                    staged_title_rm.set_text(&match locale {
                        Locale::ZhHans => format!("待发送队列（{remaining} 项）"),
                        Locale::En => format!("Selection ({remaining})"),
                    });
                });

                row.append(&lbl);
                row.append(&rm_btn);
                staged_list.append(&row);
            }
        })
    };

    // Helper: add staged item
    let push_staged: Rc<dyn Fn(String, String, StagedKind)> = {
        let staged = Rc::clone(&staged);
        let next_id = Rc::clone(&next_id);
        let rebuild = Rc::clone(&rebuild_staged);
        Rc::new(move |label, badge, kind| {
            let id = {
                let mut g = next_id.borrow_mut();
                let v = *g;
                *g += 1;
                v
            };
            staged.borrow_mut().push(StagedItem {
                id,
                label,
                badge,
                kind,
            });
            rebuild();
        })
    };

    // Clear staged button
    {
        let staged = Rc::clone(&staged);
        let rebuild = Rc::clone(&rebuild_staged);
        clear_staged_btn.connect_clicked(move |_| {
            staged.borrow_mut().clear();
            rebuild();
        });
    }

    // Tile 1: Files (multi-select)
    {
        let win = window.clone();
        let push = Rc::clone(&push_staged);
        let banner = banner_label.clone();
        file_tile.connect_clicked(move |_| {
            let dialog = gtk4::FileDialog::builder()
                .title(tr(locale, "Choose Files", "选择文件"))
                .build();
            let push_c = Rc::clone(&push);
            let banner_c = banner.clone();
            dialog.open_multiple(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(list) = res {
                    let mut count = 0usize;
                    for i in 0..list.n_items() {
                        if let Some(obj) = list.item(i) {
                            if let Ok(file) = obj.downcast::<gtk4::gio::File>() {
                                if let Some(path) = file.path() {
                                    let name = path
                                        .file_name()
                                        .map(|n| n.to_string_lossy().into_owned())
                                        .unwrap_or_else(|| path.to_string_lossy().into_owned());
                                    push_c(
                                        name,
                                        tr(locale, "File", "文件").to_string(),
                                        StagedKind::File(path.to_string_lossy().into_owned()),
                                    );
                                    count += 1;
                                }
                            }
                        }
                    }
                    if count > 0 {
                        banner_c.set_text(&match locale {
                            Locale::ZhHans => format!("已添加 {count} 个文件到待发送队列。"),
                            Locale::En => format!("Added {count} file(s) to send queue."),
                        });
                        banner_c.set_visible(true);
                    }
                }
            });
        });
    }

    // Tile 2: Folder
    {
        let win = window.clone();
        let push = Rc::clone(&push_staged);
        let banner = banner_label.clone();
        folder_tile.connect_clicked(move |_| {
            let dialog = gtk4::FileDialog::builder()
                .title(tr(locale, "Choose Folder", "选择文件夹"))
                .build();
            let push_c = Rc::clone(&push);
            let banner_c = banner.clone();
            dialog.select_folder(Some(&win), gtk4::gio::Cancellable::NONE, move |res| {
                if let Ok(file) = res {
                    if let Some(path) = file.path() {
                        let name = path
                            .file_name()
                            .map(|n| n.to_string_lossy().into_owned())
                            .unwrap_or_else(|| path.to_string_lossy().into_owned());
                        push_c(
                            name.clone(),
                            tr(locale, "Folder", "文件夹").to_string(),
                            StagedKind::Folder(path.to_string_lossy().into_owned()),
                        );
                        banner_c.set_text(&match locale {
                            Locale::ZhHans => format!("已添加文件夹「{name}」到待发送队列。"),
                            Locale::En => format!("Added folder \"{name}\" to send queue."),
                        });
                        banner_c.set_visible(true);
                    }
                }
            });
        });
    }

    // Tile 3: Text composer dialog
    {
        let win = window.clone();
        let push = Rc::clone(&push_staged);
        let banner = banner_label.clone();
        text_tile.connect_clicked(move |_| {
            let dlg = gtk4::Window::builder()
                .transient_for(&win)
                .modal(true)
                .title(tr(locale, "Send Text", "发送文本"))
                .default_width(460)
                .default_height(280)
                .build();

            let vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
            vbox.set_margin_top(16);
            vbox.set_margin_bottom(16);
            vbox.set_margin_start(16);
            vbox.set_margin_end(16);

            let tv = gtk4::TextView::new();
            tv.set_wrap_mode(gtk4::WrapMode::WordChar);
            let sw = gtk4::ScrolledWindow::builder()
                .vexpand(true)
                .child(&tv)
                .build();
            sw.add_css_class("card");
            vbox.append(&sw);

            let btn_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
            btn_row.set_halign(gtk4::Align::End);
            let cancel_btn = gtk4::Button::with_label(tr(locale, "Cancel", "取消"));
            let add_btn = gtk4::Button::with_label(tr(locale, "Add to Queue", "加入待发送队列"));
            add_btn.add_css_class("suggested-action");
            btn_row.append(&cancel_btn);
            btn_row.append(&add_btn);
            vbox.append(&btn_row);

            let dlg_c = dlg.clone();
            cancel_btn.connect_clicked(move |_| dlg_c.close());

            let dlg_a = dlg.clone();
            let push_c = Rc::clone(&push);
            let banner_c = banner.clone();
            add_btn.connect_clicked(move |_| {
                let buf = tv.buffer();
                let raw = buf
                    .text(&buf.start_iter(), &buf.end_iter(), false)
                    .to_string();
                let trimmed = raw.trim().to_string();
                if !trimmed.is_empty() {
                    let preview: String = trimmed
                        .replace('\n', " ")
                        .chars()
                        .take(44)
                        .collect();
                    push_c(
                        preview,
                        tr(locale, "Text", "文本").to_string(),
                        StagedKind::Text {
                            body: trimmed,
                            is_clipboard: false,
                        },
                    );
                    banner_c.set_text(tr(
                        locale,
                        "Text added to send queue.",
                        "文本已加入待发送队列。",
                    ));
                    banner_c.set_visible(true);
                }
                dlg_a.close();
            });

            dlg.set_child(Some(&vbox));
            dlg.present();
        });
    }

    // Tile 4: Clipboard reader
    {
        let push = Rc::clone(&push_staged);
        let banner = banner_label.clone();
        clip_tile.connect_clicked(move |_| {
            let Some(display) = gtk4::gdk::Display::default() else {
                return;
            };
            let push_c = Rc::clone(&push);
            let banner_c = banner.clone();
            display
                .clipboard()
                .read_text_async(gtk4::gio::Cancellable::NONE, move |res| match res {
                    Ok(Some(text)) if !text.trim().is_empty() => {
                        let body = text.trim().to_string();
                        let preview: String = body.replace('\n', " ").chars().take(44).collect();
                        push_c(
                            preview,
                            tr(locale, "Clipboard", "剪贴板").to_string(),
                            StagedKind::Text {
                                body,
                                is_clipboard: true,
                            },
                        );
                        banner_c.set_text(tr(
                            locale,
                            "Clipboard text added to send queue.",
                            "已读取剪贴板文本并加入待发送队列。",
                        ));
                        banner_c.set_visible(true);
                    }
                    _ => {
                        banner_c.set_text(tr(
                            locale,
                            "Clipboard has no text content.",
                            "当前剪贴板中没有文本内容。",
                        ));
                        banner_c.set_visible(true);
                    }
                });
        });
    }

    // Send Queue button (manual IP:Port)
    {
        let ep_s = ep.clone();
        let tx_s = tx.clone();
        let staged_s = Rc::clone(&staged);
        let peers_s = Rc::clone(&peers_state);
        let entry_s = target_entry.clone();
        let banner_s = banner_label.clone();
        send_target_btn.connect_clicked(move |_| {
            let addr = entry_s.text().trim().to_string();
            let items = staged_s.borrow().clone();
            if addr.is_empty() || items.is_empty() {
                banner_s.set_text(tr(
                    locale,
                    "Stage content above and enter/select a target device first.",
                    "请先选择要发送的内容并输入或点选目标设备。",
                ));
                banner_s.set_visible(true);
                return;
            }
            let spki = peers_s
                .borrow()
                .iter()
                .find(|p| p.addresses.first().map(|a| a.to_string()).as_deref() == Some(addr.as_str()))
                .and_then(|p| p.known_spki_hash.map(|h| h.to_hex()));
            banner_s.set_text(tr(locale, "Sending…", "正在发送…"));
            banner_s.set_visible(true);
            send_staged_async(ep_s.clone(), addr, spki, items, locale, tx_s.clone());
        });
    }

    // Diagnostics Export
    {
        let ep_diag = ep.clone();
        let tx_diag = tx.clone();
        diag_btn.connect_clicked(move |_| {
            let ep_c = ep_diag.clone();
            let tx_c = tx_diag.clone();
            std::thread::spawn(move || {
                if let Ok(rt) = tokio::runtime::Runtime::new() {
                    let _ = rt.block_on(async {
                        if let Ok(mut cli) = IpcClient::connect(&ep_c, "nearlane-linux-gtk").await {
                            let out = std::env::temp_dir().join("nearlane-diag.json");
                            if cli
                                .call(&IpcRequest::DiagExport {
                                    output_path: out.to_string_lossy().into_owned(),
                                })
                                .await
                                .is_ok()
                            {
                                let _ = tx_c.send(UiUpdate::Banner(format!(
                                    "Diagnostics exported: {}",
                                    out.display()
                                )));
                            }
                        }
                    });
                }
            });
        });
    }

    // Check for Updates (manual user-triggered GitHub Releases link)
    {
        let win = window.clone();
        update_btn.connect_clicked(move |_| {
            gtk4::UriLauncher::new(RELEASES_URL).launch(
                Some(&win),
                gtk4::gio::Cancellable::NONE,
                |_| {},
            );
        });
    }

    // Refresh button
    {
        let ep_r = ep.clone();
        let tx_r = tx.clone();
        refresh_btn.connect_clicked(move |_| {
            trigger_refresh(ep_r.clone(), tx_r.clone());
        });
    }

    // Poll background updates on GTK main loop
    {
        let title = title.clone();
        let banner_label = banner_label.clone();
        let inbox_frame = inbox_frame.clone();
        let inbox_list = inbox_list.clone();
        let peers_list = peers_list.clone();
        let target_entry = target_entry.clone();
        let staged = Rc::clone(&staged);
        let rebuild_staged = Rc::clone(&rebuild_staged);
        let peers_state = Rc::clone(&peers_state);
        let ep_cb = ep.clone();
        let tx_cb = tx.clone();

        gtk4::glib::timeout_add_local(Duration::from_millis(120), move || {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    UiUpdate::Banner(text) => {
                        banner_label.set_text(&text);
                        banner_label.set_visible(true);
                    }
                    UiUpdate::SendFinished {
                        ok,
                        message,
                        sent_ids,
                    } => {
                        banner_label.set_text(&message);
                        banner_label.set_visible(true);
                        if ok && !sent_ids.is_empty() {
                            staged.borrow_mut().retain(|i| !sent_ids.contains(&i.id));
                            rebuild_staged();
                        }
                        trigger_refresh(ep_cb.clone(), tx_cb.clone());
                    }
                    UiUpdate::Snapshot {
                        status,
                        peers,
                        texts,
                        error,
                    } => {
                        if let Some(st) = status {
                            title.set_subtitle(&format!(
                                "{} · UDP {} · Fleet {}",
                                st.device_name, st.listen_port, st.fleet_count
                            ));
                        } else if let Some(err) = error {
                            title.set_subtitle(&err);
                        }

                        // Update Received Text Inbox
                        while let Some(child) = inbox_list.first_child() {
                            inbox_list.remove(&child);
                        }
                        inbox_frame.set_visible(!texts.is_empty());
                        for item in texts {
                            let card = gtk4::Box::new(gtk4::Orientation::Vertical, 6);
                            card.set_margin_top(6);
                            card.set_margin_bottom(6);
                            card.set_margin_start(10);
                            card.set_margin_end(10);
                            card.add_css_class("card");

                            let top = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
                            let tag = if item.kind == "clipboard" {
                                tr(locale, "Clipboard", "剪贴板")
                            } else {
                                tr(locale, "Text", "文本")
                            };
                            let who = gtk4::Label::new(Some(&format!("{} · [{}]", item.peer_name, tag)));
                            who.set_xalign(0.0);
                            who.set_hexpand(true);
                            who.add_css_class("heading");

                            let copy_btn = gtk4::Button::with_label(tr(locale, "Copy", "复制"));
                            copy_btn.add_css_class("suggested-action");
                            let copy_body = item.text.clone();
                            let banner_cp = banner_label.clone();
                            copy_btn.connect_clicked(move |_| {
                                if let Some(display) = gtk4::gdk::Display::default() {
                                    display.clipboard().set_text(&copy_body);
                                    banner_cp.set_text(tr(
                                        locale,
                                        "Copied received text to clipboard.",
                                        "已复制到系统剪贴板。",
                                    ));
                                    banner_cp.set_visible(true);
                                }
                            });

                            let dismiss_btn = gtk4::Button::from_icon_name("window-close-symbolic");
                            dismiss_btn.add_css_class("flat");
                            let tid = item.transfer_id_hex.clone();
                            let ep_d = ep_cb.clone();
                            let tx_d = tx_cb.clone();
                            dismiss_btn.connect_clicked(move |_| {
                                let ep_c = ep_d.clone();
                                let tx_c = tx_d.clone();
                                let tid_c = tid.clone();
                                std::thread::spawn(move || {
                                    if let Ok(rt) = tokio::runtime::Runtime::new() {
                                        let _ = rt.block_on(async {
                                            if let Ok(mut cli) =
                                                IpcClient::connect(&ep_c, "nearlane-linux-gtk").await
                                            {
                                                let _ = cli
                                                    .call(&IpcRequest::DismissText {
                                                        transfer_id_hex: tid_c,
                                                    })
                                                    .await;
                                            }
                                        });
                                    }
                                    trigger_refresh(ep_c, tx_c);
                                });
                            });

                            top.append(&who);
                            top.append(&copy_btn);
                            top.append(&dismiss_btn);

                            let body_lbl = gtk4::Label::new(Some(&item.text));
                            body_lbl.set_xalign(0.0);
                            body_lbl.set_wrap(true);
                            body_lbl.set_selectable(true);

                            card.append(&top);
                            card.append(&body_lbl);
                            inbox_list.append(&card);
                        }

                        // Update Peers List
                        *peers_state.borrow_mut() = peers.clone();
                        while let Some(child) = peers_list.first_child() {
                            peers_list.remove(&child);
                        }
                        if peers.is_empty() {
                            let empty = gtk4::Label::new(Some(tr(
                                locale,
                                "No nearby devices discovered yet. Ensure both devices are on the same LAN or enter IP:Port above.",
                                "暂未发现附近设备。请确认双方在同一局域网，或在上方直接输入对方 IP:端口。",
                            )));
                            empty.set_xalign(0.0);
                            empty.set_wrap(true);
                            empty.add_css_class("dim-label");
                            peers_list.append(&empty);
                        } else {
                            for peer in peers {
                                let Some(addr) = peer.addresses.first().map(|a| a.to_string()) else {
                                    continue;
                                };
                                let name = peer
                                    .device_name
                                    .clone()
                                    .unwrap_or_else(|| peer.instance_id.clone());
                                let spki = peer.known_spki_hash.map(|h| h.to_hex());

                                let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
                                row.set_margin_top(6);
                                row.set_margin_bottom(6);
                                row.set_margin_start(10);
                                row.set_margin_end(10);
                                row.add_css_class("card");

                                let info_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
                                info_box.set_hexpand(true);
                                let name_lbl = gtk4::Label::new(Some(&name));
                                name_lbl.set_xalign(0.0);
                                name_lbl.add_css_class("heading");
                                let addr_lbl = gtk4::Label::new(Some(&addr));
                                addr_lbl.set_xalign(0.0);
                                addr_lbl.add_css_class("caption");
                                addr_lbl.add_css_class("dim-label");
                                info_box.append(&name_lbl);
                                info_box.append(&addr_lbl);

                                let select_btn =
                                    gtk4::Button::with_label(tr(locale, "Select", "选为目标"));
                                let entry_sel = target_entry.clone();
                                let addr_sel = addr.clone();
                                select_btn.connect_clicked(move |_| {
                                    entry_sel.set_text(&addr_sel);
                                });

                                let send_btn =
                                    gtk4::Button::with_label(tr(locale, "Send", "发送"));
                                send_btn.add_css_class("suggested-action");
                                let ep_p = ep_cb.clone();
                                let tx_p = tx_cb.clone();
                                let staged_p = Rc::clone(&staged);
                                let entry_p = target_entry.clone();
                                let banner_p = banner_label.clone();
                                let addr_p = addr.clone();
                                send_btn.connect_clicked(move |_| {
                                    entry_p.set_text(&addr_p);
                                    let items = staged_p.borrow().clone();
                                    if items.is_empty() {
                                        banner_p.set_text(tr(
                                            locale,
                                            "Select files, folder, text, or clipboard above first.",
                                            "请先点击上方「文件 / 文件夹 / 文本 / 剪贴板」添加内容。",
                                        ));
                                        banner_p.set_visible(true);
                                    } else {
                                        banner_p.set_text(tr(locale, "Sending…", "正在发送…"));
                                        banner_p.set_visible(true);
                                        send_staged_async(
                                            ep_p.clone(),
                                            addr_p.clone(),
                                            spki.clone(),
                                            items,
                                            locale,
                                            tx_p.clone(),
                                        );
                                    }
                                });

                                row.append(&info_box);
                                row.append(&select_btn);
                                row.append(&send_btn);
                                peers_list.append(&row);
                            }
                        }
                    }
                }
            }
            gtk4::glib::ControlFlow::Continue
        });
    }

    // Periodic 3-second peer + received-text refresh
    {
        let ep_tick = ep.clone();
        let tx_tick = tx.clone();
        trigger_refresh(ep_tick.clone(), tx_tick.clone());
        gtk4::glib::timeout_add_local(Duration::from_secs(3), move || {
            trigger_refresh(ep_tick.clone(), tx_tick.clone());
            gtk4::glib::ControlFlow::Continue
        });
    }

    window.present();
}
