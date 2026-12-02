use std::{
    cell::RefCell,
    f64::consts::PI,
    rc::Rc,
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    time::{Duration, Instant},
};

use clipsync_proto::{
    compute_sas, derive_pairing_key, encrypt_aead, random_nonce, MasterKey, PairControl, PairingUri,
};
use futures_util::{SinkExt, StreamExt};
use gtk4::{
    gdk, gio, glib, prelude::*, Align, Application, ApplicationWindow, Box as GtkBox, Button,
    CssProvider, DrawingArea, Entry, Expander, HeaderBar, Image, Label, ListBox, Orientation,
    ScrolledWindow, Stack, Switch,
};
use qrcode::QrCode;
use tokio::sync::{mpsc, watch};
use tokio_tungstenite::{connect_async, tungstenite::Message};
use x25519_dalek::{EphemeralSecret, PublicKey};

use crate::{
    config::{save_master_key, AppPaths, LinuxConfig, ThemeMode},
    engine::{ConnectionState, DeviceStatusEntry, EngineCommand, EngineStatus, SyncEngine},
};

const APP_CSS: &str = r#"
window.theme-light {
    background-color: #F4F7FB;
    color: #0F172A;
}
window.theme-light headerbar {
    background-color: #FFFFFF;
    border-bottom: 1px solid #E2E8F0;
    color: #0F172A;
}
window.theme-light .pill-nav {
    background-color: #EEF2F7;
    border-radius: 10px;
    padding: 3px;
}
window.theme-light .pill-tab {
    background-image: none;
    background-color: transparent;
    color: #475569;
    border: none;
    border-radius: 8px;
    padding: 6px 14px;
    font-weight: 600;
    transition: all 160ms ease;
}
window.theme-light .pill-tab:hover {
    color: #0F172A;
    background-color: rgba(255, 255, 255, 0.6);
}
window.theme-light .pill-tab-active {
    background-image: none;
    background-color: #FFFFFF;
    color: #2563EB;
    box-shadow: 0 1px 3px rgba(15, 23, 42, 0.08);
}
window.theme-light .card {
    background-color: #FFFFFF;
    border: 1px solid #E2E8F0;
    border-radius: 14px;
    padding: 16px;
    box-shadow: 0 2px 8px rgba(15, 23, 42, 0.04);
}
window.theme-light .hero-card {
    background-color: #FFFFFF;
    border: 1px solid #DBEAFE;
    border-radius: 14px;
    padding: 16px;
    box-shadow: 0 4px 14px rgba(37, 99, 235, 0.07);
}
window.theme-light .qr-frame {
    background-color: #FFFFFF;
    border: 1px solid #E2E8F0;
    border-radius: 12px;
    padding: 12px;
}
window.theme-light .title-lg {
    font-size: 16px;
    font-weight: 700;
    color: #0F172A;
}
window.theme-light .muted {
    font-size: 12px;
    color: #475569;
}
window.theme-light .device-row {
    background-color: #F8FAFC;
    border: 1px solid #E2E8F0;
    border-radius: 10px;
    padding: 10px 12px;
}
window.theme-light .device-avatar {
    background-color: #DBEAFE;
    color: #1D4ED8;
    border-radius: 8px;
    padding: 6px 9px;
    font-weight: 700;
}

window.theme-dark {
    background-color: #0B1120;
    color: #F8FAFC;
}
window.theme-dark headerbar {
    background-color: #111827;
    border-bottom: 1px solid #1E293B;
    color: #F8FAFC;
}
window.theme-dark .pill-nav {
    background-color: #1E293B;
    border-radius: 10px;
    padding: 3px;
}
window.theme-dark .pill-tab {
    background-image: none;
    background-color: transparent;
    color: #94A3B8;
    border: none;
    border-radius: 8px;
    padding: 6px 14px;
    font-weight: 600;
    transition: all 160ms ease;
}
window.theme-dark .pill-tab:hover {
    color: #F8FAFC;
    background-color: rgba(255, 255, 255, 0.06);
}
window.theme-dark .pill-tab-active {
    background-image: none;
    background-color: #2563EB;
    color: #FFFFFF;
    box-shadow: 0 1px 4px rgba(0, 0, 0, 0.35);
}
window.theme-dark .card {
    background-color: #111827;
    border: 1px solid #1E293B;
    border-radius: 14px;
    padding: 16px;
}
window.theme-dark .hero-card {
    background-color: #111827;
    border: 1px solid #1D4ED8;
    border-radius: 14px;
    padding: 16px;
    box-shadow: 0 4px 18px rgba(37, 99, 235, 0.14);
}
window.theme-dark .qr-frame {
    background-color: #FFFFFF;
    border: 2px solid #334155;
    border-radius: 12px;
    padding: 12px;
}
window.theme-dark .title-lg {
    font-size: 16px;
    font-weight: 700;
    color: #F8FAFC;
}
window.theme-dark .muted {
    font-size: 12px;
    color: #94A3B8;
}
window.theme-dark .device-row {
    background-color: #1E293B;
    border: 1px solid #334155;
    border-radius: 10px;
    padding: 10px 12px;
}
window.theme-dark .device-avatar {
    background-color: #1E3A8A;
    color: #93C5FD;
    border-radius: 8px;
    padding: 6px 9px;
    font-weight: 700;
}

.badge-live {
    background-color: rgba(22, 163, 74, 0.14);
    color: #16A34A;
    border-radius: 999px;
    padding: 2px 10px;
    font-size: 11px;
    font-weight: 700;
}
.badge-off {
    background-color: rgba(100, 116, 139, 0.16);
    color: #64748B;
    border-radius: 999px;
    padding: 2px 10px;
    font-size: 11px;
    font-weight: 700;
}
.status-live {
    color: #16A34A;
    font-weight: 700;
}
.status-wait {
    color: #D97706;
    font-weight: 700;
}
.status-off {
    color: #64748B;
    font-weight: 700;
}
.code-highlight {
    font-size: 18px;
    font-weight: 700;
    color: #3B82F6;
}
button.primary-btn {
    background-image: none;
    background-color: #2563EB;
    color: #FFFFFF;
    border: 1px solid #2563EB;
    border-radius: 10px;
    padding: 9px 18px;
    font-weight: 600;
    transition: background-color 150ms ease;
}
button.primary-btn:hover {
    background-color: #1D4ED8;
}
button.primary-btn:disabled {
    background-color: #93C5FD;
    border-color: #93C5FD;
}
window.theme-light button.secondary-btn {
    background-image: none;
    background-color: #F1F5F9;
    color: #0F172A;
    border: 1px solid #CBD5E1;
    border-radius: 10px;
    padding: 9px 18px;
    font-weight: 600;
}
window.theme-light button.secondary-btn:hover {
    background-color: #E2E8F0;
}
window.theme-dark button.secondary-btn {
    background-image: none;
    background-color: #1E293B;
    color: #F8FAFC;
    border: 1px solid #334155;
    border-radius: 10px;
    padding: 9px 18px;
    font-weight: 600;
}
window.theme-dark button.secondary-btn:hover {
    background-color: #334155;
}
window.theme-light entry {
    background-image: none;
    background-color: #F8FAFC;
    color: #0F172A;
    border: 1px solid #CBD5E1;
    border-radius: 10px;
    padding: 8px 12px;
}
window.theme-dark entry {
    background-image: none;
    background-color: #0F172A;
    color: #F8FAFC;
    border: 1px solid #334155;
    border-radius: 10px;
    padding: 8px 12px;
}
list, list row {
    background-color: transparent;
    border: none;
}
"#;

#[derive(Clone, Default)]
enum RemotePairUiState {
    #[default]
    Idle,
    WaitingForPeer {
        code: String,
    },
    ConfirmSas {
        sas: String,
        peer_name: String,
    },
    Done(String),
    Error(String),
}

struct SharedPairFlow {
    state: RemotePairUiState,
    confirm_tx: Option<tokio::sync::oneshot::Sender<bool>>,
}

#[allow(clippy::too_many_arguments)]
pub fn launch_gtk_gui(
    engine: Arc<SyncEngine>,
    cmd_tx: mpsc::Sender<EngineCommand>,
    status_rx: watch::Receiver<EngineStatus>,
    runtime: tokio::runtime::Handle,
    pairing_uri: String,
    master_key: MasterKey,
    paths: AppPaths,
    show_window: Arc<AtomicBool>,
    quit_requested: Arc<AtomicBool>,
    start_minimized: bool,
    initial_tab: Option<String>,
) -> anyhow::Result<()> {
    let app = Application::builder()
        .application_id("io.clipsync.Desktop")
        .flags(gio::ApplicationFlags::NON_UNIQUE)
        .build();

    let pair_flow = Arc::new(Mutex::new(SharedPairFlow {
        state: RemotePairUiState::Idle,
        confirm_tx: None,
    }));

    app.connect_activate(move |app| {
        let provider = CssProvider::new();
        provider.load_from_data(APP_CSS);
        if let Some(display) = gdk::Display::default() {
            gtk4::style_context_add_provider_for_display(
                &display,
                &provider,
                gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION,
            );
        }

        let initial_cfg = engine.config_blocking();
        let current_theme = Rc::new(RefCell::new(initial_cfg.theme));
        let run_in_bg = Rc::new(RefCell::new(initial_cfg.run_in_background));

        let stack = Stack::builder()
            .transition_type(gtk4::StackTransitionType::Crossfade)
            .build();

        // Segmented Pill Nav (React Bits style)
        let pill_nav = GtkBox::new(Orientation::Horizontal, 4);
        pill_nav.add_css_class("pill-nav");
        let tab_sync_btn = Button::with_label("Sync");
        let tab_connect_btn = Button::with_label("Connect Phone");
        let tab_settings_btn = Button::with_label("Settings");
        for b in [&tab_sync_btn, &tab_connect_btn, &tab_settings_btn] {
            b.add_css_class("pill-tab");
            pill_nav.append(b);
        }

        let header = HeaderBar::builder()
            .title_widget(&pill_nav)
            .show_title_buttons(true)
            .build();

        // === TAB 1: SYNC (Responsive 1-col / 2-col) ===
        let sync_scroll = ScrolledWindow::new();
        let sync_page = make_responsive_root();
        let sync_left = GtkBox::new(Orientation::Vertical, 14);
        sync_left.set_hexpand(true);
        let sync_right = GtkBox::new(Orientation::Vertical, 14);
        sync_right.set_hexpand(true);
        sync_page.append(&sync_left);
        sync_page.append(&sync_right);

        let status_card = GtkBox::new(Orientation::Vertical, 10);
        status_card.add_css_class("hero-card");

        // Native Cairo Aurora + Pulse Beacon (VGPU-inspired hardware-composited visual)
        let beacon_state = Rc::new(RefCell::new(status_rx.borrow().state));
        let started_at = Instant::now();
        let hero_canvas = DrawingArea::new();
        hero_canvas.set_content_height(36);
        hero_canvas.set_hexpand(true);
        {
            let bs = Rc::clone(&beacon_state);
            hero_canvas.set_draw_func(move |_area, cr, width, height| {
                let w = width as f64;
                let h = height as f64;
                let t = started_at.elapsed().as_secs_f64();
                let st = *bs.borrow();

                let (r, g, b) = match st {
                    ConnectionState::ConnectedLan | ConnectionState::ConnectedRelay => {
                        (0.086, 0.639, 0.290)
                    }
                    ConnectionState::Connecting | ConnectionState::Reconnecting => {
                        (0.851, 0.467, 0.024)
                    }
                    ConnectionState::Disabled => (0.580, 0.639, 0.722),
                };

                // Subtle mesh gradient bar
                let grad = gtk4::cairo::LinearGradient::new(0.0, 0.0, w, h);
                grad.add_color_stop_rgba(0.0, r, g, b, 0.14);
                grad.add_color_stop_rgba(0.55, 0.145, 0.388, 0.922, 0.08);
                grad.add_color_stop_rgba(1.0, 0.145, 0.388, 0.922, 0.02);
                let _ = cr.set_source(&grad);
                rounded_rect(cr, 0.0, 0.0, w, h, 8.0);
                let _ = cr.fill();

                // Animated pulse halo
                let cx = 18.0;
                let cy = h / 2.0;
                if st != ConnectionState::Disabled {
                    let pulse = (t * 2.4).sin() * 0.5 + 0.5;
                    cr.set_source_rgba(r, g, b, 0.15 + 0.22 * (1.0 - pulse));
                    cr.arc(cx, cy, 6.0 + 5.5 * pulse, 0.0, 2.0 * PI);
                    let _ = cr.fill();
                }
                cr.set_source_rgba(r, g, b, 1.0);
                cr.arc(cx, cy, 5.0, 0.0, 2.0 * PI);
                let _ = cr.fill();

                let label_txt = match st {
                    ConnectionState::ConnectedLan => "LIVE ON WI-FI",
                    ConnectionState::ConnectedRelay => "LIVE OVER INTERNET",
                    ConnectionState::Connecting | ConnectionState::Reconnecting => "SEARCHING",
                    ConnectionState::Disabled => "PAUSED",
                };
                cr.set_source_rgba(r, g, b, 0.95);
                cr.select_font_face(
                    "Sans",
                    gtk4::cairo::FontSlant::Normal,
                    gtk4::cairo::FontWeight::Bold,
                );
                cr.set_font_size(11.0);
                cr.move_to(34.0, cy + 4.0);
                let _ = cr.show_text(label_txt);
            });
        }

        let status_top = GtkBox::new(Orientation::Horizontal, 12);
        let status_title = Label::new(Some("Looking for your phone..."));
        status_title.add_css_class("title-lg");
        status_title.set_halign(Align::Start);
        status_title.set_hexpand(true);

        let sync_switch = Switch::new();
        sync_switch.set_valign(Align::Center);
        sync_switch.set_active(status_rx.borrow().sync_enabled);

        status_top.append(&status_title);
        status_top.append(&sync_switch);

        let status_detail = Label::new(Some("Make sure ClipSync is turned on in the phone app."));
        status_detail.add_css_class("muted");
        status_detail.set_halign(Align::Start);
        status_detail.set_wrap(true);

        status_card.append(&hero_canvas);
        status_card.append(&status_top);
        status_card.append(&status_detail);
        let skew_warn_label = Label::new(None);
        skew_warn_label.add_css_class("status-err");
        skew_warn_label.set_halign(Align::Start);
        skew_warn_label.set_wrap(true);
        skew_warn_label.set_visible(false);
        status_card.append(&skew_warn_label);
        sync_left.append(&status_card);

        // Connected Devices card
        let devices_card = GtkBox::new(Orientation::Vertical, 8);
        devices_card.add_css_class("card");
        let dev_list_title = Label::new(Some("Connected devices"));
        dev_list_title.add_css_class("title-lg");
        dev_list_title.set_halign(Align::Start);
        let devices_list = ListBox::new();
        devices_list.set_selection_mode(gtk4::SelectionMode::None);
        devices_card.append(&dev_list_title);
        devices_card.append(&devices_list);
        sync_left.append(&devices_card);

        let push_card = GtkBox::new(Orientation::Vertical, 6);
        push_card.add_css_class("card");
        let push_btn = Button::with_label("Send my clipboard now");
        push_btn.add_css_class("primary-btn");
        let push_hint = Label::new(Some(
            "Sends whatever you last copied on this laptop to your phone.",
        ));
        push_hint.add_css_class("muted");
        push_hint.set_halign(Align::Start);
        push_hint.set_wrap(true);
        push_card.append(&push_btn);
        push_card.append(&push_hint);
        sync_left.append(&push_card);

        let activity_card = GtkBox::new(Orientation::Vertical, 8);
        activity_card.add_css_class("card");
        activity_card.set_vexpand(true);
        let act_title = Label::new(Some("Recent activity"));
        act_title.add_css_class("title-lg");
        act_title.set_halign(Align::Start);
        let activity_list = ListBox::new();
        activity_list.set_selection_mode(gtk4::SelectionMode::None);
        activity_card.append(&act_title);
        activity_card.append(&activity_list);
        sync_right.append(&activity_card);

        sync_scroll.set_child(Some(&sync_page));
        stack.add_named(&sync_scroll, Some("sync"));

        // === TAB 2: CONNECT PHONE ===
        let connect_scroll = ScrolledWindow::new();
        let connect_page = make_responsive_root();
        let connect_left = GtkBox::new(Orientation::Vertical, 14);
        connect_left.set_hexpand(true);
        let connect_right = GtkBox::new(Orientation::Vertical, 14);
        connect_right.set_hexpand(true);
        connect_page.append(&connect_left);
        connect_page.append(&connect_right);

        let qr_card = GtkBox::new(Orientation::Vertical, 8);
        qr_card.add_css_class("card");
        qr_card.set_vexpand(false);
        let qr_title = Label::new(Some("Scan with your phone"));
        qr_title.add_css_class("title-lg");
        qr_title.set_halign(Align::Start);
        let qr_hint = Label::new(Some(
            "Open ClipSync on your phone, tap Pair, and point the camera at this code.",
        ));
        qr_hint.add_css_class("muted");
        qr_hint.set_halign(Align::Start);
        qr_hint.set_wrap(true);

        let qr_box = GtkBox::new(Orientation::Vertical, 0);
        qr_box.add_css_class("qr-frame");
        qr_box.set_halign(Align::Center);
        qr_box.set_valign(Align::Center);
        qr_box.set_vexpand(false);
        if let Some(tex) = build_qr_texture(&pairing_uri) {
            let img = Image::from_paintable(Some(&tex));
            img.set_pixel_size(220);
            img.set_halign(Align::Center);
            img.set_valign(Align::Center);
            qr_box.append(&img);
        }
        let qr_warn = Label::new(Some(
            "This QR code contains your secret key. Do not share it or take a screenshot of it.",
        ));
        qr_warn.add_css_class("muted");
        qr_warn.set_halign(Align::Start);
        qr_warn.set_wrap(true);

        qr_card.append(&qr_title);
        qr_card.append(&qr_hint);
        qr_card.append(&qr_box);
        qr_card.append(&qr_warn);
        connect_left.append(&qr_card);

        let code_card = GtkBox::new(Orientation::Vertical, 8);
        code_card.add_css_class("card");
        let code_title = Label::new(Some("Or connect with a 6-letter code"));
        code_title.add_css_class("title-lg");
        code_title.set_halign(Align::Start);
        let code_status = Label::new(Some("Useful if your phone cannot scan the screen."));
        code_status.add_css_class("muted");
        code_status.set_halign(Align::Start);
        code_status.set_wrap(true);

        let code_btn_row = GtkBox::new(Orientation::Horizontal, 8);
        let get_code_btn = Button::with_label("Get a 6-letter code");
        get_code_btn.add_css_class("secondary-btn");
        let allow_btn = Button::with_label("Allow this phone");
        allow_btn.add_css_class("primary-btn");
        allow_btn.set_visible(false);
        let cancel_btn = Button::with_label("Cancel");
        cancel_btn.add_css_class("secondary-btn");
        cancel_btn.set_visible(false);
        code_btn_row.append(&get_code_btn);
        code_btn_row.append(&allow_btn);
        code_btn_row.append(&cancel_btn);

        code_card.append(&code_title);
        code_card.append(&code_status);
        code_card.append(&code_btn_row);
        connect_right.append(&code_card);

        let adv_box = GtkBox::new(Orientation::Vertical, 8);
        adv_box.set_margin_top(6);
        let copy_uri_btn = Button::with_label("Copy setup link");
        copy_uri_btn.add_css_class("secondary-btn");
        copy_uri_btn.set_halign(Align::Start);
        let import_entry = Entry::builder()
            .placeholder_text("Paste setup link from another device")
            .build();
        let import_btn = Button::with_label("Connect using link");
        import_btn.add_css_class("secondary-btn");
        import_btn.set_halign(Align::Start);
        let adv_msg = Label::new(None);
        adv_msg.add_css_class("muted");
        adv_msg.set_halign(Align::Start);
        adv_box.append(&copy_uri_btn);
        adv_box.append(&import_entry);
        adv_box.append(&import_btn);
        adv_box.append(&adv_msg);

        let expander = Expander::builder()
            .label("Advanced: Setup link")
            .child(&adv_box)
            .build();
        connect_right.append(&expander);

        connect_scroll.set_child(Some(&connect_page));
        stack.add_named(&connect_scroll, Some("connect"));

        // === TAB 3: SETTINGS ===
        let settings_scroll = ScrolledWindow::new();
        let settings_page = make_responsive_root();
        let settings_left = GtkBox::new(Orientation::Vertical, 14);
        settings_left.set_hexpand(true);
        let settings_right = GtkBox::new(Orientation::Vertical, 14);
        settings_right.set_hexpand(true);
        settings_page.append(&settings_left);
        settings_page.append(&settings_right);

        let behavior_card = GtkBox::new(Orientation::Vertical, 10);
        behavior_card.add_css_class("card");
        let beh_title = Label::new(Some("Startup & Background"));
        beh_title.add_css_class("title-lg");
        beh_title.set_halign(Align::Start);
        behavior_card.append(&beh_title);

        let (autostart_row, autostart_switch) =
            make_switch_row("Open at startup", initial_cfg.auto_start);
        let (bg_row, bg_switch) = make_switch_row(
            "Keep running in background when closed",
            initial_cfg.run_in_background,
        );
        let (notif_row, notif_switch) = make_switch_row(
            "Show notifications when clips arrive",
            initial_cfg.notifications_enabled,
        );
        let (send_text_row, send_text_switch) = make_switch_row(
            "Send copied text from this laptop",
            initial_cfg.send_text_enabled,
        );
        behavior_card.append(&autostart_row);
        behavior_card.append(&bg_row);
        behavior_card.append(&notif_row);
        behavior_card.append(&send_text_row);
        settings_left.append(&behavior_card);

        let theme_card = GtkBox::new(Orientation::Vertical, 8);
        theme_card.add_css_class("card");
        let theme_title = Label::new(Some("Appearance"));
        theme_title.add_css_class("title-lg");
        theme_title.set_halign(Align::Start);
        let theme_row = GtkBox::new(Orientation::Horizontal, 8);
        let theme_sys_btn = Button::with_label("System");
        let theme_light_btn = Button::with_label("Light");
        let theme_dark_btn = Button::with_label("Dark");
        theme_row.append(&theme_sys_btn);
        theme_row.append(&theme_light_btn);
        theme_row.append(&theme_dark_btn);
        theme_card.append(&theme_title);
        theme_card.append(&theme_row);
        settings_left.append(&theme_card);

        let relay_card = GtkBox::new(Orientation::Vertical, 8);
        relay_card.add_css_class("card");
        let relay_title = Label::new(Some("Internet sync server"));
        relay_title.add_css_class("title-lg");
        relay_title.set_halign(Align::Start);
        let relay_hint_text = if status_rx.borrow().relay_url.trim().is_empty() {
            "No relay configured. Same-network sync still works."
        } else {
            "Only needed if your phone and laptop are on different Wi-Fi networks."
        };
        let relay_hint = Label::new(Some(relay_hint_text));
        relay_hint.add_css_class("muted");
        relay_hint.set_halign(Align::Start);
        relay_hint.set_wrap(true);
        let relay_entry = Entry::new();
        relay_entry.set_text(&status_rx.borrow().relay_url);
        let save_relay_btn = Button::with_label("Save");
        save_relay_btn.add_css_class("primary-btn");
        save_relay_btn.set_halign(Align::Start);
        let settings_msg = Label::new(None);
        settings_msg.add_css_class("muted");
        settings_msg.set_halign(Align::Start);

        relay_card.append(&relay_title);
        relay_card.append(&relay_hint);
        relay_card.append(&relay_entry);
        relay_card.append(&save_relay_btn);
        relay_card.append(&settings_msg);
        settings_right.append(&relay_card);

        let device_card = GtkBox::new(Orientation::Vertical, 4);
        device_card.add_css_class("card");
        let dev_title = Label::new(Some("This laptop"));
        dev_title.add_css_class("title-lg");
        dev_title.set_halign(Align::Start);
        let dev_name = Label::new(Some(&format!("Name: {}", status_rx.borrow().device_name)));
        dev_name.add_css_class("muted");
        dev_name.set_halign(Align::Start);
        device_card.append(&dev_title);
        device_card.append(&dev_name);
        settings_right.append(&device_card);

        settings_scroll.set_child(Some(&settings_page));
        stack.add_named(&settings_scroll, Some("settings"));

        // Wire segmented pill tabs
        let start_tab_name = initial_tab.as_deref().unwrap_or("sync");
        select_pill_tab(
            &stack,
            start_tab_name,
            &tab_sync_btn,
            &tab_connect_btn,
            &tab_settings_btn,
        );
        for (btn, name) in [
            (&tab_sync_btn, "sync"),
            (&tab_connect_btn, "connect"),
            (&tab_settings_btn, "settings"),
        ] {
            let st = stack.clone();
            let b0 = tab_sync_btn.clone();
            let b1 = tab_connect_btn.clone();
            let b2 = tab_settings_btn.clone();
            btn.connect_clicked(move |_| {
                select_pill_tab(&st, name, &b0, &b1, &b2);
            });
        }

        let window = ApplicationWindow::builder()
            .application(app)
            .title("ClipSync")
            .icon_name("clipsync")
            .default_width(460)
            .default_height(640)
            .child(&stack)
            .build();
        window.set_titlebar(Some(&header));

        apply_theme_to_window(
            &window,
            *current_theme.borrow(),
            &theme_sys_btn,
            &theme_light_btn,
            &theme_dark_btn,
        );

        let suppress_switch = Rc::new(RefCell::new(false));
        {
            let cmd_tx = cmd_tx.clone();
            let suppress = Rc::clone(&suppress_switch);
            sync_switch.connect_state_set(move |_, active| {
                if !*suppress.borrow() {
                    let _ = cmd_tx.try_send(EngineCommand::SetEnabled(active));
                }
                glib::Propagation::Proceed
            });
        }

        {
            let cmd_tx = cmd_tx.clone();
            autostart_switch.connect_state_set(move |_, active| {
                let _ = cmd_tx.try_send(EngineCommand::SetAutoStart(active));
                glib::Propagation::Proceed
            });
        }

        {
            let cmd_tx = cmd_tx.clone();
            let bg_ref = Rc::clone(&run_in_bg);
            bg_switch.connect_state_set(move |_, active| {
                *bg_ref.borrow_mut() = active;
                let _ = cmd_tx.try_send(EngineCommand::SetRunInBackground(active));
                glib::Propagation::Proceed
            });
        }

        {
            let cmd_tx = cmd_tx.clone();
            notif_switch.connect_state_set(move |_, active| {
                let _ = cmd_tx.try_send(EngineCommand::SetNotifications(active));
                glib::Propagation::Proceed
            });
        }

        {
            let cmd_tx = cmd_tx.clone();
            send_text_switch.connect_state_set(move |_, active| {
                let _ = cmd_tx.try_send(EngineCommand::SetSendText(active));
                glib::Propagation::Proceed
            });
        }

        for (btn, mode) in [
            (&theme_sys_btn, ThemeMode::System),
            (&theme_light_btn, ThemeMode::Light),
            (&theme_dark_btn, ThemeMode::Dark),
        ] {
            let cmd_tx = cmd_tx.clone();
            let win = window.clone();
            let ct = Rc::clone(&current_theme);
            let b_sys = theme_sys_btn.clone();
            let b_light = theme_light_btn.clone();
            let b_dark = theme_dark_btn.clone();
            btn.connect_clicked(move |_| {
                *ct.borrow_mut() = mode;
                let _ = cmd_tx.try_send(EngineCommand::SetTheme(mode));
                apply_theme_to_window(&win, mode, &b_sys, &b_light, &b_dark);
            });
        }

        {
            let cmd_tx = cmd_tx.clone();
            push_btn.connect_clicked(move |_| {
                let _ = cmd_tx.try_send(EngineCommand::PushNow);
            });
        }

        {
            let rt = runtime.clone();
            let pf = Arc::clone(&pair_flow);
            let mk = master_key.clone();
            let st_rx = status_rx.clone();
            get_code_btn.connect_clicked(move |_| {
                let st = st_rx.borrow().clone();
                start_remote_pair(&rt, &pf, &mk, st.relay_url, st.device_name);
            });
        }

        {
            let pf = Arc::clone(&pair_flow);
            allow_btn.connect_clicked(move |_| {
                if let Some(tx) = pf.lock().unwrap().confirm_tx.take() {
                    let _ = tx.send(true);
                }
            });
        }

        {
            let pf = Arc::clone(&pair_flow);
            cancel_btn.connect_clicked(move |_| {
                if let Some(tx) = pf.lock().unwrap().confirm_tx.take() {
                    let _ = tx.send(false);
                }
            });
        }

        {
            let uri = pairing_uri.clone();
            let msg = adv_msg.clone();
            copy_uri_btn.connect_clicked(move |_| {
                if let Some(display) = gdk::Display::default() {
                    display.clipboard().set_text(&uri);
                    msg.set_text("Setup link copied.");
                }
            });
        }

        {
            let paths = paths.clone();
            let msg = adv_msg.clone();
            let entry = import_entry.clone();
            import_btn.connect_clicked(move |_| {
                let raw = entry.text();
                match PairingUri::from_uri(raw.trim()) {
                    Ok(parsed) => {
                        if let Ok(mut cfg) = LinuxConfig::load_or_create(&paths) {
                            cfg.relay_url = parsed.relay_url.clone();
                            let _ = cfg.save(&paths);
                        }
                        let _ = save_master_key(&paths, &parsed.master_key);
                        msg.set_text("Saved! Reopen ClipSync to use the new link.");
                    }
                    Err(e) => msg.set_text(&format!("That link is not valid: {e}")),
                }
            });
        }

        {
            let cmd_tx = cmd_tx.clone();
            let entry = relay_entry.clone();
            let msg = settings_msg.clone();
            save_relay_btn.connect_clicked(move |_| {
                let _ = cmd_tx.try_send(EngineCommand::SetRelayUrl(entry.text().to_string()));
                msg.set_text("Settings saved.");
            });
        }

        // Periodic UI refresh + pulse animation + tray show/quit handling
        let last_logs: Rc<RefCell<Option<Vec<String>>>> = Rc::new(RefCell::new(None));
        let last_devs: Rc<RefCell<Option<Vec<DeviceStatusEntry>>>> = Rc::new(RefCell::new(None));
        {
            let st_rx = status_rx.clone();
            let eng = Arc::clone(&engine);
            let pf = Arc::clone(&pair_flow);
            let suppress = Rc::clone(&suppress_switch);
            let sync_switch = sync_switch.clone();
            let push_btn = push_btn.clone();
            let status_title = status_title.clone();
            let status_detail = status_detail.clone();
            let devices_list = devices_list.clone();
            let activity_list = activity_list.clone();
            let cmd_tx_dev = cmd_tx.clone();
            let get_code_btn = get_code_btn.clone();
            let allow_btn = allow_btn.clone();
            let cancel_btn = cancel_btn.clone();
            let code_status = code_status.clone();
            let show_win_flag = Arc::clone(&show_window);
            let quit_flag = Arc::clone(&quit_requested);
            let win = window.clone();
            let app_ref = app.clone();
            let bs = Rc::clone(&beacon_state);
            let hero_canvas = hero_canvas.clone();
            let sync_root = sync_page.clone();
            let connect_root = connect_page.clone();
            let settings_root = settings_page.clone();

            glib::timeout_add_local(Duration::from_millis(80), move || {
                let wide = win.width() >= 760;
                let target_orient = if wide {
                    Orientation::Horizontal
                } else {
                    Orientation::Vertical
                };
                for root in [&sync_root, &connect_root, &settings_root] {
                    if root.orientation() != target_orient {
                        root.set_orientation(target_orient);
                    }
                    root.set_homogeneous(wide);
                }
                if quit_flag.load(Ordering::Relaxed) {
                    app_ref.quit();
                    return glib::ControlFlow::Break;
                }
                if show_win_flag.swap(false, Ordering::Relaxed) {
                    win.set_visible(true);
                    win.present();
                }

                let st = st_rx.borrow().clone();
                *bs.borrow_mut() = st.state;
                hero_canvas.queue_draw();

                if sync_switch.is_active() != st.sync_enabled {
                    *suppress.borrow_mut() = true;
                    sync_switch.set_active(st.sync_enabled);
                    *suppress.borrow_mut() = false;
                }
                push_btn.set_sensitive(st.sync_enabled);

                status_title.remove_css_class("status-live");
                status_title.remove_css_class("status-wait");
                status_title.remove_css_class("status-off");

                match st.state {
                    ConnectionState::ConnectedLan => {
                        status_title.set_text("Connected on your Wi-Fi");
                        status_title.add_css_class("status-live");
                        status_detail
                            .set_text("Copied text and images sync directly between your devices.");
                    }
                    ConnectionState::ConnectedRelay => {
                        status_title.set_text("Connected over internet");
                        status_title.add_css_class("status-live");
                        status_detail.set_text("Encrypted sync is active across networks.");
                    }
                    ConnectionState::Connecting | ConnectionState::Reconnecting => {
                        status_title.set_text("Looking for your phone...");
                        status_title.add_css_class("status-wait");
                        status_detail.set_text("Make sure ClipSync is turned on in the phone app.");
                    }
                    ConnectionState::Disabled => {
                        status_title.set_text("Sync is paused");
                        status_title.add_css_class("status-off");
                        status_detail.set_text("Nothing is being sent or received.");
                    }
                }
                if let Some(warn) = eng.clock_skew_warning() {
                    skew_warn_label.set_text(&warn);
                    skew_warn_label.set_visible(true);
                } else {
                    skew_warn_label.set_visible(false);
                }

                let devs = eng.devices();
                if last_devs.borrow().as_ref() != Some(&devs) {
                    while let Some(child) = devices_list.first_child() {
                        devices_list.remove(&child);
                    }
                    if devs.is_empty() {
                        let empty = Label::new(Some(
                            "No devices connected yet. Open Connect Phone to pair.",
                        ));
                        empty.add_css_class("muted");
                        empty.set_halign(Align::Start);
                        empty.set_wrap(true);
                        devices_list.append(&empty);
                    } else {
                        for d in &devs {
                            let row = GtkBox::new(Orientation::Horizontal, 10);
                            row.add_css_class("device-row");
                            row.set_margin_top(4);
                            row.set_margin_bottom(4);

                            let avatar_box = GtkBox::new(Orientation::Vertical, 0);
                            avatar_box.add_css_class("device-avatar");
                            avatar_box.set_valign(Align::Center);
                            let phone_icon = DrawingArea::new();
                            phone_icon.set_content_width(18);
                            phone_icon.set_content_height(22);
                            phone_icon.set_draw_func(|_area, cr, w, h| {
                                let w = w as f64;
                                let h = h as f64;
                                cr.set_source_rgba(0.576, 0.773, 0.992, 1.0);
                                cr.set_line_width(1.8);
                                rounded_rect(cr, 3.0, 1.5, w - 6.0, h - 3.0, 2.5);
                                let _ = cr.stroke();
                                cr.arc(w / 2.0, h - 4.5, 1.1, 0.0, 2.0 * PI);
                                let _ = cr.fill();
                            });
                            avatar_box.append(&phone_icon);

                            let name_col = GtkBox::new(Orientation::Vertical, 2);
                            name_col.set_hexpand(true);
                            let name_lbl = Label::new(Some(&d.device_name));
                            name_lbl.set_halign(Align::Start);
                            let badge_lbl =
                                Label::new(Some(if d.online { &d.transport } else { "Offline" }));
                            badge_lbl.add_css_class(if d.online {
                                "badge-live"
                            } else {
                                "badge-off"
                            });
                            badge_lbl.set_halign(Align::Start);
                            name_col.append(&name_lbl);
                            name_col.append(&badge_lbl);

                            let rm_btn = Button::with_label("Remove");
                            rm_btn.add_css_class("secondary-btn");
                            let dev_id = d.device_id.clone();
                            let tx = cmd_tx_dev.clone();
                            rm_btn.connect_clicked(move |_| {
                                let _ = tx.try_send(EngineCommand::RemoveDevice(dev_id.clone()));
                            });
                            row.append(&avatar_box);
                            row.append(&name_col);
                            row.append(&rm_btn);
                            devices_list.append(&row);
                        }
                    }
                    *last_devs.borrow_mut() = Some(devs);
                }

                let logs = eng.recent_logs();
                if last_logs.borrow().as_ref() != Some(&logs) {
                    while let Some(child) = activity_list.first_child() {
                        activity_list.remove(&child);
                    }
                    if logs.is_empty() {
                        let empty = Label::new(Some(
                            "Copy anything on your laptop or phone to see it appear here.",
                        ));
                        empty.add_css_class("muted");
                        empty.set_halign(Align::Start);
                        empty.set_wrap(true);
                        activity_list.append(&empty);
                    } else {
                        for entry in &logs {
                            let lbl = Label::new(Some(entry));
                            lbl.set_halign(Align::Start);
                            lbl.set_margin_top(4);
                            lbl.set_margin_bottom(4);
                            activity_list.append(&lbl);
                        }
                    }
                    *last_logs.borrow_mut() = Some(logs);
                }

                let pstate = pf.lock().unwrap().state.clone();
                code_status.remove_css_class("code-highlight");
                match pstate {
                    RemotePairUiState::Idle => {
                        code_status.set_text("Useful if your phone cannot scan the screen.");
                        get_code_btn.set_label("Get a 6-letter code");
                        get_code_btn.set_visible(true);
                        allow_btn.set_visible(false);
                        cancel_btn.set_visible(false);
                    }
                    RemotePairUiState::WaitingForPeer { code } => {
                        code_status.add_css_class("code-highlight");
                        code_status.set_text(&format!("Type this code on your phone: {code}"));
                        get_code_btn.set_visible(false);
                        allow_btn.set_visible(false);
                        cancel_btn.set_visible(true);
                    }
                    RemotePairUiState::ConfirmSas { sas, peer_name } => {
                        code_status.set_text(&format!(
                            "'{peer_name}' wants to connect. Check that your phone shows: {sas}"
                        ));
                        get_code_btn.set_visible(false);
                        allow_btn.set_visible(true);
                        cancel_btn.set_visible(true);
                    }
                    RemotePairUiState::Done(msg) | RemotePairUiState::Error(msg) => {
                        code_status.set_text(&msg);
                        get_code_btn.set_label("Start over");
                        get_code_btn.set_visible(true);
                        allow_btn.set_visible(false);
                        cancel_btn.set_visible(false);
                    }
                }

                glib::ControlFlow::Continue
            });
        }

        let cmd_tx_close = cmd_tx.clone();
        let bg_close = Rc::clone(&run_in_bg);
        let win_close = window.clone();
        window.connect_close_request(move |_| {
            if *bg_close.borrow() {
                win_close.set_visible(false);
                glib::Propagation::Stop
            } else {
                let _ = cmd_tx_close.try_send(EngineCommand::Shutdown);
                glib::Propagation::Proceed
            }
        });

        if start_minimized {
            window.set_visible(false);
        } else {
            window.present();
        }
    });

    app.run_with_args::<&str>(&[]);
    Ok(())
}

fn select_pill_tab(
    stack: &Stack,
    name: &str,
    b_sync: &Button,
    b_connect: &Button,
    b_settings: &Button,
) {
    stack.set_visible_child_name(name);
    for (btn, target) in [
        (b_sync, "sync"),
        (b_connect, "connect"),
        (b_settings, "settings"),
    ] {
        btn.remove_css_class("pill-tab-active");
        if target == name {
            btn.add_css_class("pill-tab-active");
        }
    }
}

fn rounded_rect(cr: &gtk4::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 3.0 * PI / 2.0);
    cr.close_path();
}

fn make_responsive_root() -> GtkBox {
    let root = GtkBox::new(Orientation::Vertical, 16);
    root.set_margin_top(20);
    root.set_margin_bottom(24);
    root.set_margin_start(24);
    root.set_margin_end(24);
    root.set_hexpand(true);
    root.set_valign(Align::Start);
    root
}

fn make_switch_row(label: &str, active: bool) -> (GtkBox, Switch) {
    let row = GtkBox::new(Orientation::Horizontal, 12);
    let lbl = Label::new(Some(label));
    lbl.set_halign(Align::Start);
    lbl.set_hexpand(true);
    lbl.set_wrap(true);
    let sw = Switch::new();
    sw.set_active(active);
    sw.set_valign(Align::Center);
    row.append(&lbl);
    row.append(&sw);
    (row, sw)
}

fn apply_theme_to_window(
    window: &ApplicationWindow,
    mode: ThemeMode,
    sys_btn: &Button,
    light_btn: &Button,
    dark_btn: &Button,
) {
    let is_dark = match mode {
        ThemeMode::Dark => true,
        ThemeMode::Light => false,
        ThemeMode::System => detect_system_dark_theme(),
    };

    window.remove_css_class("theme-light");
    window.remove_css_class("theme-dark");
    window.add_css_class(if is_dark { "theme-dark" } else { "theme-light" });

    if let Some(settings) = gtk4::Settings::default() {
        settings.set_gtk_application_prefer_dark_theme(is_dark);
    }

    for (btn, active) in [
        (sys_btn, mode == ThemeMode::System),
        (light_btn, mode == ThemeMode::Light),
        (dark_btn, mode == ThemeMode::Dark),
    ] {
        btn.remove_css_class("primary-btn");
        btn.remove_css_class("secondary-btn");
        btn.add_css_class(if active {
            "primary-btn"
        } else {
            "secondary-btn"
        });
    }
}

fn detect_system_dark_theme() -> bool {
    if let Ok(conn) = zbus::blocking::Connection::session() {
        if let Ok(reply) = conn.call_method(
            Some("org.freedesktop.portal.Desktop"),
            "/org/freedesktop/portal/desktop",
            Some("org.freedesktop.portal.Settings"),
            "ReadOne",
            &("org.freedesktop.appearance", "color-scheme"),
        ) {
            if let Ok(val) = reply.body().deserialize::<zbus::zvariant::OwnedValue>() {
                if let Ok(scheme) = u32::try_from(val) {
                    return scheme == 1;
                }
            }
        }
    }
    gtk4::Settings::default()
        .map(|s| s.is_gtk_application_prefer_dark_theme())
        .unwrap_or(false)
}

fn build_qr_texture(uri: &str) -> Option<gdk::MemoryTexture> {
    let code = QrCode::new(uri.as_bytes()).ok()?;
    let quiet = 4usize;
    let width = code.width();
    let scale = 5usize;
    let img_size = (width + quiet * 2) * scale;
    let mut rgba = vec![255u8; img_size * img_size * 4];

    for y in 0..width {
        for x in 0..width {
            if code[(x, y)] == qrcode::Color::Dark {
                for dy in 0..scale {
                    for dx in 0..scale {
                        let px = (x + quiet) * scale + dx;
                        let py = (y + quiet) * scale + dy;
                        let idx = (py * img_size + px) * 4;
                        rgba[idx] = 0;
                        rgba[idx + 1] = 0;
                        rgba[idx + 2] = 0;
                        rgba[idx + 3] = 255;
                    }
                }
            }
        }
    }

    let bytes = glib::Bytes::from_owned(rgba);
    Some(gdk::MemoryTexture::new(
        img_size as i32,
        img_size as i32,
        gdk::MemoryFormat::R8g8b8a8,
        &bytes,
        img_size * 4,
    ))
}

fn start_remote_pair(
    runtime: &tokio::runtime::Handle,
    pair_flow: &Arc<Mutex<SharedPairFlow>>,
    master_key: &MasterKey,
    relay_url: String,
    device_name: String,
) {
    let pair_flow = Arc::clone(pair_flow);
    let mk = master_key.clone();
    {
        let mut pf = pair_flow.lock().unwrap();
        pf.state = RemotePairUiState::WaitingForPeer { code: "...".into() };
        pf.confirm_tx = None;
    }

    runtime.spawn(async move {
        let pair_url = relay_url.trim_end_matches("/ws").to_string() + "/pair";
        let Ok((mut ws, _)) = connect_async(&pair_url).await else {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Could not reach the internet sync server.".into());
            return;
        };

        let sec = EphemeralSecret::random_from_rng(rand::thread_rng());
        let pk = PublicKey::from(&sec);
        let pk_commit = clipsync_proto::sha256_hex(pk.as_bytes());
        let create = serde_json::to_string(&PairControl::CreateSession {
            pk_commit,
            device_name,
        })
        .unwrap();
        if ws.send(Message::Text(create.into())).await.is_err() {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Could not start a pairing code session.".into());
            return;
        }

        let Some(Ok(Message::Text(created_txt))) = ws.next().await else {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Connection closed before receiving a code.".into());
            return;
        };
        let Ok(PairControl::SessionCreated { code, .. }) = serde_json::from_str(&created_txt)
        else {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Unexpected response from sync server.".into());
            return;
        };
        pair_flow.lock().unwrap().state = RemotePairUiState::WaitingForPeer { code };

        let Some(Ok(Message::Text(joined_txt))) = ws.next().await else {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Code expired before your phone joined.".into());
            return;
        };
        let Ok(PairControl::PeerJoined {
            pk_commit: peer_commit,
            device_name: peer_name,
        }) = serde_json::from_str(&joined_txt)
        else {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Could not read phone pairing details.".into());
            return;
        };

        let reveal = serde_json::to_string(&PairControl::RevealPk {
            pk: hex::encode(pk.as_bytes()),
        })
        .unwrap();
        if ws.send(Message::Text(reveal.into())).await.is_err() {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Could not reveal pairing key.".into());
            return;
        }

        let Some(Ok(Message::Text(reveal_txt))) = ws.next().await else {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Phone disconnected before key reveal.".into());
            return;
        };
        let Ok(PairControl::RevealPk { pk: peer_pk_hex }) = serde_json::from_str(&reveal_txt)
        else {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Unexpected key reveal response.".into());
            return;
        };
        let Ok(peer_pk_vec) = hex::decode(peer_pk_hex) else {
            return;
        };
        let Ok(peer_pk_bytes): Result<[u8; 32], _> = peer_pk_vec.try_into() else {
            return;
        };
        if clipsync_proto::sha256_hex(&peer_pk_bytes) != peer_commit {
            pair_flow.lock().unwrap().state =
                RemotePairUiState::Error("Pairing commitment mismatch — aborted.".into());
            return;
        }
        let shared = sec
            .diffie_hellman(&PublicKey::from(peer_pk_bytes))
            .to_bytes();
        let sas = compute_sas(&shared, pk.as_bytes(), &peer_pk_bytes);

        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut pf = pair_flow.lock().unwrap();
            pf.state = RemotePairUiState::ConfirmSas { sas, peer_name };
            pf.confirm_tx = Some(tx);
        }

        if rx.await != Ok(true) {
            pair_flow.lock().unwrap().state = RemotePairUiState::Error("Pairing cancelled.".into());
            return;
        }

        let pair_key = derive_pairing_key(&shared, pk.as_bytes(), &peer_pk_bytes);
        let nonce = random_nonce();
        if let Ok(ct) = encrypt_aead(&pair_key, b"clipsync/v1/key-transfer", &nonce, &mk.0) {
            let kt = serde_json::to_string(&PairControl::KeyTransfer {
                nonce: hex::encode(nonce),
                ciphertext: hex::encode(ct),
            })
            .unwrap();
            let _ = ws.send(Message::Text(kt.into())).await;
            pair_flow.lock().unwrap().state = RemotePairUiState::Done("Phone connected!".into());
        }
    });
}
