use std::collections::HashMap;
use std::time::{Duration, Instant, SystemTime};

use crate::i18n::PercentAffix;
use eframe::egui::{self, Color32, RichText, Ui};
use egui_extras::Column;
use egui_plot::{Line, Plot, PlotPoints};
use wtm_core::Snapshot;
use wtm_core::control::ProcessRef;
// Shown text: written with the language's decimal sign.
use crate::i18n::bytes as format_bytes;
use wtm_ipc::{Command, EventLevel};

use crate::backend::{Backend, Data, Mode, Panel, ServiceOp, UiCommand, describe};
use crate::processes::{Intent, ManagedMap, ProcessView, context_menu, limit_labels};
use crate::theme::{bad, good, warn};
use crate::tray::Tray;
use crate::views;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Tab {
    Hardware,
    InstalledApps,
    Overview,
    Containers,
    Processes,
    Performance,
    Disks,
    Sensors,
    Governor,
    Events,
    History,
    Startup,
    Users,
    Services,
    Network,
    Ports,
    Limits,
    KillList,
    Settings,
    About,
    Cores,
    AppPower,
    Toolkit,
}

/// Navigation follows the task: observe, protect, inspect the system, configure.
const NAV: [(Tab, crate::navigation::Icon, &str); 23] = {
    use crate::navigation::Icon as I;
    [
        (Tab::Overview, I::Overview, "Overview"),
        (Tab::Processes, I::Processes, "Processes"),
        (Tab::Performance, I::Performance, "Performance"),
        (Tab::Disks, I::Disk, "Disks"),
        (Tab::Sensors, I::Sensors, "Sensors & cooling"),
        (Tab::Hardware, I::Cpu, "Hardware specifications"),
        (Tab::History, I::History, "App history"),
        (Tab::Containers, I::Containers, "Containers"),
        (Tab::Governor, I::Shield, "Governor"),
        (Tab::Limits, I::Limits, "Limits"),
        (Tab::Cores, I::Cpu, "Cores"),
        (Tab::AppPower, I::Power, "App power"),
        (Tab::KillList, I::Stop, "Kill list"),
        (Tab::Events, I::Events, "Events"),
        (Tab::InstalledApps, I::Containers, "Installed apps"),
        (Tab::Startup, I::Startup, "Startup apps"),
        (Tab::Services, I::Services, "Services"),
        (Tab::Users, I::Users, "Users"),
        (Tab::Network, I::Network, "Network"),
        (Tab::Ports, I::Ports, "Ports"),
        (Tab::Toolkit, I::Toolkit, "Toolkit"),
        (Tab::Settings, I::Settings, "Settings"),
        (Tab::About, I::About, "About"),
    ]
};
const NAV_AUTO_COLLAPSE: f32 = 1000.0;
/// Width of a status bar message's start that is kept beside the facts;
/// a message with less room goes to a line of its own.
const STATUS_MESSAGE_MIN_WIDTH: f32 = 240.0;
/// Narrowest the CPU and memory summary is shortened to before it is left out.
const STATUS_SUMMARY_MIN_WIDTH: f32 = 80.0;

#[derive(Default)]
struct QuickNavigation {
    open: bool,
    query: String,
    selected: usize,
    focus: bool,
}

impl QuickNavigation {
    fn show(&mut self) {
        *self = Self {
            open: true,
            focus: true,
            ..Self::default()
        };
    }
}

/// Navigation only: opening a page never executes its controls or discards edits.
fn quick_navigation(ctx: &egui::Context, state: &mut UiState) {
    if !state.quick_navigation.open {
        return;
    }
    let nav = &mut state.quick_navigation;
    let mut destination = None;
    let width = (ctx.content_rect().width() - 48.0).clamp(160.0, 580.0);
    let modal = egui::Modal::new(egui::Id::unique("quick_navigation"))
        .frame(crate::theme::dialog_frame(ctx))
        .show(ctx, |ui| {
            ui.set_width(width);
            ui.spacing_mut().item_spacing = crate::theme::SECTION_SPACING;
            ui.horizontal(|ui| {
                ui.heading(crate::i18n::tr("Quick navigation"));
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak("Ctrl+K");
                });
            });
            let down = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown));
            let up = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp));
            let enter = ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Enter));
            let label = crate::i18n::tr("Find a page");
            let edit = ui.add(
                egui::TextEdit::singleline(&mut nav.query)
                    .char_limit(128)
                    .desired_width(ui.available_width())
                    .hint_text(label),
            );
            edit.widget_info(|| egui::WidgetInfo::labeled(egui::Role::TextInput, true, label));
            if nav.focus {
                edit.request_focus();
                nav.focus = false;
            }
            if edit.changed() {
                nav.selected = 0;
            }
            let query = nav.query.to_lowercase();
            let terms: Vec<_> = query.split_whitespace().collect();
            let matches: Vec<_> = NAV
                .iter()
                .filter(|(tab, _, key)| {
                    let text = format!("{} {} {}", tab.label(), tab.subtitle(), key).to_lowercase();
                    terms.iter().all(|term| text.contains(term))
                        || *tab == Tab::Toolkit
                            && crate::toolkit_view::View::subtab_matching(&terms).is_some()
                })
                .collect();
            if matches.is_empty() {
                nav.selected = 0;
            } else {
                nav.selected = nav.selected.min(matches.len() - 1);
                if down {
                    nav.selected = (nav.selected + 1) % matches.len();
                }
                if up {
                    nav.selected = (nav.selected + matches.len() - 1) % matches.len();
                }
            }
            crate::theme::divider(ui);
            let height = (ctx.content_rect().height() * 0.46).clamp(80.0, 360.0);
            egui::ScrollArea::vertical()
                .id_salt("quick_navigation_results")
                .max_height(height)
                .show(ui, |ui| {
                    if matches.is_empty() {
                        ui.strong(crate::i18n::tr("No matching pages"));
                        ui.weak(crate::i18n::tr("Try a page name or a task description."));
                    }
                    for (index, (tab, _, _)) in matches.iter().enumerate() {
                        let selected = nav.selected == index;
                        let mut job = egui::text::LayoutJob::default();
                        job.append(
                            tab.label(),
                            0.0,
                            egui::TextFormat {
                                font_id: egui::FontId::proportional(15.0),
                                color: ui.visuals().strong_text_color(),
                                ..Default::default()
                            },
                        );
                        job.append(
                            &format!("\n{}", tab.subtitle()),
                            0.0,
                            egui::TextFormat {
                                font_id: egui::FontId::proportional(12.0),
                                color: ui.visuals().weak_text_color(),
                                ..Default::default()
                            },
                        );
                        let response = ui.add_sized(
                            [ui.available_width(), 58.0],
                            egui::Button::new("")
                                .left_text(job)
                                .selected(selected)
                                .frame(selected)
                                .wrap(),
                        );
                        response.widget_info(|| {
                            egui::WidgetInfo::selected(
                                egui::Role::Button,
                                true,
                                selected,
                                tab.label(),
                            )
                        });
                        if selected {
                            ui.painter().line_segment(
                                [response.rect.left_top(), response.rect.left_bottom()],
                                egui::Stroke::new(2.0, crate::theme::accent(ui.ctx())),
                            );
                            if up || down || edit.changed() {
                                response.scroll_to_me(Some(egui::Align::Center));
                            }
                        }
                        if response.clicked() || selected && enter {
                            destination = Some(*tab);
                        }
                    }
                });
            crate::theme::divider(ui);
            ui.weak(crate::i18n::tr("↑ ↓ Choose · Enter Open · Esc Close"));
        });
    if let Some(tab) = destination {
        state.tab = tab;
        // "ram" opens the RAM Cleaner, not the Toolkit's last subtab.
        let query = state.quick_navigation.query.to_lowercase();
        let terms: Vec<_> = query.split_whitespace().collect();
        if tab == Tab::Toolkit
            && !terms.is_empty()
            && let Some(subtab) = crate::toolkit_view::View::subtab_matching(&terms)
        {
            state.toolkit.open_subtab(subtab);
        }
    }
    if destination.is_some() || modal.should_close() {
        state.quick_navigation.open = false;
    }
}

/// Narrowest the process inspector can be made: its buttons and facts
/// still read at this width.
const INSPECTOR_MIN: f32 = 300.0;
/// Widest the process inspector can be made.
const INSPECTOR_MAX: f32 = 640.0;
/// Dragged narrower than this, the inspector closes when released.
const INSPECTOR_CLOSE: f32 = INSPECTOR_MIN / 2.0;
/// Width the process table keeps beside the inspector: the name and the
/// first few resource columns.
const PROCESS_TABLE_MIN: f32 = 420.0;
/// Width of the icon-only navigation rail.
const NAV_RAIL: f32 = 56.0;

/// How a window `window` points wide is shared.
#[derive(Debug, Clone, Copy, PartialEq)]
struct WorkspaceBudget {
    /// The navigation shows only icons.
    nav_collapsed: bool,
    /// The width range the process inspector can be resized within.
    inspector: egui::Rangef,
}

/// The process table keeps [`PROCESS_TABLE_MIN`] first, then the inspector
/// [`INSPECTOR_MIN`], then the navigation its labels (`nav_labels` wide):
/// `nav_choice` is the user's choice of icons only, if any; `inspector`
/// whether the inspector is shown. The choice itself is left as it is.
fn workspace_budget(
    window: f32,
    nav_choice: Option<bool>,
    inspector: bool,
    nav_labels: f32,
) -> WorkspaceBudget {
    let mut nav_collapsed = nav_choice.unwrap_or(window < NAV_AUTO_COLLAPSE);
    if inspector && !nav_collapsed && window - nav_labels - INSPECTOR_MIN < PROCESS_TABLE_MIN {
        nav_collapsed = true;
    }
    let nav = if nav_collapsed { NAV_RAIL } else { nav_labels };
    let widest = (window - nav - PROCESS_TABLE_MIN).clamp(INSPECTOR_MIN, INSPECTOR_MAX);
    WorkspaceBudget {
        nav_collapsed,
        inspector: egui::Rangef::new(INSPECTOR_MIN, widest),
    }
}

fn nav_width(ctx: &egui::Context) -> f32 {
    ctx.fonts_mut(|fonts| {
        NAV.iter()
            .map(|(_, _, label)| {
                fonts
                    .layout_no_wrap(
                        crate::i18n::tr(label).to_owned(),
                        egui::FontId::proportional(14.0),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                    // The row's label offset and gap, and the panel's margins.
                    + crate::navigation::LABEL_LEFT
                    + crate::navigation::LABEL_RIGHT_GAP
                    + 20.0
            })
            .fold(216.0, f32::max)
            .min(280.0)
    })
}

impl Tab {
    fn label(self) -> &'static str {
        crate::i18n::tr(NAV.iter().find(|n| n.0 == self).map_or("RustWTM", |n| n.2))
    }

    fn subtitle(self) -> &'static str {
        match self {
            Self::Hardware => crate::i18n::tr("Device models, specifications and firmware details"),
            Self::InstalledApps => {
                crate::i18n::tr("Find registered desktop apps and open their uninstallers")
            }
            Self::Containers => {
                crate::i18n::tr("Docker containers, resource usage and recent logs")
            }
            Self::Overview => crate::i18n::tr("Your machine at a glance"),
            Self::Processes => crate::i18n::tr("Find what is busy. Keep what matters running."),
            Self::Performance => crate::i18n::tr("Live resource usage and recent trends"),
            Self::Disks => crate::i18n::tr("Free space, disk activity and what takes up the space"),
            Self::Sensors => crate::i18n::tr("Temperatures, fan speeds and thermal control"),
            Self::History => crate::i18n::tr("Understand resource usage over time"),
            Self::Governor => crate::i18n::tr("How automatic protection keeps your PC responsive"),
            Self::Limits => crate::i18n::tr("Give each app a predictable resource budget"),
            Self::Cores => crate::i18n::tr("Choose which cores apps run on"),
            Self::AppPower => {
                crate::i18n::tr("Switch the power plan and stay awake while an app runs")
            }
            Self::KillList => crate::i18n::tr("Choose which background tasks may be ended"),
            Self::Events => crate::i18n::tr("A record of decisions and actions"),
            Self::Startup => crate::i18n::tr("Choose what starts when you sign in"),
            Self::Services => crate::i18n::tr("Inspect and manage Windows services"),
            Self::Users => crate::i18n::tr("Sessions and the people using this machine"),
            Self::Network => crate::i18n::tr("Connections and the processes behind them"),
            Self::Ports => crate::i18n::tr("Find listeners, developer tools and available ports"),
            Self::Toolkit => crate::i18n::tr(
                "Scan risks, clean caches, apply reversible tweaks and repair Windows",
            ),
            Self::Settings => crate::i18n::tr("Make RustWTM work the way you do"),
            Self::About => crate::i18n::tr("Built for a responsive Windows PC"),
        }
    }
}

fn nav_toggle(ui: &mut Ui, state: &mut UiState, collapsed: bool) {
    let (arrow, hint) = if collapsed {
        ("»", crate::i18n::tr("Show labels"))
    } else {
        ("«", crate::i18n::tr("Icons only"))
    };
    if ui
        .add_sized([24.0, 24.0], egui::Button::new(arrow).frame(false))
        .on_hover_text(hint)
        .clicked()
    {
        state.nav_collapsed = Some(!collapsed);
    }
}

fn nav(ui: &mut Ui, state: &mut UiState, collapsed: bool) {
    ui.spacing_mut().item_spacing.y = 2.0;
    ui.add_space(0.0);
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                let id = egui::Id::unique("nav-logo-texture");
                let logo = ui
                    .data(|d| d.get_temp::<egui::TextureHandle>(id))
                    .unwrap_or_else(|| {
                        let texture = ui.ctx().load_texture(
                            "nav-logo",
                            egui::ColorImage::from_rgba_unmultiplied(
                                [32, 32],
                                &crate::logo::rgba(32),
                            ),
                            egui::TextureOptions::LINEAR,
                        );
                        ui.data_mut(|d| d.insert_temp(id, texture.clone()));
                        texture
                    });
                ui.add(egui::Image::new(&logo).fit_to_exact_size(egui::vec2(28.0, 28.0)));
                if !collapsed {
                    ui.vertical(|ui| {
                        ui.label(RichText::new("RustWTM").size(18.0).strong());
                        ui.label(
                            RichText::new(crate::i18n::tr("SYSTEM MONITOR"))
                                .size(9.0)
                                .weak(),
                        );
                    });
                    nav_toggle(ui, state, collapsed);
                }
            });
            if collapsed {
                nav_toggle(ui, state, collapsed);
            }
        });
    if crate::navigation::row(
        ui,
        crate::navigation::Icon::Search,
        crate::i18n::tr("Quick navigation"),
        false,
        collapsed,
    )
    .on_hover_text("Ctrl+K")
    .clicked()
    {
        state.quick_navigation.show();
    }
    for (tab, icon, label) in &NAV {
        // Settings stays pinned at the bottom-left corner of the navigation sidebar.
        if *tab == Tab::Settings {
            continue;
        }
        let group = match tab {
            Tab::Overview => Some(crate::i18n::tr("MONITOR")),
            Tab::Governor => Some(crate::i18n::tr("PROTECT")),
            Tab::InstalledApps => Some(crate::i18n::tr("SYSTEM")),
            Tab::About => Some("RUSTWTM"),
            _ => None,
        };
        if let Some(group) = group {
            ui.add_space(0.0);
            if collapsed {
                crate::theme::divider(ui);
            } else {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 8,
                        top: 10,
                        bottom: 4,
                    })
                    .show(ui, |ui| {
                        ui.label(RichText::new(group).size(10.0).weak());
                    });
            }
        }
        let row = crate::navigation::row(
            ui,
            *icon,
            crate::i18n::tr(label),
            state.tab == *tab,
            collapsed,
        );
        // In a short window the rail scrolls: bring the current page's entry
        // into view when the page changes (and on first show), but leave the
        // rail where the user scrolled it otherwise.
        if state.tab == *tab {
            let shown = egui::Id::unique("nav_shown_tab");
            if ui.data(|d| d.get_temp::<Tab>(shown)) != Some(*tab) {
                row.scroll_to_me(None);
                ui.data_mut(|d| d.insert_temp(shown, *tab));
            }
        }
        if row.clicked() {
            state.tab = *tab;
        }
    }
}
pub struct App {
    backend: Backend,
    state: UiState,
    tray: Option<Tray>,
    frames: crate::frames::FrameStats,
}

struct UiState {
    /// The page the window opens on; `None` reopens the last one, as
    /// Task Manager's "Default start page".
    start_tab: Option<Tab>,
    onboarding: crate::onboarding::View,
    desktop_monitor: crate::desktop_monitor::View,
    numeric_tray: crate::numeric_tray::Preferences,
    experience: crate::experience::View,
    rules: crate::rules::View,
    governor_rules: bool,
    incidents: crate::incidents::View,
    history_incidents: bool,
    packages: crate::packages::View,
    toolkit: crate::toolkit_view::View,
    applications_page: u8,
    file_locks: crate::file_locks::View,
    disks_locks: bool,
    devices: crate::devices::View,
    hardware_devices: bool,
    installed_apps: crate::installed_apps::View,
    quick_navigation: QuickNavigation,
    charts: crate::charts::State,
    performance: crate::performance_view::State,
    resource_strip: bool,
    display: crate::preferences::Display,
    applied_display: Option<crate::preferences::Display>,
    inspector_mode: crate::workspace_inspector::Mode,
    language: crate::i18n::Language,
    language_error: Option<String>,
    tab: Tab,
    performance_focus: Option<crate::overview::Resource>,
    processes: ProcessView,
    sensors: crate::sensors::SensorsView,
    containers: crate::containers::View,
    confirm: Option<(ProcessRef, Command)>,
    /// A session to disconnect or sign out, once confirmed: (id, user, op).
    confirm_session: Option<(u32, String, crate::backend::SessionOp)>,
    /// A message being written to a session: id, user, title, text.
    compose_message: Option<(u32, String, String, String)>,
    /// The tray asked to free memory: its result is also a notification,
    /// as the window may be hidden.
    memory_from_tray: bool,
    /// Asking before the desktop's Explorer restarts.
    confirm_explorer: bool,
    /// A destructive command for every process of an app.
    confirm_many: Option<(Vec<ProcessRef>, Command)>,
    /// A service or firewall change that is easy to make by mistake.
    confirm_change: Option<Change>,
    network_filter: String,
    /// The selected process the Network tab was asked to show everything
    /// for; a new selection narrows it again.
    network_all_for: Option<ProcessRef>,
    services_filter: String,
    /// Transient event filters and the open diagnostic record.
    events: EventsView,
    selected_startup: Option<wtm_core::startup::StartupEntry>,
    startup_filter: String,
    history: views::HistoryView,
    history_dirty: bool,
    /// The connection last observed by the recorded-history views.
    history_session: Option<u64>,
    selected_service: Option<String>,
    config: crate::settings::ConfigView,
    telegram: crate::telegram_settings::TelegramView,
    ai_settings: crate::ai_assistant::AiSettingsView,
    ai: crate::ai_assistant::AiChat,
    limits: crate::limits_tab::LimitsView,
    cores: crate::cores_view::CoresView,
    app_power: crate::app_power_view::AppPowerView,
    kill: crate::kill_tab::KillView,
    ports: crate::ports_tab::PortsView,
    disks: crate::disks_tab::DisksView,
    /// The panic confirmation is open.
    panic: bool,
    /// `None`: collapse automatically on narrow windows.
    nav_collapsed: Option<bool>,
    /// Last observed Windows colorization/setting change epoch for accent sync.
    accent_epoch: Option<u64>,
    /// Tracks window focus transitions to refresh the Windows accent on regain.
    window_focused: bool,
    /// The Run new task dialog: command line and "as administrator".
    run_task: Option<(String, bool)>,
    overview_layout: crate::overview_layout::Layout,
    overview_editor: Option<crate::overview_layout::Editor>,
    /// The support bundle window, while open.
    support_bundle: Option<crate::support_bundle::View>,
    /// When to pop up on CPU overload.
    alerts: crate::alert::AlertSettings,
    container_alerts: crate::container_alerts::Settings,
    temperature_alerts: crate::temperature_alerts::Settings,
    /// The close button hides the window; the tray menu exits.
    /// Desktop notifications for notable service events (tray menu).
    notifications: bool,
    tray_on_close: bool,
    /// Show the notification-area icon. Without it, another start or the
    /// global shortcut brings back a hidden window.
    tray_icon: bool,
    /// The `tray_icon` the icon was last created or removed for: a refused
    /// icon is asked for again only after the option changes.
    tray_applied: Option<bool>,
    #[cfg(test)]
    tray_available_for_test: bool,
    /// How often a test asked for the icon.
    #[cfg(test)]
    tray_requests_for_test: usize,
    /// Start in the tray at sign-in; read from the registry when needed.
    autostart: Option<bool>,
    prefer_administrator: Option<bool>,
    startup_serial: u64,
    startup_error: Option<String>,
    /// A background launch has yet to handle its initial visibility.
    background_start: bool,
    check_updates: bool,
    skip_version: Option<String>,
    /// "Later" on the update bar: hidden until the next start.
    update_later: bool,
    /// "Update now" was clicked (its failure is shown).
    update_started: bool,
    /// Preserve the discovered location for manual recovery after an install error.
    update_release_page: Option<String>,
    last_update_check: Option<Instant>,
    last_load: HashMap<Panel, Instant>,
    /// When the Processes tab last asked for the service list (service host
    /// names); apart from `last_load`, so opening Services still loads it.
    hosted_services_loaded: Option<Instant>,
    /// Stops the reload timers in a test that compares the commands sent:
    /// on a slow runner they added reloads to the list.
    #[cfg(test)]
    frozen_now: Option<Instant>,
    /// The Limits column of the process table, for this data revision and
    /// language.
    limit_labels: Option<((u64, crate::i18n::Language), ManagedMap)>,
}

#[cfg(test)]
#[path = "onboarding_tests.rs"]
mod onboarding_tests;

impl App {
    /// `background`: start hidden in the tray.
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        background: bool,
        startup_error: Option<String>,
    ) -> Self {
        // Effective only when started elevated; harmless otherwise.
        wtm_core::control::enable_debug_privilege();
        crate::backend::register_app_id();
        crate::theme::install_fonts(&cc.egui_ctx);
        crate::theme::AppTheme::load(&cc.egui_ctx).apply(&cc.egui_ctx);
        let backend = Backend::start(cc.egui_ctx.clone());
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(handle) = cc.window_handle()
            && let RawWindowHandle::Win32(w) = handle.as_raw()
        {
            backend
                .window
                .store(w.hwnd.get(), std::sync::atomic::Ordering::Relaxed);
        }
        let mut state = UiState::restored(cc.storage);
        backend
            .notifications
            .store(state.notifications, std::sync::atomic::Ordering::Relaxed);
        let tray = if state.tray_icon {
            Tray::new(
                &cc.egui_ctx,
                backend.notifications.clone(),
                backend.window.clone(),
            )
        } else {
            None
        };
        state.tray_applied = Some(state.tray_icon);
        let first_run = cc.storage.is_none_or(|s| s.get_string(PREFS_KEY).is_none());
        if !cfg!(test) {
            backend.send(UiCommand::ConfigureGuiStartup(
                wtm_core::gui_startup::Change::Initialize { first_run },
            ));
        }
        state.onboarding.schedule(env!("CARGO_PKG_VERSION"));
        // What became of an update the last RustWTM handed to the installer.
        // Tests never read (or remove) the user's.
        if !cfg!(test)
            && let Some((version, outcome)) =
                wtm_core::update::take_outcome(&std::env::temp_dir().join("RustWTM-update"))
        {
            crate::backend::tell_update(&mut backend.data(), version, outcome);
        }
        if let Some(error) = &startup_error {
            backend.data().message = Some((
                EventLevel::Warn,
                crate::i18n::format(
                    "Cannot restart as administrator: {0}",
                    std::slice::from_ref(error),
                ),
            ));
        }
        state.startup_error = startup_error;
        state.language = crate::i18n::preference();
        state.background_start = background;
        Self {
            backend,
            tray,
            state,
            frames: crate::frames::FrameStats::from_env(),
        }
    }
}

const PREFS_KEY: &str = "prefs";

/// What the window remembers between runs (eframe keeps the window size and
/// the table sorts itself).
#[derive(Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Prefs {
    onboarding_version: Option<String>,
    numeric_tray: crate::numeric_tray::Preferences,
    desktop_monitor: crate::desktop_monitor::Preferences,
    experience: crate::experience::Preferences,
    resource_strip: bool,
    display: crate::preferences::Display,
    inspector_mode: crate::workspace_inspector::Mode,
    performance_page: crate::performance_view::Page,
    /// The disk, adapter or GPU last shown on its Performance page, by
    /// its stable key.
    performance_device: Option<String>,
    /// Devices hidden from the Performance rail, its order and each GPU's
    /// chosen engine graphs, by stable device key.
    performance_hidden: Vec<String>,
    performance_order: Vec<String>,
    performance_engines: std::collections::BTreeMap<String, Vec<String>>,
    language: crate::i18n::Language,
    tab: Tab,
    start_tab: Option<Tab>,
    nav_collapsed: Option<bool>,
    process_mode: crate::processes::ViewMode,
    process_sort: crate::processes::Col,
    process_descending: bool,
    process_columns: std::collections::HashSet<crate::processes::Col>,
    process_column_order: Vec<crate::processes::Col>,
    process_heat: bool,
    process_stripes: bool,
    process_descriptions: bool,
    process_marks: bool,
    process_hold_sorting: bool,
    process_hide_system: bool,
    process_hide_idle: bool,
    process_system_filter: crate::processes::SystemFilter,
    process_tree_collapsed: bool,
    process_user_grouping: crate::processes::UserGrouping,
    device_layout: crate::devices::Layout,
    chart_range_seconds: u32,
    chart_options: crate::charts::Options,
    cooling_profiles: HashMap<String, wtm_policy::CoolingProfile>,
    alerts: crate::alert::AlertSettings,
    container_alerts: crate::container_alerts::Settings,
    temperature_alerts: crate::temperature_alerts::Settings,
    /// The tray menu's Notifications check, which reset to on at every start.
    notifications: bool,
    tray_on_close: bool,
    tray_icon: bool,
    check_updates: bool,
    /// A release the user chose to skip.
    skip_version: Option<String>,
    /// Ports always listed in the Ports tab.
    watched_ports: Vec<u16>,
    /// The Overview cards shown and their order.
    overview: crate::overview_layout::Layout,
}

impl Default for Prefs {
    fn default() -> Self {
        UiState::default().prefs()
    }
}

impl UiState {
    fn setup_snapshot(&self, ctx: &egui::Context) -> crate::onboarding::Draft {
        crate::onboarding::Draft {
            language: self.language,
            theme: crate::theme::AppTheme::load(ctx),
            display: self.display,
            mode: self.processes.mode,
            inspector: self.inspector_mode,
            resource_strip: self.resource_strip,
            descriptions: self.processes.descriptive_names,
            lines: crate::theme::TableLines::load_context(ctx),
            numeric_tray: self.numeric_tray.clone(),
            tray_on_close: self.tray_on_close,
            check_updates: self.check_updates,
            experience: self.experience.prefs,
        }
    }

    fn apply_setup(
        &mut self,
        ctx: &egui::Context,
        draft: crate::onboarding::Draft,
        save_language: impl FnOnce(crate::i18n::Language) -> std::io::Result<()>,
    ) -> std::io::Result<()> {
        // Language is the only fallible external write. Keep the draft and all
        // previous preferences intact if it fails, so the user can retry.
        if self.language != draft.language {
            save_language(draft.language)?;
        }
        self.language = draft.language;
        self.language_error = None;
        let _language = crate::i18n::scope(self.language);
        crate::theme::install_fonts(ctx);
        draft.theme.apply(ctx);
        draft.lines.store_context(ctx);
        self.display = draft.display;
        self.applied_display = None;
        self.processes.mode = draft.mode;
        self.processes.descriptive_names = draft.descriptions;
        self.inspector_mode = draft.inspector;
        self.resource_strip = draft.resource_strip;
        self.numeric_tray = draft.numeric_tray;
        self.tray_on_close = draft.tray_on_close;
        self.check_updates = draft.check_updates;
        self.experience.prefs = draft.experience;
        self.onboarding.acknowledge();
        Ok(())
    }

    fn prefs(&self) -> Prefs {
        let p = &self.processes;
        Prefs {
            onboarding_version: self.onboarding.seen_version.clone(),
            numeric_tray: self.numeric_tray.clone(),
            desktop_monitor: self.desktop_monitor.prefs(),
            experience: self.experience.prefs,
            resource_strip: self.resource_strip,
            display: self.display,
            inspector_mode: self.inspector_mode,
            performance_page: self.performance.page,
            performance_device: self
                .performance
                .device_key()
                .or_else(|| self.performance.restore.as_ref().map(|r| r.0.clone())),
            performance_hidden: self.performance.hidden.clone(),
            performance_order: self.performance.order.clone(),
            performance_engines: self.performance.engines.clone(),
            language: self.language,
            tab: self.tab,
            start_tab: self.start_tab,
            nav_collapsed: self.nav_collapsed,
            process_mode: p.mode,
            process_sort: p.sort,
            process_descending: p.descending,
            process_columns: p.visible.clone(),
            process_column_order: p.column_order.clone(),
            process_heat: p.heat,
            process_stripes: p.stripes,
            process_descriptions: p.descriptive_names,
            process_marks: p.marks,
            process_hold_sorting: p.hold_sorting,
            process_hide_system: p.hide_system,
            process_hide_idle: p.hide_idle,
            process_system_filter: p.system.clone(),
            process_tree_collapsed: p.tree_collapsed,
            process_user_grouping: p.user_grouping,
            device_layout: self.devices.layout.clone(),
            chart_range_seconds: self.charts.range_seconds(),
            chart_options: self.charts.options,
            cooling_profiles: self.sensors.profiles.clone(),
            alerts: self.alerts,
            container_alerts: self.container_alerts,
            temperature_alerts: self.temperature_alerts,
            notifications: self.notifications,
            tray_on_close: self.tray_on_close,
            tray_icon: self.tray_icon,
            check_updates: self.check_updates,
            skip_version: self.skip_version.clone(),
            watched_ports: self.ports.watched.clone(),
            overview: self.overview_layout.clone(),
        }
    }

    /// The default state with the preferences saved by the previous run;
    /// unreadable ones (from an older version) are ignored.
    fn restored(storage: Option<&dyn eframe::Storage>) -> Self {
        let mut state = Self::default();
        if let Some(prefs) = storage.and_then(|s| eframe::get_value::<Prefs>(s, PREFS_KEY)) {
            state.apply(prefs);
        }
        state
    }

    fn apply(&mut self, prefs: Prefs) {
        self.notifications = prefs.notifications;
        self.onboarding.seen_version = prefs.onboarding_version;
        self.numeric_tray = prefs.numeric_tray;
        self.desktop_monitor.set_prefs(prefs.desktop_monitor);
        self.experience.prefs = prefs.experience;
        self.resource_strip = prefs.resource_strip;
        self.display = prefs.display;
        self.display.scale = self.display.scale.clamp(75, 150);
        self.charts.set_range(prefs.chart_range_seconds);
        self.charts.options = prefs.chart_options;
        self.inspector_mode = prefs.inspector_mode;
        self.performance.page = prefs.performance_page;
        // Selected once the devices are listed, by stable key.
        self.performance.restore = prefs.performance_device.map(|k| (k, None));
        self.performance.hidden = prefs.performance_hidden;
        self.performance.order = prefs.performance_order;
        self.performance.engines = prefs.performance_engines;
        self.language = prefs.language;
        self.start_tab = prefs.start_tab.filter(|t| NAV.iter().any(|n| n.0 == *t));
        self.tab = self.start_tab.unwrap_or(prefs.tab);
        self.nav_collapsed = prefs.nav_collapsed;
        let p = &mut self.processes;
        p.mode = prefs.process_mode;
        p.sort = prefs.process_sort;
        p.descending = prefs.process_descending;
        p.visible = prefs.process_columns;
        p.column_order = prefs.process_column_order;
        p.normalize_columns();
        p.heat = prefs.process_heat;
        p.stripes = prefs.process_stripes;
        p.descriptive_names = prefs.process_descriptions;
        p.marks = prefs.process_marks;
        p.hold_sorting = prefs.process_hold_sorting;
        p.hide_system = prefs.process_hide_system;
        p.hide_idle = prefs.process_hide_idle;
        p.system = prefs.process_system_filter;
        p.tree_collapsed = prefs.process_tree_collapsed;
        p.user_grouping = prefs.process_user_grouping;
        self.devices.layout = prefs.device_layout;
        self.sensors.profiles = prefs.cooling_profiles;
        self.alerts = prefs.alerts;
        self.container_alerts = prefs.container_alerts;
        self.temperature_alerts = prefs.temperature_alerts;
        self.tray_on_close = prefs.tray_on_close;
        self.tray_icon = prefs.tray_icon;
        self.check_updates = prefs.check_updates;
        self.skip_version = prefs.skip_version;
        self.ports.watched = prefs.watched_ports;
        self.overview_layout = prefs.overview;
        self.overview_layout.normalize();
    }
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            onboarding: crate::onboarding::View::default(),
            numeric_tray: crate::numeric_tray::Preferences::default(),
            desktop_monitor: Default::default(),
            experience: crate::experience::View::default(),
            file_locks: crate::file_locks::View::default(),
            rules: crate::rules::View::default(),
            governor_rules: false,
            incidents: crate::incidents::View::default(),
            history_incidents: false,
            packages: crate::packages::View::default(),
            toolkit: crate::toolkit_view::View::default(),
            applications_page: 0,
            disks_locks: false,
            devices: crate::devices::View::default(),
            hardware_devices: false,
            installed_apps: crate::installed_apps::View::default(),
            quick_navigation: QuickNavigation::default(),
            charts: crate::charts::State::default(),
            performance: crate::performance_view::State::default(),
            resource_strip: true,
            display: crate::preferences::Display::default(),
            applied_display: None,
            inspector_mode: crate::workspace_inspector::Mode::default(),
            language: crate::i18n::Language::System,
            language_error: None,
            tab: Tab::Overview,
            start_tab: None,
            performance_focus: None,
            processes: ProcessView::default(),
            sensors: crate::sensors::SensorsView::default(),
            containers: crate::containers::View::default(),
            confirm: None,
            confirm_session: None,
            compose_message: None,
            memory_from_tray: false,
            confirm_explorer: false,
            confirm_many: None,
            confirm_change: None,
            network_filter: String::new(),
            network_all_for: None,
            services_filter: String::new(),
            events: EventsView::default(),
            selected_startup: None,
            startup_filter: String::new(),
            history: views::HistoryView::default(),
            history_dirty: true,
            history_session: None,
            selected_service: None,
            config: crate::settings::ConfigView::default(),
            telegram: crate::telegram_settings::TelegramView::default(),
            ai_settings: Default::default(),
            ai: Default::default(),
            limits: crate::limits_tab::LimitsView::default(),
            cores: crate::cores_view::CoresView::default(),
            app_power: crate::app_power_view::AppPowerView::default(),
            kill: crate::kill_tab::KillView::default(),
            ports: crate::ports_tab::PortsView::default(),
            disks: crate::disks_tab::DisksView::default(),
            panic: false,
            nav_collapsed: None,
            accent_epoch: None,
            window_focused: false,
            run_task: None,
            overview_layout: Default::default(),
            overview_editor: None,
            support_bundle: None,
            alerts: crate::alert::AlertSettings::default(),
            container_alerts: Default::default(),
            temperature_alerts: Default::default(),
            notifications: true,
            tray_on_close: true,
            tray_icon: true,
            tray_applied: Some(true),
            #[cfg(test)]
            tray_available_for_test: false,
            #[cfg(test)]
            tray_requests_for_test: 0,
            autostart: None,
            prefer_administrator: None,
            startup_serial: 0,
            startup_error: None,
            background_start: false,
            check_updates: true,
            skip_version: None,
            update_later: false,
            update_started: false,
            update_release_page: None,
            last_update_check: None,
            last_load: HashMap::new(),
            hosted_services_loaded: None,
            #[cfg(test)]
            frozen_now: None,
            limit_labels: None,
        }
    }
}

impl UiState {
    /// Now, for the timers that reload a page's data.
    fn reload_now(&self) -> Instant {
        #[cfg(test)]
        if let Some(now) = self.frozen_now {
            return now;
        }
        Instant::now()
    }
}

/// The colour of an event's text: secondary for information.
fn level_color(ui: &Ui, level: EventLevel) -> Color32 {
    match level {
        EventLevel::Info => ui.visuals().weak_text_color(),
        EventLevel::Warn => crate::theme::text_color(ui, warn()),
        EventLevel::Error => crate::theme::text_color(ui, bad()),
    }
}

impl eframe::App for App {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        // eframe calls logic while hidden, without drawing an egui pass. Tray
        // updates and temperature refreshes must not depend on App::ui running.
        let _language = crate::i18n::scope(self.state.language);
        self.sync_tray(ctx);
        let tray_available = self.tray_available();
        if self.state.background_start && background_reveals(self.state.tray_icon, tray_available) {
            // Keep a background launch accessible if the tray icon failed.
            self.state.background_start = false;
            ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        }
        // The close button keeps RustWTM watching from the tray. A minimized
        // window gets its close request in a pass that draws nothing, so the
        // request is handled here: in App::ui RustWTM quit instead.
        if ctx.input(|i| i.viewport().close_requested())
            && close_hides(
                self.state.tray_on_close,
                self.state.tray_icon,
                tray_available,
            )
            && !crate::tray::exit_requested(ctx)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            crate::tray::hide_window(
                ctx,
                self.backend
                    .window
                    .load(std::sync::atomic::Ordering::Relaxed),
            );
        }
        self.state
            .experience
            .apply(ctx, self.backend.window.clone());
        // The screen stays on for an entry that asks, also in the tray.
        let screen = crate::screen_awake::wanted(&self.backend.data());
        crate::screen_awake::update(screen);
        let Some(tray) = self.tray.as_mut() else {
            crate::numeric_tray::publish_interval(
                ctx,
                &crate::numeric_tray::Preferences::default(),
            );
            // Hidden without an icon, App::ui does not run: these passes keep
            // the timers above (yield memory, the screen) going.
            ctx.request_repaint_after(Duration::from_secs(crate::experience::cadence(
                ctx,
                self.backend
                    .window
                    .load(std::sync::atomic::Ordering::Relaxed),
            )));
            return;
        };
        tray.set_notifications(
            self.backend
                .notifications
                .load(std::sync::atomic::Ordering::Relaxed),
        );
        crate::numeric_tray::publish_interval(ctx, &self.state.numeric_tray);
        let interval = crate::numeric_tray::background_interval(ctx).unwrap_or_else(|| {
            crate::experience::cadence(
                ctx,
                self.backend
                    .window
                    .load(std::sync::atomic::Ordering::Relaxed),
            )
        });
        ctx.request_repaint_after(Duration::from_secs(interval));
        tray.localize();
        let data = self.backend.data();
        let readings = crate::numeric_tray::readings(
            &data,
            &self.state.numeric_tray,
            Instant::now(),
            wtm_core::hardware::unix_ms(),
        );
        if let (Some(cpu), Some(memory)) = (readings[0].value, readings[1].value) {
            tray.set_tooltip(crate::i18n::format(
                "RustWTM - CPU {0}%, memory {1}%",
                &[cpu.to_string(), memory.to_string()],
            ));
            tray.set_load(f32::from(cpu));
        } else {
            tray.set_tooltip(format!("RustWTM · {}", crate::i18n::tr("Unavailable")));
            tray.clear_load();
        }
        tray.set_numbers(ctx, &self.state.numeric_tray, readings);
        drop(data);
        let now = self.state.reload_now();
        if tray.temperature_active()
            && self
                .state
                .last_load
                .get(&Panel::Sensors)
                .is_none_or(|at| now.saturating_duration_since(*at) >= Duration::from_secs(2))
        {
            self.state.last_load.insert(Panel::Sensors, now);
            self.backend.send(UiCommand::Load(Panel::Sensors));
        }
    }
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        // Toggled from the tray menu, which writes the backend's flag.
        self.state.notifications = self
            .backend
            .notifications
            .load(std::sync::atomic::Ordering::Relaxed);
        eframe::set_value(storage, PREFS_KEY, &self.state.prefs());
        self.state.onboarding.save_pending = false;
    }

    fn auto_save_interval(&self) -> Duration {
        if self.state.onboarding.save_pending {
            Duration::ZERO
        } else {
            Duration::from_secs(30)
        }
    }

    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let _language = crate::i18n::scope(self.state.language);
        let ctx = ui.ctx().clone();
        let _hues = crate::theme::hue_scope(&ctx);
        let App {
            backend,
            state,
            tray,
            frames,
        } = self;
        state.display.apply(&ctx, &mut state.applied_display);
        let epoch = wtm_core::window::accent_change_epoch();
        let focused = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let regained_focus = focused && !state.window_focused;
        state.window_focused = focused;
        if state.accent_epoch != Some(epoch) || regained_focus {
            state.accent_epoch = Some(epoch);
            if crate::theme::sync_system_accent(&ctx) {
                ctx.request_repaint();
            }
        }
        // Before the data is locked: the monitor's window reads it too.
        state
            .desktop_monitor
            .show(&ctx, backend.shared_data(), &backend.window);
        let frame_start = Instant::now();
        let mut data = backend.data();
        let data_ready = Instant::now();
        if let Some(page) = frames.bench_page() {
            state.tab = NAV[page].0;
            ctx.request_repaint();
        }
        // Freshness must age even if the worker is blocked or stops repainting.
        ctx.request_repaint_after(Duration::from_secs(crate::experience::cadence(
            &ctx,
            backend.window.load(std::sync::atomic::Ordering::Relaxed),
        )));
        if let Some(tray) = tray.as_mut() {
            tray.localize();
        }
        let service_mode = matches!(data.mode, Mode::Service { .. });
        let history_session = service_mode.then_some(data.service_session);
        if state.history_session != history_session {
            state.history_session = history_session;
            state.history_dirty = true;
            state.performance.history.reset_request();
        }
        data.alert_watch.settings = state.alerts;
        data.container_alerts.set_settings(state.container_alerts);
        data.temperature_alerts
            .set_settings(state.temperature_alerts);
        data.mark_programs = state.processes.marks;
        // Freeing memory may start from the status bar on any page, or from
        // the tray while the window is hidden.
        if let Some(result) = state.toolkit.poll_memory() {
            let message = match result {
                Ok((freed, apps)) => (
                    EventLevel::Info,
                    crate::i18n::format(
                        "Freed {0} of memory from {1} apps",
                        &[format_bytes(freed as f64), apps.to_string()],
                    ),
                ),
                Err(error) => (
                    EventLevel::Error,
                    crate::i18n::format("Cannot free memory: {0}", &[error]),
                ),
            };
            if std::mem::take(&mut state.memory_from_tray)
                && backend
                    .notifications
                    .load(std::sync::atomic::Ordering::Relaxed)
            {
                backend.send(UiCommand::Notify(message.0, message.1.clone()));
            }
            data.message = Some(message);
        }
        if crate::tray::take_free_memory_request(&ctx)
            && !state.toolkit.freeing_memory()
            && let Some(snap) = &data.snapshot
        {
            state.toolkit.free_memory(&ctx, &snap.processes);
            state.memory_from_tray = true;
        }
        if std::mem::take(&mut state.background_start) && data.alert_watch.active.is_none() {
            let window = backend.window.load(std::sync::atomic::Ordering::Relaxed);
            // Glow shows the window after the first paint, then applies this
            // command. Preserve a window already raised by a native show.
            if window == 0 || !wtm_core::window::is_visible(window) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }
        // Native creation/minimization can briefly leave no client area.
        // Keep visibility handling above, but defer page layout until there
        // is room for grids to subtract their gutters safely.
        let available = ui.available_size();
        if available.x <= 0.0 || available.y <= 0.0 {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        let mut intents = Vec::new();
        let mut service_cmds: Vec<UiCommand> = Vec::new();
        if let Some(path) =
            ctx.input(|i| i.raw.dropped_files.first().map(|f| f.path().to_path_buf()))
        {
            state.tab = Tab::Disks;
            state.disks_locks = true;
            state.file_locks.dropped(&path, &ctx);
        }

        if state.check_updates
            && state
                .last_update_check
                .is_none_or(|t| t.elapsed() >= UPDATE_CHECK_EVERY)
        {
            state.last_update_check = Some(Instant::now());
            service_cmds.push(UiCommand::CheckUpdate);
        }
        // Before the pages: a text field that Esc just left keeps it.
        shortcuts(&ctx, state);
        update_bar(ui, &data, state, &mut service_cmds);

        let window_width = ui.ctx().content_rect().width();
        let inspector = state.tab == Tab::Processes
            && data.snapshot.is_some()
            && state
                .inspector_mode
                .visible(window_width, state.processes.selected.is_some());
        // Narrow windows get the icon-only rail unless the user chose, and
        // whenever the labels would leave the process table too little room
        // beside the inspector.
        let budget = workspace_budget(
            window_width,
            state.nav_collapsed,
            inspector,
            nav_width(&ctx),
        );
        let collapsed = budget.nav_collapsed;
        egui::Panel::left("nav")
            .frame(crate::theme::surface(ui))
            .resizable(false)
            .exact_size(if collapsed { NAV_RAIL } else { nav_width(&ctx) })
            .show(ui, |ui| {
                // Lay the pinned Settings footer out first from the bottom up
                // so it keeps its real height across density and scale changes,
                // while leaving the panel's spacing intact for the scroll area.
                let spacing = ui.spacing().item_spacing;
                ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    egui::Frame::new()
                        .inner_margin(egui::Margin::symmetric(0, 6))
                        .show(ui, |ui| {
                            if crate::navigation::row(
                                ui,
                                crate::navigation::Icon::Settings,
                                crate::i18n::tr("Settings"),
                                state.tab == Tab::Settings,
                                collapsed,
                            )
                            .clicked()
                            {
                                state.tab = Tab::Settings;
                            }
                        });
                    crate::theme::divider(ui);
                    let available = ui.available_size();
                    let remaining = egui::vec2(available.x.max(0.0), available.y.max(0.0));
                    ui.allocate_ui_with_layout(
                        remaining,
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.spacing_mut().item_spacing = spacing;
                            egui::ScrollArea::vertical()
                                .id_salt("nav_scroll")
                                .auto_shrink([false, false])
                                .show(ui, |ui| nav(ui, state, collapsed));
                        },
                    );
                });
            });
        egui::Panel::bottom("status")
            .frame(crate::theme::surface(ui).inner_margin(egui::Margin::symmetric(10, 4)))
            .show(ui, |ui| {
                // One line: the actions keep their size at the right and the
                // facts on the left share what is left, the CPU and memory
                // summary shortened first. A message goes beside them while
                // there is room for it, else on a line of its own.
                ui.spacing_mut().item_spacing = egui::vec2(10.0, 5.0);
                ui.style_mut().override_font_id = Some(egui::FontId::proportional(12.0));
                let message = data.message.as_ref().map(|(level, text)| {
                    (level_color(ui, *level), crate::i18n::message(text).into_owned())
                });
                let mut message_below = false;
                ui.horizontal(|ui| {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        // Right to left: the last action first. Icons on a
                        // narrow window, so the facts keep their room in
                        // every language.
                        let narrow = ui.ctx().content_rect().width() < NAV_AUTO_COLLAPSE;
                        let action = |ui: &mut Ui, glyph: char, label: &str| {
                            if narrow {
                                crate::theme::icon_button(ui, true, glyph, label)
                            } else {
                                ui.small_button(label)
                            }
                        };
                        if !data.elevated
                            && action(
                                ui,
                                crate::theme::icon::ADMIN,
                                crate::i18n::tr("Restart as administrator"),
                            )
                            .on_hover_text(crate::i18n::tr(
                                "Control every process, including those of other users and services",
                            ))
                            .clicked()
                        {
                            service_cmds.push(UiCommand::RestartElevated);
                        }
                        if state.tab == Tab::Processes {
                            state.inspector_mode.menu(ui);
                        }
                        // One click from any page; the RAM Cleaner shows
                        // what it freed.
                        let freeing = state.toolkit.freeing_memory();
                        let label = crate::i18n::tr("Free memory now");
                        let free = if narrow {
                            crate::theme::icon_button(
                                ui,
                                !freeing && data.snapshot.is_some(),
                                crate::theme::icon::MEMORY,
                                label,
                            )
                        } else {
                            ui.add_enabled(
                                !freeing && data.snapshot.is_some(),
                                egui::Button::new(label).small(),
                            )
                        }
                        .on_hover_text(crate::i18n::tr(
                            "Trim the working sets of running apps to free RAM. Right-click to open the RAM Cleaner.",
                        ));
                        if free.clicked()
                            && let Some(snap) = &data.snapshot
                        {
                            state.toolkit.free_memory(ui.ctx(), &snap.processes);
                        }
                        free.context_menu(|ui| {
                            if ui.button(crate::i18n::tr("Open RAM Cleaner")).clicked() {
                                state.toolkit.open_subtab(crate::toolkit_view::RAM_CLEANER);
                                state.tab = Tab::Toolkit;
                                ui.close();
                            }
                        });
                        if freeing {
                            ui.spinner();
                        }
                        if action(ui, crate::theme::icon::RUN, crate::i18n::tr("Run new task"))
                            .on_hover_text(crate::i18n::tr(
                                "Start a program, folder, document or website",
                            ))
                            .clicked()
                        {
                            state.run_task = Some((String::new(), false));
                        }
                        if !data.kill_list.is_empty()
                            && ui
                                .small_button(
                                    RichText::new(crate::i18n::tr("🚨 Panic"))
                                        .strong()
                                        .color(crate::theme::text_color(ui, bad())),
                                )
                                .on_hover_text(crate::i18n::tr(
                                    "End everything on the kill list (Ctrl+Shift+K)",
                                ))
                                .clicked()
                        {
                            state.panic = true;
                        }
                        ui.separator();
                        ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                            // Facts that still do not fit are cut at the actions.
                            ui.set_clip_rect(ui.clip_rect().intersect(ui.max_rect()));
                            ui.weak(concat!("v", env!("CARGO_PKG_VERSION")));
                            crate::theme::divider(ui);
                            mode_badge(
                                ui,
                                data.mode,
                                crate::backend::service_problem(data.service_error.as_deref()),
                                stale_age(&data, Instant::now()),
                            );
                            // A narrow window leaves the age of current data
                            // to the CPU and memory summary's room; data out
                            // of date still says so.
                            let now = Instant::now();
                            let narrow = ui.ctx().content_rect().width() < NAV_AUTO_COLLAPSE;
                            if !matches!(state.tab, Tab::Hardware | Tab::InstalledApps)
                                && !(narrow
                                    && matches!(
                                        data.sample_freshness(now),
                                        crate::backend::SampleFreshness::Current(_)
                                    ))
                            {
                                data_age(ui, &data, now);
                            }
                            if let Some(game) = data.status.as_ref().and_then(|s| s.game.as_ref())
                            {
                                ui.label(
                                    RichText::new(crate::i18n::tr("▶ Game mode"))
                                        .color(crate::theme::text_color(ui, crate::theme::gpu()))
                                        .strong(),
                                )
                                .on_hover_text(crate::overview::game_text(game));
                            }
                            if let Some(rescue) =
                                data.status.as_ref().and_then(|s| s.rescue_core.as_ref())
                            {
                                ui.label(
                                    RichText::new(crate::i18n::tr("⛨ Rescue core"))
                                        .color(crate::theme::text_color(ui, crate::theme::cpu()))
                                        .strong(),
                                )
                                .on_hover_text(crate::overview::rescue_text(rescue));
                            }
                            // Room the message wants beside the facts: all of
                            // it, or enough to read its start.
                            let wanted = message.as_ref().map_or(0.0, |(_, text)| {
                                let width = ui
                                    .painter()
                                    .layout_no_wrap(
                                        text.clone(),
                                        egui::FontId::proportional(12.0),
                                        Color32::WHITE,
                                    )
                                    .size()
                                    .x;
                                width.min(STATUS_MESSAGE_MIN_WIDTH) + 10.0
                            });
                            // The message beside the facts when its start
                            // fits, else below; the summary gets the rest.
                            let mut room = ui.available_width();
                            if message.is_some() {
                                if room >= wanted {
                                    room -= wanted;
                                } else {
                                    message_below = true;
                                }
                            }
                            if let Some(s) = &data.snapshot {
                                let cpu = format!("{:.0}", s.system.cpu_percent);
                                let used = format_bytes(s.system.memory_used() as f64);
                                let total = format_bytes(s.system.memory_total as f64);
                                let summary = crate::i18n::format(
                                    "CPU {0}%   Memory {1} / {2}",
                                    &[cpu.clone(), used.clone(), total.clone()],
                                );
                                // Shorter forms when the whole summary does
                                // not fit, so the numbers stay readable.
                                let [short, shortest] = status_summary_short(&cpu, &used, &total);
                                let shown = [summary.clone(), short]
                                    .into_iter()
                                    .find(|text| {
                                        ui.painter()
                                            .layout_no_wrap(
                                                text.clone(),
                                                egui::FontId::proportional(12.0),
                                                Color32::WHITE,
                                            )
                                            .size()
                                            .x
                                            <= room
                                    })
                                    .unwrap_or(shortest);
                                // Shortened, but not to a lone ellipsis.
                                if room >= STATUS_SUMMARY_MIN_WIDTH {
                                    ui.scope(|ui| {
                                        ui.set_max_width(room);
                                        ui.add(egui::Label::new(&shown).truncate())
                                            .on_hover_text(&summary);
                                    });
                                }
                            }
                            if let Some((color, text)) = &message
                                && !message_below
                            {
                                ui.add(
                                    egui::Label::new(RichText::new(text).color(*color)).truncate(),
                                )
                                .on_hover_text(text);
                            }
                        });
                    });
                });
                if message_below && let Some((color, text)) = &message {
                    ui.add(egui::Label::new(RichText::new(text).color(*color)).truncate())
                        .on_hover_text(text);
                }
            });
        // Only the process table shows them; rebuilt once per data update.
        let labels_key = (data.revision, state.language);
        let (managed, labels_valid): (ManagedMap, bool) = match state.limit_labels.take() {
            Some((key, labels)) if key == labels_key => (labels, true),
            _ if state.tab == Tab::Processes => (limit_labels(data.status.as_ref()), true),
            _ => (ManagedMap::new(), false),
        };

        if state.tab == Tab::Processes && state.resource_strip {
            egui::Panel::top("process_workspace_header")
                .frame(crate::theme::surface(ui))
                .show(ui, |ui| {
                    crate::theme::workspace(ui, |ui| {
                        if stale_age(&data, Instant::now()).is_some() {
                            ui.multiply_opacity(STALE_OPACITY);
                        }
                        if let Some(resource) =
                            crate::resource_strip::show(ui, &data, state.display.band)
                        {
                            state.performance_focus = Some(resource);
                            state.tab = Tab::Performance;
                        }
                    });
                });
        }

        // Dragged far past its narrowest, the inspector closes when the
        // drag ends, and stays at its narrowest until then.
        let resize = ui
            .ctx()
            .read_response(ui.scope_id().with("details").with("__resize"))
            .filter(|r| r.dragged() || r.drag_stopped());
        let edge = ui.available_rect_before_wrap().right();
        let closing = resize
            .as_ref()
            .and_then(egui::Response::interact_pointer_pos)
            .is_some_and(|pointer| edge - pointer.x < INSPECTOR_CLOSE);
        let closed = inspector && closing && resize.as_ref().is_some_and(|r| r.drag_stopped());
        if closed {
            state.inspector_mode = crate::workspace_inspector::Mode::Hidden;
        }

        // Re-checked: a page chosen in the navigation this frame has no
        // inspector.
        if inspector
            && !closed
            && state.tab == Tab::Processes
            && let Some(snap) = &data.snapshot
        {
            let selected = state.processes.selected.clone();
            // Never so narrow that its facts wrap to a word a line, nor so
            // wide that the table beside it loses its last columns.
            let shown = egui::Panel::right("details")
                .frame(crate::theme::surface(ui).inner_margin(crate::theme::CONTENT_PADDING))
                .resizable(true)
                // Room for its actions on one line.
                .default_size(410.0)
                .size_range(budget.inspector)
                .show(ui, |ui| {
                    ui.add_space(0.0);
                    let close_label = crate::i18n::tr(if selected.is_some() {
                        "Close details"
                    } else {
                        "Close system overview"
                    });
                    let close = ui
                        .horizontal(|ui| {
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                let response = ui.add(
                                    egui::Button::new(RichText::new("×").size(18.0))
                                        .frame(false)
                                        .min_size(egui::vec2(24.0, 24.0)),
                                );
                                response.widget_info(|| {
                                    egui::WidgetInfo::labeled(
                                        egui::Role::Button,
                                        response.enabled(),
                                        close_label,
                                    )
                                });
                                response
                                    .on_hover_text(if selected.is_some() {
                                        format!("{close_label} (Esc)")
                                    } else {
                                        close_label.into()
                                    })
                                    .clicked()
                            })
                            .inner
                        })
                        .inner;
                    if close {
                        if selected.is_some() {
                            state.processes.selected = None;
                        } else {
                            state.inspector_mode = crate::workspace_inspector::Mode::Hidden;
                        }
                    }
                    // Text wraps at the panel's width; anything that cannot
                    // (a long path or service list) scrolls inside the panel
                    // instead of widening it past its range over the table.
                    let mut area = egui::ScrollArea::both()
                        .auto_shrink([false, true])
                        .id_salt((
                            "process_details",
                            selected.as_ref().map(|p| (p.pid, p.create_time)),
                        ));
                    if let Some(y) = crate::theme::take_scroll(ui, "process_details") {
                        area = area.vertical_scroll_offset(y);
                    }
                    let out = area.show(ui, |ui| {
                        if let Some(sel) = &selected {
                            details_panel(ui, &data, snap, sel, &mut intents);
                        } else {
                            if crate::workspace_inspector::show(ui, &data) {
                                state.ai.open_system();
                            }
                        }
                    });
                    let fill = ui.visuals().panel_fill;
                    crate::theme::more_below(ui, "process_details", &out, fill);
                });
            if closing {
                let rect = shown.response.rect;
                let painter = ui.painter().with_clip_rect(rect);
                painter.rect_filled(rect, 0.0, ui.visuals().panel_fill.gamma_multiply(0.9));
                painter.text(
                    rect.center(),
                    egui::Align2::CENTER_CENTER,
                    crate::i18n::tr("Release to close"),
                    egui::FontId::proportional(15.0),
                    ui.visuals().strong_text_color(),
                );
            }
        }

        egui::CentralPanel::default()
            .frame(crate::theme::surface(ui))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                let now = Instant::now();
                if !matches!(state.tab, Tab::Hardware | Tab::InstalledApps) {
                    stale_banner(ui, &data, now);
                }
                // Values that stopped updating must not pass for live ones.
                if !matches!(state.tab, Tab::Hardware | Tab::InstalledApps)
                    && stale_age(&data, now).is_some()
                {
                    ui.multiply_opacity(STALE_OPACITY);
                }
                if state.tab == Tab::Settings {
                    crate::settings::page_bar(ui, &mut state.config.page);
                }
                let scroll_page = match state.tab {
                    Tab::Settings => state.config.page.scrolls(),
                    Tab::Disks => state.disks_locks || !state.disks.analysis_open(),
                    _ => matches!(
                        state.tab,
                        Tab::Overview
                            | Tab::Sensors
                            | Tab::Governor
                            | Tab::Limits
                            | Tab::Cores
                            | Tab::AppPower
                            | Tab::KillList
                            | Tab::Hardware
                            | Tab::InstalledApps
                    ),
                };
                let page_id = state.tab.label();
                let settings_page = state.config.page;
                let mut content = |ui: &mut Ui| match state.tab {
                    Tab::Hardware => {
                        ui.horizontal_wrapped(|ui| {
                            crate::theme::choice(
                                ui,
                                &mut state.hardware_devices,
                                false,
                                crate::i18n::tr("Specifications"),
                            );
                            crate::theme::choice(
                                ui,
                                &mut state.hardware_devices,
                                true,
                                crate::i18n::tr("Devices and health"),
                            );
                        });
                        if state.hardware_devices {
                            state.devices.show(ui);
                        } else {
                            crate::inventory::specifications(ui);
                        }
                    }
                    Tab::InstalledApps => {
                        ui.horizontal_wrapped(|ui| {
                            crate::theme::choice(
                                ui,
                                &mut state.applications_page,
                                0,
                                crate::i18n::tr("Desktop apps"),
                            );
                            crate::theme::choice(
                                ui,
                                &mut state.applications_page,
                                1,
                                crate::i18n::tr("Store apps"),
                            );
                            crate::theme::choice(
                                ui,
                                &mut state.applications_page,
                                2,
                                crate::i18n::tr("Package updates"),
                            );
                        });
                        let settings = if state.applications_page == 0 {
                            state.installed_apps.show(ui)
                        } else {
                            state.packages.show(ui, state.applications_page == 1)
                        };
                        if settings {
                            service_cmds.push(UiCommand::Run {
                                line: "ms-settings:appsfeatures".into(),
                                elevated: false,
                            });
                        }
                    }
                    Tab::Processes => match &data.snapshot {
                        Some(snap) => {
                            // Numbered as on the Performance page, else by LUID.
                            let gpu_order: Vec<String> = if data.perf_facts.gpus.is_empty() {
                                snap.system.gpus.iter().map(|g| g.luid.clone()).collect()
                            } else {
                                data.perf_facts
                                    .gpus
                                    .iter()
                                    .map(|g| g.luid.clone())
                                    .collect()
                            };
                            let extra = crate::processes::Extra {
                                topology: data.cpu_topology.as_ref(),
                                labels: &managed,
                                command_lines: &data.command_lines,
                                image_paths: &data.image_paths,
                                descriptions: &data.descriptions,
                                icons: &data.icons,
                                hung: &data.hung,
                                facts: &data.facts,
                                versions: &data.versions,
                                services: &data.hosted_services,
                                gpu_order: &gpu_order,
                                gui_objects: &data.gui_objects,
                                publishers: &data.publishers,
                                trust: &data.trust,
                                process_states: &data.process_states,
                            };
                            // GDI and USER objects, I/O priority and
                            // efficiency mode are read only while shown.
                            if state.processes.visible.iter().any(|c| c.live()) {
                                data.gui_objects_wanted_ms.store(
                                    wtm_core::hardware::unix_ms(),
                                    std::sync::atomic::Ordering::Relaxed,
                                );
                            }
                            crate::theme::work_surface(ui, |ui| {
                                intents.extend(state.processes.ui_cached(
                                    ui,
                                    snap,
                                    &extra,
                                    data.revision,
                                ));
                            });
                        }
                        None => crate::theme::loading(ui, crate::i18n::tr("Loading processes…")),
                    },
                    Tab::Performance => performance_focused(
                        ui,
                        &data,
                        state.performance_focus.take(),
                        &mut state.charts,
                        &mut state.performance,
                    ),
                    Tab::Disks => {
                        ui.horizontal_wrapped(|ui| {
                            crate::theme::choice(
                                ui,
                                &mut state.disks_locks,
                                false,
                                crate::i18n::tr("Disk usage"),
                            );
                            crate::theme::choice(
                                ui,
                                &mut state.disks_locks,
                                true,
                                crate::i18n::tr("File owners"),
                            );
                        });
                        if state.disks_locks {
                            if let Some(process) = state.file_locks.show(ui) {
                                intents.push(Intent::Reveal(process));
                            }
                        } else {
                            if let Some(process) =
                                crate::disks_tab::disks_tab(ui, &data, &mut state.disks)
                            {
                                intents.push(Intent::Reveal(process));
                            }
                        }
                    }
                    Tab::Sensors => {
                        service_cmds.extend(crate::sensors::sensors(ui, &data, &mut state.sensors))
                    }
                    Tab::Governor => {
                        ui.horizontal_wrapped(|ui| {
                            crate::theme::choice(
                                ui,
                                &mut state.governor_rules,
                                false,
                                crate::i18n::tr("Protection status"),
                            );
                            crate::theme::choice(
                                ui,
                                &mut state.governor_rules,
                                true,
                                crate::i18n::tr("Rules and profiles"),
                            );
                        });
                        if state.governor_rules {
                            if let Some(cmd) = state.rules.show(ui, &data) {
                                service_cmds.push(cmd);
                            }
                        } else {
                            governor(ui, &data, &mut intents);
                        }
                    }
                    Tab::Containers => {
                        crate::container_alerts::notices(ui, &mut data.container_alerts);
                        let data = &mut *data;
                        crate::containers::show_with(
                            ui,
                            &data.docker,
                            Some(&mut data.container_history),
                            &mut state.containers,
                        )
                    }
                    Tab::Events => intents.extend(events(ui, &data, &mut state.events)),
                    Tab::History => {
                        ui.horizontal_wrapped(|ui| {
                            crate::theme::choice(
                                ui,
                                &mut state.history_incidents,
                                false,
                                crate::i18n::tr("Application trends"),
                            );
                            crate::theme::choice(
                                ui,
                                &mut state.history_incidents,
                                true,
                                crate::i18n::tr("Recorded incidents"),
                            );
                        });
                        if state.history_incidents {
                            if let Some(process) = state.incidents.show(ui, &data) {
                                intents.push(Intent::Reveal(process));
                            }
                        } else {
                            if views::app_history(ui, &data, &mut state.history) {
                                state.history_dirty = true;
                            }
                            if let Some((app, cores)) = state.history.limit_request.take() {
                                state.limits.prefill_cores(&app, cores);
                                state.tab = Tab::Limits;
                            }
                        }
                    }
                    Tab::Startup => {
                        if let Some(cmd) = views::startup(
                            ui,
                            &data,
                            &mut state.selected_startup,
                            &mut state.startup_filter,
                        ) {
                            service_cmds.push(cmd);
                        }
                    }
                    Tab::Users => {
                        if let Some((id, user, op)) = views::users(ui, &data) {
                            if op == crate::backend::SessionOp::Message {
                                let me = std::env::var("USERNAME").unwrap_or_default();
                                let title = crate::i18n::format("Message from {0}", &[me]);
                                state.compose_message = Some((id, user, title, String::new()));
                            } else {
                                state.confirm_session = Some((id, user, op));
                            }
                        }
                    }
                    Tab::Overview => {
                        let (cmds, more) =
                            crate::overview::overview(ui, &data, &state.overview_layout);
                        service_cmds.extend(cmds);
                        intents.extend(more);
                    }
                    Tab::Toolkit => {
                        let procs = data
                            .snapshot
                            .as_ref()
                            .map(|s| s.processes.as_slice())
                            .unwrap_or(&[]);
                        state.toolkit.show(ui, procs);
                    }
                    Tab::About => {
                        let ctx = ui.ctx().clone();
                        let diagnostics = || crate::diagnostics::for_window(&data, &ctx);
                        let bar_hidden = matches!(
                            &data.update,
                            crate::backend::UpdateState::Available(r)
                                if state.update_later
                                    || state.skip_version.as_deref() == Some(&r.tag)
                        );
                        match crate::about::about(
                            ui,
                            &data.update,
                            bar_hidden,
                            frames.summary(),
                            &diagnostics,
                        ) {
                            crate::about::Asked::CheckForUpdates => {
                                state.last_update_check = Some(Instant::now());
                                service_cmds.push(UiCommand::CheckUpdate);
                            }
                            crate::about::Asked::ShowUpdate => {
                                state.update_later = false;
                                state.skip_version = None;
                            }
                            crate::about::Asked::SupportBundle => {
                                state.support_bundle = Some(Default::default());
                            }
                            crate::about::Asked::Nothing => {}
                        }
                    }
                    Tab::Limits => {
                        service_cmds.extend(crate::limits_tab::limits_tab(
                            ui,
                            &data,
                            &mut state.limits,
                        ));
                    }
                    Tab::Cores => {
                        service_cmds.extend(crate::cores_view::cores_tab(
                            ui,
                            &data,
                            &mut state.cores,
                        ));
                    }
                    Tab::AppPower => {
                        service_cmds.extend(crate::app_power_view::app_power_tab(
                            ui,
                            &data,
                            &mut state.app_power,
                        ));
                    }
                    Tab::KillList => {
                        service_cmds.extend(crate::kill_tab::kill_tab(
                            ui,
                            &data,
                            &mut state.kill,
                            &mut state.panic,
                        ));
                    }
                    Tab::Settings => match state.config.page {
                        crate::settings::Page::Appearance => {
                            crate::theme::option_group(ui, crate::i18n::tr("Language and theme"));
                            language_settings(ui, state, crate::i18n::save);
                            theme_settings(ui);
                            crate::theme::accent_settings(ui);
                            crate::preferences::appearance(
                                ui,
                                &mut state.display,
                                &mut state.nav_collapsed,
                            );
                            crate::theme::option_group(ui, crate::i18n::tr("Overview"));
                            if ui
                                .button(crate::i18n::tr("Customize Overview…"))
                                .on_hover_text(crate::i18n::tr("Choose the cards and their order"))
                                .clicked()
                            {
                                state.overview_editor = Some(crate::overview_layout::Editor::new(
                                    &state.overview_layout,
                                ));
                            }
                        }
                        crate::settings::Page::Processes => {
                            if crate::preferences::processes(
                                ui,
                                &mut state.display,
                                &mut state.resource_strip,
                                &mut state.inspector_mode,
                                &mut state.processes,
                            ) {
                                state.processes.open_column_editor();
                                state.tab = Tab::Processes;
                            }
                        }
                        crate::settings::Page::Charts => {
                            crate::preferences::charts(ui, &mut state.charts)
                        }
                        crate::settings::Page::Window => {
                            // The tray menu also toggles notifications.
                            let notifications = &backend.notifications;
                            state.notifications =
                                notifications.load(std::sync::atomic::Ordering::Relaxed);
                            if let Some(command) = window_settings(ui, state, &data) {
                                backend.send(command);
                            }
                            notifications
                                .store(state.notifications, std::sync::atomic::Ordering::Relaxed);
                            state.desktop_monitor.settings(ui);
                            // Number icons live beside the tray icon.
                            if ui
                                .add_enabled_ui(state.tray_icon, |ui| {
                                    crate::numeric_tray::settings(
                                        ui,
                                        &mut state.numeric_tray,
                                        &data,
                                    )
                                })
                                .inner
                            {
                                state.tab = Tab::Sensors;
                            }
                        }
                        crate::settings::Page::Telegram => {
                            service_cmds.extend(crate::telegram_settings::telegram(
                                ui,
                                &data,
                                &mut state.telegram,
                            ));
                        }
                        crate::settings::Page::Ai => {
                            crate::ai_assistant::settings(ui, &mut state.ai_settings);
                        }
                        crate::settings::Page::Service | crate::settings::Page::File => {
                            service_cmds.extend(crate::settings::settings(
                                ui,
                                &data,
                                &mut state.config,
                            ));
                        }
                    },
                    Tab::Services => {
                        let mut command = service_bar(ui, &data, state.selected_service.as_deref());
                        if let Some(service) =
                            views::services(ui, &data, &mut state.services_filter, &mut command)
                        {
                            state.selected_service = Some(service.name);
                        }
                        match command {
                            Some(UiCommand::Service { name, op })
                                if Change::needs_confirming(op) =>
                            {
                                let display = data
                                    .services
                                    .as_ref()
                                    .and_then(|r| r.as_ref().ok())
                                    .and_then(|list| list.iter().find(|s| s.name == name))
                                    .map_or_else(|| name.clone(), |s| s.display_name.clone());
                                state.confirm_change = Some(Change::Service { name, display, op });
                            }
                            Some(cmd) => service_cmds.push(cmd),
                            None => {}
                        }
                    }
                    Tab::Network => {
                        let only = state
                            .processes
                            .selected
                            .clone()
                            .filter(|r| state.network_all_for.as_ref() != Some(r));
                        match views::network(ui, &data, &mut state.network_filter, only.as_ref()) {
                            Some(views::NetworkAction::Close(local, remote)) => {
                                service_cmds.push(UiCommand::CloseConnection { local, remote });
                            }
                            Some(views::NetworkAction::Unblock(path)) => {
                                service_cmds.push(UiCommand::Firewall { path, block: false });
                            }
                            Some(views::NetworkAction::Reveal(process)) => {
                                intents.push(Intent::Reveal(process))
                            }
                            Some(views::NetworkAction::ShowAll) => {
                                state.network_all_for = state.processes.selected.clone();
                            }
                            None => {}
                        }
                    }
                    Tab::Ports => {
                        crate::ports_tab::ports_tab(ui, &data, &mut state.ports, &mut intents);
                    }
                };
                let mut page_content = |ui: &mut Ui| {
                    crate::theme::workspace(ui, &mut content);
                };
                if scroll_page {
                    let mut area = egui::ScrollArea::vertical()
                        .id_salt(("page", page_id, settings_page))
                        .auto_shrink([false, false]);
                    if let Some(y) = crate::theme::take_scroll(ui, page_id) {
                        area = area.vertical_scroll_offset(y);
                    }
                    let out = area.show(ui, &mut page_content);
                    crate::theme::more_below(ui, page_id, &out, ui.visuals().panel_fill);
                } else {
                    page_content(ui);
                }
            });
        if labels_valid {
            state.limit_labels = Some((labels_key, managed));
        }

        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::F1)) {
            state.experience.help = true;
        }
        if let Some(destination) = state.experience.overlays(&ctx) {
            use crate::experience::Destination;
            match destination {
                Destination::Overview => state.tab = Tab::Overview,
                Destination::Hardware => {
                    state.tab = Tab::Hardware;
                    state.hardware_devices = true;
                }
                Destination::Applications => {
                    state.tab = Tab::InstalledApps;
                }
                Destination::Rules => {
                    state.tab = Tab::Governor;
                    state.governor_rules = true;
                }
                Destination::History => {
                    state.tab = Tab::History;
                    state.history_incidents = true;
                }
            }
        }
        quick_navigation(&ctx, state);
        state.installed_apps.dialog(&ctx);
        if crate::ai_assistant::chat_window(&ctx, &mut state.ai) {
            state.tab = Tab::Settings;
            state.config.page = crate::settings::Page::Ai;
        }
        match crate::find_view::window(&ctx, &mut state.processes.find, &data) {
            Some(crate::find_view::FindAction::Search(query)) => {
                backend.send(UiCommand::Find(Some(query)));
            }
            Some(crate::find_view::FindAction::Stop) => backend.send(UiCommand::Find(None)),
            Some(crate::find_view::FindAction::Select(target)) => {
                // Only the process that was found: its ID may since belong
                // to another.
                if crate::find_view::still_running(&data, &target) {
                    // As any other way of showing a process: its details are
                    // loaded and its row is shown whatever the list filters.
                    intents.push(Intent::Reveal(target));
                    state.processes.find.open = false;
                    state.processes.find.note = None;
                } else {
                    state.processes.find.note = Some("That process has exited.");
                }
            }
            None => {}
        }
        if let Some((target, command)) = state.confirm.clone() {
            let modal = egui::Modal::new(egui::Id::unique("confirm"))
        .frame(crate::theme::dialog_frame(&ctx))
        .show(&ctx, |ui| {
                ui.heading(describe(command));
                let values = [
                    describe(command),
                    target.name.clone(),
                    target.pid.to_string(),
                ];
                ui.label(if command == Command::Suspend {
                    crate::i18n::format(
                        "{0} \"{1}\" (PID {2})? Its windows stop responding and it does no work until it is resumed. Programs waiting for it may also stop responding.",
                        &values,
                    )
                } else if command == Command::Priority(wtm_core::control::PriorityClass::Realtime) {
                    crate::i18n::format(
                        "{0} \"{1}\" (PID {2})? A realtime process runs before Windows itself, so a busy one can make the mouse, keyboard and disk stop responding. Windows gives High instead unless RustWTM runs as administrator or through its service.",
                        &values,
                    )
                } else {
                    crate::i18n::format(
                        "{0} \"{1}\" (PID {2})? Unsaved data in that program will be lost.",
                        &values,
                    )
                });
                ui.add_space(0.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(
                            RichText::new(describe(command))
                                .color(crate::theme::text_color(ui, bad())),
                        )
                        .clicked()
                    {
                        intents.push(Intent::Command(target.clone(), command));
                        state.confirm = None;
                    }
                    if ui.button(crate::i18n::tr("Cancel")).clicked() {
                        state.confirm = None;
                    }
                });
            });
            if modal.should_close() {
                state.confirm = None;
            }
        }

        if let Some((id, user, op)) = state.confirm_session.clone() {
            use crate::backend::SessionOp;
            let (title, warning) = match op {
                SessionOp::Disconnect => (
                    crate::i18n::tr("Disconnect"),
                    crate::i18n::tr(
                        "Their programs keep running; they can sign in again to continue.",
                    ),
                ),
                SessionOp::SignOff => (
                    crate::i18n::tr("Sign off"),
                    crate::i18n::tr("Their programs close and unsaved work is lost."),
                ),
                // Written in its own dialog below, never confirmed here.
                SessionOp::Message => (crate::i18n::tr("Send message"), ""),
            };
            let modal = egui::Modal::new(egui::Id::unique("confirm_session"))
                .frame(crate::theme::dialog_frame(&ctx))
                .show(&ctx, |ui| {
                    ui.heading(title);
                    ui.label({
                        crate::i18n::format(
                            "{0} {1} (session {2})? {3}",
                            &[
                                title.to_string(),
                                user.to_string(),
                                format!("{}", id),
                                warning.to_string(),
                            ],
                        )
                    });
                    ui.add_space(0.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(RichText::new(title).color(crate::theme::text_color(ui, bad())))
                            .clicked()
                        {
                            service_cmds.push(UiCommand::Session { id, op });
                            state.confirm_session = None;
                        }
                        if ui.button(crate::i18n::tr("Cancel")).clicked() {
                            state.confirm_session = None;
                        }
                    });
                });
            if modal.should_close() {
                state.confirm_session = None;
            }
        }

        if let Some((id, user, mut title, mut text)) = state.compose_message.take() {
            let mut keep = true;
            let modal = egui::Modal::new(egui::Id::unique("compose_message"))
                .frame(crate::theme::dialog_frame(&ctx))
                .show(&ctx, |ui| {
                    ui.heading(crate::i18n::tr("Send message"));
                    ui.label(crate::i18n::format(
                        "To {0} (session {1}). It appears on their screen.",
                        &[user.clone(), id.to_string()],
                    ));
                    let title_label = ui.label(crate::i18n::tr("Message title"));
                    ui.add(
                        egui::TextEdit::singleline(&mut title)
                            .char_limit(wtm_sys::sessions::MESSAGE_TITLE_MAX)
                            .desired_width(360.0),
                    )
                    .labelled_by(title_label.id);
                    let text_label = ui.label(crate::i18n::tr("Message"));
                    ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .char_limit(wtm_sys::sessions::MESSAGE_TEXT_MAX)
                            .desired_rows(4)
                            .desired_width(360.0),
                    )
                    .labelled_by(text_label.id);
                    ui.add_space(0.0);
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                !text.trim().is_empty(),
                                egui::Button::new(crate::i18n::tr("Send now")),
                            )
                            .clicked()
                        {
                            service_cmds.push(UiCommand::SendMessage {
                                id,
                                title: title.clone(),
                                text: text.clone(),
                            });
                            keep = false;
                        }
                        if ui.button(crate::i18n::tr("Cancel")).clicked() {
                            keep = false;
                        }
                    });
                });
            if keep && !modal.should_close() {
                state.compose_message = Some((id, user, title, text));
            }
        }

        if state.confirm_explorer {
            let modal = egui::Modal::new(egui::Id::unique("confirm_explorer"))
        .frame(crate::theme::dialog_frame(&ctx))
        .show(&ctx, |ui| {
                ui.heading(crate::i18n::tr("Restart Windows Explorer?"));
                ui.label(crate::i18n::tr(
                    "The taskbar, desktop and open folder windows close for a moment and come back. Programs keep running.",
                ));
                ui.add_space(0.0);
                ui.horizontal(|ui| {
                    if ui.button(crate::i18n::tr("Restart")).clicked() {
                        service_cmds.push(UiCommand::RestartExplorer);
                        state.confirm_explorer = false;
                    }
                    if ui.button(crate::i18n::tr("Cancel")).clicked() {
                        state.confirm_explorer = false;
                    }
                });
            });
            if modal.should_close() {
                state.confirm_explorer = false;
            }
        }

        if ctx.input(|i| i.modifiers.command && i.modifiers.shift && i.key_pressed(egui::Key::K)) {
            state.panic = true;
        }
        crate::alert::dialog(
            &ctx,
            &data,
            &mut state.alerts,
            &mut state.panic,
            &mut service_cmds,
            &mut intents,
        );
        crate::kill_tab::panic_dialog(&ctx, &data, &mut state.panic, &mut intents);

        if let Some(layout) = crate::overview_layout::show_editor(&ctx, &mut state.overview_editor)
        {
            state.overview_layout = layout;
        }
        if let Some(view) = &mut state.support_bundle {
            // Made when opened and when the choice changes, not each frame:
            // what is saved is what was shown.
            if view.needs_text() {
                let input = crate::support_bundle::from_window(&data, &ctx);
                view.set_text(crate::support_bundle::build(&input, view.options));
            }
            let owner = backend.window.load(std::sync::atomic::Ordering::Relaxed);
            if !crate::support_bundle::window(&ctx, view, owner) {
                state.support_bundle = None;
            }
        }

        if let Some((line, elevated)) = &mut state.run_task {
            let mut run = false;
            let mut close = false;
            let modal = egui::Modal::new(egui::Id::unique("run_task"))
                .frame(crate::theme::dialog_frame(&ctx))
                .show(&ctx, |ui| {
                    ui.heading(crate::i18n::tr("Run new task"));
                    ui.label(crate::i18n::tr(
                        "Type the name of a program, folder, document or website.",
                    ));
                    ui.add_space(0.0);
                    let edit = ui.add(
                        egui::TextEdit::singleline(line)
                            .hint_text(r"notepad, cmd, C:\Tools\app.exe --flag, https://…")
                            .desired_width(380.0),
                    );
                    // Ready to type as soon as the dialog opens.
                    if ui.memory(|m| m.focused().is_none()) && !edit.lost_focus() {
                        edit.request_focus();
                    }
                    run |= edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    ui.checkbox(
                        elevated,
                        crate::i18n::tr("Create this task with administrator rights"),
                    );
                    ui.add_space(0.0);
                    ui.horizontal(|ui| {
                        let ready = !line.trim().is_empty();
                        run |= ui
                            .add_enabled(ready, egui::Button::new(crate::i18n::tr("Run")))
                            .clicked();
                        close |= ui.button(crate::i18n::tr("Cancel")).clicked();
                    });
                });
            if run && !line.trim().is_empty() {
                service_cmds.push(UiCommand::Run {
                    line: line.trim().to_owned(),
                    elevated: *elevated,
                });
                close = true;
            }
            if close || modal.should_close() {
                state.run_task = None;
            }
        }

        if let Some(change) = state.confirm_change.clone() {
            let (title, question) = change.describe();
            let modal = egui::Modal::new(egui::Id::unique("confirm_change"))
                .frame(crate::theme::dialog_frame(&ctx))
                .show(&ctx, |ui| {
                    ui.heading(&title);
                    ui.label(question);
                    ui.add_space(0.0);
                    ui.horizontal(|ui| {
                        if ui
                            .button(
                                RichText::new(&title).color(crate::theme::text_color(ui, bad())),
                            )
                            .clicked()
                        {
                            service_cmds.push(change.command());
                            state.confirm_change = None;
                        }
                        if ui.button(crate::i18n::tr("Cancel")).clicked() {
                            state.confirm_change = None;
                        }
                    });
                });
            if modal.should_close() {
                state.confirm_change = None;
            }
        }

        if let Some((targets, command)) = state.confirm_many.clone() {
            let name = targets.first().map_or("", |t| t.name.as_str()).to_owned();
            // One app's instances, or different programs (e.g. on one port).
            let same = targets.iter().all(|t| t.name == name);
            let modal = egui::Modal::new(egui::Id::unique("confirm_many"))
        .frame(crate::theme::dialog_frame(&ctx))
        .show(&ctx, |ui| {
                if same && command == Command::Suspend {
                    ui.heading(format!("{} — {name}", describe(command)));
                    ui.label(crate::i18n::format(
                        "{0} all {1} processes of \"{2}\"? Its windows stop responding and it does no work until it is resumed. Programs waiting for it may also stop responding.",
                        &[describe(command), targets.len().to_string(), name.clone()],
                    ));
                } else if same {
                    ui.heading(format!("{} — {name}", describe(command)));
                    ui.label({ let __wtm_i18n_0 = &(describe(command)); let __wtm_i18n_1 = &(targets.len()); crate::i18n::format("{0} all {1} processes of \"{2}\"? Unsaved data in that program will be lost.", &[__wtm_i18n_0.to_string(), format!("{}", __wtm_i18n_1), name.to_string()]) });
                } else {
                    // Enough names to recognize the selection by.
                    const NAMED: usize = 20;
                    let mut list: Vec<String> = targets
                        .iter()
                        .take(NAMED)
                        .map(|t| format!("{} ({})", t.name, t.pid))
                        .collect();
                    if targets.len() > NAMED {
                        list.push("…".into());
                    }
                    ui.heading(describe(command));
                    if command == Command::Suspend {
                        ui.label(crate::i18n::format(
                            "{0} these {1} processes: {2}? They stop responding and do no work until they are resumed.",
                            &[describe(command), targets.len().to_string(), list.join(", ")],
                        ));
                    } else {
                    ui.label({ let __wtm_i18n_0 = &(describe(command)); let __wtm_i18n_1 = &(targets.len()); let __wtm_i18n_2 = &(list.join(", ")); crate::i18n::format("{0} these {1} processes: {2}? Unsaved data in them will be lost.", &[__wtm_i18n_0.to_string(), format!("{}", __wtm_i18n_1), __wtm_i18n_2.to_string()]) });
                    }
                }
                ui.add_space(0.0);
                ui.horizontal(|ui| {
                    if ui
                        .button(RichText::new({ let __wtm_i18n_0 = &(describe(command)); crate::i18n::format("{0} all", std::slice::from_ref(__wtm_i18n_0)) }).color(crate::theme::text_color(ui, bad())))
                        .clicked()
                    {
                        intents.extend(targets.iter().map(|t| Intent::Command(t.clone(), command)));
                        state.confirm_many = None;
                    }
                    if ui.button(crate::i18n::tr("Cancel")).clicked() {
                        state.confirm_many = None;
                    }
                });
            });
            if modal.should_close() {
                state.confirm_many = None;
            }
        }

        drop(data);
        if std::mem::take(&mut state.experience.quick_setup) {
            state.onboarding.request_manual(env!("CARGO_PKG_VERSION"));
        }
        let foreground = ctx.input(|i| i.viewport().focused.unwrap_or(true));
        let other_modal = ctx
            .memory(|m| m.top_modal_layer())
            .is_some_and(|layer| layer.id != crate::onboarding::modal_id());
        if foreground && !other_modal {
            if state.onboarding.needs_draft(true) && !egui::Popup::is_any_open(&ctx) {
                let draft = state.setup_snapshot(&ctx);
                state.onboarding.begin(draft);
            }
            match state.onboarding.show(&ctx) {
                Some(crate::onboarding::Action::Skip) => state.onboarding.acknowledge(),
                Some(crate::onboarding::Action::Apply(draft)) => {
                    #[cfg(not(test))]
                    let save_language = crate::i18n::save;
                    #[cfg(test)]
                    let save_language = |_| Ok(());
                    if let Err(error) = state.apply_setup(&ctx, draft, save_language) {
                        state.onboarding.error = Some(crate::i18n::format(
                            "Cannot save language: {0}",
                            &[error.to_string()],
                        ));
                    }
                }
                None => {}
            }
            if state.onboarding.save_pending {
                ctx.request_repaint();
            }
        }
        if matches!(state.tab, Tab::Overview | Tab::Containers) {
            backend.request_docker(if state.tab == Tab::Containers {
                state.containers.selected.as_deref()
            } else {
                None
            });
        } else if state.container_alerts.enabled {
            backend.watch_containers();
        }
        let now = state.reload_now();
        if state.tab == Tab::Performance {
            let device = crate::device_history::wanted(&state.performance).map(str::to_owned);
            if let Some((device, hours)) = state.performance.history.due(device.as_deref(), now) {
                backend.send(UiCommand::LoadDeviceHistory { device, hours });
            }
        }
        if state.tab == Tab::History {
            let stale = state
                .last_load
                .get(&Panel::History)
                .is_none_or(|t| now.saturating_duration_since(*t) >= Duration::from_secs(60));
            if stale || state.history_dirty {
                state.history_dirty = false;
                state.last_load.insert(Panel::History, now);
                let hours = state.history.hours;
                backend.send(UiCommand::LoadHistory { hours });
                if let Some(app) = state.history.selected.clone() {
                    backend.send(UiCommand::LoadSeries { app, hours });
                }
            }
        }
        for cmd in service_cmds {
            backend.send(cmd);
        }
        let due = match state.tab {
            Tab::Sensors => Some((Panel::Sensors, Duration::from_secs(2))),
            Tab::Users => Some((Panel::Users, Duration::from_secs(5))),
            Tab::Network | Tab::Ports => Some((Panel::Network, Duration::from_secs(2))),
            // Only the drives overview shows it; asking for it during an
            // analysis or on File owners kept the window's disk trace running.
            Tab::Disks => (!state.disks_locks && !state.disks.analysis_open())
                .then_some((Panel::DiskActivity, Duration::from_secs(2))),
            Tab::Services => Some((Panel::Services, Duration::from_secs(5))),
            Tab::History => None,
            Tab::Startup => Some((Panel::Startup, Duration::from_secs(10))),
            Tab::Settings
            | Tab::Limits
            | Tab::Cores
            | Tab::AppPower
            | Tab::Overview
            | Tab::KillList => Some((Panel::Config, Duration::from_secs(30))),
            // The panic button needs the kill list on every tab.
            _ if service_mode => Some((Panel::Config, Duration::from_secs(30))),
            _ => None,
        };
        if let Some((panel, every)) = due
            && state
                .last_load
                .get(&panel)
                .is_none_or(|t| now.saturating_duration_since(*t) >= every)
        {
            state.last_load.insert(panel, now);
            backend.send(UiCommand::Load(panel));
        }
        // The details panel lists the selected process's ports.
        if state.tab == Tab::Processes
            && state.processes.selected.is_some()
            && state
                .last_load
                .get(&Panel::Network)
                .is_none_or(|t| now.saturating_duration_since(*t) >= Duration::from_secs(5))
        {
            state.last_load.insert(Panel::Network, now);
            backend.send(UiCommand::Load(Panel::Network));
        }
        // Service host rows name the services they run.
        if state.tab == Tab::Processes
            && state
                .hosted_services_loaded
                .is_none_or(|t| now.saturating_duration_since(t) >= Duration::from_secs(15))
        {
            state.hosted_services_loaded = Some(now);
            backend.send(UiCommand::Load(Panel::Services));
        }
        for intent in intents {
            match intent {
                Intent::ShowResource(resource) => {
                    state.tab = Tab::Performance;
                    state.performance_focus = Some(resource);
                }
                Intent::Select(t) => {
                    backend.send(UiCommand::Inspect(t.clone()));
                    state.processes.selected = Some(t);
                }
                Intent::Details(t) => {
                    // A hidden inspector comes back in adaptive mode, which
                    // shows the selected process.
                    if state.inspector_mode == crate::workspace_inspector::Mode::Hidden {
                        state.inspector_mode = crate::workspace_inspector::Mode::Auto;
                    }
                    if state.processes.selected.as_ref() != Some(&t) {
                        backend.send(UiCommand::Inspect(t.clone()));
                        state.processes.selected = Some(t);
                    }
                }
                Intent::Command(target, command) => {
                    backend.send(UiCommand::Control { target, command });
                }
                Intent::Confirm(target, command) => state.confirm = Some((target, command)),
                Intent::ConfirmMany(targets, command) => {
                    state.confirm_many = Some((targets, command));
                }
                Intent::ManageAccounts => backend.send(UiCommand::Run {
                    line: "ms-settings:otherusers".into(),
                    elevated: false,
                }),
                Intent::RestartExplorer => state.confirm_explorer = true,
                Intent::SignOut(session, user) => {
                    state.confirm_session =
                        Some((session, user, crate::backend::SessionOp::SignOff));
                }
                Intent::OpenLocation(target) => backend.send(UiCommand::OpenLocation(target)),
                Intent::DefenderScan(target) => {
                    state.toolkit.scan_process(&ctx, &target);
                    state.tab = Tab::Toolkit;
                }
                Intent::ShowToolkit(subtab) => {
                    state.toolkit.open_subtab(subtab);
                    state.tab = Tab::Toolkit;
                }
                Intent::Reveal(target) => {
                    // Asked for by name, so a hidden inspector comes back.
                    if state.inspector_mode == crate::workspace_inspector::Mode::Hidden {
                        state.inspector_mode = crate::workspace_inspector::Mode::Auto;
                    }
                    backend.send(UiCommand::Inspect(target.clone()));
                    state.processes.reveal(target);
                    state.tab = Tab::Processes;
                }
                Intent::AddToKillList(name) => {
                    state.kill.prefill(&name, "");
                    state.tab = Tab::KillList;
                }
                Intent::LimitApp(name) => {
                    state.limits.prefill(&name);
                    state.tab = Tab::Limits;
                }
                Intent::ShowContainers => state.tab = Tab::Containers,
                Intent::ShowSensors => state.tab = Tab::Sensors,
                Intent::CustomizeOverview => {
                    state.overview_editor =
                        Some(crate::overview_layout::Editor::new(&state.overview_layout));
                }
                Intent::ShowPorts => state.tab = Tab::Ports,
                Intent::ShowServices(pid) => {
                    // A number finds the services of that process.
                    state.services_filter = pid.to_string();
                    crate::views::show_every_service_state(&ctx);
                    state.selected_service = None;
                    state.tab = Tab::Services;
                }
                Intent::Dump(target) => backend.send(UiCommand::CreateDump(target)),
                Intent::WatchExit(target) => backend.send(UiCommand::WatchExit(target)),
                Intent::WaitChain(target) => backend.send(UiCommand::WaitChain(target)),
                Intent::WhyAlive(target) => backend.send(UiCommand::WhyAlive(target)),
                Intent::Modules(target) => backend.send(UiCommand::Modules(target)),
                Intent::Security(target) => backend.send(UiCommand::Security(target)),
                Intent::Environment(target) => backend.send(UiCommand::Environment(target)),
                Intent::Handles(target) => backend.send(UiCommand::Handles(target)),
                Intent::Windows(target) => backend.send(UiCommand::Windows(target)),
                Intent::SwitchToWindow(target, handle) => {
                    backend.send(UiCommand::SwitchToWindow(target, handle))
                }
                Intent::MemoryMap(target) => backend.send(UiCommand::MemoryMap(target)),
                Intent::Threads(target) => backend.send(UiCommand::Threads(target)),
                Intent::AskAi(target) => state.ai.open_process(target),
                Intent::Network(target, block) => {
                    let path = backend
                        .data()
                        .image_paths
                        .get(&(target.pid, target.create_time))
                        .cloned()
                        .unwrap_or_default();
                    if path.is_empty() {
                        backend.data().message = Some((
                            EventLevel::Error,
                            crate::i18n::format(
                                "The program file of {0} is unknown, so it cannot be blocked",
                                std::slice::from_ref(&target.name),
                            ),
                        ));
                    } else if block {
                        state.confirm_change = Some(Change::Block {
                            path,
                            name: target.name,
                        });
                    } else {
                        backend.send(UiCommand::Firewall { path, block });
                    }
                }
            }
        }
        let pages: Vec<&str> = NAV.iter().map(|n| n.2).collect();
        if frames.record(frame_start, data_ready, &pages) {
            // Report mode is a benchmark run; nothing to save.
            std::process::exit(0);
        }
    }
}

/// Whether the close button hides the window instead of quitting. Without
/// the icon by choice, another start or the global shortcut shows the window
/// again; an icon the shell refused leaves the user no way back, so closing
/// quits then.
fn close_hides(on_close: bool, icon_wanted: bool, icon_available: bool) -> bool {
    on_close && (icon_available || !icon_wanted)
}

/// Whether a start in the background must show the window: only when the
/// icon is wanted but missing.
fn background_reveals(icon_wanted: bool, icon_available: bool) -> bool {
    icon_wanted && !icon_available
}

impl App {
    /// Adds or removes the icon after the option changed.
    fn sync_tray(&mut self, ctx: &egui::Context) {
        if self.state.tray_applied == Some(self.state.tray_icon) {
            return;
        }
        self.state.tray_applied = Some(self.state.tray_icon);
        // Dropping the icon removes it, with its number icons.
        self.tray = None;
        if !self.state.tray_icon {
            return;
        }
        #[cfg(test)]
        {
            let _ = ctx;
            self.state.tray_requests_for_test += 1;
        }
        #[cfg(not(test))]
        {
            self.tray = Tray::new(
                ctx,
                self.backend.notifications.clone(),
                self.backend.window.clone(),
            );
        }
    }

    fn tray_available(&self) -> bool {
        self.tray.is_some() || {
            #[cfg(test)]
            {
                self.state.tray_available_for_test
            }
            #[cfg(not(test))]
            {
                false
            }
        }
    }
}

/// How often RustWTM asks GitHub for a newer release.
const UPDATE_CHECK_EVERY: Duration = Duration::from_secs(12 * 3600);

/// A bar above everything when a newer release is out (or being installed).
fn update_bar(ui: &mut Ui, data: &Data, state: &mut UiState, commands: &mut Vec<UiCommand>) {
    use crate::backend::UpdateState;
    if let UpdateState::Available(release) | UpdateState::Installing(release) = &data.update {
        state.update_release_page = Some(release.page.clone());
    }
    let release = match &data.update {
        UpdateState::Available(r)
            if !state.update_later && state.skip_version.as_deref() != Some(&r.tag) =>
        {
            r
        }
        UpdateState::Installing(r) => r,
        // Only the failure of an install the user started is worth a bar.
        UpdateState::Failed(e) if state.update_started => {
            egui::Panel::top("update_bar")
                .frame(crate::theme::surface(ui))
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        crate::theme::colored(ui, bad(), {
                            crate::i18n::format("The update failed: {0}", std::slice::from_ref(e))
                        });
                        ui.hyperlink_to(
                            crate::i18n::tr("Release page"),
                            state
                                .update_release_page
                                .as_deref()
                                .unwrap_or(wtm_core::update::RELEASES_PAGE),
                        );
                        if ui.button(crate::i18n::tr("Dismiss")).clicked() {
                            state.update_started = false;
                        }
                    });
                });
            return;
        }
        _ => return,
    };
    egui::Panel::top("update_bar").frame(crate::theme::surface(ui)).show(ui, |ui| {
        ui.horizontal(|ui| {
            if matches!(data.update, UpdateState::Installing(_)) {
                ui.spinner();
                ui.label({ let __wtm_i18n_0 = &(release.version_text()); crate::i18n::format("Downloading and verifying RustWTM {0}; the installer starts next and RustWTM restarts by itself.", std::slice::from_ref(__wtm_i18n_0)) });
                return;
            }
            ui.label(
                RichText::new({ let __wtm_i18n_0 = &(release.version_text()); let __wtm_i18n_1 = &(env!("CARGO_PKG_VERSION")); crate::i18n::format("⬆ RustWTM {0} is available (you have {1}).", &[__wtm_i18n_0.to_string(), __wtm_i18n_1.to_string()]) })
                .strong()
                .color(crate::theme::text_color(ui, good())),
            );
            if data.installable && release.msi.is_some() {
                if ui
                    .button(RichText::new(crate::i18n::tr("Update now")).strong())
                    .on_hover_text(
                        crate::i18n::tr("Downloads the installer, checks it against its published SHA-256 \
                         and, when this RustWTM is signed, that the same publisher signed it, \
                         installs it (Windows asks for administrator rights) and restarts RustWTM"),
                    )
                    .clicked()
                {
                    commands.push(UiCommand::InstallUpdate(release.clone()));
                    state.update_started = true;
                }
            } else {
                ui.hyperlink_to(crate::i18n::tr("Download"), &release.page)
                    .on_hover_text(crate::i18n::tr("This copy was not installed with the installer"));
            }
            ui.hyperlink_to(crate::i18n::tr("What's new"), &release.page);
            if ui.button(crate::i18n::tr("Later")).clicked() {
                state.update_later = true;
            }
            if ui.button(crate::i18n::tr("Skip this version")).clicked() {
                state.skip_version = Some(release.tag.clone());
            }
        });
    });
}

fn language_settings(
    ui: &mut Ui,
    state: &mut UiState,
    save: impl Fn(crate::i18n::Language) -> std::io::Result<()>,
) {
    let previous = state.language;
    crate::theme::option_named_by_control(
        ui,
        crate::theme::icon::GLOBE,
        crate::i18n::tr("Language"),
        "",
        |ui| {
            egui::ComboBox::from_id_salt("language")
                .selected_text(state.language.name())
                .width(180.0)
                .show_ui(ui, |ui| {
                    for language in crate::i18n::Language::ALL {
                        crate::theme::choice(ui, &mut state.language, language, language.name());
                    }
                })
                .response
                .widget_info(|| {
                    egui::WidgetInfo::labeled(
                        egui::Role::ComboBox,
                        true,
                        crate::i18n::tr("Language"),
                    )
                });
        },
    );
    if previous != state.language {
        match save(state.language) {
            Ok(()) => {
                state.language_error = None;
                // The frame still runs in the old language's scope.
                let _language = crate::i18n::scope(state.language);
                crate::theme::install_fonts(ui.ctx());
                ui.ctx().request_repaint();
            }
            Err(e) => {
                state.language = previous;
                state.language_error = Some(e.to_string());
            }
        }
    }
    if let Some(error) = &state.language_error {
        crate::theme::colored(
            ui,
            bad(),
            crate::i18n::format("Cannot save language: {0}", std::slice::from_ref(error)),
        );
    }
}

fn theme_settings(ui: &mut Ui) {
    crate::theme::option(
        ui,
        crate::theme::icon::COLOR,
        crate::i18n::tr("Theme"),
        "",
        |ui| {
            let mut current = crate::theme::AppTheme::load(ui.ctx());
            for value in [
                crate::theme::AppTheme::System,
                crate::theme::AppTheme::Light,
                crate::theme::AppTheme::Dark,
                crate::theme::AppTheme::Oled,
                crate::theme::AppTheme::Frappe,
            ] {
                let label = crate::i18n::tr(value.label_key());
                if crate::theme::choice(ui, &mut current, value, label).changed() {
                    current.apply(ui.ctx());
                }
            }
        },
    );
}

/// Preferences of this window (the service's settings follow below them).
fn window_settings(ui: &mut Ui, state: &mut UiState, data: &Data) -> Option<UiCommand> {
    if let Some(status) = data
        .gui_startup
        .as_ref()
        .filter(|s| !s.busy && s.serial != state.startup_serial)
    {
        state.startup_serial = status.serial;
        state.autostart = Some(status.settings.autostart);
        state.prefer_administrator = Some(status.settings.administrator);
        state.startup_error = status.error.clone();
    }
    let mut command = None;
    crate::theme::option_group(ui, crate::i18n::tr("Language and theme"));
    language_settings(ui, state, crate::i18n::save);
    theme_settings(ui);
    crate::theme::accent_settings(ui);
    crate::theme::option_switch(
        ui,
        crate::theme::icon::MONITOR,
        crate::i18n::tr("Show resource cards above processes"),
        "",
        &mut state.resource_strip,
    );
    crate::theme::option_group(ui, crate::i18n::tr("Window behavior"));
    {
        let a = &mut state.alerts;
        crate::theme::option_named_by_control(
            ui,
            crate::theme::icon::WARNING,
            crate::i18n::tr("Pop up when the CPU stays above"),
            crate::i18n::tr(
                "Shows the busiest apps with one-click fixes before the PC becomes unusable",
            ),
            |ui| {
                ui.add_enabled(
                    a.enabled,
                    egui::Slider::new(&mut a.threshold, 50.0..=100.0)
                        .clamping(egui::SliderClamping::Edits)
                        .percent_affix()
                        .fixed_decimals(0)
                        .text("CPU"),
                );
                ui.label(crate::i18n::tr("for"));
                ui.add_enabled(
                    a.enabled,
                    egui::DragValue::new(&mut a.seconds)
                        .range(1..=120)
                        .suffix(crate::i18n::tr(" s")),
                );
                ui.add_space(8.0);
                ui.label(crate::i18n::tr(if a.enabled { "On" } else { "Off" }));
                crate::theme::switch(
                    ui,
                    &mut a.enabled,
                    crate::i18n::tr("Pop up when the CPU stays above"),
                );
            },
        );
        crate::container_alerts::settings(ui, &mut state.container_alerts);
        crate::temperature_alerts::settings(ui, &mut state.temperature_alerts, &data.hardware);
        crate::theme::option_switch(
            ui,
            crate::theme::icon::MONITOR,
            crate::i18n::tr("Show the tray icon"),
            crate::i18n::tr(
                "Without it, start RustWTM again or use the global shortcut to show the window; number icons are hidden too.",
            ),
            &mut state.tray_icon,
        );
        crate::theme::option_switch(
            ui,
            crate::theme::icon::MINIMIZE,
            crate::i18n::tr("Keep running in the tray when the window is closed"),
            "",
            &mut state.tray_on_close,
        );
        crate::theme::option_switch(
            ui,
            crate::theme::icon::BELL,
            crate::i18n::tr("Notifications"),
            "",
            &mut state.notifications,
        );
        crate::theme::option_named_by_control(
            ui,
            crate::theme::icon::POWER,
            crate::i18n::tr("Exit RustWTM"),
            "",
            |ui| {
                if ui.button(crate::i18n::tr("Exit")).clicked() {
                    crate::tray::request_exit(ui.ctx());
                }
            },
        );
        crate::theme::option_labelled(
            ui,
            crate::theme::icon::VIEW,
            crate::i18n::tr("Default start page"),
            "",
            |ui, id| {
                let name = |tab: Option<Tab>| match tab {
                    None => crate::i18n::tr("Last page used"),
                    Some(t) => NAV
                        .iter()
                        .find(|n| n.0 == t)
                        .map_or("", |n| crate::i18n::tr(n.2)),
                };
                egui::ComboBox::from_id_salt("start_page")
                    .width(220.0)
                    .selected_text(name(state.start_tab))
                    .show_ui(ui, |ui| {
                        for tab in std::iter::once(None).chain(NAV.iter().map(|n| Some(n.0))) {
                            if ui
                                .selectable_label(state.start_tab == tab, name(tab))
                                .clicked()
                            {
                                state.start_tab = tab;
                            }
                        }
                    })
                    .response
                    .labelled_by(id);
            },
        );
        crate::theme::option_switch(
            ui,
            crate::theme::icon::SYNC,
            crate::i18n::tr("Check for updates automatically"),
            crate::i18n::tr("Asks GitHub for a newer release at start and twice a day"),
            &mut state.check_updates,
        );
        let mut on = *state
            .autostart
            .get_or_insert_with(crate::backend::autostart_enabled);
        let mut administrator = *state
            .prefer_administrator
            .get_or_insert_with(|| wtm_core::gui_startup::settings().administrator);
        let busy = data.gui_startup.as_ref().is_some_and(|s| s.busy);
        // Administrator startup is kept in a task only an elevated window
        // may change; from this window the tray start cannot be saved.
        let needs_elevation = administrator && !data.elevated;
        let mut turned_admin_on = false;
        let mut changed = false;
        ui.add_enabled_ui(!busy, |ui| {
            let admin_switch = crate::theme::option_switch(
                ui,
                crate::theme::icon::ADMIN,
                crate::i18n::tr("Always open RustWTM as administrator"),
                "",
                &mut administrator,
            );
            turned_admin_on = admin_switch.changed() && administrator;
            changed |= admin_switch.changed();
            ui.add_enabled_ui(!needs_elevation, |ui| {
                changed |= crate::theme::option_switch(
                    ui,
                    crate::theme::icon::PLAY,
                    crate::i18n::tr("Start RustWTM in the tray when I sign in"),
                    "",
                    &mut on,
                )
                .changed();
            });
            if needs_elevation {
                ui.weak(crate::i18n::tr(
                    "Restart RustWTM as administrator to change administrator startup",
                ));
            }
        });
        if changed {
            // Only turning administrator start on restarts the window, as
            // it asks for; another change is never dropped for a restart.
            if turned_admin_on && !data.elevated {
                command = Some(UiCommand::RestartElevated);
            } else {
                state.autostart = Some(on);
                state.prefer_administrator = Some(administrator);
                command = Some(UiCommand::ConfigureGuiStartup(
                    wtm_core::gui_startup::Change::Set(wtm_core::gui_startup::Settings {
                        administrator,
                        autostart: on,
                    }),
                ));
            }
        }
        if busy {
            ui.weak(crate::i18n::tr("Saving startup settings…"));
        }
        if let Some(error) = &state.startup_error {
            crate::theme::colored(
                ui,
                bad(),
                crate::i18n::format(
                    "Startup settings could not be saved: {0}",
                    &[crate::i18n::message_with_detail(error)],
                ),
            );
        }
    }
    use wtm_core::task_manager::State as TaskManager;
    crate::theme::option_group(ui, crate::i18n::tr("Windows Task Manager"));
    let title = crate::i18n::tr("Use RustWTM for Ctrl+Shift+Esc");
    crate::theme::option_named_by_control(
        ui,
        crate::theme::icon::KEYBOARD,
        title,
        crate::i18n::tr("Open RustWTM whenever Windows starts Task Manager. Applies to all users."),
        |ui| {
            let status = data.task_manager.as_ref().and_then(|s| s.as_ref().ok());
            let mut enabled = status == Some(&TaskManager::RustWTM);
            let allowed = data.elevated
                && !data.task_manager_busy
                && status.is_some_and(|s| *s != TaskManager::Other);
            ui.label(crate::i18n::tr(if enabled { "On" } else { "Off" }));
            if ui
                .add_enabled_ui(allowed, |ui| crate::theme::switch(ui, &mut enabled, title))
                .inner
                .changed()
            {
                command = Some(UiCommand::TaskManager(Some(enabled)));
            }
        },
    );
    // Notes and actions sit under the row, without a box of their own.
    egui::Frame::new()
        .inner_margin(egui::Margin { left: 14, right: 14, top: 2, bottom: 6 })
        .show(ui, |ui| {
            match &data.task_manager {
                Some(Ok(status)) => {
                    if *status == TaskManager::Other {
                        ui.weak(crate::i18n::tr(
                            "Another application currently replaces Task Manager. Restore it there first.",
                        ));
                    }
                    ui.weak(crate::i18n::tr("Requires an administrator-protected installation. Turn this off to restore Windows Task Manager."));
                }
                Some(Err(error)) => {
                    crate::theme::colored(ui, bad(), error);
                }
                None => {
                    ui.weak(crate::i18n::tr("Checking Task Manager integration…"));
                }
            }
            if data.task_manager_busy {
                ui.weak(crate::i18n::tr("Saving Task Manager settings…"));
            }
            if let Some(error) = &data.task_manager_error {
                crate::theme::colored(ui, bad(), crate::i18n::message_with_detail(error));
            }
            ui.horizontal_wrapped(|ui| {
                let failed = matches!(data.task_manager, Some(Err(_)));
                let other = matches!(data.task_manager, Some(Ok(TaskManager::Other)));
                if !data.elevated
                    && data.task_manager.is_some()
                    && !other
                    && ui
                        .button(crate::i18n::tr("Restart as administrator"))
                        .clicked()
                {
                    command = Some(UiCommand::RestartElevated);
                }
                if matches!(data.task_manager, Some(Ok(TaskManager::RustWTM)))
                    && ui
                        .button(crate::i18n::tr("Open Windows Task Manager once"))
                        .on_hover_text(crate::i18n::tr(
                            "Starts the real Task Manager this time; Ctrl+Shift+Esc still opens RustWTM.",
                        ))
                        .clicked()
                {
                    command = Some(UiCommand::OpenWindowsTaskManager);
                }
                if ui
                    .add_enabled(
                        !data.task_manager_busy,
                        egui::Button::new(crate::i18n::tr(if failed { "Retry" } else { "Refresh" })),
                    )
                    .clicked()
                {
                    command = Some(UiCommand::TaskManager(None));
                }
            });
        });
    state.experience.settings(ui);
    command
}

/// How much page content fades while its data is out of date.
const STALE_OPACITY: f32 = 0.55;

/// `Some` while the shown data is out of date, with its age when known.
fn stale_age(data: &Data, now: Instant) -> Option<Option<Duration>> {
    match data.sample_freshness(now) {
        crate::backend::SampleFreshness::Stale(age) => Some(age),
        _ => None,
    }
}

/// How old the shown data is: secondary text, a warning once out of date.
/// The status bar summary for a narrow window: without the word "Memory"
/// and a unit shared by both amounts, then without the total.
fn status_summary_short(cpu: &str, used: &str, total: &str) -> [String; 2] {
    let cpu = format!("CPU {}", crate::i18n::percent(cpu));
    let amount = match (used.rsplit_once(' '), total.rsplit_once(' ')) {
        (Some((number, unit)), Some((_, total_unit))) if unit == total_unit => number,
        _ => used,
    };
    [
        format!("{cpu}   {amount} / {total}"),
        format!("{cpu}   {used}"),
    ]
}

fn data_age(ui: &mut Ui, data: &Data, now: Instant) {
    use crate::backend::SampleFreshness;
    let (age, stale) = match data.sample_freshness(now) {
        SampleFreshness::Waiting => {
            ui.weak(crate::i18n::tr("Waiting for monitoring data…"));
            return;
        }
        SampleFreshness::Current(age) => (age, false),
        SampleFreshness::Stale(Some(age)) => (age, true),
        SampleFreshness::Stale(None) => return,
    };
    let text = crate::i18n::format("Data measured {0}s ago", &[age.as_secs().to_string()]);
    if stale {
        crate::theme::colored(ui, warn(), text);
    } else {
        ui.weak(text);
    }
}

/// A full-width warning while the data is out of date, with the reason.
fn stale_banner(ui: &mut Ui, data: &Data, now: Instant) {
    if stale_age(data, now).is_none() {
        return;
    }
    ui.add_space(0.0);
    crate::theme::strip(ui, warn(), |ui| {
        ui.horizontal_wrapped(|ui| {
            let color = crate::theme::text_color(ui, warn());
            ui.label(RichText::new("⚠").size(16.0).color(color));
            ui.label(
                RichText::new(crate::i18n::tr("Monitoring data is out of date"))
                    .size(16.0)
                    .color(color),
            )
            .on_hover_text(crate::i18n::tr("Displayed values remain from the last received sample. They do not indicate current activity."));
        });
        if let Some(error) = &data.sample_error {
            ui.label(crate::i18n::message(error).as_ref());
        }
    });
}

/// Keys that work on every page: Ctrl+Tab and Ctrl+Shift+Tab go through
/// the pages, Esc closes the process details.
fn shortcuts(ctx: &egui::Context, state: &mut UiState) {
    let blocked = egui::Popup::is_any_open(ctx) || ctx.memory(|m| m.top_modal_layer().is_some());
    if blocked {
        return;
    }
    // egui's shortcut matching tolerates extra modifiers: preserve Ctrl+Shift+K
    // for the existing panic confirmation instead of consuming it here.
    if ctx.input_mut(|i| {
        !i.modifiers.shift
            && !i.modifiers.alt
            && i.consume_key(egui::Modifiers::COMMAND, egui::Key::K)
    }) {
        state.quick_navigation.show();
        return;
    }
    let step = ctx.input_mut(|i| {
        if i.consume_key(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Tab,
        ) {
            Some(NAV.len() - 1)
        } else if i.consume_key(egui::Modifiers::COMMAND, egui::Key::Tab) {
            Some(1)
        } else {
            None
        }
    });
    if let Some(step) = step
        && let Some(i) = NAV.iter().position(|n| n.0 == state.tab)
    {
        state.tab = NAV[(i + step) % NAV.len()].0;
    }
    if state.tab == Tab::Processes
        && state.processes.selected.is_some()
        && !ctx.text_edit_focused()
        && ctx.input(|i| i.key_pressed(egui::Key::Escape))
    {
        state.processes.selected = None;
    }
}

/// The connection in the status bar; a warning while no data arrives.
/// `problem`: why there is no service connection, for `Mode::Local`.
fn mode_badge(
    ui: &mut Ui,
    mode: Mode,
    problem: crate::backend::ServiceProblem,
    stale: Option<Option<Duration>>,
) {
    use crate::backend::ServiceProblem;
    let (text, color, hover) = match mode {
        Mode::Starting => {
            ui.weak(crate::i18n::tr("○ Starting"))
                .on_hover_text(crate::i18n::tr("Collecting data…"));
            return;
        }
        Mode::Service {
            verified: false, ..
        } => (
            crate::i18n::tr("● Console instance"),
            warn(),
            crate::i18n::tr(
                "Connected to a RustWTM engine that is not the installed service (e.g. `wtm-service console`).",
            ),
        ),
        Mode::Service { admin: true, .. } => (
            crate::i18n::tr("● Service"),
            good(),
            crate::i18n::tr("Connected to the RustWTM service with full control."),
        ),
        Mode::Service { admin: false, .. } => (
            crate::i18n::tr("● Service (read-only)"),
            warn(),
            crate::i18n::tr(
                "Connected to the service. Run RustWTM as administrator to send commands through it; until then actions use your own rights.",
            ),
        ),
        Mode::Local => (
            crate::i18n::tr("○ Local"),
            warn(),
            match problem {
                ServiceProblem::NotRunning => crate::i18n::tr(
                    "The RustWTM service is not running. Monitoring and actions use this window's own rights.",
                ),
                ServiceProblem::Older => crate::i18n::tr(
                    "The RustWTM service is an older version this window cannot talk to; update it. Monitoring and actions use this window's own rights.",
                ),
                ServiceProblem::Newer => crate::i18n::tr(
                    "The RustWTM service is newer than this window; restart RustWTM to use it. Until then monitoring and actions use this window's own rights.",
                ),
                ServiceProblem::Impostor => crate::i18n::tr(
                    "Another program answers in place of the RustWTM service, so it is not used. Monitoring and actions use this window's own rights.",
                ),
            },
        ),
    };
    let (text, color) = match stale {
        None => (text.to_owned(), crate::theme::text_color(ui, color)),
        Some(age) => (
            match age {
                Some(age) => crate::i18n::format(
                    "{0} · no data for {1} s",
                    &[text.to_owned(), age.as_secs().to_string()],
                ),
                None => crate::i18n::format("{0} · no data", &[text.to_owned()]),
            },
            crate::theme::text_color(ui, warn()),
        ),
    };
    ui.label(RichText::new(text).color(color))
        .on_hover_text(hover);
}

fn uptime(start: Option<SystemTime>) -> String {
    let Some(secs) = start
        .and_then(|s| SystemTime::now().duration_since(s).ok())
        .map(|d| d.as_secs())
    else {
        return "n/a".into();
    };
    if crate::i18n::Language::current() != crate::i18n::Language::English {
        return crate::i18n::duration(Duration::from_secs(secs));
    }
    let (d, h, m, s) = (secs / 86_400, secs / 3600 % 24, secs / 60 % 60, secs % 60);
    if d > 0 {
        format!("{d}d {h:02}h {m:02}m")
    } else {
        format!("{h}h {m:02}m {s:02}s")
    }
}

/// Why the program does not respond: its hung window and, on request, what
/// its threads wait for.
fn diagnostics(ui: &mut Ui, data: &Data, sel: &ProcessRef, intents: &mut Vec<Intent>) {
    ui.add_space(0.0);
    ui.strong(crate::i18n::tr("Diagnostics"));
    if let Some(title) = data.hung.get(&sel.pid) {
        crate::theme::colored(
            ui,
            bad(),
            crate::i18n::format("Not responding: \"{0}\"", std::slice::from_ref(title)),
        );
    }
    let report = data.wait_report.as_ref().filter(|(r, _)| r == sel);
    let running = report.is_some_and(|(_, r)| r.is_none());
    let ending = data.end_report.as_ref().filter(|(r, _)| r == sel);
    let checking = ending.is_some_and(|(_, r)| r.is_none());
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                !running,
                egui::Button::new(crate::i18n::tr("Analyze wait chain")),
            )
            .on_hover_text(crate::i18n::tr(
                "What the program's blocked threads are waiting for, across processes",
            ))
            .clicked()
        {
            intents.push(Intent::WaitChain(sel.clone()));
        }
        if ui
            .add_enabled(
                !checking,
                egui::Button::new(crate::i18n::tr("Why won't it end?")),
            )
            .on_hover_text(crate::i18n::tr(
                "Protection, drivers that block ending it, and who still holds it open",
            ))
            .clicked()
        {
            intents.push(Intent::WhyAlive(sel.clone()));
        }
        let modules = data.modules.as_ref().filter(|(r, _)| r == sel);
        if ui
            .add_enabled(
                !modules.is_some_and(|(_, m)| m.is_none()),
                egui::Button::new(crate::i18n::tr("Modules")),
            )
            .on_hover_text(crate::i18n::tr(
                "The DLLs it has loaded and who signed each one",
            ))
            .clicked()
        {
            intents.push(Intent::Modules(sel.clone()));
        }
        let security = data.security.as_ref().filter(|(r, _)| r == sel);
        if ui
            .add_enabled(
                !security.is_some_and(|(_, t)| t.is_none()),
                egui::Button::new(crate::i18n::tr("Security")),
            )
            .on_hover_text(crate::i18n::tr(
                "The account, groups and privileges it runs with",
            ))
            .clicked()
        {
            intents.push(Intent::Security(Some(sel.clone())));
        }
        let environment = data.environment.as_ref().filter(|(r, _)| r == sel);
        if ui
            .add_enabled(
                !environment.is_some_and(|(_, v)| v.is_none()),
                egui::Button::new(crate::i18n::tr("Environment")),
            )
            .on_hover_text(crate::i18n::tr(
                "Its environment variables, read with this window's rights",
            ))
            .clicked()
        {
            intents.push(Intent::Environment(Some(sel.clone())));
        }
        let handles = data.handles.as_ref().filter(|(r, _)| r == sel);
        if ui
            .add_enabled(
                !handles.is_some_and(|(_, h)| h.is_none()),
                egui::Button::new(crate::i18n::tr("Handles")),
            )
            .on_hover_text(crate::i18n::tr(
                "The files, registry keys and other objects it has open",
            ))
            .clicked()
        {
            intents.push(Intent::Handles(Some(sel.clone())));
        }
        let windows = data.windows.as_ref().filter(|(r, _)| r == sel);
        if ui
            .add_enabled(
                !windows.is_some_and(|(_, w)| w.is_none()),
                egui::Button::new(crate::i18n::tr("Windows")),
            )
            .on_hover_text(crate::i18n::tr(
                "Its top-level windows on this desktop, and switching to one",
            ))
            .clicked()
        {
            intents.push(Intent::Windows(Some(sel.clone())));
        }
        let memory_map = data.memory_map.as_ref().filter(|(r, _)| r == sel);
        if ui
            .add_enabled(
                !memory_map.is_some_and(|(_, m)| m.is_none()),
                egui::Button::new(crate::i18n::tr("Memory map")),
            )
            .on_hover_text(crate::i18n::tr(
                "Its address space by allocation: programs and DLLs, mapped files and private memory",
            ))
            .clicked()
        {
            intents.push(Intent::MemoryMap(Some(sel.clone())));
        }
        let threads_open = data.threads.as_ref().is_some_and(|p| p.target == *sel);
        if ui
            .add_enabled(!threads_open, egui::Button::new(crate::i18n::tr("Threads")))
            .on_hover_text(crate::i18n::tr(
                "Each thread's CPU, start address, priority and state, updated every second",
            ))
            .clicked()
        {
            intents.push(Intent::Threads(Some(sel.clone())));
        }
        if ui
            .button(crate::i18n::tr("Ask AI about it"))
            .on_hover_text(crate::i18n::tr(
                "What it is, whether it is safe and whether to end it, from your AI provider",
            ))
            .clicked()
        {
            intents.push(Intent::AskAi(sel.clone()));
        }
    });
    match data
        .modules
        .as_ref()
        .filter(|(r, _)| r == sel)
        .map(|(_, m)| m)
    {
        Some(None) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(crate::i18n::tr("Reading modules and checking signatures…"));
            });
        }
        Some(Some(Err(e))) => {
            crate::theme::colored(ui, bad(), e);
        }
        Some(Some(Ok(list))) => modules_list(ui, list),
        None => {}
    }
    crate::security_view::show(ui, data, sel, intents);
    crate::environment_view::show(ui, data, sel, intents);
    crate::handles_view::show(ui, data, sel, intents);
    crate::windows_view::show(ui, data, sel, intents);
    crate::memory_map_view::show(ui, data, sel, intents);
    match ending.map(|(_, r)| r) {
        Some(None) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(crate::i18n::tr("Checking…"));
            });
        }
        Some(Some(Err(e))) => {
            crate::theme::colored(ui, bad(), e);
        }
        Some(Some(Ok(r))) => end_report(ui, r, data.elevated),
        None => {}
    }
    match report.map(|(_, r)| r) {
        Some(None) => {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label(crate::i18n::tr("Analyzing…"));
            });
        }
        Some(Some(Err(e))) => {
            crate::theme::colored(ui, bad(), e);
        }
        Some(Some(Ok(r))) => wait_report(ui, r),
        None => {}
    }
    crate::threads_view::show(ui, data, sel, intents);
}

/// Unsigned and invalid modules first: they are the ones worth a look.
fn modules_list(ui: &mut Ui, list: &[(wtm_core::Module, wtm_core::Signature)]) {
    use wtm_core::Signature;
    let rank = |s: &Signature| match s {
        Signature::Invalid(_) => 0,
        Signature::Unsigned => 1,
        Signature::Signed { .. } => 2,
    };
    let mut sorted: Vec<_> = list.iter().collect();
    sorted.sort_by_key(|(m, s)| (rank(s), m.name.to_lowercase()));
    let unsigned = list.iter().filter(|(_, s)| rank(s) == 1).count();
    let invalid = list.iter().filter(|(_, s)| rank(s) == 0).count();
    ui.label(crate::i18n::format(
        "{0} modules: {1} unsigned, {2} with an invalid signature",
        &[
            list.len().to_string(),
            unsigned.to_string(),
            invalid.to_string(),
        ],
    ));
    egui::ScrollArea::vertical()
        .id_salt("modules_list")
        .max_height(260.0)
        .show(ui, |ui| {
            for (m, s) in sorted {
                let (risk_level, risk_reason) =
                    wtm_core::risk::assess_process_risk(&m.name, &m.path, Some(s));
                let (color, state) = match s {
                    Signature::Invalid(e) => (
                        crate::theme::text_color(ui, bad()),
                        crate::i18n::format("invalid signature: {0}", std::slice::from_ref(e)),
                    ),
                    _ if risk_level == wtm_core::risk::RiskLevel::Suspicious => {
                        (crate::theme::text_color(ui, bad()), risk_reason)
                    }
                    Signature::Unsigned => (
                        crate::theme::text_color(ui, warn()),
                        crate::i18n::tr("unsigned").to_owned(),
                    ),
                    Signature::Signed { signer, .. } => (
                        ui.visuals().weak_text_color(),
                        signer
                            .clone()
                            .unwrap_or_else(|| crate::i18n::tr("signed").to_owned()),
                    ),
                };
                ui.horizontal(|ui| {
                    ui.label(RichText::new(&m.name).small().strong())
                        .on_hover_text(&m.path);
                    ui.label(RichText::new(state).small().color(color));
                });
            }
        });
}

/// The reasons a process stays, most decisive first.
pub(crate) fn end_reasons(r: &wtm_core::EndReport, elevated: bool) -> Vec<(bool, String)> {
    let mut out = Vec::new();
    if r.deleting || r.exited {
        let holders: Vec<String> = r
            .holders
            .iter()
            .take(5)
            .map(|h| {
                crate::i18n::format(
                    "{0} (PID {1}, {2} handles)",
                    &[h.name.clone(), h.pid.to_string(), h.handles.to_string()],
                )
            })
            .collect();
        out.push((
            true,
            if holders.is_empty() {
                crate::i18n::format(
                    "Windows is already ending it ({0} threads left) and cannot remove it yet.",
                    &[r.threads.to_string()],
                )
            } else {
                crate::i18n::format(
                    "Windows is already ending it, but these keep it open: {0}. Closing them lets it go.",
                    &[holders.join(", ")],
                )
            },
        ));
    }
    if r.critical {
        out.push((
            true,
            crate::i18n::tr("It is a critical system process: ending it would stop Windows.")
                .into(),
        ));
    }
    if let Some(p) = &r.protection {
        out.push((
            true,
            crate::i18n::format(
                "Windows protects it ({0}); no program may end it.",
                std::slice::from_ref(p),
            ),
        ));
    }
    if r.can_end == Some(false) {
        let guards: Vec<String> = r
            .guards
            .iter()
            .map(|(_, product)| product.clone())
            .collect();
        out.push((
            true,
            if guards.is_empty() {
                crate::i18n::tr(
                    "The right to end it is withheld, usually by a security or anti-cheat driver.",
                )
                .into()
            } else {
                crate::i18n::format(
                    "The right to end it is withheld; loaded drivers known to do this: {0}.",
                    &[guards.join(", ")],
                )
            },
        ));
    }
    if let Some(e) = &r.open_error {
        out.push((
            true,
            if elevated {
                crate::i18n::format("It cannot be opened to end it: {0}", std::slice::from_ref(e))
            } else {
                crate::i18n::format(
                    "It cannot be opened to end it: {0}. Restart RustWTM as administrator and try again.",
                    std::slice::from_ref(e),
                )
            },
        ));
    }
    if out.is_empty() {
        out.push((
            false,
            crate::i18n::tr("Nothing stops it: it can be ended normally.").into(),
        ));
    }
    if !r.holders_known && !elevated {
        out.push((
            false,
            crate::i18n::tr("Run as administrator to also see which programs hold it open.").into(),
        ));
    }
    out
}

fn end_report(ui: &mut Ui, r: &wtm_core::EndReport, elevated: bool) {
    for (problem, text) in end_reasons(r, elevated) {
        if problem {
            crate::theme::colored(ui, bad(), text);
        } else {
            ui.label(text);
        }
    }
}

fn wait_report(ui: &mut Ui, r: &wtm_core::WaitReport) {
    // Zero counts from an analysis that never ran would read as "nothing
    // is blocked", just when a program hangs.
    if r.busy {
        crate::theme::colored(
            ui,
            warn(),
            crate::i18n::tr(
                "Earlier analyses are still waiting on programs that do not answer. Try again in a minute.",
            ),
        );
        return;
    }
    if r.deadlocked() {
        crate::theme::colored(
            ui,
            bad(),
            crate::i18n::tr("Deadlock: threads wait for each other and will never continue."),
        );
    }
    ui.weak(crate::i18n::format(
        "{0} threads, {1} blocked, {2} with a wait chain",
        &[
            r.threads.to_string(),
            r.analyzed.to_string(),
            r.chains.len().to_string(),
        ],
    ));
    if r.skipped > 0 {
        ui.weak(crate::i18n::format(
            "{0} threads could not be analyzed in time",
            &[r.skipped.to_string()],
        ));
    } else if !r.complete {
        ui.weak(crate::i18n::tr(
            "The analysis stopped before it finished; these counts are partial.",
        ));
    }
    for chain in r.chains.iter().take(12) {
        let text: Vec<String> = chain.links.iter().map(link_text).collect();
        let mut line = RichText::new(text.join("  →  ")).small().monospace();
        if chain.cycle {
            line = line.color(crate::theme::text_color(ui, bad()));
        }
        ui.label(line);
    }
}

fn link_text(link: &wtm_core::Link) -> String {
    use wtm_core::{Link, LinkStatus, WaitKind};
    match link {
        Link::Thread { pid, tid, status } => {
            let state = match status {
                LinkStatus::Blocked => crate::i18n::tr("blocked"),
                LinkStatus::Running => crate::i18n::tr("running"),
                LinkStatus::NoAccess => crate::i18n::tr("no access"),
                _ => "",
            };
            crate::i18n::format(
                "thread {0} (PID {1}) {2}",
                &[tid.to_string(), pid.to_string(), state.to_owned()],
            )
            .trim_end()
            .to_owned()
        }
        Link::Object { kind, name, .. } => {
            let kind = match kind {
                WaitKind::CriticalSection => crate::i18n::tr("critical section"),
                WaitKind::SendMessage => crate::i18n::tr("window message"),
                WaitKind::Mutex => crate::i18n::tr("mutex"),
                WaitKind::Alpc => "ALPC",
                WaitKind::Com => "COM",
                WaitKind::Thread => crate::i18n::tr("thread exit"),
                WaitKind::Process => crate::i18n::tr("process exit"),
                WaitKind::ComActivation => crate::i18n::tr("COM activation"),
                WaitKind::Socket => crate::i18n::tr("network socket"),
                WaitKind::Smb => crate::i18n::tr("network share (SMB)"),
                WaitKind::Unknown => crate::i18n::tr("unknown"),
            };
            if name.is_empty() {
                kind.to_owned()
            } else {
                format!("{kind} \"{name}\"")
            }
        }
    }
}

fn details_panel(
    ui: &mut Ui,
    data: &Data,
    snap: &Snapshot,
    sel: &ProcessRef,
    intents: &mut Vec<Intent>,
) {
    ui.label(
        RichText::new(crate::i18n::tr("Process inspector"))
            .small()
            .color(crate::theme::accent_text(ui)),
    );
    ui.add_space(0.0);
    let heading = ui.heading(&sel.name).interact(egui::Sense::click());
    let Some(p) = snap
        .processes
        .iter()
        .find(|p| p.pid == sel.pid && p.create_time == sel.create_time)
    else {
        crate::theme::colored(ui, warn(), crate::i18n::tr("This process has exited."));
        return;
    };

    crate::context_actions::menu(
        &heading,
        ("process-inspector", sel.pid, sel.create_time),
        |ui| {
            crate::context_actions::copy(ui, "PID", || sel.pid.to_string());
            crate::context_actions::copy(ui, crate::i18n::tr("Name"), || sel.name.clone());
            context_menu(
                ui,
                sel,
                snap.system.logical_cpus,
                data.cpu_topology.as_ref(),
                data.hosted_services
                    .get(&sel.pid)
                    .map_or(&[][..], Vec::as_slice),
                intents,
            );
        },
    );
    ui.horizontal_wrapped(|ui| {
        ui.weak(format!("PID {}", p.pid));
        crate::theme::divider(ui);
        ui.weak(uptime(p.start_time()));
        if data.foreground_pid == Some(p.pid) {
            crate::theme::colored(ui, good(), crate::i18n::tr("Foreground app"));
        }
    });
    ui.add_space(0.0);
    ui.horizontal_wrapped(|ui| {
        if ui
            .button(
                RichText::new(crate::i18n::tr("End task"))
                    .color(crate::theme::text_color(ui, bad())),
            )
            .clicked()
        {
            intents.push(Intent::Confirm(sel.clone(), Command::Kill));
        }
        ui.menu_button(crate::i18n::tr("More actions"), |ui| {
            context_menu(
                ui,
                sel,
                snap.system.logical_cpus,
                data.cpu_topology.as_ref(),
                data.hosted_services
                    .get(&sel.pid)
                    .map_or(&[][..], Vec::as_slice),
                intents,
            )
        });
        if ui.button(crate::i18n::tr("Open file location")).clicked() {
            intents.push(Intent::OpenLocation(sel.clone()));
        }
        // An icon: as a word it wrapped onto a row of its own in Turkish.
        if crate::theme::icon_button(
            ui,
            true,
            crate::theme::icon::SYNC,
            crate::i18n::tr("Refresh"),
        )
        .clicked()
        {
            intents.push(Intent::Select(sel.clone()));
        }
    });

    ui.add_space(0.0);
    crate::theme::panel(ui, |ui| {
        ui.columns(2, |cols| {
            cols[0].label(RichText::new("CPU").small().weak());
            cols[0].label(
                RichText::new(crate::i18n::percent(format!("{:.1}", p.cpu_percent)))
                    .size(27.0)
                    .color(crate::theme::text_color(&cols[0], crate::theme::cpu())),
            );
            cols[1].label(RichText::new(crate::i18n::tr("Memory")).small().weak());
            cols[1].label(
                RichText::new(format_bytes(p.private_working_set as f64))
                    .size(22.0)
                    .color(crate::theme::text_color(&cols[1], crate::theme::memory())),
            );
        });
        if let Some(h) = data.process_history.get(&(p.pid, p.create_time))
            && h.cpu.len() > 1
        {
            ui.add_space(0.0);
            process_plot(
                ui,
                "proc_cpu",
                PlotUnit::Percent,
                &h.times,
                &[("CPU", &h.cpu, crate::theme::cpu())],
            );
            process_plot(
                ui,
                "proc_mem",
                PlotUnit::Bytes,
                &h.times,
                &[(crate::i18n::tr("Memory"), &h.memory, crate::theme::memory())],
            );
            // As in System Informer: I/O, network and GPU graphs, each once
            // the process has used it in the window, so an idle process
            // keeps a short panel.
            let used = |series: &[&std::collections::VecDeque<f32>]| {
                series.iter().any(|s| s.iter().any(|v| *v > 0.0))
            };
            if used(&[&h.disk_read, &h.disk_write]) {
                process_plot(
                    ui,
                    "proc_disk",
                    PlotUnit::Rate,
                    &h.times,
                    &[
                        (
                            crate::i18n::tr("Disk read"),
                            &h.disk_read,
                            crate::theme::disk_read(),
                        ),
                        (
                            crate::i18n::tr("Disk write"),
                            &h.disk_write,
                            crate::theme::disk_write(),
                        ),
                    ],
                );
            }
            if used(&[&h.net_rx, &h.net_tx]) {
                process_plot(
                    ui,
                    "proc_net",
                    PlotUnit::Rate,
                    &h.times,
                    &[
                        (
                            crate::i18n::tr("Network receive"),
                            &h.net_rx,
                            crate::theme::net_rx(),
                        ),
                        (
                            crate::i18n::tr("Network send"),
                            &h.net_tx,
                            crate::theme::net_tx(),
                        ),
                    ],
                );
            }
            if used(&[&h.gpu]) {
                process_plot(
                    ui,
                    "proc_gpu",
                    PlotUnit::Percent,
                    &h.times,
                    &[("GPU", &h.gpu, crate::theme::gpu())],
                );
            }
            ui.weak(crate::i18n::tr("Last two minutes"));
        }
    });
    ui.add_space(0.0);

    if let Some((r, Ok(d))) = &data.details
        && r == sel
    {
        if let Some(user) = &d.user {
            ui.add_space(0.0);
            ui.label(crate::i18n::format("User: {0}", std::slice::from_ref(user)));
        }
        if let Some(path) = &d.path {
            ui.add_space(0.0);
            let response = ui.label(RichText::new(path).small().weak());
            crate::context_actions::copy_text(
                &response,
                ("process-path", sel.pid, sel.create_time),
                crate::i18n::tr("Path"),
                path,
            );
        }
        if let Some(cmd) = d.command_line.as_deref().filter(|c| !c.is_empty()) {
            ui.add_space(0.0);
            let response = ui.label(RichText::new(cmd).small().monospace());
            crate::context_actions::copy_text(
                &response,
                ("process-command", sel.pid, sel.create_time),
                crate::i18n::tr("Command line"),
                cmd,
            );
            if ui
                .small_button(crate::i18n::tr("Copy command line"))
                .clicked()
            {
                ui.ctx().copy_text(cmd.to_owned());
            }
        }
    }

    diagnostics(ui, data, sel, intents);

    egui::Grid::new("details_grid")
        .num_columns(2)
        .striped(true)
        .show(ui, |ui| {
            let mut row = |k: &str, v: String| {
                ui.label(k);
                let response = ui.label(&v);
                crate::context_actions::copy_text(
                    &response,
                    ("process-fact", sel.pid, sel.create_time, k),
                    k,
                    &v,
                );
                crate::theme::end_row(ui);
            };
            row("PID", p.pid.to_string());
            row(crate::i18n::tr("Parent PID"), p.parent_pid.to_string());
            row(crate::i18n::tr("Session"), p.session_id.to_string());
            row(crate::i18n::tr("Uptime"), uptime(p.start_time()));
            row("CPU", crate::i18n::percent(format!("{:.1}", p.cpu_percent)));
            row(
                crate::i18n::tr("CPU time"),
                crate::i18n::decimal(format!("{:.1} s", p.cpu_time.as_secs_f64())),
            );
            row(
                crate::i18n::tr("Private working set"),
                format_bytes(p.private_working_set as f64),
            );
            row(
                crate::i18n::tr("Working set"),
                format_bytes(p.working_set as f64),
            );
            row(
                crate::i18n::tr("Commit"),
                format_bytes(p.private_bytes as f64),
            );
            row(
                crate::i18n::tr("Disk read"),
                format!("{}/s", format_bytes(p.io_read_rate)),
            );
            row(
                crate::i18n::tr("Disk write"),
                format!("{}/s", format_bytes(p.io_write_rate)),
            );
            row(
                crate::i18n::tr("Network receive"),
                format!("{}/s", format_bytes(p.net_rx_rate)),
            );
            row(
                crate::i18n::tr("Network send"),
                format!("{}/s", format_bytes(p.net_tx_rate)),
            );
            row(crate::i18n::tr("Threads"), p.thread_count.to_string());
            row(crate::i18n::tr("Handles"), p.handle_count.to_string());
            if let Some(names) = data.hosted_services.get(&sel.pid)
                && !names.is_empty()
            {
                row(crate::i18n::tr("Services"), names.join(", "));
            }
            if let Some(level) = data
                .facts
                .get(&(sel.pid, sel.create_time))
                .and_then(|f| f.integrity)
            {
                row(
                    crate::i18n::tr("Integrity"),
                    crate::processes::integrity_label(level),
                );
            }

            match &data.details {
                Some((r, Ok(d))) if r == sel => {
                    let na = || "n/a".to_owned();
                    row(
                        crate::i18n::tr("Priority"),
                        d.priority
                            .map_or_else(na, |p| crate::processes::priority_label(p).into()),
                    );
                    row(
                        crate::i18n::tr("Efficiency"),
                        d.eco_qos
                            .map_or_else(na, |e| crate::processes::eco_label(e).into()),
                    );
                    row(
                        crate::i18n::tr("Affinity"),
                        d.affinity.map_or_else(na, |(m, s)| {
                            let __wtm_i18n_0 = &(m.count_ones());
                            let __wtm_i18n_1 = &(s.count_ones());
                            crate::i18n::format(
                                "{0} of {1} CPUs",
                                &[format!("{}", __wtm_i18n_0), format!("{}", __wtm_i18n_1)],
                            )
                        }),
                    );
                    row(
                        crate::i18n::tr("Critical"),
                        d.critical.map_or_else(na, |c| {
                            crate::i18n::tr(if c { "yes" } else { "no" }).into()
                        }),
                    );
                    row(
                        crate::i18n::tr("Protected"),
                        d.protected
                            .clone()
                            .unwrap_or_else(|| crate::i18n::tr("no").into()),
                    );
                }
                Some((r, Err(e))) if r == sel => row(crate::i18n::tr("Details"), e.clone()),
                _ => row(
                    crate::i18n::tr("Details"),
                    crate::i18n::tr("loading…").into(),
                ),
            }
        });
    if let Some((r, Ok(d))) = &data.details
        && r == sel
        && let Some((mask, system)) = d.affinity
        && system != 0
    {
        affinity_editor(ui, sel, mask, system, intents);
    }

    if let Some(Ok(conns)) = &data.connections {
        let uses: Vec<_> = wtm_core::ports::port_uses(conns)
            .into_iter()
            .filter(|u| u.pid == p.pid)
            .collect();
        if !uses.is_empty() {
            ui.add_space(0.0);
            ui.label(RichText::new(crate::i18n::tr("Listening on")).strong());
            for u in &uses {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        RichText::new(format!(
                            "{} {}",
                            format!("{:?}", u.protocol).to_uppercase(),
                            u.port
                        ))
                        .monospace(),
                    );
                    if let Some(k) = u.known() {
                        ui.weak(k.service);
                    }
                    ui.weak(crate::i18n::tr(u.exposure().label()));
                });
            }
            if ui.small_button(crate::i18n::tr("Show in Ports")).clicked() {
                intents.push(Intent::ShowPorts);
            }
        }
    }
}

/// A small graph in the details panel: CPU in percent or memory in bytes.
/// What a process graph's values are.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PlotUnit {
    Percent,
    Bytes,
    /// Bytes per second.
    Rate,
}

impl PlotUnit {
    fn format(self, v: f64) -> String {
        match self {
            Self::Percent => crate::i18n::percent(format!("{v:.0}")),
            Self::Bytes => format_bytes(v.max(0.0)),
            Self::Rate => format!("{}/s", format_bytes(v.max(0.0))),
        }
    }

    /// A round step near `target`: 1, 2 or 5 times a power of ten for
    /// percentages, a power of two times a power of 1024 for bytes, so
    /// marks read as "20%", "4.0 MiB/s" or "1.0 GiB".
    fn round_step(self, target: f64) -> f64 {
        let target = target.max(f64::MIN_POSITIVE);
        let (base, multipliers): (f64, &[f64]) = if self == Self::Percent {
            (10.0, &[1.0, 2.0, 5.0, 10.0])
        } else {
            (
                1024.0,
                &[
                    1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0, 512.0, 1024.0,
                ],
            )
        };
        let scale = base.powf(target.log(base).floor());
        multipliers
            .iter()
            .map(|m| m * scale)
            .find(|step| *step >= target)
            .unwrap_or(base * scale)
    }

    /// About two labelled marks over `bounds`: a graph is 80 points tall,
    /// too short for the default decimal steps, whose labels fade out.
    fn grid(self, bounds: (f64, f64)) -> Vec<egui_plot::GridMark> {
        let (low, high) = bounds;
        let step = self.round_step((high - low) / 2.5);
        let mut marks = Vec::new();
        let mut value = (low / step).ceil() * step;
        while value <= high && marks.len() < 8 {
            marks.push(egui_plot::GridMark {
                // Never "-0%": the scale's margin dips just below zero.
                value: if value == 0.0 { 0.0 } else { value },
                step_size: step,
            });
            value += step;
        }
        marks
    }

    /// The least top of the scale, so a near-idle series is not drawn as
    /// a full-height graph.
    fn least_top(self) -> f64 {
        match self {
            Self::Percent => 5.0,
            Self::Bytes => 1024.0 * 1024.0,
            Self::Rate => 64.0 * 1024.0,
        }
    }
}

/// The lines of one process graph, each named with its latest value.
fn process_plot(
    ui: &mut Ui,
    id: &str,
    unit: PlotUnit,
    times: &std::collections::VecDeque<u64>,
    lines: &[(&str, &std::collections::VecDeque<f32>, Color32)],
) {
    Plot::new(id)
        .height(80.0)
        .show_background(false)
        .grid_color(ui.visuals().weak_text_color().gamma_multiply(0.20))
        .include_y(0.0)
        .include_y(unit.least_top())
        // One axis width for every graph, so their time axes line up.
        .y_axis_min_width(72.0)
        .y_grid_spacer(move |input| unit.grid(input.bounds))
        .include_x(-(crate::backend::PROCESS_HISTORY_LEN as f64))
        .include_x(0.0)
        .allow_drag(false)
        .allow_zoom(false)
        .allow_scroll(false)
        .show_x(false)
        .show_axes([false, true])
        .y_axis_formatter(move |mark, _| unit.format(mark.value))
        .legend(egui_plot::Legend::default())
        .show(ui, |plot| {
            // One line fills to the axis; two are drawn as lines only, so
            // neither hides the other.
            let fill = lines.len() == 1;
            for (label, values, color) in lines {
                let latest = values.back().map_or(0.0, |v| f64::from(*v));
                let line = Line::new(
                    format!("{label} {}", unit.format(latest)),
                    series_points(times, values),
                )
                .color(*color)
                .width(1.8);
                plot.line(if fill { line.fill(0.0) } else { line });
            }
        });
}

/// `values` at the times they were measured (Unix milliseconds), in seconds
/// before the newest, so a slower sampling interval or a delayed sample
/// keeps its real place on the time axis. The newest entries of both pair up.
fn series_points(
    times: &std::collections::VecDeque<u64>,
    values: &std::collections::VecDeque<f32>,
) -> PlotPoints<'static> {
    let n = times.len().min(values.len());
    let newest = times.back().copied().unwrap_or_default();
    times
        .iter()
        .skip(times.len() - n)
        .zip(values.iter().skip(values.len() - n))
        .map(|(t, v)| {
            let before = newest.saturating_sub(*t) as f64 / 1000.0;
            [-before, f64::from(*v)]
        })
        .collect()
}

/// A percentage series on the shared, interactive time window.
fn history_plot(
    ui: &mut Ui,
    id: &str,
    label: &str,
    times: &std::collections::VecDeque<u64>,
    values: &std::collections::VecDeque<f32>,
    color: Color32,
    view: &mut crate::charts::State,
) {
    view.plot(
        ui,
        id,
        times,
        &[(label, values, color)],
        crate::charts::Unit::Percent,
    );
}

/// Paired byte rates on the same time window as the percentage charts.
fn rate_plot(
    ui: &mut Ui,
    id: &str,
    times: &std::collections::VecDeque<u64>,
    series: [(&str, &std::collections::VecDeque<f32>, Color32); 2],
    view: &mut crate::charts::State,
) {
    view.plot(ui, id, times, &series, crate::charts::Unit::Rate);
}
pub(crate) fn rate_label(hover: &egui_plot::HoverPosition<'_>) -> Option<String> {
    match hover {
        egui_plot::HoverPosition::NearDataPoint {
            plot_name,
            position,
            ..
        } => Some(format!(
            "{plot_name}: {}/s",
            format_bytes(position.y.max(0.0))
        )),
        egui_plot::HoverPosition::Elsewhere { .. } => None,
    }
}

/// Rows of name, a slim bar filled to `load` (0..=100) and its caption.
pub(crate) fn load_bars(ui: &mut Ui, id: &str, rows: impl Iterator<Item = (String, f32, String)>) {
    egui::Grid::new(id)
        .num_columns(3)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            for (name, load, caption) in rows {
                ui.label(name);
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(160.0, 8.0), egui::Sense::hover());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 0.0, crate::theme::track_color(ui));
                let frac = load.clamp(0.0, 100.0) / 100.0;
                if frac > 0.0 {
                    let mut fill = rect;
                    fill.set_width((rect.width() * frac).max(rect.height()));
                    painter.rect_filled(fill, 0.0, crate::theme::load_color(load));
                }
                ui.weak(caption);
                crate::theme::end_row(ui);
            }
        });
}

/// One small history graph per logical processor, as Task Manager shows them.
fn core_grid(
    ui: &mut Ui,
    cores: &[f32],
    history: &[std::collections::VecDeque<f32>],
    kernel: Option<&[std::collections::VecDeque<f32>]>,
    topology: Option<&wtm_core::cpu::Topology>,
    class: Option<u8>,
) {
    let columns = (ui.available_width() / 155.0).floor().clamp(1.0, 6.0);
    let cell = egui::vec2(
        (ui.available_width() - (columns - 1.0) * 4.0) / columns,
        88.0,
    );
    let topology = crate::performance_view::matched_topology(topology, cores.len());
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(4.0, 4.0);
        for (i, &load) in cores.iter().enumerate() {
            let cpu = topology.and_then(|t| t.cpus.iter().find(|c| usize::from(c.index) == i));
            if class.is_some_and(|class| cpu.is_none_or(|c| c.efficiency_class != class)) {
                continue;
            }
            let label = cpu.zip(topology.filter(|t| t.hybrid())).map_or_else(
                || crate::i18n::format("CPU {0}", &[format!("{}", i)]),
                |(c, t)| {
                    let __wtm_i18n_0 = &(t.tier(c.efficiency_class));
                    crate::i18n::format(
                        "CPU {0} · {1}",
                        &[format!("{}", i), __wtm_i18n_0.to_string()],
                    )
                },
            );
            let (rect, response) = ui.allocate_exact_size(cell, egui::Sense::hover());
            let painter = ui.painter_at(rect);
            let visuals = ui.visuals();
            let color = crate::theme::text_color(ui, crate::theme::load_color(load));
            painter.rect_filled(rect, 0.0, visuals.extreme_bg_color);
            painter.rect_filled(
                rect.shrink(1.0),
                0.0,
                crate::theme::load_color(load)
                    .gamma_multiply(0.035 + 0.07 * load.clamp(0.0, 100.0) / 100.0),
            );
            painter.rect_stroke(
                rect,
                0.0,
                egui::Stroke::new(1.0, crate::theme::cpu().gamma_multiply(0.35)),
                egui::StrokeKind::Inside,
            );
            let graph = rect
                .shrink2(egui::vec2(4.0, 4.0))
                .with_min_y(rect.top() + 18.0);
            if let Some(h) = history.get(i) {
                crate::theme::sparkline(
                    &painter,
                    graph,
                    h,
                    100.0,
                    crate::backend::CORE_HISTORY_LEN,
                    crate::theme::cpu(),
                );
            }
            // Kernel time, darker, under the total as Task Manager draws it.
            if let Some(k) = kernel.and_then(|k| k.get(i)) {
                crate::theme::sparkline(
                    &painter,
                    graph,
                    k,
                    100.0,
                    crate::backend::CORE_HISTORY_LEN,
                    {
                        // An opaque, darker shade of the CPU colour in both themes.
                        let c = crate::theme::cpu();
                        let dim = |v: u8| (f32::from(v) * 0.55) as u8;
                        egui::Color32::from_rgb(dim(c.r()), dim(c.g()), dim(c.b()))
                    },
                );
            }
            painter.text(
                rect.left_top() + egui::vec2(6.0, 3.0),
                egui::Align2::LEFT_TOP,
                &label,
                egui::FontId::proportional(11.0),
                visuals.weak_text_color(),
            );
            painter.text(
                rect.right_top() + egui::vec2(-6.0, 3.0),
                egui::Align2::RIGHT_TOP,
                crate::i18n::percent(format!("{load:.0}")),
                egui::FontId::proportional(12.0),
                color,
            );
            let mut text = format!("{label}: {}", crate::i18n::percent(format!("{load:.1}")));
            if let Some(c) = cpu {
                text.push_str(&{
                    let __wtm_i18n_0 = &(c.group);
                    let __wtm_i18n_1 = &(c.core);
                    let __wtm_i18n_2 = &(c.efficiency_class);
                    crate::i18n::format(
                        " · Group {0}, physical core {1}, Windows class {2}",
                        &[
                            format!("{}", __wtm_i18n_0),
                            format!("{}", __wtm_i18n_1),
                            format!("{}", __wtm_i18n_2),
                        ],
                    )
                });
            }
            response
                .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Label, true, text.clone()));
            response.on_hover_text(text);
        }
    });
}

#[cfg(test)]
pub(crate) fn performance(ui: &mut Ui, data: &Data) {
    performance_focused(
        ui,
        data,
        None,
        &mut crate::charts::State::default(),
        &mut crate::performance_view::State::default(),
    );
}

fn performance_focused(
    ui: &mut Ui,
    data: &Data,
    focus: Option<crate::overview::Resource>,
    view: &mut crate::charts::State,
    selection: &mut crate::performance_view::State,
) {
    let Some(snap) = &data.snapshot else {
        crate::theme::loading(ui, crate::i18n::tr("Waiting for monitoring data…"));
        return;
    };
    let s = &snap.system;
    let focused = focus.is_some();
    if let Some(resource) = focus {
        selection.page = resource.into();
        selection.device = None;
    }
    let entries = selection.arrange(crate::performance_view::entries(data));
    selection.settle(&entries);
    if selection.summary {
        let changed = selection.summary_view(ui, &entries);
        if !changed {
            return;
        }
    }
    if ui.available_width() >= crate::performance_view::RAIL_FROM {
        ui.horizontal_top(|ui| {
            let changed = selection.rail(ui, &entries) || focused;
            ui.add_space(12.0);
            ui.vertical(|ui| performance_content(ui, data, s, changed, view, selection));
        });
    } else {
        let changed = selection.navigation(ui, &entries) || focused;
        performance_content(ui, data, s, changed, view, selection);
    }
}

fn performance_content(
    ui: &mut Ui,
    data: &Data,
    s: &wtm_core::SystemStats,
    changed: bool,
    view: &mut crate::charts::State,
    selection: &mut crate::performance_view::State,
) {
    use crate::performance_view::Page;
    let device = selection.device.clone();
    let device = device.as_deref();
    view.plot_height = match (selection.page, device) {
        (Page::All, _) => 128.0,
        // Two graphs: active time and transfer rate.
        (Page::Disk, Some(_)) => (ui.available_height() * 0.24).clamp(96.0, 220.0),
        (Page::Gpu, Some(_)) => (ui.available_height() * 0.26).clamp(110.0, 240.0),
        (Page::Memory | Page::Network, _) => (ui.available_height() - 240.0).clamp(128.0, 600.0),
        _ => (ui.available_height() * 0.32).clamp(128.0, 280.0),
    };
    let mut area = egui::ScrollArea::vertical().id_salt((
        "performance",
        selection.page,
        device.map(str::to_owned),
    ));
    let requested_scroll = crate::theme::take_scroll(ui, "performance");
    if changed {
        area = area.vertical_scroll_offset(0.0);
    } else if let Some(y) = requested_scroll {
        area = area.vertical_scroll_offset(y);
    }
    let out = area.show(ui, |ui| {
        view.controls(ui, data);
        // The selected GPU's stable key, for its saved engine graphs.
        let gpu_key = selection.device_key().unwrap_or_default();
        let mut show_section = |ui: &mut Ui, page| {
            match page {
                Page::Cpu => perf_cpu(ui, data, s, view, (selection.page == Page::Cpu).then_some(&mut selection.class)),
                Page::Memory => perf_memory(ui, data, s, view, selection.page == Page::Memory),
                Page::Battery => crate::perf_pages::battery(ui, data, view),
                Page::Gpu => match device.and_then(|d| d.strip_prefix("gpu:")).filter(|_| selection.page == Page::Gpu) {
                    Some(luid) => {
                        // Saved only once an engine is chosen.
                        let mut choice = selection.engines.get(&gpu_key).cloned().unwrap_or_default();
                        crate::perf_pages::gpu(ui, data, s, view, luid, &mut selection.engine_search, &mut choice);
                        if !choice.is_empty() {
                            selection.engines.insert(gpu_key.clone(), choice);
                        }
                    }
                    None => perf_gpu(ui, data, s, view, (selection.page == Page::Gpu).then_some(&mut selection.engine_search)),
                },
                Page::Network => match device
                    .and_then(|d| d.strip_prefix("net:"))
                    .and_then(|luid| u64::from_str_radix(luid, 16).ok())
                    .filter(|_| selection.page == Page::Network)
                {
                    Some(luid) => crate::perf_pages::network(ui, data, s, view, luid),
                    None => {
                        if selection.page == Page::Network {
                            ui.weak(crate::i18n::tr("Combined traffic of all adapters."));
                        }
                        perf_network(ui, data, s, view);
                    }
                },
                Page::Disk => match device
                    .and_then(|d| d.strip_prefix("disk:"))
                    .and_then(|n| n.parse::<u32>().ok())
                    .filter(|_| selection.page == Page::Disk)
                {
                    Some(number) => crate::perf_pages::disk(ui, data, s, view, number),
                    None => {
                        if selection.page == Page::Disk {
                            ui.weak(crate::i18n::tr("The chart shows the I/O of all processes together; each disk has its own page with its graphs."));
                        }
                        perf_disk(ui, data, s, view);
                    }
                },
                Page::All => perf_summary(ui, data, s, view),
            }
            ui.add_space(0.0);
        };
        ui.add_space(0.0);
        if selection.page != Page::All {
            show_section(ui, selection.page);
            if let Some(device) = crate::device_history::wanted(selection).map(str::to_owned) {
                crate::device_history::show(ui, data, &device, &mut selection.history);
            }
            match selection.page {
                Page::Disk if !device.is_some_and(|d| d.starts_with("disk:")) => {
                    crate::perf_pages::top_processes(ui, data, false)
                }
                Page::Network => crate::perf_pages::top_processes(ui, data, true),
                _ => {}
            }
        } else if ui.available_width() >= PERF_TWO_COLUMNS {
            ui.columns(2, |cols| {
                for (col, list) in cols.iter_mut().zip([
                    &[Page::Cpu, Page::Disk, Page::All][..],
                    &[Page::Memory, Page::Gpu, Page::Network][..],
                ]) {
                    for &page in list {
                        show_section(col, page);
                    }
                }
            });
        } else {
            for page in [Page::Cpu, Page::Memory, Page::Gpu, Page::Network, Page::Disk, Page::All] {
                show_section(ui, page);
            }
        }
    });
    crate::theme::more_below(ui, "performance", &out, ui.visuals().panel_fill);
}

/// GPU engines listed by load; the rest are summarised in one line.
const GPU_ENGINES_SHOWN: usize = 4;

/// Width from which the Performance tab uses two columns.
const PERF_TWO_COLUMNS: f32 = 900.0;

/// Each series of a rate graph in its colour with its current value, for
/// the card title.
fn rate_legend(series: [(&str, f64, Color32); 2]) -> [(String, Color32); 2] {
    series.map(|(name, rate, color)| (format!("● {name} {}/s", format_bytes(rate)), color))
}

fn perf_cpu(
    ui: &mut Ui,
    data: &Data,
    s: &wtm_core::SystemStats,
    view: &mut crate::charts::State,
    mut filter: Option<&mut Option<u8>>,
) {
    crate::theme::card_with(
        ui,
        "CPU",
        &[(
            &crate::i18n::percent(format!("{:.0}", s.cpu_percent)),
            crate::theme::load_color(s.cpu_percent),
        )],
        |ui| {
            // As Process Explorer's graph: who used the CPU at that moment.
            view.plot_noted(
                ui,
                "cpu_plot",
                &data.history.times,
                &[("CPU", &data.history.cpu, crate::theme::cpu())],
                crate::charts::Unit::Percent,
                &|i| {
                    data.history.top_cpu_at(i).map(|top| {
                        format!(
                            "{} {}",
                            top.name,
                            crate::i18n::percent(format!("{:.1}", top.cpu))
                        )
                    })
                },
            );
            if filter.is_some() {
                crate::perf_pages::cpu_details(ui, data, s);
            }
            if !s.core_percent.is_empty() {
                ui.add_space(0.0);
                ui.weak({
                    let __wtm_i18n_0 = &(s.core_percent.len());
                    crate::i18n::format(
                        "Per logical processor ({0})",
                        &[format!("{}", __wtm_i18n_0)],
                    )
                });
                if let Some(t) = data.cpu_topology.as_ref().filter(|t| t.hybrid()) {
                    let summary = t
                        .classes()
                        .iter()
                        .rev()
                        .map(|class| {
                            let __wtm_i18n_0 = &(t.tier(*class));
                            let __wtm_i18n_1 = &(t
                                .cpus
                                .iter()
                                .filter(|c| c.efficiency_class == *class)
                                .count());
                            crate::i18n::format(
                                "{0}: {1} threads",
                                &[__wtm_i18n_0.to_string(), format!("{}", __wtm_i18n_1)],
                            )
                        })
                        .collect::<Vec<_>>()
                        .join(" · ");
                    ui.label(summary).on_hover_text(crate::i18n::tr(
                        "Relative Windows CPU performance tiers; not vendor model identifiers.",
                    ));
                    if t.groups().len() > 1 {
                        ui.weak(crate::i18n::tr("Per-core tier labels are unavailable across multiple processor groups."));
                    }
                }
                if let Some(class) = filter.as_mut() {
                    crate::performance_view::cpu_filter(
                        ui,
                        class,
                        data.cpu_topology.as_ref(),
                        s.core_percent.len(),
                    );
                }
                let kernel = &data.history.core_kernel;
                ui.horizontal_wrapped(|ui| {
                    ui.checkbox(
                        &mut view.options.kernel_time,
                        crate::i18n::tr("Show kernel time"),
                    )
                    .on_hover_text(crate::i18n::tr(
                        "The darker area of each graph is time the processor spent in Windows kernel code, drivers and interrupts.",
                    ));
                });
                core_grid(
                    ui,
                    &s.core_percent,
                    &data.history.cores,
                    (view.options.kernel_time && kernel.len() == s.core_percent.len())
                        .then_some(&kernel[..]),
                    data.cpu_topology.as_ref(),
                    filter.as_deref().copied().flatten(),
                );
            }
        },
    );
}

fn perf_memory(
    ui: &mut Ui,
    data: &Data,
    s: &wtm_core::SystemStats,
    view: &mut crate::charts::State,
    focused: bool,
) {
    let mem_pct = if s.memory_total > 0 {
        s.memory_used() as f64 / s.memory_total as f64 * 100.0
    } else {
        0.0
    };
    crate::theme::card_with(
        ui,
        crate::i18n::tr("Memory"),
        &[(
            &format!(
                "{} / {} ({})",
                format_bytes(s.memory_used() as f64),
                format_bytes(s.memory_total as f64),
                crate::i18n::percent(format!("{mem_pct:.0}"))
            ),
            crate::theme::load_color(mem_pct as f32),
        )],
        |ui| {
            history_plot(
                ui,
                "mem_plot",
                crate::i18n::tr("Memory"),
                &data.history.times,
                &data.history.memory,
                crate::theme::memory(),
                view,
            );
            ui.add_space(0.0);
            let committed = s.commit_limit.saturating_sub(s.commit_available);
            ui.horizontal_wrapped(|ui| {
                ui.weak({
                    let __wtm_i18n_0 = &(format_bytes(s.memory_used() as f64));
                    crate::i18n::format("In use {0}", std::slice::from_ref(__wtm_i18n_0))
                });
                ui.weak("·");
                ui.weak({
                    let __wtm_i18n_0 = &(format_bytes(s.memory_available as f64));
                    crate::i18n::format("Available {0}", std::slice::from_ref(__wtm_i18n_0))
                });
                ui.weak("·");
                ui.weak({
                    let __wtm_i18n_0 = &(format_bytes(committed as f64));
                    let __wtm_i18n_1 = &(format_bytes(s.commit_limit as f64));
                    crate::i18n::format(
                        "Committed {0} of {1}",
                        &[__wtm_i18n_0.to_string(), __wtm_i18n_1.to_string()],
                    )
                });
            });
            crate::memory_view::show(ui, data.memory_composition.as_ref());
            if focused {
                crate::perf_pages::memory_details(ui, data);
            }
        },
    );
}

fn perf_gpu(
    ui: &mut Ui,
    data: &Data,
    s: &wtm_core::SystemStats,
    view: &mut crate::charts::State,
    mut search: Option<&mut String>,
) {
    crate::theme::card_with(
        ui,
        "GPU",
        &[(
            &crate::i18n::format("{0}%  busiest engine", &[format!("{:.0}", s.gpu_percent)]),
            crate::theme::gpu(),
        )],
        |ui| {
            history_plot(
                ui,
                "gpu_plot",
                "GPU",
                &data.history.times,
                &data.history.gpu,
                crate::theme::gpu(),
                view,
            );
            if let Some(search) = search.as_mut() {
                ui.weak(crate::i18n::tr("Current engine-type totals across GPUs; the chart follows the busiest engine. Per-device history and VRAM are not recorded here."));
                let search_label = ui.label(crate::i18n::tr("Find GPU engine types"));
                ui.add(egui::TextEdit::singleline(*search).desired_width(ui.available_width()))
                    .labelled_by(search_label.id);
                if s.gpu_engines.is_empty() {
                    ui.weak(crate::i18n::tr("GPU engine counters are unavailable."));
                }
            }
            if !s.gpu_engines.is_empty() {
                // The busiest engines; most of the others idle at 0%.
                let mut engines: Vec<&(String, f32)> = s.gpu_engines.iter().collect();
                engines.sort_by(|a, b| b.1.total_cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
                let limit = if let Some(query) = search.as_deref() {
                    let query = query.trim().to_lowercase();
                    engines.retain(|(name, _)| name.to_lowercase().contains(&query));
                    if engines.is_empty() {
                        ui.weak(crate::i18n::tr("No GPU engine types match this search."));
                    }
                    engines.len()
                } else {
                    GPU_ENGINES_SHOWN
                };
                ui.add_space(0.0);
                load_bars(
                    ui,
                    "gpu_engines",
                    engines.iter().take(limit).map(|(name, load)| {
                        (
                            name.clone(),
                            *load,
                            crate::i18n::percent(format!("{load:.0}")),
                        )
                    }),
                );
                if engines.len() > limit {
                    let rest: Vec<String> = engines[GPU_ENGINES_SHOWN..]
                        .iter()
                        .map(|(name, load)| {
                            format!("{name} {}", crate::i18n::percent(format!("{load:.0}")))
                        })
                        .collect();
                    ui.weak({
                        let __wtm_i18n_0 = &(engines.len() - GPU_ENGINES_SHOWN);
                        crate::i18n::format("+ {0} more engines", &[format!("{}", __wtm_i18n_0)])
                    })
                    .on_hover_text(rest.join("\n"));
                }
            }
        },
    );
}

fn perf_network(
    ui: &mut Ui,
    data: &Data,
    s: &wtm_core::SystemStats,
    view: &mut crate::charts::State,
) {
    let legend = rate_legend([
        (
            crate::i18n::tr("Receive"),
            s.net_rx_rate,
            crate::theme::net_rx(),
        ),
        (
            crate::i18n::tr("Send"),
            s.net_tx_rate,
            crate::theme::net_tx(),
        ),
    ]);
    crate::theme::card_with(
        ui,
        crate::i18n::tr("Network"),
        &legend.each_ref().map(|(t, c)| (t.as_str(), *c)),
        |ui| {
            rate_plot(
                ui,
                "net_plot",
                &data.history.times,
                [
                    (
                        crate::i18n::tr("Receive"),
                        &data.history.net_rx,
                        crate::theme::net_rx(),
                    ),
                    (
                        crate::i18n::tr("Send"),
                        &data.history.net_tx,
                        crate::theme::net_tx(),
                    ),
                ],
                view,
            );
        },
    );
}

fn perf_disk(ui: &mut Ui, data: &Data, s: &wtm_core::SystemStats, view: &mut crate::charts::State) {
    let legend = rate_legend([
        (
            crate::i18n::tr("Read"),
            s.io_read_rate,
            crate::theme::disk_read(),
        ),
        (
            crate::i18n::tr("Write"),
            s.io_write_rate,
            crate::theme::disk_write(),
        ),
    ]);
    crate::theme::card_with(
        ui,
        crate::i18n::tr("Disk & I/O"),
        &legend.each_ref().map(|(t, c)| (t.as_str(), *c)),
        |ui| {
            rate_plot(
                ui,
                "io_plot",
                &data.history.times,
                [
                    (
                        crate::i18n::tr("Read"),
                        &data.history.io_read,
                        crate::theme::disk_read(),
                    ),
                    (
                        crate::i18n::tr("Write"),
                        &data.history.io_write,
                        crate::theme::disk_write(),
                    ),
                ],
                view,
            );
            if !s.disks.is_empty() {
                ui.add_space(0.0);
                load_bars(
                    ui,
                    "disks",
                    s.disks.iter().map(|d| {
                        (
                            {
                                let __wtm_i18n_0 = &(d.name);
                                crate::i18n::format("Disk {0}", std::slice::from_ref(__wtm_i18n_0))
                            },
                            d.active_percent,
                            {
                                let __wtm_i18n_0 = &(d.active_percent);
                                let __wtm_i18n_1 = &(format_bytes(d.read_rate));
                                let __wtm_i18n_2 = &(format_bytes(d.write_rate));
                                crate::i18n::format(
                                    "{0}% active   read {1}/s   write {2}/s",
                                    &[
                                        format!("{:.0}", __wtm_i18n_0),
                                        __wtm_i18n_1.to_string(),
                                        __wtm_i18n_2.to_string(),
                                    ],
                                )
                            },
                        )
                    }),
                );
            }
        },
    );
}

fn perf_summary(
    ui: &mut Ui,
    data: &Data,
    s: &wtm_core::SystemStats,
    _view: &mut crate::charts::State,
) {
    crate::theme::card(ui, crate::i18n::tr("System"), |ui| {
        // A short list of facts: no stripes that would end mid-card.
        egui::Grid::new("perf_grid")
            .num_columns(2)
            .spacing([8.0, 4.0])
            .show(ui, |ui| {
                let mut row = |k: &str, v: String| {
                    ui.weak(k);
                    ui.strong(v);
                    crate::theme::end_row(ui);
                };
                row(
                    crate::i18n::tr("Logical processors"),
                    s.logical_cpus.to_string(),
                );
                row(crate::i18n::tr("Processes"), s.process_count.to_string());
                row(crate::i18n::tr("Threads"), s.thread_count.to_string());
                row(crate::i18n::tr("Handles"), s.handle_count.to_string());
                row(
                    crate::i18n::tr("Committed"),
                    format!(
                        "{} / {}",
                        format_bytes(s.commit_limit.saturating_sub(s.commit_available) as f64),
                        format_bytes(s.commit_limit as f64)
                    ),
                );
                if let Some(up) = data.perf_facts.uptime {
                    row(crate::i18n::tr("Up time"), crate::perf_pages::uptime(up));
                }
            });
    });
}
fn governor(ui: &mut Ui, data: &Data, intents: &mut Vec<Intent>) {
    let Some(status) = &data.status else {
        crate::theme::panel(ui, |ui| {
            crate::theme::empty_state(
                ui,
                crate::i18n::tr("Service not running"),
                crate::i18n::tr(
                    "The governor runs inside the RustWTM service. Install and start it from an elevated prompt:",
                ),
            );
            ui.add_space(0.0);
            ui.code("wtm-service install\nwtm-service start");
        });
        return;
    };
    crate::theme::card(ui, crate::i18n::tr("Status"), |ui| {
        governor_status(ui, status)
    });
    ui.add_space(0.0);
    crate::theme::card(
        ui,
        &crate::i18n::format(
            "Managed processes ({0})",
            &[status.managed.len().to_string()],
        ),
        |ui| managed_table(ui, status, intents),
    );
}

/// The governor's mode and settings, as a list of facts.
fn governor_status(ui: &mut Ui, status: &wtm_ipc::Status) {
    egui::Grid::new("gov_grid")
        .num_columns(2)
        .spacing([8.0, 4.0])
        .show(ui, |ui| {
            let mode = if status.dry_run {
                RichText::new(crate::i18n::tr(
                    "Monitoring only (decisions are only logged)",
                ))
                .color(crate::theme::text_color(ui, warn()))
            } else {
                RichText::new(crate::i18n::tr("Enforcing"))
                    .color(crate::theme::text_color(ui, good()))
            };
            let mut row = |k: &str, v: RichText| {
                ui.weak(k);
                ui.label(v);
                crate::theme::end_row(ui);
            };
            row(crate::i18n::tr("Mode"), mode);
            row(
                crate::i18n::tr("Governor"),
                RichText::new(if status.governor_enabled {
                    crate::i18n::tr("enabled")
                } else {
                    crate::i18n::tr("disabled")
                }),
            );
            row(
                crate::i18n::tr("Thresholds"),
                RichText::new({
                    let __wtm_i18n_0 = &(status.high_cpu_percent);
                    let __wtm_i18n_1 = &(status.recover_cpu_percent);
                    crate::i18n::format(
                        "act at ≥ {0}% CPU, roll back at ≤ {1}%",
                        &[
                            format!("{:.0}", __wtm_i18n_0),
                            format!("{:.0}", __wtm_i18n_1),
                        ],
                    )
                }),
            );
            row(
                crate::i18n::tr("Rules"),
                RichText::new(status.rules.to_string()),
            );
            row(
                crate::i18n::tr("Config"),
                RichText::new(&status.config_path).monospace(),
            );
        });
}

/// What the service limits right now, sortable.
fn managed_table(ui: &mut Ui, status: &wtm_ipc::Status, intents: &mut Vec<Intent>) {
    if status.managed.is_empty() {
        ui.weak(crate::i18n::tr("No process is currently limited."));
        return;
    }
    use crate::sort::{Sort, header, text};
    let sources = |m: &wtm_ipc::Managed| {
        let s: Vec<String> = m.sources.iter().map(crate::i18n::debug).collect();
        s.join(", ")
    };
    let mut rows: Vec<_> = status.managed.iter().collect();
    let mut sort = Sort::load(ui, "managed", Sort::new(1, false));
    sort.apply(&mut rows, |a, b, col| match col {
        0 => a.target.pid.cmp(&b.target.pid),
        1 => text(&a.target.name, &b.target.name),
        2 => text(&sources(a), &sources(b)),
        _ => text(&a.summary, &b.summary),
    });
    let row_height = ui.spacing().interact_size.y;
    crate::theme::sideways(
        ui,
        "managed_columns",
        egui::ScrollArea::horizontal()
            .id_salt("managed_columns")
            .auto_shrink([false, true]),
        crate::theme::card_fill(ui),
        |ui| {
            ui.set_min_width(680.0);
            crate::theme::table(ui)
                .id_salt("managed_table")
                .striped(true)
                .resizable(true)
                .auto_shrink([false, true])
                .min_scrolled_height(0.0)
                .max_scroll_height(320.0)
                .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
                .column(Column::initial(64.0))
                .column(Column::initial(220.0).clip(true))
                .column(Column::initial(160.0).clip(true))
                .column(Column::remainder().at_least(200.0).clip(true))
                .header(row_height, |mut row| {
                    for (col, label) in [
                        "PID",
                        crate::i18n::tr("Name"),
                        crate::i18n::tr("Source"),
                        crate::i18n::tr("Effective limits"),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        row.col(|ui| {
                            crate::theme::table_cell(ui, |ui| {
                                header(ui, label, col, col == 0, &mut sort)
                            })
                        });
                    }
                })
                .body(|body| {
                    body.rows(row_height, rows.len(), |mut row| {
                        let managed = rows[row.index()];
                        row.col(|ui| {
                            crate::theme::table_cell(ui, |ui| {
                                crate::theme::right(ui, managed.target.pid.to_string())
                            })
                        });
                        row.col(|ui| {
                            crate::theme::table_cell(ui, |ui| {
                                let response = ui
                                    .add(
                                        egui::Label::new(&managed.target.name)
                                            .truncate()
                                            .sense(egui::Sense::click()),
                                    )
                                    .on_hover_text(&managed.target.name);
                                crate::context_actions::menu(
                                    &response,
                                    (
                                        "managed-process",
                                        managed.target.pid,
                                        managed.target.create_time,
                                    ),
                                    |ui| {
                                        crate::context_actions::copy(ui, "PID", || {
                                            managed.target.pid.to_string()
                                        });
                                        if crate::context_actions::action(
                                            ui,
                                            crate::i18n::tr("Show in Processes"),
                                        ) {
                                            intents.push(Intent::Reveal(managed.target.clone()));
                                        }
                                    },
                                );
                            })
                        });
                        row.col(|ui| {
                            crate::theme::table_cell(ui, |ui| {
                                let value = sources(managed);
                                ui.add(egui::Label::new(&value).truncate());
                            })
                        });
                        row.col(|ui| {
                            crate::theme::table_cell(ui, |ui| {
                                let value = crate::i18n::message(&managed.summary);
                                ui.add(egui::Label::new(value.as_ref()).truncate());
                            })
                        });
                    })
                });
        },
    );
    sort.store(ui, "managed");
}

/// Order of event levels when sorting, the most severe last.
fn level_rank(level: EventLevel) -> u8 {
    match level {
        EventLevel::Info => 0,
        EventLevel::Warn => 1,
        EventLevel::Error => 2,
    }
}

#[derive(Default)]
struct EventsView {
    level: Option<EventLevel>,
    source: Option<crate::event_rows::Source>,
    search: String,
    selected: Option<(crate::event_rows::Source, u64, u64)>,
}

/// The process an event names, if it still runs: its PID alone may have
/// been reused since.
fn event_process(data: &Data, pid: Option<u32>, name: Option<&str>) -> Option<ProcessRef> {
    let (pid, name) = (pid?, name?);
    let snapshot = data.snapshot.as_ref()?;
    snapshot
        .processes
        .iter()
        .find(|p| p.pid == pid && p.name.eq_ignore_ascii_case(name))
        .map(ProcessRef::from)
}

fn events(ui: &mut Ui, data: &Data, view: &mut EventsView) -> Vec<Intent> {
    use crate::event_rows::Source;
    use crate::sort::{Sort, header, text};
    let mut intents = Vec::new();
    let all = crate::event_rows::rows(data);
    if all.is_empty() {
        view.selected = None;
        crate::theme::panel(ui, |ui| {
            crate::theme::empty_state(
                ui,
                crate::i18n::tr("No events yet."),
                crate::i18n::tr(
                    "Decisions of the service, actions taken from this window and container alerts are listed here.",
                ),
            );
        });
        return intents;
    }
    crate::theme::panel(ui, |ui| {
        ui.horizontal_wrapped(|ui| {
            for (value, label) in [
                (None, crate::i18n::tr("All events")),
                (Some(EventLevel::Info), crate::i18n::tr("Information")),
                (Some(EventLevel::Warn), crate::i18n::tr("Warnings")),
                (Some(EventLevel::Error), crate::i18n::tr("Errors")),
            ] {
                crate::theme::choice(ui, &mut view.level, value, label);
            }
        });
        ui.horizontal_wrapped(|ui| {
            crate::theme::choice(ui, &mut view.source, None, crate::i18n::tr("All sources"));
            for source in Source::ALL {
                crate::theme::choice(ui, &mut view.source, Some(source), source.label());
            }
        });
        ui.horizontal_wrapped(|ui| {
            let label = ui.label(crate::i18n::tr("Search events"));
            ui.add(
                egui::TextEdit::singleline(&mut view.search)
                    .hint_text(crate::i18n::tr("Process, PID or message"))
                    .desired_width((ui.available_width() - 100.0).clamp(100.0, 320.0)),
            )
            .labelled_by(label.id);
            if !view.search.is_empty() && ui.small_button(crate::i18n::tr("Clear search")).clicked()
            {
                view.search.clear();
            }
        });
    });
    let query = view.search.trim().to_lowercase();
    let mut items: Vec<_> = all
        .iter()
        .rev()
        .filter(|e| view.level.is_none_or(|l| e.level == l))
        .filter(|e| view.source.is_none_or(|s| e.source == s))
        .filter(|e| {
            query.is_empty()
                || e.name.unwrap_or("").to_lowercase().contains(&query)
                || e.raw().to_lowercase().contains(&query)
                || e.text().to_lowercase().contains(&query)
                || e.source.label().to_lowercase().contains(&query)
                || e.pid.is_some_and(|pid| pid.to_string().contains(&query))
        })
        .collect();
    ui.weak(crate::i18n::format_count(
        "{0} of {1} event",
        "{0} of {1} events",
        all.len(),
        &[items.len().to_string(), all.len().to_string()],
    ));
    // Filtering keeps an open detail; eviction from the bounded buffer clears it.
    if let Some(event) = view
        .selected
        .and_then(|key| all.iter().find(|e| e.key == key))
    {
        crate::theme::card(ui, crate::i18n::tr("Event details"), |ui| {
            ui.horizontal_wrapped(|ui| {
                crate::theme::colored(
                    ui,
                    level_color(ui, event.level),
                    crate::i18n::debug(event.level),
                );
                ui.weak(event.source.label());
                if let Some(name) = event.name {
                    ui.strong(name);
                }
                if let Some(pid) = event.pid {
                    ui.monospace(format!("PID {pid}"));
                }
                if ui.small_button(crate::i18n::tr("Copy message")).clicked() {
                    ui.ctx().copy_text(event.text().into_owned());
                }
                if ui.small_button(crate::i18n::tr("Close details")).clicked() {
                    view.selected = None;
                }
            });
            egui::ScrollArea::vertical()
                .id_salt("event_detail")
                .max_height(96.0)
                .show(ui, |ui| {
                    ui.add(
                        egui::Label::new(event.text().as_ref())
                            .wrap()
                            .selectable(true),
                    );
                });
            ui.add(egui::Label::new(RichText::new(event.source.explanation()).weak()).wrap());
            if event.source == Source::Service && event.about_sensors() {
                ui.add(
                    egui::Label::new(
                        RichText::new(crate::i18n::tr(
                            "Sensor and cooling changes are logged once they have lasted about six seconds, and only while the sensor helper runs.",
                        ))
                        .weak(),
                    )
                    .wrap(),
                );
            }
            ui.horizontal_wrapped(|ui| {
                if event.source == Source::Docker
                    && ui.button(crate::i18n::tr("Show in Containers")).clicked()
                {
                    intents.push(Intent::ShowContainers);
                }
                if event.about_sensors() && ui.button(crate::i18n::tr("Show sensors")).clicked() {
                    intents.push(Intent::ShowSensors);
                }
                if event.pid.is_some() && event.name.is_some() {
                    match event_process(data, event.pid, event.name) {
                        Some(process) => {
                            if ui.button(crate::i18n::tr("Show process")).clicked() {
                                intents.push(Intent::Reveal(process));
                            }
                        }
                        None => {
                            ui.weak(crate::i18n::tr("The process is no longer running."));
                        }
                    }
                }
            });
        });
    } else {
        view.selected = None;
    }
    ui.add_space(0.0);
    // Newest first, the order they arrive in.
    let mut sort = Sort::load(ui, "event_rows", Sort::new(0, true));
    sort.apply(&mut items, |a, b, col| match col {
        0 => a.unix_ms.cmp(&b.unix_ms),
        1 => level_rank(a.level).cmp(&level_rank(b.level)),
        2 => text(a.source.label(), b.source.label()),
        3 => a.pid.cmp(&b.pid),
        4 => text(a.name.unwrap_or(""), b.name.unwrap_or("")),
        _ => text(a.raw(), b.raw()),
    });
    let row_height = ui.spacing().interact_size.y;
    // Every header fits at first; narrow windows scroll sideways.
    let widths: Vec<f32> = [
        ("Time", 80.0),
        ("Level", 90.0),
        ("Source", 100.0),
        ("PID", 64.0),
        ("Process", 160.0),
    ]
    .iter()
    .map(|(label, width)| crate::sort::width(ui, label, *width))
    .collect();
    let min_width = widths.iter().sum::<f32>() + 200.0;
    crate::theme::table_panel(ui, "events", min_width, |ui| {
        if items.is_empty() {
            crate::theme::empty_state(
                ui,
                crate::i18n::tr("No events of this kind"),
                crate::i18n::tr("Choose another level to see more."),
            );
            return;
        }
        crate::theme::table(ui)
            .striped(true)
            .resizable(true)
            .cell_layout(egui::Layout::left_to_right(egui::Align::Center))
            .column(Column::initial(widths[0]))
            .column(Column::initial(widths[1]))
            .column(Column::initial(widths[2]).clip(true))
            .column(Column::initial(widths[3]))
            .column(Column::initial(widths[4]).clip(true))
            .column(Column::remainder().clip(true))
            .header(row_height, |mut h| {
                for (col, (label, numeric)) in [
                    (crate::i18n::tr("Time"), false),
                    (crate::i18n::tr("Level"), false),
                    (crate::i18n::tr("Source"), false),
                    ("PID", true),
                    (crate::i18n::tr("Process"), false),
                    (crate::i18n::tr("Message"), false),
                ]
                .into_iter()
                .enumerate()
                {
                    h.col(|ui| {
                        crate::theme::table_cell(ui, |ui| {
                            header(ui, label, col, numeric, &mut sort);
                        })
                    });
                }
            })
            .body(|body| {
                body.rows(row_height, items.len(), |mut row| {
                    let e = items[row.index()];
                    row.col(|ui| {
                        crate::theme::table_cell(ui, |ui| {
                            let time = chrono::DateTime::from_timestamp_millis(e.unix_ms as i64)
                                .map(|t| {
                                    t.with_timezone(&chrono::Local)
                                        .format("%H:%M:%S")
                                        .to_string()
                                })
                                .unwrap_or_default();
                            ui.label(RichText::new(time).monospace().size(11.5));
                        })
                    });
                    row.col(|ui| {
                        crate::theme::table_cell(ui, |ui| {
                            let color = level_color(ui, e.level);
                            crate::theme::pill(ui, color, &crate::i18n::debug(e.level));
                        })
                    });
                    row.col(|ui| {
                        crate::theme::table_cell(ui, |ui| {
                            ui.label(e.source.label());
                        })
                    });
                    row.col(|ui| {
                        crate::theme::table_cell(ui, |ui| {
                            crate::theme::right(
                                ui,
                                e.pid.map(|p| p.to_string()).unwrap_or_default(),
                            );
                        })
                    });
                    row.col(|ui| {
                        crate::theme::table_cell(ui, |ui| {
                            ui.label(e.name.unwrap_or_default());
                        })
                    });
                    row.col(|ui| {
                        crate::theme::table_cell(ui, |ui| {
                            let message = e.text();
                            // A label, so the message starts where its header does.
                            let response = crate::theme::table_name(
                                ui,
                                message.as_ref(),
                                view.selected == Some(e.key),
                            );
                            let mut open = response.clicked();
                            crate::context_actions::menu(&response, ("event", e.key), |ui| {
                                if crate::context_actions::action(
                                    ui,
                                    crate::i18n::tr("Copy message"),
                                ) {
                                    ui.ctx().copy_text(message.to_string());
                                }
                                open |=
                                    crate::context_actions::action(ui, crate::i18n::tr("Details"));
                            });
                            if open {
                                view.selected = Some(e.key);
                            }
                        })
                    });
                });
            });
    });
    sort.store(ui, "event_rows");
    intents
}

/// A change asked about before it is made: stopping or disabling a service
/// can break what depends on it, and a blocked program stays offline.
#[derive(Debug, Clone, PartialEq)]
enum Change {
    Service {
        name: String,
        display: String,
        op: ServiceOp,
    },
    Block {
        path: String,
        name: String,
    },
}

impl Change {
    fn needs_confirming(op: ServiceOp) -> bool {
        matches!(
            op,
            ServiceOp::Stop
                | ServiceOp::Restart
                | ServiceOp::StartType(wtm_core::StartType::Disabled)
        )
    }

    /// The confirming button's label and the question.
    fn describe(&self) -> (String, String) {
        match self {
            Change::Service { display, op, .. } => {
                let (title, question) = match op {
                    ServiceOp::Restart => (
                        "Restart",
                        "Restart the service \"{0}\"? It stops for a moment; programs that rely on it may lose their connection to it.",
                    ),
                    ServiceOp::StartType(_) => (
                        "Disable",
                        "Disable the service \"{0}\"? It will no longer start, not even when Windows or a program needs it.",
                    ),
                    _ => (
                        "Stop",
                        "Stop the service \"{0}\"? Programs that rely on it may stop working until it runs again.",
                    ),
                };
                (
                    crate::i18n::tr(title).to_owned(),
                    crate::i18n::format(question, std::slice::from_ref(display)),
                )
            }
            Change::Block { name, .. } => (
                crate::i18n::tr("Block network access").to_owned(),
                crate::i18n::format(
                    "Block network access for {0}? It cannot connect until you unblock it in the Network tab.",
                    std::slice::from_ref(name),
                ),
            ),
        }
    }

    fn command(&self) -> UiCommand {
        match self.clone() {
            Change::Service { name, op, .. } => UiCommand::Service { name, op },
            Change::Block { path, .. } => UiCommand::Firewall { path, block: true },
        }
    }
}

/// Actions for the selected service; requires elevation to take effect.
/// Task Manager's Set affinity: the processors the process may run on, out
/// of those of its processor group (`system`, as Windows reports it with the
/// process's own mask).
fn affinity_editor(
    ui: &mut Ui,
    sel: &ProcessRef,
    mask: u64,
    system: u64,
    intents: &mut Vec<Intent>,
) {
    let id = egui::Id::unique(("affinity-editor", sel.pid, sel.create_time));
    let mut editing: Option<u64> = ui.data(|d| d.get_temp(id));
    if editing.is_none() && ui.small_button(crate::i18n::tr("Set affinity…")).clicked() {
        editing = Some(mask & system);
    }
    let mut done = false;
    if let Some(chosen) = editing.as_mut() {
        ui.group(|ui| {
            let mut all = *chosen == system;
            if ui
                .checkbox(&mut all, crate::i18n::tr("All processors"))
                .changed()
            {
                *chosen = if all { system } else { 0 };
            }
            ui.horizontal_wrapped(|ui| {
                for bit in (0..64).filter(|b| system >> b & 1 == 1) {
                    let mut on = *chosen >> bit & 1 == 1;
                    if ui
                        .checkbox(&mut on, crate::i18n::format("CPU {0}", &[bit.to_string()]))
                        .changed()
                    {
                        *chosen ^= 1 << bit;
                    }
                }
            });
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(*chosen != 0, egui::Button::new(crate::i18n::tr("Apply")))
                    .on_disabled_hover_text(crate::i18n::tr("Choose at least one processor"))
                    .clicked()
                {
                    intents.push(Intent::Command(sel.clone(), Command::Affinity(*chosen)));
                    done = true;
                }
                if ui.button(crate::i18n::tr("Cancel")).clicked() {
                    done = true;
                }
            });
        });
    }
    ui.data_mut(|d| match editing.filter(|_| !done) {
        Some(chosen) => {
            d.insert_temp(id, chosen);
        }
        None => d.remove::<u64>(id),
    });
}

fn service_bar(ui: &mut Ui, data: &Data, selected: Option<&str>) -> Option<UiCommand> {
    let service = selected.and_then(|name| {
        data.services
            .as_ref()?
            .as_ref()
            .ok()?
            .iter()
            .find(|s| s.name == name)
    });
    let mut out = None;
    ui.horizontal(|ui| {
        let Some(s) = service else {
            ui.weak(crate::i18n::tr(
                "Select a service to start, stop or change its startup type.",
            ));
            return;
        };
        ui.strong(&s.display_name);
        out = views::service_operations(ui, s).map(|op| UiCommand::Service {
            name: s.name.clone(),
            op,
        });
    });
    crate::theme::divider(ui);
    out
}

#[cfg(all(test, feature = "visual-tests"))]
#[path = "demo_media.rs"]
mod demo_media;

#[cfg(test)]
mod tests {
    #[test]
    fn failed_update_keeps_the_release_page_from_discovery_across_transfer() {
        for repository in ["ersinkoc/RustWTM", "rustwtm/rustwtm"] {
            let page = format!("https://github.com/{repository}/releases/tag/v0.28.0");
            let mut d = data();
            d.update = crate::backend::UpdateState::Available(wtm_core::update::Release {
                version: (0, 28, 0),
                tag: "v0.28.0".into(),
                page: page.clone(),
                msi: None,
            });
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([1000.0, 500.0])
                .build_ui_state(
                    |ui, s: &mut (Data, UiState)| {
                        update_bar(ui, &s.0, &mut s.1, &mut Vec::new());
                    },
                    (d, UiState::default()),
                );
            h.run_steps(2);
            h.state_mut().1.update_started = true;
            h.state_mut().0.update = crate::backend::UpdateState::Failed("injected failure".into());
            h.run_steps(2);
            h.get_by_label("Release page").click();
            h.step();
            assert!(
                h.output()
                    .platform_output
                    .commands
                    .iter()
                    .any(|command| matches!(command,
                egui::OutputCommand::OpenUrl(url) if url.url == page)),
                "manual recovery must keep the resolved release source"
            );
        }
    }
    #[test]
    fn quick_navigation_localized_results_fit_and_open_by_click() {
        for language in crate::i18n::Language::TRANSLATED {
            let _language = crate::i18n::scope(language);
            for theme in [egui::Theme::Dark, egui::Theme::Light] {
                let mut h = Harness::builder()
                    .allow_missing_glyphs()
                    .with_size([420.0, 500.0])
                    .build_ui_state(
                        |ui, state| quick_navigation(ui.ctx(), state),
                        UiState::default(),
                    );
                h.ctx.set_theme(theme);
                h.state_mut().quick_navigation.show();
                h.run_steps(3);
                let search = h.get_by_label(crate::i18n::tr("Find a page"));
                assert!(search.rect().left() >= 0.0 && search.rect().right() <= 420.0);
                search.type_text(crate::i18n::tr("Settings"));
                h.run_steps(2);
                let result = h.get_by_label(crate::i18n::tr("Settings"));
                assert!(result.rect().left() >= 0.0 && result.rect().right() <= 420.0);
                result.click();
                h.run_steps(2);
                assert_eq!(h.state().tab, Tab::Settings);
                assert!(!h.state().quick_navigation.open);
            }
        }
    }

    #[test]
    fn quick_navigation_does_not_replace_an_existing_confirmation() {
        let (mut h, _rx) = kill_app(Tab::Processes);
        h.state_mut().state.run_task = Some(("draft command".into(), false));
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        assert!(!h.state().state.quick_navigation.open);
        assert_eq!(
            h.state().state.run_task.as_ref().unwrap().0,
            "draft command"
        );
    }

    #[cfg(feature = "visual-tests")]
    #[test]
    fn render_quick_navigation_review() {
        let root = std::env::var_os("WTM_REVIEW_OUTPUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../target/visual-review/quick-navigation")
            });
        std::fs::create_dir_all(&root).unwrap();
        for (code, language) in [
            ("en", crate::i18n::Language::English),
            ("tr", crate::i18n::Language::Turkish),
        ] {
            let _language = crate::i18n::scope(language);
            for (name, theme) in [("dark", egui::Theme::Dark), ("light", egui::Theme::Light)] {
                for (size, dimensions) in [("compact", [420.0, 500.0]), ("wide", [1440.0, 1000.0])]
                {
                    let (mut h, _rx) = kill_app(Tab::Processes);
                    h.set_size(egui::vec2(dimensions[0], dimensions[1]));
                    crate::theme::install_fonts(&h.ctx);
                    crate::theme::apply(&h.ctx);
                    h.ctx.set_theme(theme);
                    h.state_mut().state.language = language;
                    h.state_mut().state.quick_navigation.show();
                    for (status, query) in [
                        ("open", ""),
                        ("filtered", "disk"),
                        ("empty", "no-such-page"),
                    ] {
                        h.state_mut().state.quick_navigation.query = query.into();
                        h.state_mut().state.quick_navigation.selected = 0;
                        h.state().backend.data().sample_received_at = Some(Instant::now());
                        h.run_steps(3);
                        h.render()
                            .unwrap()
                            .save(root.join(format!("{code}-{name}-{size}-{status}.png")))
                            .unwrap();
                    }
                }
            }
        }
    }

    #[test]
    fn quick_navigation_search_keyboard_and_cancel_preserve_page_state() {
        let (mut h, _rx) = kill_app(Tab::Processes);
        h.state_mut().state.processes.search = "keep this filter".into();
        h.run_steps(2);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        h.get_by_label("Find a page").type_text("startup");
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Startup);
        assert_eq!(h.state().state.processes.search, "keep this filter");
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        h.get_by_label("Find a page").type_text("no-such-page");
        h.run_steps(2);
        assert!(h.query_by_label("No matching pages").is_some());
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Startup);
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(h.query_by_label("Find a page").is_none());
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::K);
        h.run_steps(2);
        h.key_press(egui::Key::ArrowDown);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Processes);
    }

    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    use crate::backend::Backend;
    use crate::ui_tests::data;

    #[test]
    fn settings_appearance_opens_the_overview_editor() {
        let (mut h, _rx) = kill_app(Tab::Settings);
        h.state_mut().state.config.page = crate::settings::Page::Appearance;
        h.run_steps(3);
        h.get_by_label("Customize Overview…").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("Customize Overview…").click();
        h.run_steps(3);
        assert!(h.state().state.overview_editor.is_some());
        assert!(h.query_by_label("Customize Overview").is_some());
        assert_eq!(h.state().state.tab, Tab::Settings, "stays on Settings");
        h.get_by_label("Cancel").click();
        h.run_steps(3);
        assert!(h.state().state.overview_editor.is_none());
    }

    #[test]
    fn settings_use_the_workspace_width_without_a_page_header() {
        use egui::accesskit::Role;
        let (mut h, _rx) = kill_app(Tab::Settings);
        h.state_mut().state.config.page = crate::settings::Page::Appearance;
        let mut positions = Vec::new();
        for width in [1440.0, 1920.0] {
            h.set_size(egui::vec2(width, 900.0));
            h.run_steps(3);
            let left = h
                .get_by_role_and_label(Role::Label, "Control and row height")
                .rect()
                .left();
            let right = h
                .get_by_role_and_label(Role::Button, "Comfortable")
                .rect()
                .right();
            positions.push((left, right));
        }
        assert!(
            (positions[1].0 - positions[0].0).abs() < 2.0,
            "settings left gutter stays aligned: {positions:?}"
        );
        assert!(
            (positions[1].1 - positions[0].1 - 480.0).abs() < 2.0,
            "settings controls follow the right edge: {positions:?}"
        );
        assert!(h.query_by_label(Tab::Settings.subtitle()).is_none());
    }

    #[test]
    fn application_and_container_rows_follow_the_selected_density() {
        for (tab, first, second) in [
            (Tab::InstalledApps, "Example Editor", "Example Tools"),
            (Tab::Containers, "web-0", "web-1"),
        ] {
            let (mut h, _rx) = kill_app(tab);
            h.state().backend.data().docker = std::sync::Arc::new(crate::containers::fixture());
            h.state_mut().state.installed_apps = crate::installed_apps::fixture();
            for (density, expected) in [
                (crate::preferences::Density::Compact, 22.0),
                (crate::preferences::Density::Comfortable, 34.0),
            ] {
                h.state_mut().state.display.density = density;
                h.run_steps(3);
                let gap = h.get_by_label(second).rect().center().y
                    - h.get_by_label(first).rect().center().y;
                assert!(
                    (gap - expected).abs() < 1.0,
                    "{tab:?} {density:?}: row spacing {gap}, expected {expected}"
                );
            }
        }
    }

    #[test]
    fn compact_process_context_uses_window_height_for_diagnostics() {
        let (mut h, _rx) = kill_app(Tab::Processes);
        h.set_size(egui::vec2(820.0, 620.0));
        crate::theme::apply(&h.ctx);
        {
            let mut data = h.state().backend.data();
            let process = data
                .snapshot
                .as_ref()
                .unwrap()
                .processes
                .iter()
                .find(|process| process.pid == 100)
                .unwrap();
            let key = (process.pid, process.create_time);
            data.image_paths.insert(key, r"C:\Example\alpha.exe".into());
        }
        h.run_steps(3);
        h.get_by_label_contains("alpha.exe").click_secondary();
        h.run_steps(3);
        let point = h.get_by_label("Diagnostics").rect().center();
        assert_eq!(
            h.ctx.layer_id_at(point).map(|layer| layer.order),
            Some(egui::Order::Foreground),
            "last action is inside the visible popup at {point:?}"
        );
        h.get_by_label("Diagnostics").hover();
        h.run_steps(3);
        assert!(h.query_by_label("Create memory dump file").is_some());
    }

    #[test]
    fn go_to_services_finds_the_services_of_a_process_by_pid() {
        let (mut h, rx) = kill_app(Tab::Processes);
        {
            // alpha.exe (100) hosts the Spooler service.
            let mut data = h.state().backend.data();
            data.hosted_services
                .insert(100, vec!["Print Spooler".into()]);
            if let Some(Ok(services)) = data.services.as_mut() {
                services[0].pid = 100;
            }
        }
        // Services was last left showing only stopped services; this one runs.
        h.ctx
            .data_mut(|d| d.insert_temp(egui::Id::unique("service-state-filter"), 2u8));
        h.run_steps(2);
        h.get_by_label_contains("alpha.exe").click_secondary();
        h.run_steps(2);
        h.get_by_label("Go to services").click();
        h.run_steps(3);
        assert_eq!(h.state().state.tab, Tab::Services);
        assert_eq!(h.state().state.services_filter, "100");
        assert!(
            h.query_by_label("Print Spooler").is_some(),
            "shown whatever its state"
        );
        assert!(h.query_by_label("Fax").is_none());
        // Clear search on an empty list clears the state chip too.
        h.state_mut().state.services_filter = "no such service".into();
        h.ctx
            .data_mut(|d| d.insert_temp(egui::Id::unique("service-state-filter"), 1u8));
        h.run_steps(2);
        h.get_by_label("Clear search").click();
        h.run_steps(3);
        assert!(
            h.query_all_by_label("Fax").next().is_some(),
            "a stopped service shows again"
        );
        // Task Manager's "Open Services" link.
        h.get_by_label("Open Services").click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c.contains("services.msc"))
        );
    }

    #[test]
    fn set_affinity_sends_the_chosen_processors() {
        use egui_kittest::kittest::NodeT;
        let (backend, rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            // Tall enough that the whole details panel shows.
            .with_size([1400.0, 2400.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        h.get_by_label("alpha.exe").click();
        h.run_steps(2);
        h.get_by_label("Set affinity…").click();
        h.run_steps(2);
        // The fixture's process may use all 8 processors.
        for cpu in 0..8 {
            assert!(
                h.query_by_label(&format!("CPU {cpu}")).is_some(),
                "CPU {cpu}"
            );
        }
        h.get_by_label("CPU 0").click();
        h.run_steps(2);
        h.get_by_label("Apply").click();
        h.run_steps(2);
        let sent: Vec<String> = rx.try_iter().map(describe_command).collect();
        assert!(
            sent.iter().any(|c| c == "control 100 Affinity(254)"),
            "{sent:?}"
        );
        // Applied: the editor closes.
        assert!(h.query_by_label("Apply").is_none());
        // No processor at all cannot be applied.
        h.get_by_label("Set affinity…").click();
        h.run_steps(2);
        h.get_by_label("All processors").click();
        h.run_steps(2);
        assert!(h.get_by_label("Apply").accesskit_node().is_disabled());
    }

    #[test]
    fn service_context_restart_reviews_the_service_after_rows_change() {
        let (mut h, rx) = kill_app(Tab::Services);
        h.run_steps(2);
        h.get_by_label("Print Spooler").click_secondary();
        h.run_steps(2);
        h.state()
            .backend
            .data()
            .services
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap()
            .reverse();
        h.run_steps(2);
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Restart")
            .last()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            matches!(&h.state().state.confirm_change, Some(Change::Service { name, op: ServiceOp::Restart, .. }) if name == "Spooler")
        );
        assert!(
            !rx.try_iter()
                .any(|command| matches!(command, UiCommand::Service { .. }))
        );
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(h.state().state.confirm_change.is_none());
        assert!(
            !rx.try_iter()
                .any(|command| matches!(command, UiCommand::Service { .. }))
        );
    }

    #[test]
    fn startup_search_and_filters_fit_compact_windows() {
        use egui::accesskit::Role;
        for width in [420.0, 820.0] {
            let (mut h, _rx) = kill_app(Tab::Startup);
            h.set_size(egui::vec2(width, 620.0));
            h.run_steps(3);
            let search = h.get_by_role(Role::TextInput).rect();
            assert!(
                search.min.x >= 56.0 && search.max.x <= width,
                "search fits {width}: {search:?}"
            );
            for label in ["All apps", "Enabled", "Disabled"] {
                let rect = h.get_by_role_and_label(Role::Button, label).rect();
                assert!(
                    rect.min.x >= 56.0 && rect.max.x <= width && rect.max.y < 620.0,
                    "{label} fits {width}: {rect:?}"
                );
            }
        }
    }

    #[test]
    fn startup_search_and_status_filters_follow_backend_results() {
        use egui::accesskit::Role;
        let (mut h, rx) = kill_app(Tab::Startup);
        h.set_size(egui::vec2(820.0, 620.0));
        {
            let mut data = h.state().backend.data();
            let entries = data.startup.as_mut().unwrap();
            let mut backup = entries[0].clone();
            backup.name = "Backup agent".into();
            backup.command = r"C:\Tools\backup.exe --background".into();
            backup.enabled = false;
            let mut helper = entries[0].clone();
            helper.name = "Hardware helper".into();
            helper.command = r"C:\Tools\hardware.exe /quiet".into();
            helper.scope = wtm_core::startup::StartupScope::AllUsers;
            entries.extend([backup, helper]);
        }
        h.run_steps(3);
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        h.run_steps(2);
        h.get_by_role(Role::TextInput).type_text("BACKUP");
        h.run_steps(2);
        assert_eq!(h.state().state.startup_filter, "BACKUP");
        h.get_by_role_and_label(Role::Button, "Disabled").click();
        h.run_steps(2);
        assert!(h.query_by_label("Updater").is_none());
        assert!(h.query_by_label("1 of 3 apps").is_some());
        assert!(
            !rx.try_iter()
                .any(|command| matches!(command, UiCommand::SetStartup { .. }))
        );
        h.get_by_label("Backup agent").click();
        h.run_steps(2);
        h.get_by_label("Backup agent: Disabled").click();
        h.run_steps(2);
        assert!(rx.try_iter().any(|command| matches!(command, UiCommand::SetStartup { entry, enabled: true } if entry.name == "Backup agent")));
        assert!(h.query_by_label("Backup agent: Disabled").is_some());
        h.state()
            .backend
            .data()
            .startup
            .as_mut()
            .unwrap()
            .iter_mut()
            .find(|entry| entry.name == "Backup agent")
            .unwrap()
            .enabled = true;
        h.run_steps(2);
        assert!(h.query_by_label("No matching applications").is_some());
        assert!(h.query_by_role_and_label(Role::Button, "Disable").is_none());
        h.get_by_label("Clear filters").click();
        h.run_steps(2);
        assert!(h.state().state.startup_filter.is_empty());
        assert!(h.query_by_label("3 startup apps, 3 enabled").is_some());
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        h.run_steps(2);
        h.get_by_role(Role::TextInput).type_text("/QUIET");
        h.run_steps(2);
        assert!(h.query_by_label("Hardware helper").is_some());
        assert!(h.query_by_label("Updater").is_none());
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(h.state().state.startup_filter.is_empty());
    }

    #[test]
    fn startup_context_action_keeps_the_registration_after_rows_change() {
        let (mut h, rx) = kill_app(Tab::Startup);
        h.run_steps(2);
        h.get_by_label("Updater").click_secondary();
        h.run_steps(2);
        let mut new_entry = h.state().backend.data().startup.as_ref().unwrap()[0].clone();
        new_entry.name = "Earlier application".into();
        new_entry.command = r"C:\Example\earlier.exe".into();
        h.state()
            .backend
            .data()
            .startup
            .as_mut()
            .unwrap()
            .insert(0, new_entry);
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Disable")
            .click();
        h.run_steps(2);
        let commands: Vec<_> = rx
            .try_iter()
            .filter_map(|command| match command {
                UiCommand::SetStartup { entry, enabled } => Some((entry.name, enabled)),
                _ => None,
            })
            .collect();
        assert_eq!(commands, [("Updater".to_owned(), false)]);
    }

    #[test]
    fn service_startup_menu_and_confirmation_keep_the_selected_service_on_refresh() {
        let (mut h, rx) = kill_app(Tab::Services);
        h.run_steps(2);
        h.get_by_label("Spooler").click();
        h.run_steps(2);
        h.get_by_label("Startup type").click();
        h.run_steps(2);
        h.state()
            .backend
            .data()
            .services
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap()
            .reverse();
        h.run_steps(2);
        h.get_by_label("Disabled").click();
        h.run_steps(2);
        assert!(matches!(
            &h.state().state.confirm_change,
            Some(Change::Service { name, .. }) if name == "Spooler"
        ));
        // The confirmation also retains its target if a later sample no
        // longer contains the service, rather than using the remaining row.
        h.state()
            .backend
            .data()
            .services
            .as_mut()
            .unwrap()
            .as_mut()
            .unwrap()
            .retain(|s| s.name != "Spooler");
        h.run_steps(2);
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Disable")
            .last()
            .unwrap()
            .click();
        h.run_steps(2);
        let commands: Vec<_> = rx
            .try_iter()
            .filter(|c| matches!(c, UiCommand::Service { .. }))
            .collect();
        assert!(matches!(
            commands.as_slice(),
            [UiCommand::Service {
                name,
                op: ServiceOp::StartType(wtm_core::StartType::Disabled)
            }] if name == "Spooler"
        ));
    }

    fn startup_fixture(background: bool, tray_available: bool) -> (App, egui::Context) {
        let (backend, _rx) = Backend::offline(data());
        let state = UiState {
            background_start: background,
            tray_available_for_test: tray_available,
            check_updates: false,
            ..Default::default()
        };
        (
            App {
                backend,
                state,
                tray: None,
                frames: Default::default(),
            },
            egui::Context::default(),
        )
    }

    fn startup_paint(
        app: &mut App,
        ctx: &egui::Context,
        focused: bool,
    ) -> Vec<egui::ViewportCommand> {
        let mut input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1240.0, 780.0),
            )),
            focused,
            ..Default::default()
        };
        input
            .viewports
            .get_mut(&egui::ViewportId::ROOT)
            .unwrap()
            .focused = Some(focused);
        let mut frame = eframe::Frame::_new_kittest();
        let output = ctx.run_ui(input, |ui| {
            eframe::App::logic(app, ui.ctx(), &mut frame);
            eframe::App::ui(app, ui, &mut frame);
        });
        let commands = output.viewport_output[&egui::ViewportId::ROOT]
            .commands
            .clone();
        output.drop_without_applying_deltas();
        commands
    }

    #[test]
    fn background_start_hides_only_once_and_preserves_the_first_reopen() {
        use egui::ViewportCommand as Cmd;
        let (mut app, ctx) = startup_fixture(true, true);
        assert!(startup_paint(&mut app, &ctx, false).contains(&Cmd::Visible(false)));
        ctx.send_viewport_cmd(Cmd::Visible(true));
        let reopened = startup_paint(&mut app, &ctx, true);
        assert!(reopened.contains(&Cmd::Visible(true)));
        assert!(!reopened.contains(&Cmd::Visible(false)));
    }

    #[test]
    fn background_without_a_tray_reveals_the_window() {
        for alert in [false, true] {
            let mut d = data();
            if alert {
                d.alert_watch.active = Some(crate::alert::Alert {
                    cpu: 97.0,
                    started: Instant::now(),
                });
            }
            let (backend, _rx) = Backend::offline(d);
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([1240.0, 780.0])
                .build_eframe(|_| App {
                    backend,
                    state: UiState {
                        check_updates: false,
                        ..Default::default()
                    },
                    tray: None,
                    frames: Default::default(),
                });
            h.state_mut().state.background_start = true;
            h.run_steps(1);
            let commands = &h.output().viewport_output[&egui::ViewportId::ROOT].commands;
            assert!(commands.contains(&egui::ViewportCommand::Visible(true)));
            assert!(!commands.contains(&egui::ViewportCommand::Visible(false)));
            assert!(!h.state().state.background_start);
            for _ in 0..4 {
                h.run_steps(1);
                let commands = &h.output().viewport_output[&egui::ViewportId::ROOT].commands;
                assert!(!commands.contains(&egui::ViewportCommand::Visible(false)));
            }
        }
    }

    /// Closes the window in a pass that draws nothing, as eframe does for a
    /// minimized window, and returns the viewport commands RustWTM sent.
    fn close_without_drawing(tray_available: bool) -> Vec<egui::ViewportCommand> {
        close_without_drawing_with(true, tray_available)
    }

    fn close_without_drawing_with(
        tray_icon: bool,
        tray_available: bool,
    ) -> Vec<egui::ViewportCommand> {
        let (backend, _rx) = Backend::offline(data());
        let mut app = App {
            backend,
            state: UiState {
                tray_icon,
                tray_applied: Some(tray_icon),
                tray_available_for_test: tray_available,
                check_updates: false,
                ..Default::default()
            },
            tray: None,
            frames: Default::default(),
        };
        let mut input = egui::RawInput::default();
        let viewport = input.viewports.get_mut(&egui::ViewportId::ROOT).unwrap();
        viewport.minimized = Some(true);
        viewport.events.push(egui::ViewportEvent::Close);
        let mut frame = eframe::Frame::_new_kittest();
        egui::Context::default()
            .run_logic(&input, |ctx| eframe::App::logic(&mut app, ctx, &mut frame))
            .viewport_commands
            .remove(&egui::ViewportId::ROOT)
            .unwrap_or_default()
    }

    #[test]
    fn closing_a_minimized_window_keeps_rustwtm_in_the_tray() {
        let commands = close_without_drawing(true);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(commands.contains(&egui::ViewportCommand::Visible(false)));
    }

    #[test]
    fn closing_without_a_tray_icon_still_quits() {
        let commands = close_without_drawing(false);
        assert!(!commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(!commands.contains(&egui::ViewportCommand::Visible(false)));
    }

    #[test]
    fn closing_with_the_icon_turned_off_keeps_rustwtm_running() {
        let commands = close_without_drawing_with(false, false);
        assert!(commands.contains(&egui::ViewportCommand::CancelClose));
        assert!(commands.contains(&egui::ViewportCommand::Visible(false)));
    }

    #[test]
    fn the_close_button_and_a_background_start_follow_the_icon_option() {
        // (keep running, icon wanted, icon available) → hides
        for (on_close, wanted, available, hides) in [
            (true, true, true, true),
            (true, true, false, false),
            (true, false, false, true),
            (true, false, true, true),
            (false, true, true, false),
            (false, false, false, false),
        ] {
            assert_eq!(
                close_hides(on_close, wanted, available),
                hides,
                "{on_close} {wanted} {available}"
            );
        }
        assert!(background_reveals(true, false));
        assert!(!background_reveals(true, true));
        assert!(!background_reveals(false, false));
    }

    #[test]
    fn a_background_start_without_the_icon_stays_hidden() {
        use egui::ViewportCommand as Cmd;
        let (mut app, ctx) = startup_fixture(true, false);
        app.state.tray_icon = false;
        app.state.tray_applied = Some(false);
        let first = startup_paint(&mut app, &ctx, false);
        assert!(first.contains(&Cmd::Visible(false)));
        assert!(!first.contains(&Cmd::Visible(true)));
    }

    #[test]
    fn the_icon_is_asked_for_only_when_its_option_changes() {
        let (mut app, ctx) = startup_fixture(false, false);
        let pass = |app: &mut App| {
            let mut frame = eframe::Frame::_new_kittest();
            let _ = ctx.run_logic(&egui::RawInput::default(), |ctx| {
                eframe::App::logic(app, ctx, &mut frame)
            });
        };
        pass(&mut app);
        assert_eq!(app.state.tray_requests_for_test, 0, "already applied");
        app.state.tray_icon = false;
        pass(&mut app);
        assert_eq!(app.state.tray_requests_for_test, 0);
        app.state.tray_icon = true;
        // The shell refuses the icon in tests: it is not asked for again
        // on every pass.
        for _ in 0..3 {
            pass(&mut app);
        }
        assert_eq!(app.state.tray_requests_for_test, 1);
        assert!(app.tray.is_none());
    }

    #[test]
    fn the_icon_option_is_kept_and_on_by_default() {
        let mut state = UiState {
            tray_icon: false,
            ..Default::default()
        };
        let saved = state.prefs();
        assert!(!saved.tray_icon);
        state = UiState::default();
        assert!(state.tray_icon);
        state.apply(saved);
        assert!(!state.tray_icon);
        let older: Prefs = serde_json::from_str("{}").unwrap();
        assert!(older.tray_icon, "saved before the option existed");
    }

    #[test]
    fn compact_disk_analysis_keeps_scrolled_results_when_activity_changes_and_on_reopen() {
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            let (backend, _rx) = Backend::offline(data());
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([820.0, 500.0])
                .with_theme(theme)
                .build_eframe(|cc| {
                    crate::theme::apply(&cc.egui_ctx);
                    App {
                        backend,
                        state: UiState {
                            tab: Tab::Disks,
                            disks: crate::disks_tab::review_fixture(),
                            autostart: Some(false),
                            check_updates: false,
                            ..Default::default()
                        },
                        tray: None,
                        frames: Default::default(),
                    }
                });
            h.run_steps(3);
            h.event(egui::Event::PointerMoved(egui::pos2(350.0, 350.0)));
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -10000.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            });
            h.run_steps(20);
            let before = h.get_by_label("(files in this folder)").rect();
            assert!(
                before.min.y > 100.0 && before.max.y < 440.0,
                "last folder row must be above the status bar: {before:?}"
            );
            h.state().backend.data().disk_activity = Some(Ok((
                (0..20)
                    .map(|i| wtm_core::FileIo {
                        pid: 100,
                        path: Some(format!("C:/busy/file-{i}")),
                        read: 4096,
                        write: 1024,
                    })
                    .collect(),
                1.0,
            )));
            h.run_steps(3);
            let after = h.get_by_label("(files in this folder)").rect();
            assert!((before.top() - after.top()).abs() < 0.5);
            h.get_by_label("Back to disks").click();
            h.run_steps(3);
            h.get_by_label("Open disk analysis").click();
            h.run_steps(3);
            let reopened = h.get_by_label("(files in this folder)").rect();
            assert!(
                (before.top() - reopened.top()).abs() < 0.5,
                "reopening retains scroll position: {before:?} -> {reopened:?}"
            );
        }
    }

    #[test]
    fn task_manager_settings_handle_enable_restore_conflicts_and_busy_state() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        use wtm_core::task_manager::State;
        for current in [State::Windows, State::RustWTM, State::Other] {
            let mut d = data();
            d.elevated = true;
            d.task_manager = Some(Ok(current));
            let mut h = Harness::builder()
                .with_size([1000.0, 1100.0])
                .build_ui_state(
                    |ui, s: &mut (UiState, Data, Option<UiCommand>)| {
                        if let Some(command) = window_settings(ui, &mut s.0, &s.1) {
                            s.2 = Some(command);
                        }
                    },
                    (
                        UiState {
                            autostart: Some(false),
                            prefer_administrator: Some(false),
                            ..Default::default()
                        },
                        d,
                        None,
                    ),
                );
            h.run();
            h.get_by_label("Use RustWTM for Ctrl+Shift+Esc").click();
            h.run();
            match current {
                State::Windows => assert!(matches!(
                    h.state().2,
                    Some(UiCommand::TaskManager(Some(true)))
                )),
                State::RustWTM => assert!(matches!(
                    h.state().2,
                    Some(UiCommand::TaskManager(Some(false)))
                )),
                State::Other => assert!(h.state().2.is_none()),
            }
            h.state_mut().2 = None;
            // While RustWTM replaces it, the real one can still be opened once.
            let once = h.query_by_label("Open Windows Task Manager once");
            assert_eq!(once.is_some(), current == State::RustWTM, "{current:?}");
            if let Some(once) = once {
                once.click();
                h.run();
                assert!(matches!(
                    h.state().2,
                    Some(UiCommand::OpenWindowsTaskManager)
                ));
                h.state_mut().2 = None;
            }
            h.state_mut().1.task_manager_busy = true;
            h.run();
            h.get_by_label("Use RustWTM for Ctrl+Shift+Esc").click();
            h.run();
            assert!(h.state().2.is_none());
            h.state_mut().1.task_manager_busy = false;
            h.state_mut().1.task_manager_error = Some("Owned setting failure".into());
            h.run();
            assert!(h.query_by_label("Owned setting failure").is_some());
            h.get_by_label("Refresh").click();
            h.run();
            assert!(matches!(h.state().2, Some(UiCommand::TaskManager(None))));
        }
    }

    #[test]
    fn task_manager_changes_need_elevation_and_unreadable_state_can_retry() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let mut d = data();
        d.elevated = false;
        d.task_manager = Some(Ok(wtm_core::task_manager::State::Windows));
        let mut h = Harness::builder()
            .with_size([1000.0, 1100.0])
            .build_ui_state(
                |ui, s: &mut (UiState, Data, Option<UiCommand>)| {
                    if let Some(command) = window_settings(ui, &mut s.0, &s.1) {
                        s.2 = Some(command);
                    }
                },
                (
                    UiState {
                        autostart: Some(false),
                        prefer_administrator: Some(false),
                        ..Default::default()
                    },
                    d,
                    None,
                ),
            );
        h.run();
        h.get_by_label("Use RustWTM for Ctrl+Shift+Esc").click();
        h.run();
        assert!(h.state().2.is_none());
        h.get_by_label("Restart as administrator").click();
        h.run();
        assert!(matches!(h.state().2, Some(UiCommand::RestartElevated)));
        h.state_mut().2 = None;
        h.state_mut().1.elevated = true;
        h.state_mut().1.task_manager = Some(Err("Read failure".into()));
        h.run();
        assert!(h.query_by_label("Read failure").is_some());
        h.get_by_label("Retry").click();
        h.run();
        assert!(matches!(h.state().2, Some(UiCommand::TaskManager(None))));
    }

    #[test]
    fn startup_preferences_request_elevation_and_reconcile_failed_saves() {
        for elevated in [false, true] {
            let mut d = data();
            d.elevated = elevated;
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([1000.0, 900.0])
                .build_ui_state(
                    |ui, s: &mut (UiState, Data, Option<UiCommand>)| {
                        if let Some(command) = window_settings(ui, &mut s.0, &s.1) {
                            s.2 = Some(command);
                        }
                    },
                    (
                        UiState {
                            autostart: Some(true),
                            prefer_administrator: Some(false),
                            ..Default::default()
                        },
                        d,
                        None,
                    ),
                );
            h.run();
            h.get_by_label("Always open RustWTM as administrator")
                .click();
            h.run();
            if elevated {
                assert!(matches!(
                    h.state().2,
                    Some(UiCommand::ConfigureGuiStartup(
                        wtm_core::gui_startup::Change::Set(wtm_core::gui_startup::Settings {
                            administrator: true,
                            autostart: true
                        })
                    ))
                ));
                assert_eq!(h.state().0.prefer_administrator, Some(true));
            } else {
                assert!(matches!(h.state().2, Some(UiCommand::RestartElevated)));
                assert_eq!(h.state().0.prefer_administrator, Some(false));
            }
            h.state_mut().1.gui_startup = Some(crate::backend::GuiStartup {
                serial: 1,
                busy: false,
                settings: wtm_core::gui_startup::Settings {
                    administrator: false,
                    autostart: true,
                },
                error: Some("Owned test failure".into()),
            });
            h.run();
            assert_eq!(h.state().0.prefer_administrator, Some(false));
            assert!(h.query_by_label_contains("Owned test failure").is_some());
            h.state_mut().1.gui_startup.as_mut().unwrap().busy = true;
            h.state_mut().2 = None;
            h.run();
            h.get_by_label("Always open RustWTM as administrator")
                .click();
            h.run();
            assert!(
                h.state().2.is_none(),
                "a pending save cannot enqueue another startup change"
            );
        }

        // Administrator startup is on, but this window is not elevated (the
        // UAC prompt was declined). Changing the tray start cannot be saved
        // from here; it must not restart the window and drop the change.
        let mut d = data();
        d.elevated = false;
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1000.0, 700.0])
            .build_ui_state(
                |ui, s: &mut (UiState, Data, Option<UiCommand>)| {
                    if let Some(command) = window_settings(ui, &mut s.0, &s.1) {
                        s.2 = Some(command);
                    }
                },
                (
                    UiState {
                        autostart: Some(false),
                        prefer_administrator: Some(true),
                        ..Default::default()
                    },
                    d,
                    None,
                ),
            );
        h.run();
        {
            use egui_kittest::kittest::NodeT;
            let switch = h.get_by_label("Start RustWTM in the tray when I sign in");
            assert!(switch.accesskit_node().is_disabled(), "said, not attempted");
            switch.click();
        }
        h.run();
        assert!(h.state().2.is_none(), "nothing sent, no restart");
        assert!(
            h.query_by_label("Restart RustWTM as administrator to change administrator startup")
                .is_some()
        );
    }

    #[test]
    fn toolkit_controls_fit_in_a_compact_japanese_window() {
        let language = crate::i18n::Language::Japanese;
        let _language = crate::i18n::scope(language);
        let (backend, _rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 500.0])
            .build_eframe(|cc| {
                crate::theme::install_fonts(&cc.egui_ctx);
                crate::theme::apply(&cc.egui_ctx);
                App {
                    backend,
                    state: UiState {
                        tab: Tab::Toolkit,
                        language,
                        autostart: Some(false),
                        check_updates: false,
                        ..Default::default()
                    },
                    tray: None,
                    frames: Default::default(),
                }
            });
        h.run_steps(3);
        for key in ["Risk status", "Repair & Network"] {
            let rect = h.get_by_label(crate::i18n::tr(key)).rect();
            assert!(rect.right() <= 820.0, "{key}: {rect:?}");
        }
    }

    #[test]
    fn containers_keep_selected_details_visible_in_a_compact_app_window() {
        for theme in [egui::Theme::Light, egui::Theme::Dark] {
            let mut d = data();
            d.docker = std::sync::Arc::new(crate::containers::fixture());
            let (backend, _rx) = Backend::offline(d);
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([820.0, 500.0])
                .build_eframe(|cc| {
                    crate::theme::apply(&cc.egui_ctx);
                    cc.egui_ctx.set_theme(theme);
                    App {
                        backend,
                        state: UiState {
                            tab: Tab::Containers,
                            autostart: Some(false),
                            check_updates: false,
                            ..Default::default()
                        },
                        tray: None,
                        frames: Default::default(),
                    }
                });
            h.run();
            h.get_by_label("web-0").click();
            h.run();
            let rect = h.get_by_label("Close details").rect();
            assert!(
                rect.max.y < 445.0,
                "selected details must be visible above the status bar: {rect:?}"
            );
        }
    }

    #[test]
    fn overview_opens_the_container_monitor_without_affecting_process_controls() {
        let mut d = data();
        d.docker = std::sync::Arc::new(crate::containers::fixture());
        let (mut h, _rx) = overview_app(d);
        h.run();
        h.get_by_label("View containers").click();
        h.run();
        assert_eq!(h.state().state.tab, Tab::Containers);
        assert!(h.query_by_label("Search containers").is_some());
        h.get_by_label("web-0").click();
        h.run();
        assert!(h.state().state.containers.selected.is_some());
    }

    #[test]
    fn overview_details_reveal_a_process_despite_old_filters_and_a_paused_list() {
        let (mut h, _rx) = overview_app(data());
        {
            let view = &mut h.state_mut().state.processes;
            view.search = "does-not-match".into();
            view.filter = crate::processes::QuickFilter::Memory;
            view.more.disk_active = true;
            view.mode = crate::processes::ViewMode::Apps;
            view.paused = Some(std::sync::Arc::new(Snapshot {
                processes: Vec::new(),
                ..crate::ui_tests::snapshot()
            }));
        }
        h.get_all_by_label("Details").next().unwrap().click();
        h.run_steps(20);
        let view = &h.state().state.processes;
        assert_eq!(view.selected.as_ref().unwrap().pid, 100);
        println!(
            "EXPECTED: requested process visible despite old filters; ACTUAL search: {:?}",
            view.search
        );
        assert!(view.search.is_empty());
        assert_eq!(view.filter, crate::processes::QuickFilter::All);
        assert!(view.more.is_empty());
        assert!(view.paused.is_none());
        assert!(view.expanded.contains("alpha.exe"));
        assert!(h.query_by_label("alpha.exe (1)").is_some());
    }

    #[test]
    fn overview_resource_cards_open_their_focused_graph_below_timeline_controls() {
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            for (name, graph_label, keyboard) in [
                ("CPU", "CPU   ·   42%", false),
                ("Memory", "Memory   ·   8.0 GiB", true),
                ("GPU", "GPU   ·   12%", false),
                ("Disk & I/O", "Disk & I/O   ·   ●", false),
                ("Network", "Network   ·   ●", false),
            ] {
                let (backend, _rx) = Backend::offline(data());
                let mut h = Harness::builder()
                    .allow_missing_glyphs()
                    .with_size([820.0, 600.0])
                    .with_theme(theme)
                    .build_eframe(|cc| {
                        crate::theme::apply(&cc.egui_ctx);
                        App {
                            backend,
                            state: UiState {
                                check_updates: false,
                                ..Default::default()
                            },
                            tray: None,
                            frames: Default::default(),
                        }
                    });
                h.run_steps(3);
                let card_label = format!("{name}:");
                let card = h.get_by_label_contains(&card_label);
                if keyboard {
                    card.focus();
                    h.run_steps(2);
                    h.key_press(egui::Key::Enter);
                } else {
                    card.click();
                }
                h.run_steps(20);
                assert_eq!(h.state().state.tab, Tab::Performance, "{name}");
                assert_ne!(
                    h.state().state.performance.page,
                    crate::performance_view::Page::All
                );
                let graph = h.get_by_label_contains(graph_label);
                let rect = graph.rect();
                assert!(
                    rect.min.y >= 40.0 && rect.max.y < 350.0,
                    "{name} graph must be visible below the resource navigation and timeline controls: {rect:?}"
                );
            }
        }
    }

    fn status_app(d: Data, language: crate::i18n::Language, tab: Tab) -> Harness<'static, App> {
        status_app_with(d, language, tab, false)
    }

    /// `fonts`: Windows' own fonts as the window uses them, for widths.
    fn status_app_with(
        d: Data,
        language: crate::i18n::Language,
        tab: Tab,
        fonts: bool,
    ) -> Harness<'static, App> {
        let (backend, _rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 500.0])
            .build_eframe(|cc| {
                if fonts {
                    crate::theme::install_fonts(&cc.egui_ctx);
                }
                crate::theme::apply(&cc.egui_ctx);
                App {
                    backend,
                    state: UiState {
                        language,
                        tab,
                        check_updates: false,
                        ..Default::default()
                    },
                    tray: None,
                    frames: Default::default(),
                }
            });
        h.run_steps(3);
        h
    }

    #[test]
    fn status_actions_stay_inside_a_compact_window_with_a_long_message() {
        for language in crate::i18n::Language::TRANSLATED {
            let _language = crate::i18n::scope(language);
            let mut d = data();
            d.elevated = false;
            let long = "A process could not be controlled. ".repeat(12);
            d.message = Some((EventLevel::Warn, long.clone()));
            let mut h = status_app(d, language, Tab::Overview);
            let version = h
                .get_by_label(concat!("v", env!("CARGO_PKG_VERSION")))
                .rect();
            let mut actions = Vec::new();
            for label in ["Run new task", "Restart as administrator"] {
                let node = h.get_by_role_and_label(egui::Role::Button, crate::i18n::tr(label));
                let rect = node.rect();
                println!("EXPECTED: {label} inside 820x500; ACTUAL: {rect:?}");
                assert!(
                    rect.min.x >= 0.0 && rect.max.x <= 820.0 && rect.max.y <= 500.0,
                    "{language:?} {label}: {rect:?}"
                );
                assert!(
                    (rect.center().y - version.center().y).abs() < 4.0,
                    "{language:?} {label} on the version's line: {rect:?} {version:?}"
                );
                actions.push(rect);
            }
            // Beside the facts when its start fits, before the actions;
            // else on a line of its own. Shortened to the window either way.
            let message = h
                .get_by_label_contains("A process could not be controlled.")
                .rect();
            let inline = (message.center().y - version.center().y).abs() < 4.0;
            let first_action = actions.iter().map(|r| r.min.x).fold(f32::MAX, f32::min);
            assert!(
                if inline {
                    message.max.x <= first_action
                } else {
                    message.min.y >= actions[0].max.y
                } && message.max.x <= 820.0
                    && message.max.y <= 500.0,
                "{language:?} message clear of the actions: {message:?} {actions:?}"
            );
            h.get_by_role_and_label(egui::Role::Button, crate::i18n::tr("Run new task"))
                .click();
            h.run_steps(2);
            assert!(h.state().state.run_task.is_some());
        }
    }

    #[test]
    fn the_status_bar_keeps_to_one_line_on_a_compact_window() {
        use crate::i18n::Language;
        // The Processes page adds the inspector menu; the fixture has the
        // rescue core. Without a message every language fits one line, and
        // so does a short one in the reviewed languages.
        let cases = Language::TRANSLATED
            .into_iter()
            .map(|language| (language, false, None))
            .chain(
                [Language::English, Language::Turkish, Language::German]
                    .map(|language| (language, true, Some("ready"))),
            );
        for (language, elevated, message) in cases {
            let _language = crate::i18n::scope(language);
            let mut d = data();
            d.elevated = elevated;
            d.message = message.map(|m| (EventLevel::Info, m.to_owned()));
            let h = status_app(d, language, Tab::Processes);
            let version = h
                .get_by_label(concat!("v", env!("CARGO_PKG_VERSION")))
                .rect();
            let line = |rect: egui::Rect, what: &str| {
                assert!(
                    (rect.center().y - version.center().y).abs() < 4.0
                        && rect.min.x >= 0.0
                        && rect.max.x <= 820.0,
                    "{language:?} {what} on the version's line: {rect:?} {version:?}"
                );
            };
            let mut actions = vec!["Run new task"];
            if !elevated {
                actions.push("Restart as administrator");
            }
            for label in actions {
                line(
                    h.get_by_role_and_label(egui::Role::Button, crate::i18n::tr(label))
                        .rect(),
                    label,
                );
            }
            line(
                h.get_by_label(crate::i18n::tr("Inspector")).rect(),
                "Inspector",
            );
            if let Some(m) = message {
                line(h.get_by_label(&crate::i18n::message(m)).rect(), "message");
            }
            assert!(
                version.max.y > 500.0 - 30.0,
                "{language:?} one line at the bottom: {version:?}"
            );
        }
    }

    #[test]
    fn the_compact_status_bar_shows_the_memory_numbers_in_every_language() {
        // As the release review renders it (the rescue core on, a page
        // without the inspector menu), and at its fullest: the Processes
        // page's inspector menu and "Restart as administrator". Where the
        // summary does not fit it drops words before numbers, and is cut
        // only in its shortest form.
        assert_eq!(
            status_summary_short("42", "8.0 GiB", "16.0 GiB"),
            ["CPU 42%   8.0 / 16.0 GiB", "CPU 42%   8.0 GiB"]
        );
        assert_eq!(
            status_summary_short("42", "900 MiB", "16.0 GiB")[0],
            "CPU 42%   900 MiB / 16.0 GiB"
        );
        let cases = crate::i18n::Language::TRANSLATED
            .into_iter()
            .flat_map(|language| {
                [
                    (language, Tab::Cores, true),
                    (language, Tab::Processes, false),
                ]
            });
        for (language, tab, elevated) in cases {
            let _language = crate::i18n::scope(language);
            let mut d = data();
            d.elevated = elevated;
            let s = d.snapshot.clone().expect("fixture snapshot");
            let cpu = format!("{:.0}", s.system.cpu_percent);
            let used = format_bytes(s.system.memory_used() as f64);
            let total = format_bytes(s.system.memory_total as f64);
            let full = crate::i18n::format(
                "CPU {0}%   Memory {1} / {2}",
                &[cpu.clone(), used.clone(), total.clone()],
            );
            let [short, shortest] = status_summary_short(&cpu, &used, &total);
            let h = status_app_with(d, language, tab, true);
            let (text, node) = [&full, &short, &shortest]
                .into_iter()
                .find_map(|text| h.query_by_label(text).map(|node| (text, node)))
                .unwrap_or_else(|| panic!("{language:?} {tab:?}: no CPU and memory summary"));
            let shown = node.rect().width();
            let width = |text: &str| {
                h.ctx.fonts_mut(|f| {
                    f.layout_no_wrap(
                        text.to_owned(),
                        egui::FontId::proportional(12.0),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                })
            };
            println!(
                "EXPECTED: {language:?} {tab:?} summary uncut; ACTUAL: {text:?} {shown} px of {}",
                width(text)
            );
            assert!(
                shown + 1.0 >= width(text),
                "{language:?} {tab:?}: {text:?} is cut to {shown} px"
            );
        }
    }

    #[test]
    fn graphs_place_points_at_their_measurement_time() {
        use std::collections::VecDeque;
        // Every 2 s, then a sample that arrived 5 s late.
        let times = VecDeque::from([10_000, 12_000, 14_000, 21_000]);
        let values = VecDeque::from([9.0, 1.0, 2.0, 3.0, 4.0]);
        let xy: Vec<[f64; 2]> = series_points(&times, &values)
            .points()
            .iter()
            .map(|p| [p.x, p.y])
            .collect();
        // The extra oldest value has no time and is left out.
        assert_eq!(xy, [[-11.0, 1.0], [-9.0, 2.0], [-7.0, 3.0], [0.0, 4.0]]);
        assert!(series_points(&VecDeque::new(), &values).points().is_empty());
    }

    #[test]
    fn workspace_system_facts_fit_the_wide_pane_and_unknown_counters_are_explicit() {
        let (mut h, _) = overview_app(data());
        h.state_mut().state.tab = Tab::Processes;
        h.run_steps(3);
        assert!(h.query_by_label("Hardware details").is_none());
        assert!(h.query_by_label("Example processor").is_some());
        let handles = h
            .get_all_by_role_and_label(egui::accesskit::Role::Label, "Handles")
            .max_by(|a, b| a.rect().min.x.total_cmp(&b.rect().min.x))
            .unwrap();
        assert!(handles.rect().min.x > 1100.0);
        assert!(
            handles.rect().max.y < 900.0,
            "core system facts fit above the footer"
        );
        {
            let mut d = h.state().backend.data();
            let s = &mut std::sync::Arc::make_mut(d.snapshot.as_mut().unwrap()).system;
            s.logical_cpus = 0;
            s.memory_total = 0;
            s.gpu_engines.clear();
        }
        h.run_steps(2);
        assert!(h.query_by_label("CPU counters are unavailable.").is_some());
        assert!(
            h.query_by_label("Memory counters are unavailable.")
                .is_some()
        );
        assert!(
            h.query_by_label("GPU engine counters are unavailable.")
                .is_some()
        );
        h.get_by_label("Copy system summary").click();
        h.step();
        assert!(h.output().platform_output.commands.iter().any(|command|
            matches!(command, egui::OutputCommand::CopyText(text) if text.contains("Example processor") && !text.contains("NaN"))));
    }

    #[test]
    fn desktop_contract_copy_contains_hardware_identity() {
        let (mut h, _) = overview_app(data());
        h.state_mut().state.tab = Tab::Processes;
        h.run_steps(3);
        h.get_by_label("Copy system summary").click();
        h.step();
        assert!(h.output().platform_output.commands.iter().any(|command|
            matches!(command, egui::OutputCommand::CopyText(text) if text.contains("Example processor") && !text.contains("42.0%"))), "copy must describe hardware, not current utilization");
    }

    #[test]
    fn resource_cards_start_at_the_workspace_gutter_without_a_page_header() {
        let (mut h, _) = overview_app(data());
        for tab in [Tab::Overview, Tab::Processes] {
            h.state_mut().state.tab = tab;
            h.run_steps(3);
            let card = h.get_by_label_contains("CPU: 42%").rect();
            assert!(
                (card.left() - nav_width(&h.ctx) - 16.0).abs() < 2.0,
                "{tab:?}: resource card follows the workspace gutter: {card:?}"
            );
            assert!(
                card.top() < 24.0,
                "{tab:?}: resource content starts at the top: {card:?}"
            );
            assert!(h.query_by_label(tab.subtitle()).is_none());
        }
    }

    #[test]
    fn adaptive_workspace_inspector_returns_to_system_facts_and_copies_them() {
        let (mut h, rx) = overview_app(data());
        h.state_mut().state.tab = Tab::Processes;
        h.run_steps(3);
        assert!(h.query_by_label("System overview").is_some());
        h.get_by_label("Copy system summary").click();
        h.step();
        assert!(h.output().platform_output.commands.iter().any(|command|
            matches!(command, egui::OutputCommand::CopyText(text) if text.contains("Example processor") && !text.contains("CPU: 42.0%"))));
        h.get_by_label("alpha.exe").click();
        h.run_steps(3);
        assert!(h.query_by_label("Process inspector").is_some());
        assert!(h.query_by_label("System overview").is_none());
        h.get_by_label("Close details").click();
        h.run_steps(3);
        assert!(h.query_by_label("System overview").is_some());
        assert!(h.query_by_label("Process inspector").is_none());
        assert!(
            rx.try_iter()
                .all(|c| !matches!(c, UiCommand::Control { .. }))
        );
    }

    #[test]
    fn workspace_inspector_visibility_is_saved_and_supports_compact_windows() {
        let (mut h, _) = overview_app(data());
        h.state_mut().state.tab = Tab::Processes;
        h.run_steps(3);
        h.get_by_label("Inspector").click();
        h.run_steps(2);
        h.get_by_label("Hide inspector").click();
        h.run_steps(2);
        assert!(h.query_by_label("System overview").is_none());
        let encoded = serde_json::to_string(&h.state().state.prefs()).unwrap();
        let mut restored = UiState::default();
        restored.apply(serde_json::from_str(&encoded).unwrap());
        assert_eq!(
            restored.inspector_mode,
            crate::workspace_inspector::Mode::Hidden
        );
        assert_eq!(
            serde_json::from_str::<Prefs>(r#"{"inspector_mode":"FutureMode"}"#)
                .unwrap()
                .inspector_mode,
            crate::workspace_inspector::Mode::Auto
        );
        h.get_by_label("Inspector").click();
        h.run_steps(2);
        h.get_by_label("Always show inspector").click();
        h.run_steps(2);
        assert!(h.query_by_label("System overview").is_some());
        assert!(!crate::workspace_inspector::Mode::Auto.visible(820.0, false));
        assert!(crate::workspace_inspector::Mode::Always.visible(820.0, false));
    }

    #[test]
    fn workspace_budget_keeps_the_table_then_the_inspector_then_nav_labels() {
        // The narrowest window: icons only, and an inspector that still
        // reads, with the table keeping its minimum.
        let compact = workspace_budget(820.0, None, true, 216.0);
        assert!(compact.nav_collapsed);
        assert_eq!(compact.inspector.min, INSPECTOR_MIN);
        assert_eq!(compact.inspector.max, 820.0 - NAV_RAIL - PROCESS_TABLE_MIN);
        // Labels chosen on that window give way to the inspector only while
        // it is shown; the choice itself is untouched by the budget.
        assert!(workspace_budget(820.0, Some(false), true, 216.0).nav_collapsed);
        assert!(!workspace_budget(820.0, Some(false), false, 216.0).nav_collapsed);
        assert!(workspace_budget(1400.0, Some(true), true, 216.0).nav_collapsed);
        // Wide windows: labels stay and the inspector has its widest.
        let wide = workspace_budget(1440.0, None, true, 216.0);
        assert!(!wide.nav_collapsed);
        assert_eq!(wide.inspector.max, INSPECTOR_MAX);
        // Never an empty range, however little room there is.
        for window in [0.0, 300.0, 600.0, 760.0] {
            let budget = workspace_budget(window, None, true, 216.0);
            assert!(budget.inspector.min <= budget.inspector.max, "{window}");
        }
    }

    fn processes_at(width: f32, selected: bool) -> Harness<'static, App> {
        let (backend, _rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([width, 700.0])
            .build_eframe(|cc| {
                crate::theme::apply(&cc.egui_ctx);
                App {
                    backend,
                    state: UiState {
                        tab: Tab::Processes,
                        inspector_mode: crate::workspace_inspector::Mode::Always,
                        autostart: Some(false),
                        check_updates: false,
                        ..Default::default()
                    },
                    tray: None,
                    frames: Default::default(),
                }
            });
        h.run_steps(3);
        if selected {
            h.get_by_label("alpha.exe").click();
            h.run_steps(3);
        }
        h
    }

    /// The inspector's outer width: from its frame's left edge, just
    /// before its title, to the window's right.
    fn inspector_width(h: &Harness<'_, App>) -> f32 {
        let title = h.get_by_label("Process inspector").rect();
        h.ctx.content_rect().right() - title.left() + crate::theme::CONTENT_PADDING.leftf() + 1.0
    }

    fn drag_inspector_edge_to(h: &mut Harness<'_, App>, x: f32) {
        let edge = h.get_by_label("Resize panel").rect().center();
        h.hover_at(edge);
        h.step();
        h.drag_at(edge);
        h.step();
        for step in 1..=8 {
            let t = step as f32 / 8.0;
            h.hover_at(egui::pos2(edge.x + (x - edge.x) * t, edge.y));
            h.step();
        }
        h.drop_at(egui::pos2(x, edge.y));
        h.run_steps(3);
    }

    /// The inspector's actions that reach past the window's right edge.
    fn inspector_overflow(h: &Harness<'_, App>) -> Vec<String> {
        let right = h.ctx.content_rect().right();
        [
            "Close details",
            "End task",
            "More actions",
            "Open file location",
            "Refresh",
        ]
        .into_iter()
        .filter_map(|label| {
            let rect = h.get_by_label(label).rect();
            (rect.right() > right + 1.0).then(|| format!("{label} {rect:?}"))
        })
        .collect()
    }

    #[test]
    fn inspector_cannot_be_dragged_narrower_than_it_reads_or_wider_than_the_table_allows() {
        let mut h = processes_at(1400.0, true);
        assert!(h.query_by_label("Process inspector").is_some());
        // Well under its minimum, short of closing: never narrower.
        drag_inspector_edge_to(&mut h, 1400.0 - (INSPECTOR_CLOSE + 40.0));
        let narrowest = inspector_width(&h);
        assert!(narrowest >= INSPECTOR_MIN - 4.0, "{narrowest}");
        assert!(
            h.state().state.processes.selected.is_some(),
            "a narrowing drag never closes the selection"
        );
        // Wider by a drag, as far as the table keeps its room.
        drag_inspector_edge_to(&mut h, 900.0);
        let wider = inspector_width(&h);
        assert!((wider - 500.0).abs() < 6.0, "{wider}");
        drag_inspector_edge_to(&mut h, 40.0);
        let widest = inspector_width(&h);
        assert!(
            (INSPECTOR_MAX - 6.0..=INSPECTOR_MAX + 6.0).contains(&widest),
            "the inspector leaves the table its room: {widest}"
        );

        // The window shrinks to the narrowest: the labels make room, the
        // table keeps its minimum and the inspector still fits its content.
        h.set_size(egui::vec2(820.0, 700.0));
        h.run_steps(4);
        assert!(
            h.query_by_label("»").is_some(),
            "icon rail beside the inspector"
        );
        let width = inspector_width(&h);
        let widest = 820.0 - NAV_RAIL - PROCESS_TABLE_MIN;
        assert!(
            (INSPECTOR_MIN - 4.0..=widest + 6.0).contains(&width),
            "{width}"
        );
        assert_inspector_beside_the_table(&h);
        drop(h);
        assert_inspector_beside_the_table(&processes_at(820.0, true));
    }

    #[test]
    fn inspector_dragged_to_the_window_edge_closes_on_release() {
        let mut h = processes_at(1400.0, true);
        let edge = h.get_by_label("Resize panel").rect().center();
        h.hover_at(edge);
        h.step();
        h.drag_at(edge);
        h.step();
        for step in 1..=8 {
            let t = step as f32 / 8.0;
            h.hover_at(egui::pos2(edge.x + (1390.0 - edge.x) * t, edge.y));
            h.step();
        }
        // Held there it still shows, at its narrowest, until let go.
        assert!(h.query_by_label("Process inspector").is_some());
        assert!(inspector_width(&h) >= INSPECTOR_MIN - 4.0);
        // Flung past the window's edge and let go out there.
        h.hover_at(egui::pos2(1430.0, edge.y));
        h.step();
        h.drop_at(egui::pos2(1430.0, edge.y));
        h.run_steps(3);
        assert!(h.query_by_label("Process inspector").is_none(), "closed");
        assert_eq!(
            h.state().state.inspector_mode,
            crate::workspace_inspector::Mode::Hidden
        );
        assert!(
            h.state().state.processes.selected.is_some(),
            "closing the panel keeps the table's selection"
        );
        // Back from the status bar.
        h.get_by_label("Inspector").click();
        h.run_steps(2);
        h.get_by_label("Adaptive inspector").click();
        h.run_steps(3);
        assert!(h.query_by_label("Process inspector").is_some(), "reopened");
    }

    /// The inspector's actions are in the window, the panel reserves the
    /// width it draws, and the table's toolbar stays out from under it.
    fn assert_inspector_beside_the_table(h: &Harness<'_, App>) {
        let overflow = inspector_overflow(h);
        assert!(overflow.is_empty(), "{overflow:?}");
        let right = h.ctx.content_rect().right();
        let drawn = inspector_width(h);
        let reserved = right - h.get_by_label("Resize panel").rect().center().x;
        assert!(
            (drawn - reserved).abs() < 6.0,
            "drawn {drawn} wide but reserves {reserved}"
        );
        let toolbar = h.get_by_label("Columns").rect();
        assert!(
            toolbar.right() <= right - drawn + 1.0,
            "the table's toolbar ends before the inspector: {toolbar:?}, inspector {drawn}"
        );
    }

    #[test]
    fn columns_beyond_the_table_edge_are_named_and_one_click_away() {
        use egui_kittest::kittest::NodeT;
        let mut h = processes_at(820.0, true);
        let more = h.get_by_label_contains("more columns");
        let count: usize = more
            .accesskit_node()
            .label()
            .unwrap_or_default()
            .split_whitespace()
            .next()
            .and_then(|n| n.parse().ok())
            .unwrap_or(0);
        assert!(
            count > 0,
            "the button says how many columns are out of view"
        );
        let name = |h: &Harness<'_, App>| {
            h.query_all_by_role(egui::accesskit::Role::Button)
                .find(|n| {
                    n.accesskit_node()
                        .label()
                        .is_some_and(|l| l.starts_with("Name"))
                })
                .map(|n| n.rect().left())
        };
        let before = name(&h).expect("the Name header is in view");
        more.click();
        h.run_steps(3);
        assert!(
            name(&h).is_none_or(|after| after < before - 50.0),
            "a click scrolls the columns to the right"
        );
        drop(h);

        // A window wide enough for every default column has no button.
        let h = processes_at(2600.0, false);
        assert!(h.query_by_label_contains("more columns").is_none());
    }

    #[test]
    fn memory_can_be_freed_from_the_status_bar_on_any_page() {
        use egui_kittest::kittest::NodeT;
        let (mut h, _rx) = overview_app(data());
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Overview);
        // Tests never run the real trim: the task answers with a fixture.
        let reply = h.state_mut().state.toolkit.hold_ram_reply();
        h.run_steps(2);
        assert!(
            h.get_by_label("Free memory now")
                .accesskit_node()
                .is_disabled(),
            "one trim at a time"
        );
        reply
            .send(Ok(wtm_core::cleanup::MemoryTrimReport {
                total_bytes: 16 << 30,
                before_used_bytes: 8 << 30,
                after_used_bytes: 7 << 30,
                freed_bytes: 1 << 30,
                trimmed_processes: 12,
                skipped_processes: 3,
                details: Vec::new(),
            }))
            .unwrap();
        h.run_steps(3);
        let message = h.state().backend.data().message.clone();
        assert!(
            matches!(&message, Some((EventLevel::Info, text)) if text.contains("1.0 GiB") && text.contains("12")),
            "{message:?}"
        );
        assert!(
            !h.get_by_label("Free memory now")
                .accesskit_node()
                .is_disabled()
        );
        assert_eq!(
            h.state().state.tab,
            Tab::Overview,
            "freeing stays on the page"
        );

        h.get_by_label("Free memory now").click_secondary();
        h.run_steps(2);
        h.get_by_label("Open RAM Cleaner").click();
        h.run_steps(3);
        assert_eq!(h.state().state.tab, Tab::Toolkit);
        assert!(
            h.query_by_label("System Memory").is_some(),
            "the RAM Cleaner is open"
        );
    }

    #[test]
    fn the_tray_frees_memory_and_says_so_while_the_window_is_hidden() {
        let (mut h, rx) = overview_app(data());
        for notifications in [true, false] {
            h.state()
                .backend
                .notifications
                .store(notifications, std::sync::atomic::Ordering::Relaxed);
            crate::tray::request_free_memory(&h.ctx);
            // Tests never trim: the task answers at once with an error.
            h.run_steps(3);
            assert_eq!(h.state().state.tab, Tab::Overview, "the page stays");
            let message = h.state().backend.data().message.clone();
            assert!(
                matches!(&message, Some((EventLevel::Error, text)) if text.starts_with("Cannot free memory")),
                "{message:?}"
            );
            let notified = rx
                .try_iter()
                .filter(|c| matches!(c, UiCommand::Notify(EventLevel::Error, text) if text.starts_with("Cannot free memory")))
                .count();
            assert_eq!(
                notified,
                usize::from(notifications),
                "notifications {notifications}"
            );
        }
        // A click in the window is seen in the window: no notification.
        h.get_by_label("Free memory now").click();
        h.run_steps(3);
        assert!(!rx.try_iter().any(|c| matches!(c, UiCommand::Notify(..))));
    }

    #[test]
    fn quick_navigation_finds_the_ram_cleaner() {
        let (mut h, _rx) = overview_app(data());
        h.state_mut().state.quick_navigation.open = true;
        h.state_mut().state.quick_navigation.query = "ram".into();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(3);
        assert_eq!(h.state().state.tab, Tab::Toolkit);
        assert!(h.query_by_label("System Memory").is_some());
    }

    #[test]
    fn performance_cpu_tiers_filter_tiles_and_reset_when_topology_changes() {
        let mut d = timeline_fixture(false);
        d.cpu_topology = Some(crate::ui_tests::hybrid_topology());
        std::sync::Arc::make_mut(d.snapshot.as_mut().unwrap())
            .system
            .core_percent = vec![10.0; 8];
        let (mut h, _) = overview_app(d);
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "CPU performance view")
            .click();
        h.run_steps(2);
        h.get_by_label("P tier (2)").click();
        h.run_steps(2);
        assert!(h.query_by_label_contains("CPU 0 · P:").is_some());
        assert!(h.query_by_label_contains("CPU 2 · E:").is_none());
        assert!(h.query_by_label_contains("CPU 7 · LP-E:").is_none());
        h.get_by_label("LP-E tier (2)").click();
        h.run_steps(2);
        assert!(h.query_by_label_contains("CPU 0 · P:").is_none());
        assert!(h.query_by_label_contains("CPU 7 · LP-E:").is_some());
        assert!(h.query_by_label("CPU history graph").is_some());
        h.state().backend.data().cpu_topology.as_mut().unwrap().cpus[7].group = 1;
        h.run_steps(2);
        assert!(h.state().state.performance.class.is_none());
        assert!(h.query_by_label_contains("CPU 0:").is_some());
        assert!(h.query_by_label_contains("CPU 7:").is_some());
        assert!(h.query_by_label("P tier (2)").is_none());
        // Duplicate indices are also ambiguous despite matching CPU counts.
        {
            let mut d = h.state().backend.data();
            d.cpu_topology = Some(crate::ui_tests::hybrid_topology());
            d.cpu_topology.as_mut().unwrap().cpus[7].index = 0;
        }
        h.run_steps(2);
        assert!(h.query_by_label("P tier (2)").is_none());
        assert!(h.query_by_label_contains("CPU 7:").is_some());
    }

    #[test]
    fn performance_gives_every_disk_adapter_and_gpu_its_own_page() {
        use egui::accesskit::Role;
        let (mut h, rx) = overview_app(crate::ui_tests::device_data());
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        for device in [
            "Disk 0 (C:)",
            "Disk 1 (D: E:)",
            "Wi-Fi",
            "Ethernet",
            "GPU 0",
            "GPU 1",
        ] {
            assert!(
                h.query_by_role_and_label(Role::Button, &format!("{device} performance view"))
                    .is_some(),
                "{device} is listed"
            );
        }
        // Single devices replace the combined entries; process I/O stays.
        assert!(
            h.query_by_role_and_label(Role::Button, "Network performance view")
                .is_none()
        );
        assert!(
            h.query_by_role_and_label(Role::Button, "GPU performance view")
                .is_none()
        );
        assert!(
            h.query_by_role_and_label(Role::Button, "Disk & I/O performance view")
                .is_some()
        );

        h.get_by_role_and_label(Role::Button, "Disk 1 (D: E:) performance view")
            .click();
        h.run_steps(3);
        let perf = &h.state().state.performance;
        assert_eq!(perf.page, crate::performance_view::Page::Disk);
        assert_eq!(perf.device.as_deref(), Some("disk:1"));
        assert!(h.query_by_label("Active time history graph").is_some());
        assert!(h.query_by_label("Read history graph").is_some());
        for text in [
            "12.5 ms",
            "Example Desktop HDD 4TB",
            "HDD (SATA)",
            "3.6 TiB",
        ] {
            assert!(h.query_all_by_label(text).next().is_some(), "{text}");
        }
        assert!(h.query_by_label_contains("Games · NTFS").is_some());
        // The open disk page asks the worker for that disk's temperature.
        let wanted = h
            .state()
            .backend
            .data()
            .disk_wanted
            .load(std::sync::atomic::Ordering::Relaxed);
        assert_eq!(wanted, 2);
        // A spinning drive shows no temperature.
        assert!(h.query_by_label("Temperature").is_none());

        h.get_by_role_and_label(Role::Button, "Disk 0 (C:) performance view")
            .click();
        h.run_steps(3);
        for text in ["38 °C", "60 °C", "70 °C"] {
            assert!(h.query_all_by_label(text).next().is_some(), "{text}");
        }

        h.get_by_role_and_label(Role::Button, "Wi-Fi performance view")
            .click();
        h.run_steps(3);
        for text in [
            "Example Network",
            "802.11be",
            "86%",
            "192.168.1.42",
            "2.9 Gbit/s",
            "Example Wi-Fi 7 BE200 320MHz",
            "00-1A-2B-3C-4D-5E",
        ] {
            assert!(h.query_all_by_label(text).next().is_some(), "{text}");
        }

        h.get_by_role_and_label(Role::Button, "GPU 0 performance view")
            .click();
        h.run_steps(3);
        for graph in [
            "Utilization history graph",
            "3D history graph",
            "VideoDecode history graph",
            "Dedicated GPU memory usage history graph",
            "Shared GPU memory usage history graph",
        ] {
            assert!(h.query_by_label(graph).is_some(), "{graph}");
        }
        for text in [
            "Example discrete graphics",
            "32.0.15.6614",
            "12_2",
            "46 °C",
            "88 °C",
            "1\u{202F}250 RPM",
            "405 MHz",
        ] {
            assert!(h.query_all_by_label(text).next().is_some(), "{text}");
        }
        assert!(h.query_by_label_contains("/ 12.0 GiB").is_some());
        // The rail shows the GPU's temperature with its load, as Task Manager.
        let entries = crate::performance_view::entries(&h.state().backend.data());
        let gpu = entries
            .iter()
            .find(|e| e.label == "GPU 0")
            .expect("GPU 0 entry");
        assert!(gpu.reading.contains("(46 °C)"), "{}", gpu.reading);

        h.get_by_role_and_label(Role::Button, "CPU performance view")
            .click();
        h.run_steps(3);
        for text in [
            "2.40 GHz",
            "4.38 GHz",
            "3:04:05:06",
            "36.0 MiB",
            "Enabled",
            "Example 24-core processor",
        ] {
            assert!(h.query_all_by_label(text).next().is_some(), "{text}");
        }
        h.get_by_role_and_label(Role::Button, "Memory performance view")
            .click();
        h.run_steps(3);
        for text in ["5200 MT/s", "2 of 2", "SODIMM", "DDR5"] {
            assert!(h.query_all_by_label(text).next().is_some(), "{text}");
        }
        assert!(h.query_by_label("Copy details").is_some());
        assert!(
            rx.try_iter()
                .all(|c| !matches!(c, UiCommand::Control { .. })),
            "browsing pages changes nothing on the machine"
        );
    }

    #[test]
    fn recorded_history_refreshes_for_a_replacement_service() {
        use egui::accesskit::Role;
        let mut d = crate::ui_tests::device_data();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        d.service_session = 1;
        let (mut h, rx) = overview_app(d);
        h.state_mut().state.frozen_now = Some(Instant::now());
        h.state_mut().state.tab = Tab::History;
        h.state_mut().state.history.selected = Some("fixture.exe".into());
        let history_commands = || {
            rx.try_iter()
                .filter(|c| {
                    matches!(
                        c,
                        UiCommand::LoadHistory { .. }
                            | UiCommand::LoadSeries { .. }
                            | UiCommand::LoadDeviceHistory { .. }
                    )
                })
                .map(describe_command)
                .collect::<Vec<_>>()
        };
        h.run_steps(3);
        let before_apps = history_commands();
        assert_eq!(before_apps.len(), 2, "{before_apps:?}");
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Disk 1 (D: E:) performance view")
            .click();
        h.run_steps(3);
        let before_device = history_commands();
        assert_eq!(before_device.len(), 1, "{before_device:?}");

        h.state().backend.data().service_session = 2;
        h.run_steps(3);
        let after_device = history_commands();
        h.state_mut().state.tab = Tab::History;
        h.run_steps(3);
        let after_apps = history_commands();
        assert_eq!(
            (after_device, after_apps),
            (before_device, before_apps),
            "the replacement service must receive fresh requests before the periodic timer expires"
        );
        h.run_steps(3);
        assert!(
            history_commands().is_empty(),
            "one load per history, not every frame"
        );
    }

    #[test]
    fn a_device_page_asks_the_service_for_its_recorded_history() {
        use egui::accesskit::Role;
        let (mut h, rx) = overview_app(crate::ui_tests::device_data());
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        let asked = |rx: &std::sync::mpsc::Receiver<UiCommand>| -> Vec<String> {
            rx.try_iter()
                .filter_map(|c| match c {
                    UiCommand::LoadDeviceHistory { device, hours } => {
                        Some(format!("{device} {hours}"))
                    }
                    _ => None,
                })
                .collect()
        };
        assert!(asked(&rx).is_empty(), "no device page yet");
        h.get_by_role_and_label(Role::Button, "Disk 1 (D: E:) performance view")
            .click();
        h.run_steps(3);
        assert_eq!(asked(&rx), ["disk:1 24"], "once, not every frame");
        let now = std::time::SystemTime::now();
        let minute = now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() as i64 / 60;
        h.state().backend.data().device_history = Some(crate::device_history::Loaded {
            device: "disk:1".into(),
            hours: 24,
            result: Ok(Some(wtm_ipc::DeviceHistory {
                label: "Example Desktop HDD 4TB".into(),
                minutes: (minute - 90..minute)
                    .map(|m| wtm_ipc::DeviceMinute {
                        minute: m,
                        values: [Some((5.0, 20.0)), Some((1e6, 4e6)), Some((2e6, 8e6))],
                    })
                    .collect(),
            })),
            at: now,
        });
        h.run_steps(2);
        assert!(h.query_by_label("Recorded history").is_some());
        assert!(
            h.query_by_label_contains("Recorded 1h 30m in this period")
                .is_some()
        );
        // Below the graphs: scrolled to, and the scroll let finish.
        h.get_by_label("7 days").scroll_to_me();
        h.run_steps(10);
        h.get_by_label("7 days").click();
        h.run_steps(2);
        assert_eq!(h.state().state.performance.history.hours, 168);
        assert_eq!(asked(&rx), ["disk:1 168"]);
        // A network adapter's page asks for that adapter.
        h.get_by_role_and_label(Role::Button, "Wi-Fi performance view")
            .click();
        h.run_steps(2);
        let wifi = asked(&rx);
        assert_eq!(wifi.len(), 1);
        assert!(
            wifi[0].starts_with("net:") && wifi[0].ends_with(" 168"),
            "{wifi:?}"
        );
    }

    #[test]
    fn saved_device_choices_survive_a_new_gpu_luid() {
        use crate::performance_view::{Page, gpu_id};
        use egui::accesskit::Role;
        let (mut h, _) = overview_app(crate::ui_tests::device_data());
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "GPU 0 performance view")
            .click();
        h.run_steps(2);
        let key = h.state().state.performance.device_key().unwrap();
        assert_eq!(key, "gpu:Example discrete graphics#0");
        assert!(
            h.state().state.performance.engines.is_empty(),
            "nothing saved until an engine is chosen"
        );
        h.state_mut()
            .state
            .performance
            .engines
            .insert(key, vec!["Copy".into()]);
        let prefs = serde_json::to_string(&h.state().state.prefs()).unwrap();

        // After a restart Windows gives the same GPU another LUID.
        let mut data = crate::ui_tests::device_data();
        let new = "00000000_0000beef";
        let snap = std::sync::Arc::make_mut(data.snapshot.as_mut().unwrap());
        for g in &mut snap.system.gpus {
            if g.luid == crate::ui_tests::GPU0 {
                g.luid = new.into();
            }
        }
        for g in &mut data.perf_facts.gpus {
            if g.luid == crate::ui_tests::GPU0 {
                g.luid = new.into();
            }
        }
        let (mut h, _) = overview_app(data);
        h.state_mut()
            .state
            .apply(serde_json::from_str(&prefs).unwrap());
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        assert_eq!(h.state().state.performance.page, Page::Gpu);
        assert_eq!(h.state().state.performance.device, Some(gpu_id(new)));
        // Its chosen engine graph came with it: Copy in the first graph,
        // and Task Manager's second choice (also Copy) after it.
        assert_eq!(h.query_all_by_label("Copy history graph").count(), 2);
    }

    #[test]
    fn rail_devices_can_be_hidden_moved_and_shown_again() {
        use egui::accesskit::Role;
        let (mut h, _) = overview_app(crate::ui_tests::device_data());
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Disk 1 (D: E:) performance view")
            .click_secondary();
        h.run_steps(2);
        h.get_all_by_label("Hide").last().unwrap().click();
        h.run_steps(3);
        assert!(
            h.query_by_role_and_label(Role::Button, "Disk 1 (D: E:) performance view")
                .is_none()
        );
        // A device hidden earlier and not plugged in now is not counted.
        h.state_mut()
            .state
            .performance
            .hidden
            .push("disk:a-drive-not-plugged-in".into());
        h.run_steps(2);
        h.get_by_label("Show hidden devices (1)").click();
        h.run_steps(3);
        assert!(
            h.query_by_role_and_label(Role::Button, "Disk 1 (D: E:) performance view")
                .is_some()
        );
        // GPU 1 moves above GPU 0, and stays there.
        h.get_by_role_and_label(Role::Button, "GPU 1 performance view")
            .click_secondary();
        h.run_steps(2);
        h.get_by_label("Move up").click();
        h.run_steps(3);
        let labels: Vec<String> = {
            let data = h.state().backend.data();
            let entries = crate::performance_view::entries(&data);
            drop(data);
            h.state_mut()
                .state
                .performance
                .arrange(entries)
                .into_iter()
                .map(|e| e.label)
                .collect()
        };
        let at = |l: &str| labels.iter().position(|x| x == l).unwrap();
        assert!(at("GPU 1") < at("GPU 0"), "{labels:?}");
        // Always-listed resources cannot be hidden.
        h.get_by_role_and_label(Role::Button, "CPU performance view")
            .click_secondary();
        h.run_steps(2);
        assert!(h.query_by_label("Move up").is_none());
    }

    #[test]
    fn battery_page_shows_charge_and_time_left_only_on_pcs_with_a_battery() {
        use egui::accesskit::Role;
        let (mut h, _) = overview_app(crate::ui_tests::device_data());
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        assert!(
            h.query_by_role_and_label(Role::Button, "Battery performance view")
                .is_none(),
            "no battery, no page"
        );
        h.state().backend.data().perf_facts.battery = Some(wtm_sys::power::BatteryStatus {
            percent: Some(84),
            on_ac: Some(false),
            charging: false,
            seconds_left: Some(9000),
            saver: true,
        });
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Battery performance view")
            .click();
        h.run_steps(3);
        for text in ["2:30", "On battery"] {
            assert!(h.query_all_by_label(text).next().is_some(), "{text}");
        }
        assert!(h.query_all_by_label_contains("84%").next().is_some());
    }

    #[test]
    fn summary_view_shows_only_the_resources_and_returns_to_a_page() {
        use egui::accesskit::Role;
        let (mut h, _) = overview_app(crate::ui_tests::device_data());
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_label("Summary view").click();
        h.run_steps(3);
        assert!(h.state().state.performance.summary);
        assert!(h.query_by_label("Show details").is_some());
        assert!(h.query_by_label("Utilization history graph").is_none());
        h.get_by_role_and_label(Role::Button, "CPU performance view")
            .click();
        h.run_steps(3);
        assert!(!h.state().state.performance.summary);
        assert_eq!(
            h.state().state.performance.page,
            crate::performance_view::Page::Cpu
        );
    }

    #[test]
    fn cpu_page_lists_each_processors_speed_and_disk_page_the_busiest_processes() {
        use egui::accesskit::Role;
        let mut data = crate::ui_tests::device_data();
        data.perf_facts.core_mhz = vec![5364.0, 4210.0];
        let snap = std::sync::Arc::make_mut(data.snapshot.as_mut().unwrap());
        let alpha = snap.processes.iter_mut().find(|p| p.pid == 100).unwrap();
        alpha.io_read_rate = 2.0 * 1024.0 * 1024.0;
        let (mut h, _) = overview_app(data);
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "CPU performance view")
            .click();
        h.run_steps(3);
        assert!(
            h.query_by_label("Speed of each logical processor")
                .is_some()
        );
        assert!(h.query_by_label_contains("5.36 GHz").is_some());
        assert!(h.query_by_label_contains("4.21 GHz").is_some());
        h.get_by_role_and_label(Role::Button, "Disk & I/O performance view")
            .click();
        h.run_steps(3);
        assert!(h.query_by_label("Most I/O (all devices)").is_some());
        assert!(h.query_all_by_label("alpha.exe").next().is_some());
        assert!(h.query_all_by_label("2.0 MiB/s").next().is_some());
        // Not on one disk's page: the list is not that disk's.
        h.get_by_role_and_label(Role::Button, "Disk 0 (C:) performance view")
            .click();
        h.run_steps(3);
        assert!(h.query_by_label("Most I/O (all devices)").is_none());
        // Without tracing, the adapter page says why there is no list.
        h.get_by_role_and_label(Role::Button, "Wi-Fi performance view")
            .click();
        h.run_steps(3);
        assert!(
            h.query_by_label("Most network activity (all adapters)")
                .is_some()
        );
        assert!(
            h.query_by_label(
                "Per-process network needs the RustWTM service or administrator rights"
            )
            .is_some()
        );
    }

    #[test]
    fn adapter_pages_list_the_processes_with_the_most_traffic() {
        use egui::accesskit::Role;
        let mut data = crate::ui_tests::device_data();
        let snap = std::sync::Arc::make_mut(data.snapshot.as_mut().unwrap());
        snap.net_traced = true;
        for p in &mut snap.processes {
            (p.net_rx_rate, p.net_tx_rate) = (0.0, 0.0);
        }
        let beta = snap.processes.iter_mut().find(|p| p.pid == 200).unwrap();
        beta.net_rx_rate = 3.0 * 1024.0 * 1024.0;
        beta.net_tx_rate = 512.0 * 1024.0;
        let (mut h, _) = overview_app(data);
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Ethernet performance view")
            .click();
        h.run_steps(3);
        assert!(
            h.query_by_label("Most network activity (all adapters)")
                .is_some()
        );
        assert!(h.query_all_by_label("beta.exe").next().is_some());
        assert!(h.query_all_by_label("3.0 MiB/s").next().is_some());
        assert!(h.query_all_by_label("512.0 KiB/s").next().is_some());
        assert!(
            h.query_by_label("alpha.exe").is_none(),
            "idle processes are not listed"
        );
    }

    #[test]
    fn the_default_start_page_wins_over_the_last_page() {
        let mut last = UiState {
            tab: Tab::Services,
            ..UiState::default()
        };
        let mut restored = UiState::default();
        restored.apply(last.prefs());
        assert_eq!(restored.tab, Tab::Services, "last page used");

        last.start_tab = Some(Tab::Processes);
        let mut restored = UiState::default();
        restored.apply(last.prefs());
        assert_eq!(restored.tab, Tab::Processes);
        assert_eq!(restored.start_tab, Some(Tab::Processes));
    }

    #[test]
    fn performance_device_selection_is_saved_and_falls_back_when_a_device_leaves() {
        use crate::performance_view::{Page, net_id};
        use egui::accesskit::Role;
        let (mut h, _) = overview_app(crate::ui_tests::device_data());
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "Ethernet performance view")
            .click();
        h.run_steps(2);
        let encoded = serde_json::to_string(&h.state().state.prefs()).unwrap();
        let mut restored = UiState::default();
        restored.apply(serde_json::from_str(&encoded).unwrap());
        assert_eq!(restored.performance.page, Page::Network);
        // Selected again once the devices are listed.
        let entries = restored
            .performance
            .arrange(crate::performance_view::entries(&h.state().backend.data()));
        restored.performance.settle(&entries);
        assert_eq!(
            restored.performance.device,
            Some(net_id(crate::ui_tests::ETHERNET))
        );
        // Older preferences have no device.
        assert_eq!(
            serde_json::from_str::<Prefs>(r#"{"performance_page":"Disk"}"#)
                .unwrap()
                .performance_device,
            None
        );
        // Ethernet is unplugged: the page moves to the remaining adapter.
        {
            let mut d = h.state().backend.data();
            let snap = std::sync::Arc::make_mut(d.snapshot.as_mut().unwrap());
            snap.system.net_adapters.retain(|a| a.name != "Ethernet");
        }
        h.run_steps(3);
        assert_eq!(
            h.state().state.performance.device,
            Some(net_id(crate::ui_tests::WIFI))
        );
        assert!(h.query_by_label("Example Network").is_some());
        // No adapter reports at all: the combined view comes back.
        {
            let mut d = h.state().backend.data();
            let snap = std::sync::Arc::make_mut(d.snapshot.as_mut().unwrap());
            snap.system.net_adapters.clear();
        }
        h.run_steps(3);
        assert_eq!(h.state().state.performance.device, None);
        assert!(
            h.query_by_role_and_label(Role::Button, "Network performance view")
                .is_some()
        );
        assert!(
            h.query_by_label("Combined traffic of all adapters.")
                .is_some()
        );
        // A disk that leaves falls back to the process I/O view.
        h.get_by_role_and_label(Role::Button, "Disk 1 (D: E:) performance view")
            .click();
        h.run_steps(2);
        {
            let mut d = h.state().backend.data();
            let snap = std::sync::Arc::make_mut(d.snapshot.as_mut().unwrap());
            snap.system.disks.truncate(1);
        }
        h.run_steps(3);
        assert_eq!(h.state().state.performance.page, Page::Disk);
        assert_eq!(h.state().state.performance.device, None);
    }

    #[test]
    fn compact_performance_chips_reach_every_device() {
        use egui::accesskit::Role;
        let (backend, _rx) = Backend::offline(crate::ui_tests::device_data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 500.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Performance,
                    ..UiState::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(3);
        h.get_by_role_and_label(Role::Button, "GPU 1 performance view")
            .click();
        h.run_steps(3);
        assert_eq!(
            h.state().state.performance.device.as_deref(),
            Some("gpu:00000000_0000d1a0")
        );
        assert!(h.query_by_label("Example integrated graphics").is_some());
        // The overview's network card opens the first adapter.
        h.state_mut().state.performance_focus = Some(crate::overview::Resource::Network);
        h.run_steps(3);
        assert_eq!(
            h.state().state.performance.device,
            Some(crate::performance_view::net_id(crate::ui_tests::WIFI))
        );
    }

    /// Screenshots of every per-device Performance page from synthetic
    /// devices; nothing is read from the host. Run with
    /// `--features visual-tests render_device_pages_review`;
    /// `WTM_REVIEW_LANGS=en,tr` picks the languages (English by default).
    #[cfg(feature = "visual-tests")]
    #[test]
    fn render_device_pages_review() {
        use egui::accesskit::Role;
        let root = std::env::var_os("WTM_REVIEW_OUTPUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("../../target/device-pages-review")
            });
        let only = std::env::var("WTM_REVIEW_LANGS").unwrap_or_else(|_| "en".into());
        for language in crate::i18n::Language::TRANSLATED {
            let code = language.code();
            if !only.split(',').any(|c| c == code) {
                continue;
            }
            let _language = crate::i18n::scope(language);
            let out = root.join(code);
            std::fs::create_dir_all(&out).unwrap();
            for (theme_name, theme) in [("dark", egui::Theme::Dark), ("light", egui::Theme::Light)]
            {
                for (size_name, size) in [("wide", [1440.0, 1000.0]), ("compact", [820.0, 500.0])] {
                    let (backend, _rx) = Backend::offline(crate::ui_tests::device_data());
                    let mut h = Harness::builder()
                        .allow_missing_glyphs()
                        .with_size(size)
                        .with_theme(theme)
                        .build_eframe(|cc| {
                            crate::theme::install_fonts(&cc.egui_ctx);
                            cc.egui_ctx.add_font_provider(std::sync::Arc::new(
                                egui_system_font_provider::SystemFontProvider::new(),
                            ));
                            crate::theme::apply(&cc.egui_ctx);
                            cc.egui_ctx.set_theme(theme);
                            App {
                                backend,
                                state: UiState {
                                    tab: Tab::Performance,
                                    language,
                                    check_updates: false,
                                    ..UiState::default()
                                },
                                tray: None,
                                frames: Default::default(),
                            }
                        });
                    h.run_steps(3);
                    for (entry, name) in [
                        ("CPU".to_owned(), "Cpu"),
                        (crate::i18n::tr("Memory").to_owned(), "Memory"),
                        (
                            crate::i18n::format("Disk {0} ({1})", &["0".into(), "C:".into()]),
                            "Disk0",
                        ),
                        (
                            crate::i18n::format("Disk {0} ({1})", &["1".into(), "D: E:".into()]),
                            "Disk1",
                        ),
                        ("Wi-Fi".to_owned(), "WiFi"),
                        ("Ethernet".to_owned(), "Ethernet"),
                        (crate::i18n::format("GPU {0}", &["0".into()]), "Gpu0"),
                        (crate::i18n::format("GPU {0}", &["1".into()]), "Gpu1"),
                    ] {
                        let label = crate::i18n::format("{0} performance view", &[entry]);
                        h.get_by_role_and_label(Role::Button, &label).click();
                        h.run_steps(3);
                        for (part, scroll) in [("", 0.0), ("Bottom", -100_000.0)] {
                            if scroll != 0.0 {
                                h.event(egui::Event::PointerMoved(egui::pos2(
                                    size[0] * 0.7,
                                    size[1] * 0.6,
                                )));
                                h.event(egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, scroll),
                                    modifiers: egui::Modifiers::NONE,
                                    phase: egui::TouchPhase::Move,
                                    source: egui::MouseWheelSource::Unknown,
                                });
                                h.run_steps(20);
                            }
                            h.state().backend.data().sample_received_at = Some(Instant::now());
                            h.run_steps(2);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-{name}{part}.png"));
                            h.render().expect("GPU render").save(&path).unwrap();
                            println!("Rendered {}", path.display());
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn performance_gpu_search_includes_idle_engines_and_explains_missing_counters() {
        let (mut h, _) = overview_app(timeline_fixture(false));
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "GPU performance view")
            .click();
        h.run_steps(2);
        assert!(
            h.query_by_label("OFA_0").is_some(),
            "idle engines remain available"
        );
        let search =
            h.get_by_role_and_label(egui::accesskit::Role::TextInput, "Find GPU engine types");
        search.click();
        search.type_text("vIdEo");
        h.run_steps(2);
        assert!(h.query_by_label("Video Decode").is_some());
        assert!(h.query_by_label("OFA_0").is_none());
        h.state_mut().state.performance.engine_search = "absent-engine".into();
        h.run_steps(2);
        assert!(
            h.query_by_label("No GPU engine types match this search.")
                .is_some()
        );
        {
            let mut d = h.state().backend.data();
            std::sync::Arc::make_mut(d.snapshot.as_mut().unwrap())
                .system
                .gpu_engines
                .clear();
        }
        h.run_steps(2);
        assert!(
            h.query_by_label("GPU engine counters are unavailable.")
                .is_some()
        );
        assert!(h.query_by_label("GPU history graph").is_some());
    }

    #[test]
    fn performance_resource_pages_keep_the_timeline_and_restore_selection() {
        let (mut h, rx) = overview_app(timeline_fixture(false));
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "CPU performance view")
            .click();
        h.run_steps(2);
        assert!(h.query_by_label("CPU history graph").is_some());
        assert!(h.query_by_label("Memory history graph").is_none());
        h.get_by_label("Inspect timeline").click();
        h.run_steps(2);
        let window = h.state().state.charts.window;
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Memory performance view")
            .click();
        h.run_steps(2);
        assert!(h.query_by_label("Memory history graph").is_some());
        assert!(h.query_by_label("CPU history graph").is_none());
        assert_eq!(h.state().state.charts.window, window);
        let encoded = serde_json::to_string(&h.state().state.prefs()).unwrap();
        let mut restored = UiState::default();
        restored.apply(serde_json::from_str(&encoded).unwrap());
        assert_eq!(restored.prefs(), h.state().state.prefs());
        assert_eq!(
            restored.performance.page,
            crate::performance_view::Page::Memory
        );
        assert_eq!(
            serde_json::from_str::<Prefs>("{}")
                .unwrap()
                .performance_page,
            crate::performance_view::Page::All
        );
        assert_eq!(
            serde_json::from_str::<Prefs>(r#"{"performance_page":"FutureDevice"}"#)
                .unwrap()
                .performance_page,
            crate::performance_view::Page::All
        );
        h.get_by_label("All resources").click();
        h.run_steps(2);
        assert!(h.query_by_label("CPU history graph").is_some());
        assert!(h.query_by_label("Memory history graph").is_some());
        assert!(
            rx.try_iter()
                .all(|c| !matches!(c, UiCommand::Control { .. }))
        );
    }

    #[test]
    fn performance_has_timeline_inspection_controls() {
        let (mut h, _) = kill_app(Tab::Performance);
        h.run_steps(3);
        assert!(h.query_by_label("Inspect timeline").is_some());
    }

    fn timeline_fixture(gap: bool) -> Data {
        let mut d = data();
        d.history = Default::default();
        d.events.clear();
        for i in 0..300 {
            if gap && (240..=260).contains(&i) {
                continue;
            }
            d.history.times.push_back(1_700_000_000_000 + i * 1000);
            d.history.cpu.push_back(42.0);
            d.history.memory.push_back(50.0);
            d.history.gpu.push_back(12.0);
            d.history.net_rx.push_back(2048.0);
            d.history.net_tx.push_back(512.0);
            d.history.io_read.push_back(1000.0);
            d.history.io_write.push_back(0.0);
        }
        d
    }

    #[test]
    fn inspecting_the_cpu_graph_names_the_busiest_process_of_that_sample() {
        let mut fixture = timeline_fixture(false);
        fixture.history.top_cpu = (0..fixture.history.times.len())
            .map(|i| {
                Some(crate::backend::TopProcess {
                    name: format!("p{i}.exe"),
                    cpu: (i % 40) as f32,
                })
            })
            .collect();
        let (mut h, _) = overview_app(fixture);
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_role_and_label(egui::accesskit::Role::Image, "CPU history graph")
            .click();
        h.run_steps(2);
        let selected = h.state().state.charts.cursor.unwrap();
        let nearest = h
            .state()
            .backend
            .data()
            .history
            .times
            .iter()
            .enumerate()
            .min_by_key(|(_, t)| t.abs_diff(selected))
            .map(|(i, _)| i)
            .unwrap();
        let note = format!("p{nearest}.exe {:.1}%", (nearest % 40) as f32);
        assert!(h.query_by_label(&note).is_some(), "{note}");
        // Other graphs have no process to name.
        assert!(h.query_by_label("CPU: 42.0%").is_some());
        assert_eq!(h.query_all_by_label(&note).count(), 1);
    }

    #[test]
    fn performance_cursor_zoom_keyboard_and_live_mode_follow_real_sample_times() {
        let mut fixture = timeline_fixture(false);
        for (i, value) in fixture.history.memory.iter_mut().enumerate() {
            *value = (i % 90) as f32;
        }
        let (mut h, _) = overview_app(fixture);
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_label("1 min").click();
        h.run_steps(2);
        let plot_rect = h
            .get_by_role_and_label(egui::accesskit::Role::Image, "CPU history graph")
            .rect();
        h.get_by_role_and_label(egui::accesskit::Role::Image, "CPU history graph")
            .click();
        h.run_steps(2);
        let window = h.state().state.charts.window.unwrap();
        assert_eq!(
            h.get_by_role_and_label(egui::accesskit::Role::Image, "CPU history graph")
                .rect(),
            plot_rect,
            "pinning must not move the chart under the pointer"
        );
        assert_eq!(window.end - window.start, 60_000);
        assert!(h.state().state.charts.cursor.is_some());
        assert!(h.query_by_label("CPU: 42.0%").is_some());
        let selected = h.state().state.charts.cursor.unwrap();
        let nearest = h
            .state()
            .backend
            .data()
            .history
            .times
            .iter()
            .enumerate()
            .min_by_key(|(_, t)| t.abs_diff(selected))
            .map(|(i, _)| i)
            .unwrap();
        let memory = format!("Memory: {:.1}%", (nearest % 90) as f32);
        assert!(
            h.query_by_label(&memory).is_some(),
            "both plots use the selected instant"
        );
        h.get_by_label("Zoom in").click();
        h.run_steps(2);
        let zoom = h.state().state.charts.window.unwrap();
        assert_eq!(zoom.end - zoom.start, 30_000);
        h.get_by_label("Previous sample").click();
        h.run_steps(2);
        let before = h.state().state.charts.cursor.unwrap();
        h.key_press(egui::Key::ArrowLeft);
        h.run_steps(2);
        assert_eq!(h.state().state.charts.cursor, Some(before - 1000));
        let pinned = h.state().state.charts.cursor;
        let mut newer = timeline_fixture(false);
        for (i, t) in newer.history.times.iter_mut().enumerate() {
            *t += 1000;
            newer.history.memory[i] = ((i + 1) % 90) as f32;
        }
        h.state().backend.data().history = newer.history;
        h.run_steps(2);
        assert_eq!(h.state().state.charts.window, Some(zoom));
        assert_eq!(h.state().state.charts.cursor, pinned);
        h.get_by_label("Reset zoom").click();
        h.run_steps(2);
        let reset = h.state().state.charts.window.unwrap();
        assert_eq!(reset.end - reset.start, 60_000);
        h.get_by_label("Back to live").click();
        h.run_steps(2);
        assert!(h.state().state.charts.window.is_none());
        assert!(h.state().state.charts.cursor.is_none());
    }

    #[test]
    fn performance_cpu_hover_uses_the_sample_after_a_clock_restart() {
        let mut fixture = timeline_fixture(false);
        let midpoint = 269;
        fixture.history.times[0] = fixture.history.times[midpoint];
        fixture.history.cpu.iter_mut().for_each(|cpu| *cpu = 50.0);
        fixture
            .history
            .top_cpu
            .resize(fixture.history.times.len(), None);
        fixture.history.top_cpu[0] = Some(crate::backend::TopProcess {
            name: "older.exe".into(),
            cpu: 31.0,
        });
        fixture.history.top_cpu[midpoint] = Some(crate::backend::TopProcess {
            name: "measured.exe".into(),
            cpu: 23.5,
        });

        let (mut h, _) = overview_app(fixture);
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_label("1 min").click();
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::Image, "CPU history graph")
            .hover();
        h.run_steps(2);

        assert!(
            h.query_by_label_contains("CPU: 50.0% · measured.exe 23.5%")
                .is_some()
        );
        assert!(h.query_by_label_contains("older.exe").is_none());
    }

    #[test]
    fn performance_event_selection_explains_a_gap_instead_of_showing_zero() {
        let mut d = timeline_fixture(true);
        d.events.push_back(wtm_ipc::Event {
            id: 99,
            unix_ms: 1_700_000_250_000,
            level: EventLevel::Warn,
            pid: None,
            name: None,
            message: "Synthetic timeline event".into(),
            notify: false,
        });
        let (mut h, _) = overview_app(d);
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_label("Recent events in view (1)").click();
        h.run_steps(2);
        h.get_by_label_contains("Synthetic timeline event").click();
        h.run_steps(2);
        assert_eq!(h.state().state.charts.cursor, Some(1_700_000_250_000));
        assert!(
            h.query_by_label("No recorded sample at this time.")
                .is_some()
        );
        assert!(h.query_by_label("CPU: —").is_some());
        h.get_by_label("Next sample").click();
        h.run_steps(2);
        assert_eq!(h.state().state.charts.cursor, Some(1_700_000_261_000));
        assert!(h.query_by_label("CPU: 42.0%").is_some());
    }

    #[test]
    fn performance_double_click_returns_to_live_without_moving_the_plot() {
        let (backend, _rx) = Backend::offline(timeline_fixture(false));
        // The standard harness advances 250 ms per frame. Use a bounded
        // 60 Hz input clock to exercise an actual double-click interval.
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 1000.0])
            .with_step_dt(1.0 / 60.0)
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Performance,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(3);
        let label = "CPU history graph";
        let rect = h
            .get_by_role_and_label(egui::accesskit::Role::Image, label)
            .rect();
        h.get_by_role_and_label(egui::accesskit::Role::Image, label)
            .click();
        h.run_steps(2);
        assert!(h.state().state.charts.window.is_some());
        assert_eq!(
            h.get_by_role_and_label(egui::accesskit::Role::Image, label)
                .rect(),
            rect
        );
        h.get_by_role_and_label(egui::accesskit::Role::Image, label)
            .click();
        h.run_steps(2);
        assert!(h.state().state.charts.window.is_none());
        assert!(h.state().state.charts.cursor.is_none());
    }

    #[test]
    fn full_app_navigates_every_tab() {
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1300.0, 850.0])
            .build_eframe(|cc| {
                let mut app = App::new(cc, false, None);
                app.state.language = crate::i18n::Language::English;
                app
            });
        let me = std::process::id();
        let sampled = (0..100).any(|_| {
            std::thread::sleep(Duration::from_millis(50));
            // An installed service can first return a cached sample from
            // before this test started. Wait for the process we will select.
            h.state()
                .backend
                .data()
                .snapshot
                .as_ref()
                .is_some_and(|s| s.processes.iter().any(|p| p.pid == me))
        });
        assert!(sampled, "no snapshot containing this test process");
        h.step();

        for tab in [
            "Performance",
            "Governor",
            "App history",
            "Startup apps",
            "Users",
            "Services",
            "Network",
            "Events",
            "Processes",
        ] {
            nav_to(&mut h, tab);
            h.run_steps(2);
            // Let the backend answer the tab's load request.
            std::thread::sleep(Duration::from_millis(200));
            h.run_steps(2);
        }

        // Select our own process, open its details, ask to end it and cancel.
        let name = std::env::current_exe()
            .unwrap()
            .file_name()
            .unwrap()
            .to_string_lossy()
            .into_owned();
        // Metadata arrival is asynchronous. Exercise the descriptive rendering
        // deterministically instead of passing only when the raw name is shown.
        {
            let mut d = h.state().backend.data();
            let created = d
                .snapshot
                .as_ref()
                .unwrap()
                .processes
                .iter()
                .find(|p| p.pid == me)
                .unwrap()
                .create_time;
            let path = std::env::current_exe()
                .unwrap()
                .to_string_lossy()
                .into_owned();
            d.image_paths.insert((me, created), path.clone());
            d.descriptions
                .insert(path, Some("RustWTM task manager".into()));
            d.revision = d.revision.wrapping_add(1);
        }
        h.state_mut().state.processes.search = me.to_string();
        h.run_steps(2);
        let descriptive_name = format!("RustWTM task manager  {name}");
        h.query_by_label(&name)
            .unwrap_or_else(|| h.get_by_label(&descriptive_name))
            .click();
        h.run_steps(2);
        std::thread::sleep(Duration::from_millis(300));
        h.run_steps(2);
        assert_eq!(
            h.state().state.processes.selected.as_ref().map(|r| r.pid),
            Some(me)
        );
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        assert!(h.state().state.confirm.is_some());
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(h.state().state.confirm.is_none());
    }

    #[test]
    fn graph_marks_are_round_in_their_unit() {
        assert_eq!(PlotUnit::Percent.round_step(17.0), 20.0);
        assert_eq!(PlotUnit::Percent.round_step(3.0), 5.0);
        assert_eq!(PlotUnit::Rate.round_step(3.0e6), 4.0 * 1024.0 * 1024.0);
        // A process just over 1 GiB gets a "1.0 GiB" mark, not "1000 MiB".
        let gib = 1024.0 * 1024.0 * 1024.0;
        assert_eq!(
            PlotUnit::Bytes.round_step(1.1 * gib / 2.5),
            512.0 * 1024.0 * 1024.0
        );
        assert!(
            PlotUnit::Bytes
                .grid((0.0, 1.1 * gib))
                .iter()
                .any(|m| m.value == gib)
        );
        assert_eq!(PlotUnit::Bytes.round_step(700.0), 1024.0);
        let marks: Vec<f64> = PlotUnit::Percent
            .grid((0.0, 45.0))
            .iter()
            .map(|m| m.value)
            .collect();
        assert_eq!(marks, [0.0, 20.0, 40.0]);
        let rate = PlotUnit::Rate.grid((0.0, 8.0e6));
        assert!(
            (2..=4).contains(&rate.len()),
            "{:?}",
            rate.iter().map(|m| m.value).collect::<Vec<_>>()
        );
        assert!(PlotUnit::Rate.grid((0.0, 0.0)).len() <= 8);
        let zero = PlotUnit::Percent.grid((-0.5, 20.0))[0].value;
        assert!(zero == 0.0 && zero.is_sign_positive());
        assert_eq!(PlotUnit::Percent.format(zero), "0%");
    }

    #[test]
    fn inspector_graphs_io_network_and_gpu_only_once_used() {
        let mut d = data();
        let sel = d.details.as_ref().unwrap().0.clone();
        let snap = d.snapshot.clone().unwrap();
        let history = d
            .process_history
            .entry((sel.pid, sel.create_time))
            .or_default();
        history.times.extend([1_000, 2_000, 3_000]);
        history.cpu.extend([1.0, 30.0, 12.0]);
        history.memory.extend([1e6, 2e6, 3e6]);
        history.disk_read.extend([0.0, 1024.0, 3072.0]);
        history.disk_write.extend([0.0, 0.0, 2048.0]);
        // Idle: no network or GPU use in the window.
        history.net_rx.extend([0.0; 3]);
        history.net_tx.extend([0.0; 3]);
        history.gpu.extend([0.0; 3]);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([900.0, 1600.0])
            .build_ui(|ui| {
                let mut intents = Vec::new();
                details_panel(ui, &d, &snap, &sel, &mut intents);
            });
        h.run_steps(2);
        for text in [
            "CPU 12%",
            "Disk read 3.0 KiB/s",
            "Disk write 2.0 KiB/s",
            "Last two minutes",
        ] {
            assert!(
                h.query_all_by_label_contains(text).next().is_some(),
                "{text}"
            );
        }
        for text in ["Network receive 0 B/s", "GPU 0%"] {
            assert!(
                h.query_all_by_label_contains(text).next().is_none(),
                "{text}"
            );
        }
    }

    #[test]
    fn panels_render_with_synthetic_data() {
        let mut d = data();
        for level in [EventLevel::Info, EventLevel::Error] {
            let mut e = d.events[0].clone();
            e.level = level;
            d.events.push_back(e);
        }
        let sel = d.details.as_ref().unwrap().0.clone();
        let snap = d.snapshot.clone().unwrap();
        let history = d
            .process_history
            .entry((sel.pid, sel.create_time))
            .or_default();
        history.cpu.extend([1.0, 30.0, 12.0]);
        history.memory.extend([1e6, 2e6, 3e6]);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 1600.0])
            .build_ui(|ui| {
                let mut intents = Vec::new();
                ui.columns(2, |cols| {
                    details_panel(&mut cols[0], &d, &snap, &sel, &mut intents);
                    governor(&mut cols[0], &d, &mut Vec::new());
                    let _ = service_bar(&mut cols[0], &d, Some("Spooler"));
                    let _ = service_bar(&mut cols[0], &d, None);
                    for mode in [
                        Mode::Starting,
                        Mode::Local,
                        Mode::Service {
                            admin: true,
                            verified: true,
                        },
                        Mode::Service {
                            admin: false,
                            verified: true,
                        },
                        Mode::Service {
                            admin: true,
                            verified: false,
                        },
                    ] {
                        mode_badge(
                            &mut cols[0],
                            mode,
                            crate::backend::ServiceProblem::NotRunning,
                            None,
                        );
                    }
                    for problem in [
                        crate::backend::ServiceProblem::Older,
                        crate::backend::ServiceProblem::Newer,
                        crate::backend::ServiceProblem::Impostor,
                    ] {
                        mode_badge(&mut cols[0], Mode::Local, problem, None);
                    }
                    mode_badge(
                        &mut cols[0],
                        Mode::Local,
                        crate::backend::ServiceProblem::NotRunning,
                        Some(None),
                    );
                    performance(&mut cols[1], &d);
                    let _ = events(&mut cols[1], &d, &mut EventsView::default());
                });
            });
        h.run_steps(3);
        assert!(
            h.query_by_label("Monitoring only (decisions are only logged)")
                .is_some()
        );
        assert!(h.query_by_label("Last two minutes").is_some());
        assert!(h.query_by_label(r"C:\Apps\alpha.exe").is_some());
        // alpha.exe listens on 127.0.0.1:8080.
        assert!(h.query_by_label("Listening on").is_some());
        assert!(h.query_by_label("TCP 8080").is_some());
        drop(h);

        // Empty states.
        d.status = None;
        d.events.clear();
        d.snapshot = None;
        let mut h = Harness::builder().allow_missing_glyphs().build_ui(|ui| {
            governor(ui, &d, &mut Vec::new());
            let _ = events(ui, &d, &mut EventsView::default());
            performance(ui, &d);
        });
        h.run_steps(2);
        assert!(h.query_by_label("Service not running").is_some());
        assert!(h.query_by_label("No events yet.").is_some());
        drop(h);

        // Enforcing governor without managed processes; no memory figures.
        let mut d = data();
        let status = d.status.as_mut().unwrap();
        status.dry_run = false;
        status.governor_enabled = false;
        status.managed.clear();
        let mut snap = crate::ui_tests::snapshot();
        snap.system.memory_total = 0;
        d.snapshot = Some(std::sync::Arc::new(snap));
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([900.0, 1200.0])
            .build_ui(|ui| {
                governor(ui, &d, &mut Vec::new());
                performance(ui, &d);
            });
        h.run_steps(2);
        assert!(h.query_by_label("Enforcing").is_some());
        assert!(h.query_by_label("disabled").is_some());
        assert!(
            h.query_by_label("No process is currently limited.")
                .is_some()
        );
        assert!(h.query_by_label_contains("(0%)").is_some());
    }

    #[derive(Default)]
    struct MemStorage(HashMap<String, String>);

    impl eframe::Storage for MemStorage {
        fn get_string(&self, key: &str) -> Option<String> {
            self.0.get(key).cloned()
        }
        fn set_string(&mut self, key: &str, value: String) {
            self.0.insert(key.to_owned(), value);
        }
        fn remove_string(&mut self, key: &str) {
            self.0.remove(key);
        }
        fn flush(&mut self) {}
    }

    #[test]
    fn compact_settings_keep_page_actions_reachable_at_large_scale() {
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            for (page, action) in [
                (
                    crate::settings::Page::Appearance,
                    "Reset display preferences",
                ),
                (
                    crate::settings::Page::Processes,
                    "Open process column editor",
                ),
                (crate::settings::Page::Charts, "Reset chart preferences"),
            ] {
                let (backend, _rx) = Backend::offline(data());
                let mut h = Harness::builder()
                    .allow_missing_glyphs()
                    .with_size([820.0, 500.0])
                    .with_theme(theme)
                    .build_eframe(|cc| {
                        crate::theme::apply(&cc.egui_ctx);
                        let mut state = UiState {
                            tab: Tab::Settings,
                            autostart: Some(false),
                            prefer_administrator: Some(false),
                            check_updates: false,
                            ..UiState::default()
                        };
                        state.config.page = page;
                        state.display.scale = 150;
                        App {
                            backend,
                            state,
                            tray: None,
                            frames: Default::default(),
                        }
                    });
                h.run_steps(4);
                let viewport = h.ctx.content_rect();
                h.event(egui::Event::PointerMoved(egui::pos2(
                    viewport.right() - 40.0,
                    viewport.height() * 0.65,
                )));
                h.event(egui::Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: egui::vec2(0.0, -3000.0),
                    modifiers: egui::Modifiers::NONE,
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                });
                h.run_steps(20);
                let rect = h.get_by_label(action).rect();
                assert!(
                    viewport.contains_rect(rect),
                    "{theme:?} {page:?}: {rect:?} outside {viewport:?}"
                );
                h.get_by_label(action).click();
                h.run_steps(4);
                match page {
                    crate::settings::Page::Appearance => assert_eq!(
                        h.state().state.display,
                        crate::preferences::Display::default()
                    ),
                    crate::settings::Page::Processes => {
                        assert_eq!(h.state().state.tab, Tab::Processes);
                        assert!(h.query_by_label("Find a column").is_some());
                    }
                    crate::settings::Page::Charts => assert_eq!(
                        h.state().state.charts.options,
                        crate::charts::Options::default()
                    ),
                    _ => unreachable!(),
                }
            }
        }
    }

    #[test]
    fn compact_rule_lists_keep_edit_and_remove_reachable() {
        for tab in [Tab::Limits, Tab::KillList] {
            let (mut h, _) = kill_app(tab);
            if tab == Tab::Limits {
                h.state().backend.data().config = Some(Ok(("config.toml".into(),
                    "dry_run = true\n[[limit]]\nname = \"alpha.exe\"\ncpu_cores = 2.0\nmemory_gb = 8.0\n".into())));
            }
            h.set_size(egui::vec2(820.0, 500.0));
            h.run_steps(3);
            let row = h.get_all_by_label("Remove").next().unwrap().rect();
            h.event(egui::Event::PointerMoved(egui::pos2(400.0, row.center().y)));
            h.event(egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(-10_000.0, 0.0),
                modifiers: egui::Modifiers::NONE,
                phase: egui::TouchPhase::Move,
                source: egui::MouseWheelSource::Unknown,
            });
            h.run_steps(20);
            let remove = h.get_all_by_label("Remove").next().unwrap().rect();
            assert!(
                remove.min.x >= 0.0 && remove.max.x <= 820.0,
                "{tab:?}: {remove:?}"
            );
        }
    }

    #[test]
    fn workspace_settings_apply_profiles_and_open_the_existing_column_editor() {
        let (mut h, rx) = overview_app(data());
        h.state_mut().state.autostart = Some(false);
        h.state_mut().state.prefer_administrator = Some(false);
        nav_to(&mut h, "Settings");
        h.run();
        h.get_by_label("Process workspace").click();
        h.run();
        h.get_by_label("Compact").click();
        h.run();
        h.get_by_label("Alternating row backgrounds").click();
        h.run();
        h.get_by_label("Hold live row order during inspection")
            .click();
        h.run();
        h.get_by_label("CPU profile").click();
        h.run();
        assert_eq!(
            h.state().state.display.band,
            crate::preferences::Band::Compact
        );
        assert!(h.state().state.processes.stripes);
        assert!(!h.state().state.processes.hold_sorting);
        assert_eq!(h.state().state.processes.sort, crate::processes::Col::Cpu);
        h.get_by_label("Open process column editor").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("Open process column editor").click();
        h.run_steps(4);
        assert_eq!(h.state().state.tab, Tab::Processes);
        assert!(h.query_by_label("Find a column").is_some());
        assert!(!rx.try_iter().any(|cmd| matches!(
            cmd,
            UiCommand::SaveConfig { .. } | UiCommand::Control { .. }
        )));
    }

    #[test]
    fn table_separator_choices_survive_saved_window_memory() {
        use egui::accesskit::Toggled;
        use egui_kittest::kittest::NodeT;
        let mut storage = MemStorage::default();
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .build_ui(crate::theme::TableLines::controls);
        h.run_steps(2);
        h.get_by_label("Row separators").click();
        h.run_steps(2);
        h.get_by_label("Column separators").click();
        h.run_steps(2);
        h.ctx
            .memory(|memory| eframe::set_value(&mut storage, "egui", memory));
        let saved: egui::Memory = eframe::get_value(&storage, "egui").unwrap();
        drop(h);
        let mut restored = Harness::builder()
            .allow_missing_glyphs()
            .with_context_setup(move |ctx| ctx.memory_mut(|memory| *memory = saved))
            .build_ui(crate::theme::TableLines::controls);
        restored.run_steps(2);
        // Both were off by default; the choice to turn them on is kept.
        for label in ["Row separators", "Column separators"] {
            assert_eq!(
                restored.get_by_label(label).accesskit_node().toggled(),
                Some(Toggled::True)
            );
        }
    }

    #[test]
    fn preferences_survive_a_restart() {
        use crate::processes::{Col, ViewMode};
        use eframe::Storage as _;
        let mut storage = MemStorage::default();
        assert_eq!(UiState::restored(None).tab, Tab::Overview);
        assert_eq!(UiState::restored(Some(&storage)).tab, Tab::Overview);

        let mut state = UiState {
            tab: Tab::Performance,
            language: crate::i18n::Language::French,
            nav_collapsed: Some(true),
            // Turned off from the tray menu.
            notifications: false,
            ..UiState::default()
        };
        state.processes.mode = ViewMode::Apps;
        state.processes.sort = Col::Memory;
        state.processes.descending = false;
        state.processes.visible.insert(Col::CommandLine);
        state.processes.column_order.swap(2, 3);
        state.processes.heat = false;
        state.processes.stripes = true;
        state.processes.descriptive_names = false;
        state.processes.hold_sorting = false;
        state.display = crate::preferences::Display {
            density: crate::preferences::Density::Compact,
            scale: 125,
            reduced_motion: true,
            band: crate::preferences::Band::Full,
        };
        state.charts.set_range(60);
        state.charts.options = crate::charts::Options {
            grid: false,
            fill: false,
            events: false,
            link_hover: false,
            kernel_time: false,
        };
        eframe::set_value(&mut storage, PREFS_KEY, &state.prefs());

        let restored = UiState::restored(Some(&storage));
        assert_eq!(restored.prefs(), state.prefs());
        assert!(!restored.notifications);
        assert!(
            restored.processes.search.is_empty(),
            "only preferences return"
        );

        // Settings from another version fall back to the defaults.
        storage.set_string(PREFS_KEY, "(tab: Gone)".into());
        assert_eq!(UiState::restored(Some(&storage)).prefs(), Prefs::default());
        // Missing fields keep their defaults.
        storage.set_string(PREFS_KEY, "(tab: About)".into());
        let partial = UiState::restored(Some(&storage)).prefs();
        assert_eq!(partial.tab, Tab::About);
        assert_eq!(partial.process_sort, Prefs::default().process_sort);
        assert!(partial.process_descriptions);
        assert!(partial.notifications, "on unless turned off");
    }

    #[test]
    fn uptime_formats_days_and_hours() {
        assert_eq!(uptime(None), "n/a");
        let start = SystemTime::now() - Duration::from_secs(2 * 86_400 + 3 * 3600 + 4 * 60);
        assert!(uptime(Some(start)).starts_with("2d 03h 04m"));
        let start = SystemTime::now() - Duration::from_secs(3661);
        assert!(uptime(Some(start)).starts_with("1h 01m 0"));
        let _tr = crate::i18n::scope(crate::i18n::Language::Turkish);
        let start = SystemTime::now() - Duration::from_secs(2 * 86_400 + 3 * 3600 + 4 * 60);
        assert_eq!(uptime(Some(start)), "2 gün 3 sa");
    }

    #[test]
    fn overview_cards_are_arranged_by_keyboard_and_kept_after_a_restart() {
        use crate::overview_layout::Card;
        use egui::accesskit::Role;
        let (mut h, _rx) = overview_app(data());
        let open = h.get_by_label("Customize Overview…");
        open.scroll_to_me();
        h.run_steps(2);
        h.get_by_label("Customize Overview…").click();
        h.run_steps(3);
        // Hide Memory, move Network before Disk & I/O by keyboard and the
        // recent actions before the busiest apps by mouse.
        h.get_by_role_and_label(Role::CheckBox, "Memory").click();
        h.run_steps(2);
        h.get_by_label("Move Network up").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(2);
        h.get_by_label("Move Recent automatic actions up").click();
        h.run_steps(2);
        // Nothing changes before Apply.
        assert_eq!(
            h.state().state.overview_layout,
            crate::overview_layout::Layout::default()
        );
        h.get_by_label("Apply").click();
        h.run_steps(5);
        let layout = h.state().state.overview_layout.clone();
        assert!(h.state().state.overview_editor.is_none());
        assert_eq!(layout.hidden, [Card::Memory]);
        assert_eq!(
            layout.resources(),
            [Card::Cpu, Card::Gpu, Card::Network, Card::Disk]
        );
        assert_eq!(
            layout.sections(),
            [
                Card::Containers,
                Card::Protection,
                Card::Recent,
                Card::Busiest,
                Card::Hardware
            ]
        );
        // The Overview follows it.
        assert!(h.query_by_label_contains("Memory:").is_none());
        let network = h.get_by_label_contains("Network:").rect();
        let disk = h.get_by_label_contains("Disk & I/O:").rect();
        assert!(network.max.x <= disk.min.x, "{network:?} {disk:?}");
        let recent = h.get_by_label("Recent automatic actions").rect();
        let busiest = h.get_by_label("Busiest apps right now").rect();
        assert!(recent.max.x <= busiest.min.x, "{recent:?} {busiest:?}");
        // A moved card still opens its own graph from the keyboard.
        h.get_by_label_contains("Network:").focus();
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        h.run_steps(10);
        assert_eq!(h.state().state.tab, Tab::Performance);
        assert_eq!(
            h.state().state.performance.page,
            crate::performance_view::Page::Network
        );
        // And the layout is remembered.
        let mut storage = MemStorage::default();
        eframe::set_value(&mut storage, PREFS_KEY, &h.state().state.prefs());
        assert_eq!(UiState::restored(Some(&storage)).overview_layout, layout);
    }

    #[test]
    fn a_fully_hidden_overview_offers_the_default_back() {
        use crate::overview_layout::{Card, Layout, RESOURCES, SECTIONS};
        let (mut h, _rx) = overview_app(data());
        h.state_mut().state.overview_layout = Layout {
            hidden: RESOURCES.iter().chain(&SECTIONS).copied().collect(),
            ..Layout::default()
        };
        h.run_steps(3);
        assert!(h.query_by_label("Every Overview card is hidden.").is_some());
        assert!(h.query_by_label_contains("CPU:").is_none());
        // Cancel keeps the hidden layout; Restore default layout then Apply
        // shows every card again.
        for (button, hidden) in [("Cancel", true), ("Apply", false)] {
            h.get_by_label("Customize Overview…").click();
            h.run_steps(3);
            h.get_by_label("Restore default layout").click();
            h.run_steps(2);
            h.get_by_label(button).click();
            h.run_steps(5);
            assert_eq!(
                h.state().state.overview_layout.shows(Card::Cpu),
                !hidden,
                "{button}"
            );
        }
        assert_eq!(h.state().state.overview_layout, Layout::default());
        assert!(h.query_by_label("Every Overview card is hidden.").is_none());
        assert!(h.query_by_label_contains("CPU:").is_some());
    }

    #[test]
    fn the_overview_editor_scrolls_on_a_short_window_and_keeps_its_buttons() {
        use crate::overview_layout::Card;
        let (backend, _rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 500.0])
            .build_eframe(|_| App {
                backend,
                state: UiState::default(),
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        h.state_mut().state.overview_editor = Some(crate::overview_layout::Editor::new(
            &crate::overview_layout::Layout::default(),
        ));
        h.run_steps(3);
        for label in [
            "Customize Overview",
            "Apply",
            "Cancel",
            "Restore default layout",
        ] {
            let rect = h.get_by_label(label).rect();
            assert!(
                rect.min.y >= 0.0 && rect.max.y <= 500.0,
                "{label} in view: {rect:?}"
            );
        }
        let last = h.get_by_label("Move Hardware details up");
        last.scroll_to_me();
        h.run_steps(3);
        h.get_by_label("Move Hardware details up").click();
        h.run_steps(2);
        h.get_by_label("Apply").click();
        h.run_steps(3);
        assert_eq!(
            h.state().state.overview_layout.sections(),
            [
                Card::Containers,
                Card::Protection,
                Card::Busiest,
                Card::Hardware,
                Card::Recent
            ]
        );
    }

    #[test]
    fn container_alert_settings_reach_the_docker_reader_from_any_page() {
        // Offline: no sampler and no Docker reader run on this PC.
        let (backend, _rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    ..UiState::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        assert!(!h.state().backend.data().container_alerts.settings.enabled);
        h.state_mut().state.container_alerts.enabled = true;
        h.state_mut().state.container_alerts.cpu = 42.0;
        h.run_steps(2);
        let settings = h.state().backend.data().container_alerts.settings;
        assert!(settings.enabled);
        assert_eq!(settings.cpu, 42.0);
    }

    #[test]
    fn container_alert_settings_are_kept_and_start_off() {
        use eframe::Storage as _;
        let mut storage = MemStorage::default();
        let state = UiState {
            container_alerts: crate::container_alerts::Settings {
                enabled: true,
                cpu: 55.0,
                memory: 70.0,
                seconds: 120,
            },
            ..UiState::default()
        };
        eframe::set_value(&mut storage, PREFS_KEY, &state.prefs());
        assert_eq!(
            UiState::restored(Some(&storage)).container_alerts,
            state.container_alerts
        );
        // Saved before container alerts existed: off.
        storage.set_string(PREFS_KEY, "(tab: About)".into());
        assert!(!UiState::restored(Some(&storage)).container_alerts.enabled);
    }

    #[test]
    fn temperature_alert_settings_are_kept_start_off_and_reach_the_reader() {
        use eframe::Storage as _;
        let mut storage = MemStorage::default();
        let chosen = crate::temperature_alerts::Settings {
            enabled: true,
            cpu: 80.0,
            gpu: 75.0,
            ssd: 65.0,
            hdd: 50.0,
            seconds: 120,
        };
        let state = UiState {
            temperature_alerts: chosen,
            ..UiState::default()
        };
        eframe::set_value(&mut storage, PREFS_KEY, &state.prefs());
        let restored = UiState::restored(Some(&storage));
        assert_eq!(restored.temperature_alerts, chosen);
        let (mut h, _) = overview_app(data());
        h.state_mut().state.temperature_alerts = chosen;
        h.run_steps(2);
        let settings = h.state().backend.data().temperature_alerts.settings;
        assert_eq!(settings, chosen);
        // Saved before temperature alerts existed: off.
        storage.set_string(PREFS_KEY, "(tab: About)".into());
        assert!(!UiState::restored(Some(&storage)).temperature_alerts.enabled);
    }

    #[test]
    fn future_overview_cards_do_not_discard_other_window_preferences() {
        use crate::overview_layout::{Card, Layout};
        use eframe::Storage as _;
        let mut storage = MemStorage::default();
        storage.set_string(
            PREFS_KEY,
            "(tab: About, language: German, overview: (order: [Network, FutureCard, Cpu, Cpu], hidden: [FutureCard, Gpu]))"
                .into(),
        );
        let restored = UiState::restored(Some(&storage));
        assert_eq!(restored.tab, Tab::About);
        assert_eq!(restored.language, crate::i18n::Language::German);
        let layout = &restored.overview_layout;
        assert_eq!(
            layout.resources(),
            [Card::Network, Card::Cpu, Card::Memory, Card::Disk]
        );
        assert_eq!(layout.hidden, [Card::Gpu]);
        // Preferences saved before the Overview could be arranged.
        storage.set_string(PREFS_KEY, "(tab: About)".into());
        assert_eq!(
            UiState::restored(Some(&storage)).overview_layout,
            Layout::default()
        );
    }

    #[test]
    fn future_process_columns_do_not_discard_other_window_preferences() {
        use eframe::Storage as _;
        let mut storage = MemStorage::default();
        storage.set_string(
            PREFS_KEY,
            "(tab: About, language: German, process_columns: [Name, FutureColumn, Cpu])".into(),
        );
        let restored = UiState::restored(Some(&storage));
        assert_eq!(restored.tab, Tab::About);
        assert_eq!(restored.language, crate::i18n::Language::German);
        assert!(
            restored
                .processes
                .visible
                .contains(&crate::processes::Col::Cpu)
        );
    }

    #[test]
    fn saved_column_order_normalizes_future_ids_duplicates_and_missing_columns() {
        use crate::processes::Col;
        use eframe::Storage as _;
        let mut storage = MemStorage::default();
        storage.set_string(PREFS_KEY, "(tab: About, process_sort: FutureColumn, process_columns: [FutureColumn, Cpu], process_column_order: [FutureColumn, Cpu, Cpu, Name])".into());
        let restored = UiState::restored(Some(&storage));
        assert_eq!(restored.tab, Tab::About);
        assert_eq!(restored.processes.sort, Col::Name);
        assert_eq!(
            &restored.processes.column_order[..2],
            &[Col::Name, Col::Cpu]
        );
        assert_eq!(
            restored.processes.column_order.len(),
            crate::processes::COLUMNS.len()
        );
        assert!(restored.processes.visible.contains(&Col::Name));
        assert!(!restored.processes.visible.contains(&Col::Unknown));
        let saved = restored.prefs();
        eframe::set_value(&mut storage, PREFS_KEY, &saved);
        assert_eq!(UiState::restored(Some(&storage)).prefs(), saved);
    }

    /// Clicks the navigation entry ending with `label` (entries carry an icon).
    fn nav_to(h: &mut Harness<'_, App>, label: &str) {
        use egui_kittest::kittest::NodeT;
        h.get_all_by_role(egui::accesskit::Role::Button)
            .find(|n| {
                n.accesskit_node()
                    .label()
                    .is_some_and(|l| l.ends_with(label))
            })
            .unwrap_or_else(|| panic!("no navigation entry {label}"))
            .click();
    }

    fn describe_command(c: UiCommand) -> String {
        match c {
            UiCommand::Control { target, command } => format!("control {} {command:?}", target.pid),
            UiCommand::Inspect(t) => format!("inspect {}", t.pid),
            UiCommand::WaitChain(t) => format!("wait chain {}", t.pid),
            UiCommand::WhyAlive(t) => format!("why alive {}", t.pid),
            UiCommand::Modules(t) => format!("modules {}", t.pid),
            UiCommand::Security(t) => format!("security {:?}", t.as_ref().map(|t| t.pid)),
            UiCommand::Environment(t) => format!("environment {:?}", t.as_ref().map(|t| t.pid)),
            UiCommand::Handles(t) => format!("handles {:?}", t.as_ref().map(|t| t.pid)),
            UiCommand::Windows(t) => format!("windows {:?}", t.as_ref().map(|t| t.pid)),
            UiCommand::SwitchToWindow(t, handle) => {
                format!("switch to window {handle:#x} of {}", t.pid)
            }
            UiCommand::MemoryMap(t) => format!("memory map {:?}", t.as_ref().map(|t| t.pid)),
            UiCommand::Find(q) => format!("find {q:?}"),
            UiCommand::Threads(t) => format!("threads {:?}", t.as_ref().map(|t| t.pid)),
            UiCommand::CloseConnection { local, remote } => format!("close {local} {remote}"),
            UiCommand::Firewall { path, block } => format!("firewall {path} {block}"),
            UiCommand::Load(panel) => format!("load {panel:?}"),
            UiCommand::LoadHistory { hours } => format!("history {hours}"),
            UiCommand::SetStartup { entry, enabled } => {
                format!("startup {} {enabled}", entry.name)
            }
            UiCommand::LoadSeries { app, hours } => format!("series {app} {hours}"),
            UiCommand::LoadDeviceHistory { device, hours } => {
                format!("device history {device} {hours}")
            }
            UiCommand::Service { name, op } => format!("service {name} {op:?}"),
            UiCommand::SaveConfig { toml, .. } => format!("save config {}", toml.len()),
            UiCommand::SaveTelegram { config, .. } => format!("save telegram {}", config.enabled),
            UiCommand::TestTelegram { .. } => "test telegram".into(),
            UiCommand::SetCooling { channel, .. } => format!("cooling {channel}"),
            UiCommand::SetFrequency(request) => {
                format!("frequency {} {}", request.class, request.mhz)
            }
            UiCommand::RestoreFrequency => "restore frequency".into(),
            UiCommand::CreateDump(t) => format!("dump {}", t.pid),
            UiCommand::WatchExit(t) => format!("watch exit {}", t.pid),
            UiCommand::Session { id, op } => format!("session {id} {op:?}"),
            UiCommand::SendMessage { id, title, text } => format!("message {id} {title}: {text}"),
            UiCommand::RestartExplorer => "restart explorer".into(),
            UiCommand::OpenWindowsTaskManager => "open windows task manager".into(),
            UiCommand::OpenLocation(t) => format!("open {}", t.pid),
            UiCommand::Run { line, elevated } => format!("run {line} {elevated}"),
            UiCommand::RestartElevated => "restart elevated".into(),
            UiCommand::Notify(level, text) => format!("notify {level:?} {text}"),
            UiCommand::ConfigureGuiStartup(change) => format!("gui startup {change:?}"),
            UiCommand::TaskManager(enabled) => format!("task manager {enabled:?}"),
            UiCommand::CloseAlert(_, quiet) => format!("close alert {}", quiet.as_secs()),
            UiCommand::HoldAlert(_) => "hold alert".into(),
            UiCommand::CheckUpdate => "check update".into(),
            UiCommand::InstallUpdate(r) => format!("install update {}", r.tag),
        }
    }

    const KILL_CONFIG: &str = "dry_run = false\n\
        [[kill]]\nname = \"alpha.exe\"\ncmdline = \"vitest\"\ncpu_above = 50.0\nfor_secs = 60\n\
        [[kill]]\nname = \"beta.exe\"\ncmdline = \"never\"\n";

    #[test]
    fn the_welcome_guide_continues_to_the_overview() {
        // Opened again from Settings, as its button there does.
        let (mut h, _rx) = kill_app(Tab::Settings);
        h.state_mut().state.experience.guide = true;
        h.run_steps(2);
        h.get_by_label("Continue to overview").click();
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Overview);
        assert!(!h.state().state.experience.guide);
    }

    #[test]
    fn disk_activity_is_asked_for_only_where_it_is_shown() {
        let (mut h, rx) = kill_app(Tab::Disks);
        let asked = |h: &mut Harness<'_, App>| {
            // Past the two-second refresh, so a new request would be due.
            h.state_mut().state.last_load.clear();
            h.run_steps(2);
            // All of them: an earlier frame may have sent it twice.
            let sent: Vec<String> = rx.try_iter().map(describe_command).collect();
            sent.iter().any(|c| c == "load DiskActivity")
        };
        assert!(asked(&mut h), "the drives overview shows it");
        h.state_mut().state.disks_locks = true;
        assert!(!asked(&mut h), "File owners does not");
        h.state_mut().state.disks_locks = false;
        h.state_mut().state.disks.start(
            &egui::Context::default(),
            std::path::Path::new(
                r"Z:
o-such-folder",
            ),
        );
        assert!(h.state().state.disks.analysis_open());
        assert!(!asked(&mut h), "an analysis does not");
    }

    fn kill_app(tab: Tab) -> (Harness<'static, App>, std::sync::mpsc::Receiver<UiCommand>) {
        let mut d = data();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        d.config = Some(Ok(("config.toml".into(), KILL_CONFIG.into())));
        d.kill_list = wtm_policy::Config::from_toml(KILL_CONFIG).unwrap().kill;
        let snap = d.snapshot.clone().unwrap();
        for p in &snap.processes {
            let line = match p.pid {
                100 => "node node_modules/vitest/vitest.mjs run",
                _ => "something else",
            };
            d.command_lines.insert((p.pid, p.create_time), line.into());
        }
        let (backend, rx) = Backend::offline(d);
        let h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(move |_| App {
                backend,
                state: UiState {
                    tab,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        (h, rx)
    }

    #[test]
    fn users_are_signed_off_and_services_restarted_after_asking() {
        use egui_kittest::kittest::NodeT;
        let (mut h, rx) = kill_app(Tab::Users);
        h.state().backend.data().sessions = Some(Ok(vec![wtm_core::Session {
            id: 3,
            station: "RDP-Tcp#1".into(),
            user: "guest".into(),
            domain: "DESK".into(),
            state: wtm_core::SessionState::Active,
        }]));
        let sent = |h: &mut Harness<'_, App>| {
            h.run_steps(2);
            rx.try_iter().map(describe_command).collect::<Vec<_>>()
        };
        sent(&mut h);
        h.get_by_label("Sign off").click();
        h.run_steps(2);
        assert!(
            sent(&mut h).iter().all(|c| !c.starts_with("session")),
            "asks first"
        );
        assert!(h.query_by_label_contains("unsaved work is lost").is_some());
        h.get_all_by_label("Sign off").last().unwrap().click();
        assert!(sent(&mut h).contains(&"session 3 SignOff".to_owned()));

        h.get_by_label("Disconnect").click();
        h.run_steps(2);
        h.get_by_label("Cancel").click();
        assert!(sent(&mut h).iter().all(|c| !c.starts_with("session")));
        assert!(h.state().state.confirm_session.is_none());

        // Task Manager's Send message: written first, sent without waiting.
        h.get_by_label("RDP-Tcp#1").click_secondary();
        h.run_steps(2);
        h.get_by_label("Send message…").click();
        h.run_steps(2);
        assert!(h.state().state.compose_message.is_some());
        assert!(h.query_by_label_contains("To DESK").is_some());
        assert!(
            h.get_by_label("Send now").accesskit_node().is_disabled(),
            "no text yet"
        );
        h.state_mut().state.compose_message.as_mut().unwrap().3 = "Back in 5".into();
        h.run_steps(2);
        h.get_by_label("Send now").click();
        let commands = sent(&mut h);
        assert!(
            commands
                .iter()
                .any(|c| c.starts_with("message 3 ") && c.ends_with(": Back in 5")),
            "{commands:?}"
        );
        assert!(h.state().state.compose_message.is_none());
    }

    #[test]
    fn panic_button_ends_the_kill_list_after_one_confirmation() {
        let (mut h, rx) = kill_app(Tab::Processes);
        let sent = |h: &mut Harness<'_, App>| {
            h.run_steps(2);
            rx.try_iter().map(describe_command).collect::<Vec<_>>()
        };
        sent(&mut h);
        h.get_by_label("🚨 Panic").click();
        h.run_steps(2);
        // alpha.exe runs vitest and alpha-child.exe was started by it.
        assert!(h.query_by_label("  └ alpha-child.exe").is_some());
        h.get_by_label("End 2 processes now").click();
        let s = sent(&mut h);
        assert_eq!(s, ["control 100 Kill", "control 101 Kill"]);
        assert!(!h.state().state.panic);

        // The shortcut opens it too; Cancel ends nothing.
        h.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::K,
        );
        h.run_steps(2);
        assert!(h.state().state.panic);
        h.get_by_label("Cancel").click();
        assert!(sent(&mut h).iter().all(|c| !c.contains("Kill")));
        assert!(!h.state().state.panic);

        // Nothing running: it says so.
        h.state().backend.data().command_lines.clear();
        h.state_mut().state.panic = true;
        h.run_steps(2);
        assert!(
            h.query_by_label("Nothing on the kill list is running right now.")
                .is_some()
        );
        h.get_by_label("Close").click();
        h.run_steps(2);
        assert!(!h.state().state.panic);
    }

    #[test]
    fn kill_list_tab_lists_adds_edits_and_removes_entries() {
        let (mut h, rx) = kill_app(Tab::KillList);
        let saved = |h: &mut Harness<'_, App>| {
            h.run_steps(2);
            rx.try_iter().find_map(|c| match c {
                UiCommand::SaveConfig { toml: t, .. } => {
                    Some(wtm_policy::Config::from_toml(&t).unwrap())
                }
                _ => None,
            })
        };
        h.run_steps(2);
        assert!(h.query_by_label("alpha.exe running \"vitest\"").is_some());
        assert!(
            h.query_by_label("automatically after 60 s at 50% CPU or more")
                .is_some()
        );
        assert!(h.query_by_label("only with the panic button").is_some());
        h.get_by_label("🚨 Panic: end 2 processes now").click();
        h.run_steps(2);
        assert!(h.state().state.panic);
        h.get_by_label("Cancel").click();
        h.run_steps(2);

        // A new entry; the preview shows what it matches.
        let inputs =
            |h: &Harness<'_, App>| h.get_all_by_role(egui::accesskit::Role::TextInput).count();
        assert_eq!(inputs(&h), 2);
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap()
            .click();
        h.run_steps(1);
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap()
            .type_text("beta.exe");
        h.run_steps(2);
        assert!(
            h.query_by_label("Matches 1 running now: beta.exe (200)")
                .is_some()
        );
        h.get_by_label("only while the PC is above").click();
        h.get_by_label("Also end the processes it started").click();
        h.run_steps(1);
        h.get_by_label("Add entry").click();
        let c = saved(&mut h).expect("saved");
        assert_eq!(c.kill.len(), 3);
        let added = &c.kill[2];
        assert_eq!(added.name, "beta.exe");
        assert_eq!(added.cpu_above, Some(50.0));
        assert_eq!(added.system_cpu_above, Some(85.0));
        assert!(!added.tree && added.cmdline.is_none());

        // Edit the first entry in place.
        h.get_all_by_label("Edit").next().unwrap().click();
        h.run_steps(2);
        assert!(h.query_by_label("Change entry").is_some());
        h.get_by_label("End it automatically at").click();
        h.run_steps(1);
        h.get_by_label("Save entry").click();
        let c = saved(&mut h).expect("saved");
        assert_eq!(c.kill.len(), 2);
        assert_eq!(c.kill[0].name, "alpha.exe");
        assert_eq!(c.kill[0].cpu_above, None, "now panic button only");

        // Cancel an edit, then remove the second entry.
        h.get_all_by_label("Edit").nth(1).unwrap().click();
        h.run_steps(2);
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(h.query_by_label("Add to the kill list").is_some());
        h.get_all_by_label("Remove").nth(1).unwrap().click();
        let c = saved(&mut h).expect("saved");
        assert_eq!(c.kill.len(), 1);
        assert_eq!(c.kill[0].name, "alpha.exe");

        // Invalid input is explained, not saved.
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .nth(1)
            .unwrap()
            .click();
        h.run_steps(1);
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .nth(1)
            .unwrap()
            .type_text("vitest");
        h.run_steps(1);
        h.get_by_label("Add entry").click();
        h.run_steps(2);
        assert!(h.query_by_label("name must not be empty").is_some());
    }

    #[test]
    fn add_to_kill_list_from_a_process_and_states_without_a_config() {
        let (mut h, _rx) = kill_app(Tab::Processes);
        h.run_steps(2);
        h.get_by_label("beta.exe").click_secondary();
        h.run_steps(2);
        h.get_by_label("Add to kill list…").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("Add to kill list…").click();
        h.run_steps(3);
        assert_eq!(h.state().state.tab, Tab::KillList);
        assert!(
            h.query_by_label("Matches 1 running now: beta.exe (200)")
                .is_some()
        );

        // Read-only, loading and broken configuration.
        h.state().backend.data().mode = Mode::Service {
            admin: false,
            verified: true,
        };
        h.run_steps(2);
        assert!(
            h.query_by_label("Run RustWTM as administrator to change the kill list.")
                .is_some()
        );
        h.state().backend.data().config = Some(Err("no service".into()));
        h.run_steps(2);
        assert!(h.query_by_label("no service").is_some());
        h.get_by_label("Retry").click();
        h.run_steps(2);
        h.state().backend.data().config = None;
        h.state().backend.data().kill_list.clear();
        h.run_steps(2);
        assert!(
            h.query_by_label("🚨 Panic").is_none(),
            "no kill list, no button"
        );
    }

    #[test]
    fn without_the_service_calming_spares_the_window_in_front() {
        let mut d = data();
        d.mode = Mode::Local;
        // No service status to name the app in front; the window's PID does.
        d.status = None;
        d.foreground_pid = Some(100);
        d.alert_watch.active = Some(crate::alert::Alert {
            cpu: 97.0,
            started: Instant::now(),
        });
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        rx.try_iter().for_each(drop);
        h.get_by_label("⚡ Calm them all down").click();
        h.run_steps(2);
        let sent: Vec<_> = rx.try_iter().map(describe_command).collect();
        assert_eq!(
            sent,
            [
                "control 101 EcoQos(On)",
                "control 101 Priority(BelowNormal)"
            ]
        );
    }

    #[test]
    fn cpu_alert_offers_quick_fixes_and_closes() {
        let mut d = data();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        d.config = Some(Ok(("config.toml".into(), "dry_run = true\n".into())));
        d.alert_watch.active = Some(crate::alert::Alert {
            cpu: 97.0,
            started: Instant::now(),
        });
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        let sent = |h: &mut Harness<'_, App>| {
            h.run_steps(2);
            rx.try_iter().map(describe_command).collect::<Vec<_>>()
        };
        sent(&mut h);
        assert!(
            h.query_by_label("⚠ Your PC is overloaded: CPU 97%")
                .is_some()
        );
        // alpha.exe is in the foreground (see `data`), so only its child is
        // calmed; System is protected and beta.exe is idle.
        h.get_by_label("⚡ Calm them all down").click();
        assert_eq!(
            sent(&mut h),
            [
                "control 101 EcoQos(On)",
                "control 101 Priority(BelowNormal)"
            ]
        );
        h.get_all_by_label("Efficiency mode")
            .next()
            .unwrap()
            .click();
        assert_eq!(
            sent(&mut h),
            [
                "control 100 EcoQos(On)",
                "control 100 Priority(BelowNormal)"
            ]
        );
        h.get_all_by_label("Limit to 1 core")
            .next()
            .unwrap()
            .click();
        let s = sent(&mut h);
        assert_eq!(s.len(), 1);
        assert!(
            s[0].starts_with("control 100 Limit(Limits { cpu_percent: Some(12.5)"),
            "{s:?}"
        );
        h.get_all_by_label("Pause").next().unwrap().click();
        assert_eq!(sent(&mut h), ["control 100 Suspend"]);

        // Automatic protection can be switched on right here.
        h.get_by_label("Turn it on").click();
        let s = sent(&mut h);
        assert!(s.iter().any(|c| c.starts_with("save config")), "{s:?}");
        // Not from an invalid file: the button says why instead of doing
        // nothing.
        let valid = h.state().backend.data().config.clone();
        h.state().backend.data().config =
            Some(Ok(("config.toml".into(), "dry_run = maybe".into())));
        h.run_steps(2);
        {
            use egui_kittest::kittest::NodeT;
            assert!(h.get_by_label("Turn it on").accesskit_node().is_disabled());
        }
        h.state().backend.data().config = valid;
        h.run_steps(2);

        h.get_by_label("Snooze for 1 hour").click();
        assert_eq!(sent(&mut h), ["close alert 3600"]);
        h.get_by_label("Turn off these alerts").click();
        assert_eq!(sent(&mut h), ["close alert 300"]);
        assert!(!h.state().state.alerts.enabled);

        // End asks first.
        h.get_all_by_label("End").next().unwrap().click();
        h.run_steps(2);
        assert!(h.state().state.confirm_many.is_some());

        // Once closed by the backend, the dialog is gone.
        h.state().backend.data().alert_watch.active = None;
        h.state_mut().state.confirm_many = None;
        h.run_steps(2);
        assert!(h.query_by_label("Snooze for 1 hour").is_none());
    }

    #[test]
    fn update_bar_offers_the_new_version() {
        use crate::backend::UpdateState;
        let release = |tag: &str, msi: bool| wtm_core::update::Release {
            version: (99, 1, 0),
            tag: tag.into(),
            page: "https://example.invalid/r".into(),
            msi: msi.then(|| ("https://x/a.msi".into(), "https://x/a.sha256".into())),
        };
        let mut d = data();
        d.update = UpdateState::Available(release("v99.1.0", true));
        d.installable = true;
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState::default(),
                tray: None,
                frames: Default::default(),
            });
        let sent = |h: &mut Harness<'_, App>| {
            h.run_steps(2);
            rx.try_iter().map(describe_command).collect::<Vec<_>>()
        };
        let s = sent(&mut h);
        assert!(
            s.contains(&"check update".to_owned()),
            "checked at start: {s:?}"
        );
        assert!(
            h.query_by_label_contains("RustWTM 99.1.0 is available (you have")
                .is_some()
        );
        h.get_by_label("Update now").click();
        assert_eq!(sent(&mut h), ["install update v99.1.0"]);
        assert!(h.state().state.update_started);

        // Installing shows progress, a failure says why.
        h.state().backend.data().update = UpdateState::Installing(release("v99.1.0", true));
        h.run_steps(2);
        assert!(
            h.query_by_label_contains("Downloading and verifying RustWTM 99.1.0")
                .is_some()
        );
        h.state().backend.data().update = UpdateState::Failed("checksum mismatch".into());
        h.run_steps(2);
        assert!(
            h.query_by_label("The update failed: checksum mismatch")
                .is_some()
        );
        h.get_by_label("Dismiss").click();
        h.run_steps(2);
        assert!(h.query_by_label_contains("The update failed").is_none());

        // Not installed with the installer: a download link instead.
        h.state().backend.data().installable = false;
        h.state().backend.data().update = UpdateState::Available(release("v99.1.0", true));
        h.run_steps(2);
        assert!(h.query_by_label("Update now").is_none());
        assert!(h.query_by_label("Download").is_some());
        // Skip remembers the version; Later hides it for this run.
        h.get_by_label("Skip this version").click();
        h.run_steps(2);
        assert_eq!(h.state().state.skip_version.as_deref(), Some("v99.1.0"));
        assert!(h.query_by_label_contains("is available").is_none());
        h.state().backend.data().update = UpdateState::Available(release("v99.2.0", false));
        h.run_steps(2);
        assert!(h.query_by_label_contains("is available").is_some());
        h.get_by_label("Later").click();
        h.run_steps(2);
        assert!(h.query_by_label_contains("is available").is_none());

        // About does not point at a bar that is not there, and brings it
        // back on request.
        h.state_mut().state.tab = Tab::About;
        h.run_steps(2);
        assert!(
            h.query_by_label_contains("see the bar at the top")
                .is_none()
        );
        assert!(h.query_by_label("Version 99.1.0 is available.").is_some());
        h.get_by_label("Show the update").click();
        h.run_steps(2);
        assert!(!h.state().state.update_later);
        assert!(
            h.query_by_label_contains("is available (you have")
                .is_some()
        );

        // About checks on request.
        h.state_mut().state.tab = Tab::About;
        h.run_steps(2);
        sent(&mut h);
        h.get_by_label("Check for updates").click();
        assert_eq!(sent(&mut h), ["check update"]);
        h.state().backend.data().update = UpdateState::Checking;
        h.run_steps(2);
        assert!(h.query_by_label("Checking for updates…").is_some());
    }

    #[test]
    fn about_opens_the_support_bundle_and_closes_it() {
        let (backend, _rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::About,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        // Below the release notes.
        h.get_by_label("Export support bundle…").scroll_to_me();
        h.run_steps(20);
        h.get_by_label("Export support bundle…").click();
        h.run_steps(2);
        let text = h
            .state()
            .state
            .support_bundle
            .as_ref()
            .unwrap()
            .text()
            .to_owned();
        assert!(text.starts_with("RustWTM support bundle"), "{text}");
        assert!(text.contains("RustWTM diagnostic information"), "{text}");
        assert!(text.contains("Engine: "), "{text}");
        // Shown as it will be saved.
        assert!(
            h.query_by_label_contains("== Recent warnings and errors")
                .is_some()
        );
        h.get_by_label("Close").click();
        h.run_steps(2);
        assert!(h.state().state.support_bundle.is_none());
    }

    #[test]
    fn closing_the_window_hides_it_to_the_tray_setting() {
        let (backend, _rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Settings,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        assert!(h.query_by_label("This window").is_some());
        h.get_by_label("Pop up when the CPU stays above").click();
        h.get_by_label("Keep running in the tray when the window is closed")
            .click();
        h.run_steps(2);
        let st = &h.state().state;
        assert!(!st.alerts.enabled && !st.tray_on_close);
        assert!(
            !h.state().backend.data().alert_watch.settings.enabled,
            "the backend follows the setting"
        );
        assert!(st.autostart.is_some(), "read once from the registry");
    }

    #[test]
    fn settings_turn_the_icon_and_notifications_off_and_exit() {
        let (backend, _rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Settings,
                    autostart: Some(false),
                    prefer_administrator: Some(false),
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        h.get_by_label("Show the tray icon").click();
        h.get_by_label("Notifications").click();
        h.run_steps(2);
        let app = h.state();
        assert!(!app.state.tray_icon);
        assert_eq!(app.state.tray_applied, Some(false), "the icon is removed");
        assert!(
            !app.backend
                .notifications
                .load(std::sync::atomic::Ordering::Relaxed),
            "the tray menu and notifications follow the switch"
        );
        assert!(!crate::tray::exit_requested(&h.ctx));
        h.get_by_label("Exit").click();
        h.run_steps(1);
        assert!(crate::tray::exit_requested(&h.ctx));
    }

    #[test]
    fn run_new_task_and_restart_as_administrator() {
        let (backend, rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState::default(),
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        let sent = |h: &mut Harness<'_, App>| {
            h.run_steps(3);
            rx.try_iter().map(describe_command).collect::<Vec<_>>()
        };
        // The Overview loads the configuration first.
        sent(&mut h);

        h.get_by_label("Restart as administrator").click();
        assert_eq!(sent(&mut h), ["restart elevated"]);

        // Cancel closes the dialog without running anything.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Run new task")
            .click();
        h.run_steps(2);
        assert!(h.get_all_by_label("Run new task").count() >= 2);
        h.get_by_label("Cancel").click();
        assert!(sent(&mut h).is_empty());
        assert!(h.state().state.run_task.is_none());

        // Typing and Enter runs it; the checkbox asks for elevation.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Run new task")
            .click();
        h.run_steps(2);
        h.get_by_label("Create this task with administrator rights")
            .click();
        h.run_steps(2);
        h.get_by_role(egui::accesskit::Role::TextInput).click();
        h.run_steps(2);
        h.get_by_role(egui::accesskit::Role::TextInput)
            .type_text("  notepad a.txt ");
        h.run_steps(2);
        h.key_press(egui::Key::Enter);
        assert_eq!(sent(&mut h), ["run notepad a.txt true"]);
        assert!(h.state().state.run_task.is_none());

        // The Run button works too; elevated GUIs hide the restart button.
        h.state().backend.data().elevated = true;
        // Without the restart button the actions move right.
        h.run_steps(2);
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Run new task")
            .click();
        h.run_steps(2);
        h.get_by_role(egui::accesskit::Role::TextInput)
            .type_text("cmd");
        h.run_steps(2);
        h.get_by_label("Run").click();
        assert_eq!(sent(&mut h), ["run cmd false"]);
        assert!(h.query_by_label("Restart as administrator").is_none());
    }

    #[test]
    fn established_ipv4_connections_can_be_closed_from_the_network_tab() {
        let mut d = data();
        let established = wtm_core::Connection {
            protocol: wtm_core::Protocol::Tcp,
            local: "10.0.0.5:51000".parse().unwrap(),
            remote: Some("93.184.216.34:443".parse().unwrap()),
            state: Some(wtm_core::TcpState::Established),
            pid: 100,
        };
        assert!(views::closable(&established).is_some());
        let listening = wtm_core::Connection {
            remote: None,
            state: Some(wtm_core::TcpState::Listen),
            ..established.clone()
        };
        assert!(views::closable(&listening).is_none());
        let v6 = wtm_core::Connection {
            local: "[::1]:51000".parse().unwrap(),
            remote: Some("[::1]:443".parse().unwrap()),
            ..established.clone()
        };
        assert!(views::closable(&v6).is_none());

        d.connections = Some(Ok(vec![established, listening]));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Network,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        assert_eq!(
            h.get_all_by_label("Close").count(),
            1,
            "only the open IPv4 one"
        );
        h.get_by_label("Close").click();
        h.run_steps(2);
        let sent: Vec<String> = rx.try_iter().map(describe_command).collect();
        assert!(
            sent.contains(&"close 10.0.0.5:51000 93.184.216.34:443".to_owned()),
            "{sent:?}"
        );
    }

    #[test]
    fn threads_panel_lists_busiest_threads_first_and_can_be_hidden() {
        use crate::threads_view::{ThreadRow, ThreadsPanel};
        use egui_kittest::kittest::NodeT;
        let row = |tid: u32, cpu: f32, state: u32, wait: u32, start: Option<&str>| ThreadRow {
            tid,
            create_time: 1,
            cpu_percent: cpu,
            cpu_time: 12_345_000_000,
            context_switches: 1_500,
            switch_delta: 7,
            priority: 10,
            base_priority: 8,
            state,
            wait_reason: wait,
            start: start.map(str::to_owned),
        };
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        let mut panel = ThreadsPanel::new(alpha.clone());
        panel.read = true;
        panel.rows = vec![
            row(11, 0.0, 5, 15, Some("ntdll.dll+0x2a3c0")),
            row(12, 12.5, 2, 0, Some("alpha.exe+0x1f00")),
            row(13, 0.0, 5, 6, None),
        ];
        d.threads = Some(panel);
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha);
        h.run_steps(2);
        assert!(h.query_by_label("Threads (3)").is_some());
        for text in [
            "alpha.exe+0x1f00",
            "ntdll.dll+0x2a3c0",
            "12.50%",
            "Running",
            "Waiting",
            "10 (8)",
            "+7",
        ] {
            assert!(
                h.query_all_by_label_contains(text).next().is_some(),
                "{text}"
            );
        }
        // A waiting thread says what for on hover.
        h.get_all_by_label("Waiting").next().unwrap().hover();
        h.run();
        assert!(h.query_by_label_contains("Wait reason: Wr").is_some());
        // The busiest thread is listed first.
        let y = |l: &str| h.get_by_label(l).rect().min.y;
        assert!(y("12") < y("11"));
        // The panel is drawn for this process, so its button is off.
        // (The table's Threads column header is a button too.)
        assert!(
            h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Threads")
                .any(|n| n.accesskit_node().is_disabled())
        );
        h.get_by_label("Hide threads").click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "threads None")
        );
        // Without the panel, the button asks for this process's threads.
        h.state().backend.data().threads = None;
        h.run_steps(2);
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Threads")
            .find(|n| !n.rect().is_negative() && n.rect().min.x > 900.0)
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "threads Some(100)")
        );
    }

    #[test]
    fn inspector_lists_wider_than_the_panel_offer_their_hidden_columns() {
        use crate::threads_view::{ThreadRow, ThreadsPanel};
        let row = |tid: u32| ThreadRow {
            tid,
            create_time: 1,
            cpu_percent: 1.0,
            cpu_time: 12_345_000_000,
            context_switches: 1_500,
            switch_delta: 7,
            priority: 10,
            base_priority: 8,
            state: 5,
            wait_reason: 15,
            start: Some("ntdll.dll+0x2a3c0".into()),
        };
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        let mut panel = ThreadsPanel::new(alpha.clone());
        panel.read = true;
        panel.rows = (11..15).map(row).collect();
        d.threads = Some(panel);
        let (backend, _rx) = Backend::offline(d);
        // The narrowest window: the inspector at its narrowest beside the
        // table, and tall enough to show the threads.
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 1600.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha);
        h.run_steps(3);
        let inspector_left = h.get_by_label("Resize panel").rect().center().x;
        let more = h
            .get_all_by_label("More columns")
            .find(|n| n.rect().min.x > inspector_left)
            .expect("the threads list offers its hidden columns");
        let state = |h: &Harness<'_, App>| {
            h.get_all_by_label("Waiting")
                .map(|n| n.rect().min.x)
                .fold(f32::MAX, f32::min)
        };
        let before = state(&h);
        more.click();
        h.run_steps(3);
        assert!(state(&h) < before - 20.0, "{before} -> {}", state(&h));
        assert!(
            h.query_all_by_label("More columns")
                .all(|n| n.rect().min.x <= inspector_left),
            "scrolled to its last column"
        );
    }

    /// How many lists in the inspector, right of its resize handle, offer
    /// columns they hide.
    fn inspector_more_columns(h: &Harness<'_, App>) -> usize {
        let left = h.get_by_label("Resize panel").rect().center().x;
        h.query_all_by_label("More columns")
            .filter(|n| n.rect().min.x > left)
            .count()
    }

    /// The narrowest window, with `alpha` (PID 100) selected so the inspector
    /// sits at its narrowest beside the table, tall enough for its lists.
    fn narrow_inspector(d: Data) -> Harness<'static, App> {
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        let (backend, _rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 1600.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha);
        h.run_steps(3);
        h
    }

    #[test]
    fn inspector_lists_of_a_single_row_still_offer_their_hidden_columns() {
        use crate::threads_view::{ThreadRow, ThreadsPanel};
        use wtm_core::control::{
            Account, Allocation, HandleInfo, HandleReport, MemoryKind, MemoryMap, TokenGroup,
            TokenPrivilege, TokenReport, Usage, WindowInfo,
        };
        // A list of one row is only as tall as the button that shows only its
        // chevron: it still says the row goes on, and scrolls to it.
        fn offers(mut h: Harness<'static, App>, list: &str, first: &str, by: f32) {
            assert_eq!(
                inspector_more_columns(&h),
                1,
                "{list} offers its hidden columns"
            );
            let left = h.get_by_label("Resize panel").rect().center().x;
            let x = |h: &Harness<'_, App>| h.get_by_label(first).rect().min.x;
            let before = x(&h);
            h.get_all_by_label("More columns")
                .find(|n| n.rect().min.x > left)
                .unwrap()
                .click();
            h.run_steps(3);
            assert!(x(&h) < before - by, "{list}: {before} -> {}", x(&h));
        }
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        let long = r"C:\Program Files\Contoso Analytics\Enterprise Suite\Shared Components\telemetry-pipeline-cache.dat";

        let mut d = data();
        d.handles = Some((
            alpha.clone(),
            Some(Ok(crate::handles_view::HandleList::from(HandleReport {
                total: 1,
                handles: vec![HandleInfo {
                    value: 0x1A4,
                    kind: "File".into(),
                    name: Some(long.into()),
                    access: 0x0012_0089,
                }],
                can_name: true,
                names_incomplete: false,
            }))),
        ));
        offers(narrow_inspector(d), "Handles", "0x1A4", 100.0);

        let mut d = data();
        d.windows = Some((
            alpha.clone(),
            Some(Ok(crate::windows_view::WindowList::from(vec![
                WindowInfo {
                    handle: 0x20,
                    tid: 900,
                    title: long.into(),
                    class: "AlphaMain".into(),
                    visible: true,
                    minimized: false,
                    hung: false,
                },
            ]))),
        ));
        offers(narrow_inspector(d), "Windows", "Switch to", 100.0);

        let group = r"CONTOSO-ENTERPRISE\Contractors of the northern region with read access to shared reports";
        let mut d = data();
        d.security = Some((
            alpha.clone(),
            Some(Ok(TokenReport {
                user: Account {
                    sid: "S-1-5-21-1-2-3-1001".into(),
                    name: Some(r"PC\ada".into()),
                },
                session: 3,
                app_container: false,
                groups: vec![TokenGroup {
                    account: Account {
                        sid: "S-1-5-21-1-2-3-513".into(),
                        name: Some(group.into()),
                    },
                    attributes: 0x7,
                }],
                privileges: Vec::new(),
            })),
        ));
        offers(narrow_inspector(d), "Security groups", group, 100.0);

        // The longest name Windows gives a privilege runs past the inspector
        // on its own; the common ones fit.
        let privileges = |names: &[&str]| {
            let mut d = data();
            d.security = Some((
                alpha.clone(),
                Some(Ok(TokenReport {
                    user: Account {
                        sid: "S-1-5-21-1-2-3-1001".into(),
                        name: Some(r"PC\ada".into()),
                    },
                    session: 3,
                    app_container: false,
                    groups: Vec::new(),
                    privileges: names
                        .iter()
                        .map(|&name| TokenPrivilege {
                            name: name.into(),
                            description: None,
                            attributes: 0,
                        })
                        .collect(),
                })),
            ));
            narrow_inspector(d)
        };
        let h = privileges(&["SeShutdownPrivilege", "SeChangeNotifyPrivilege"]);
        assert!(h.query_by_label("SeShutdownPrivilege").is_some());
        assert_eq!(inspector_more_columns(&h), 0, "common privileges fit");
        let longest = "SeDelegateSessionUserImpersonatePrivilege";
        offers(privileges(&[longest]), "Security privileges", longest, 20.0);

        let mut d = data();
        d.environment = Some((
            alpha.clone(),
            Some(Ok(crate::backend::Variables(vec![(
                "Path".into(),
                r"C:\Windows\system32;".repeat(8),
            )]))),
        ));
        offers(narrow_inspector(d), "Environment", "Path", 100.0);

        let mut d = data();
        let mut panel = ThreadsPanel::new(alpha.clone());
        panel.read = true;
        panel.rows = vec![ThreadRow {
            tid: 11,
            create_time: 1,
            cpu_percent: 1.0,
            cpu_time: 12_345_000_000,
            context_switches: 1_500,
            switch_delta: 7,
            priority: 10,
            base_priority: 8,
            state: 5,
            wait_reason: 15,
            start: Some("ntdll.dll+0x2a3c0".into()),
        }];
        d.threads = Some(panel);
        offers(narrow_inspector(d), "Threads", "ntdll.dll+0x2a3c0", 20.0);

        // A thread's stack high in the address space: its name is cut.
        let mut d = data();
        d.memory_map = Some((
            alpha,
            Some(Ok(crate::memory_map_view::MemoryList::from(MemoryMap {
                allocations: vec![Allocation {
                    base: 0x7FF6_0000_0000,
                    kind: MemoryKind::Private,
                    reserved: 4 << 20,
                    committed: 1 << 20,
                    regions: 2,
                    protection: 0x04,
                    executable: false,
                    name: None,
                    usage: vec![Usage::Stack {
                        tid: 5120,
                        wow64: false,
                    }],
                }],
                ..MemoryMap::default()
            }))),
        ));
        offers(narrow_inspector(d), "Memory map", "RW", 20.0);
    }

    #[test]
    fn memory_map_wider_than_the_inspector_offers_its_hidden_columns() {
        use wtm_core::control::{Allocation, MemoryKind, MemoryMap, Usage};
        let allocation = |base: u64, name: &str| Allocation {
            base,
            kind: MemoryKind::Image,
            reserved: 4 << 20,
            committed: 1 << 20,
            regions: 2,
            protection: 0x20,
            executable: true,
            name: Some(name.into()),
            usage: Vec::new(),
        };
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        d.memory_map = Some((
            alpha.clone(),
            Some(Ok(crate::memory_map_view::MemoryList::from(MemoryMap {
                allocations: (0..4u64)
                    .map(|i| allocation(0x7FF6_0000_0000 + (i << 24), r"C:\Apps\alphacore.dll"))
                    // A thread's stack is named in words, wider than a file.
                    .chain([Allocation {
                        kind: MemoryKind::Private,
                        protection: 0x04,
                        executable: false,
                        name: None,
                        usage: vec![Usage::Stack {
                            tid: 5120,
                            wow64: false,
                        }],
                        ..allocation(0x3_0000, "")
                    }])
                    .collect(),
                ..MemoryMap::default()
            }))),
        ));
        let (backend, _rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 1600.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha);
        h.run_steps(3);
        assert_eq!(
            inspector_more_columns(&h),
            1,
            "the map offers its hidden columns"
        );
        let left = h.get_by_label("Resize panel").rect().center().x;
        let protection = |h: &Harness<'_, App>| {
            h.get_all_by_label("RX")
                .map(|n| n.rect().min.x)
                .fold(f32::MAX, f32::min)
        };
        let before = protection(&h);
        h.get_all_by_label("More columns")
            .find(|n| n.rect().min.x > left)
            .unwrap()
            .click();
        h.run_steps(3);
        assert!(
            protection(&h) < before - 20.0,
            "{before} -> {}",
            protection(&h)
        );
        assert_eq!(inspector_more_columns(&h), 0, "scrolled to its last column");
    }

    #[test]
    fn environment_list_offers_its_hidden_columns_only_when_a_value_runs_past_the_inspector() {
        use crate::backend::Variables;
        // The inspector at its narrowest, with these variables listed.
        let offered = |variables: Vec<(String, String)>| {
            let mut d = data();
            let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
            d.environment = Some((alpha.clone(), Some(Ok(Variables(variables)))));
            let (backend, _rx) = Backend::offline(d);
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([820.0, 1600.0])
                .build_eframe(|_| App {
                    backend,
                    state: UiState {
                        tab: Tab::Processes,
                        check_updates: false,
                        ..Default::default()
                    },
                    tray: None,
                    frames: Default::default(),
                });
            h.state_mut().state.processes.selected = Some(alpha);
            h.run_steps(3);
            assert!(h.query_by_label("windir").is_some());
            inspector_more_columns(&h)
        };
        let short = vec![
            ("windir".into(), r"C:\Windows".into()),
            ("OS".into(), "Windows_NT".into()),
        ];
        assert_eq!(offered(short.clone()), 0, "short values fit");
        let mut long = short;
        long.push(("Path".into(), r"C:\Windows\system32;".repeat(8)));
        assert_eq!(offered(long), 1, "a long Path runs past the inspector");
    }

    #[test]
    fn modules_list_puts_unsigned_and_invalid_first() {
        use wtm_core::{Module, Signature};
        let m = |name: &str| Module {
            name: name.into(),
            path: format!("C:/x/{name}"),
            size: 4096,
            base: 0,
        };
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        d.modules = Some((
            alpha.clone(),
            Some(Ok(vec![
                (
                    m("kernel32.dll"),
                    Signature::Signed {
                        signer: Some("Microsoft Windows".into()),
                        catalog: true,
                    },
                ),
                (m("hook.dll"), Signature::Unsigned),
                (m("evil.dll"), Signature::Invalid("bad digest".into())),
            ])),
        ));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha);
        h.run_steps(2);
        assert!(
            h.query_by_label("3 modules: 1 unsigned, 1 with an invalid signature")
                .is_some()
        );
        assert!(h.query_by_label("invalid signature: bad digest").is_some());
        assert!(h.query_by_label("Microsoft Windows").is_some());
        let names: Vec<_> = ["evil.dll", "hook.dll", "kernel32.dll"]
            .iter()
            .map(|n| h.get_by_label(n).rect().min.y)
            .collect();
        assert!(
            names.windows(2).all(|w| w[0] < w[1]),
            "invalid, unsigned, signed"
        );
        h.get_by_label("Modules").click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "modules 100")
        );
    }

    #[test]
    fn security_panel_lists_groups_and_privileges() {
        use wtm_core::control::{Account, TokenGroup, TokenPrivilege, TokenReport};
        let account = |sid: &str, name: Option<&str>| Account {
            sid: sid.into(),
            name: name.map(Into::into),
        };
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        d.security = Some((
            alpha.clone(),
            Some(Ok(TokenReport {
                user: account("S-1-5-21-1-2-3-1001", Some(r"PC\ada")),
                session: 3,
                app_container: true,
                groups: vec![
                    TokenGroup {
                        account: account("S-1-5-32-544", Some(r"BUILTIN\Administrators")),
                        attributes: 0x10,
                    },
                    TokenGroup {
                        account: account("S-1-5-5-0-1234", None),
                        attributes: 0xC000_0007,
                    },
                    TokenGroup {
                        account: account("S-1-16-8192", Some("Mandatory Label\\Medium")),
                        attributes: 0x60,
                    },
                ],
                privileges: vec![
                    TokenPrivilege {
                        name: "SeShutdownPrivilege".into(),
                        description: Some("Shut down the system".into()),
                        attributes: 0,
                    },
                    TokenPrivilege {
                        name: "SeChangeNotifyPrivilege".into(),
                        description: None,
                        attributes: 3,
                    },
                ],
            })),
        ));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 1400.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha);
        h.run_steps(2);
        for text in [
            "S-1-5-21-1-2-3-1001",
            "Session 3",
            "Runs in an app container",
            "Groups (3)",
            "Privileges (2)",
            "Deny only",
            "Logon session, Mandatory",
            // A SID Windows cannot name is shown as the SID.
            "S-1-5-5-0-1234",
        ] {
            assert!(
                h.query_all_by_label_contains(text).next().is_some(),
                "{text}"
            );
        }
        // The integrity label is not reported as a disabled group.
        assert!(
            h.query_all_by_label_contains("Disabled, Integrity")
                .next()
                .is_none()
        );
        // Enabled privileges first.
        let y = |n: &str| h.get_by_label(n).rect().min.y;
        assert!(y("SeChangeNotifyPrivilege") < y("SeShutdownPrivilege"));
        h.get_by_label("SeShutdownPrivilege").hover();
        h.run();
        assert!(h.query_by_label("Shut down the system").is_some());
        h.get_by_label("S-1-5-21-1-2-3-1001").hover();
        h.run();
        assert!(h.query_by_label(r"PC\ada").is_some());

        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Security")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "security Some(100)")
        );
        // Hide lets the panel go.
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Hide")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "security None")
        );
        h.state().backend.data().security = None;
        h.run_steps(2);
        assert!(h.query_by_label("Session 3").is_none());
    }

    #[test]
    fn environment_panel_lists_variables_by_name() {
        use crate::backend::Variables;
        // Printing the data never prints a variable.
        let secret = Variables(vec![("TOKEN".into(), "s3cret".into())]);
        assert_eq!(format!("{secret:?}"), "Variables(1 hidden)");
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        let path = "C:\\Windows\\system32;".repeat(8);
        d.environment = Some((
            alpha.clone(),
            Some(Ok(Variables(vec![
                ("windir".into(), "C:\\Windows".into()),
                ("Path".into(), path.clone()),
                ("=C:".into(), "C:\\Users".into()),
            ]))),
        ));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha.clone());
        h.run_steps(2);
        assert!(h.query_by_label("3 variables").is_some());
        // Sorted by name, ignoring case.
        let y = |n: &str| h.get_by_label(n).rect().min.y;
        assert!(y("=C:") < y("Path") && y("Path") < y("windir"));
        // A long value is cut, whole on hover.
        assert!(h.query_by_label(&path).is_none());
        h.get_all_by_label_contains("C:\\Windows\\system32;C:")
            .next()
            .unwrap()
            .hover();
        h.run();
        assert!(h.query_by_label(&path).is_some());

        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Environment")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "environment Some(100)")
        );
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Hide")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "environment None")
        );

        // A refusal is shown in place of the list.
        h.state().backend.data().environment = Some((
            alpha,
            Some(Err(
                "PID 100 is protected: holds this PC's sign-in secrets".into()
            )),
        ));
        h.run_steps(2);
        assert!(h.query_by_label_contains("sign-in secrets").is_some());
        assert!(h.query_by_label("windir").is_none());
    }

    #[test]
    fn handles_panel_lists_named_handles_and_filters_them() {
        use wtm_core::control::{HandleInfo, HandleReport};
        let handle = |kind: &str, name: Option<&str>, value: u64| HandleInfo {
            value,
            kind: kind.into(),
            name: name.map(Into::into),
            access: 0x0012_0089,
        };
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        d.handles = Some((
            alpha.clone(),
            Some(Ok(crate::handles_view::HandleList::from(HandleReport {
                total: 4,
                handles: vec![
                    handle("File", Some(r"C:\Users\ada\notes.txt"), 0x1A4),
                    handle("Key", Some(r"HKLM\SOFTWARE\Contoso"), 0x2B0),
                    handle("Event", None, 0x10),
                    handle("Process", Some("beta.exe (200)"), 0x3C),
                ],
                can_name: true,
                names_incomplete: true,
            }))),
        ));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha.clone());
        h.run_steps(2);
        for text in [
            "4 handles",
            r"C:\Users\ada\notes.txt",
            r"HKLM\SOFTWARE\Contoso",
            "beta.exe (200)",
            "0x1A4",
            "Some names were not read",
        ] {
            assert!(
                h.query_all_by_label_contains(text).next().is_some(),
                "{text}"
            );
        }
        // Unnamed handles only on request.
        assert!(h.query_by_label("0x10").is_none());
        h.get_by_label("Show unnamed handles").click();
        h.run_steps(2);
        assert!(h.query_by_label("0x10").is_some());
        // The access mask is on the value's hover.
        h.get_by_label("0x1A4").hover();
        h.run();
        assert!(h.query_by_label("Access: 0x00120089").is_some());

        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Handles")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "handles Some(100)")
        );
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Hide")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "handles None")
        );

        // Without the right to name them, every handle is listed.
        h.state().backend.data().handles = Some((
            alpha.clone(),
            Some(Ok(crate::handles_view::HandleList::from(HandleReport {
                total: 2,
                handles: vec![handle("Event", None, 0x18), handle("File", None, 0x1C)],
                can_name: false,
                names_incomplete: false,
            }))),
        ));
        h.run_steps(2);
        assert!(h.query_by_label("0x18").is_some() && h.query_by_label("0x1C").is_some());
        assert!(h.query_by_label("Show unnamed handles").is_none());
        assert!(
            h.query_by_label("Names need administrator rights for this process.")
                .is_some()
        );
        // The filter matches types as well as names.
        h.get_by_label("Filter by type or name").click();
        h.run_steps(2);
        h.get_by_label("Filter by type or name").type_text("event");
        h.run_steps(2);
        assert!(h.query_by_label("0x18").is_some() && h.query_by_label("0x1C").is_none());

        // Too many to list: only the count.
        h.state().backend.data().handles = Some((
            alpha,
            Some(Ok(crate::handles_view::HandleList::from(HandleReport {
                total: 250_000,
                handles: Vec::new(),
                can_name: false,
                names_incomplete: false,
            }))),
        ));
        h.run_steps(2);
        assert!(
            h.query_by_label_contains("250000 handles, too many")
                .is_some()
        );
    }

    /// Presses on the window picker, drags past egui's threshold and
    /// releases outside RustWTM's window, as the captured mouse reports it.
    fn drop_window_picker(h: &mut Harness<'_, App>) {
        let start = h.get_by_label("Find window's process").rect().center();
        h.event(egui::Event::PointerMoved(start));
        h.event(egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(2);
        for step in 1..=4 {
            h.event(egui::Event::PointerMoved(
                start + egui::vec2(0.0, -60.0 * step as f32),
            ));
            h.run_steps(1);
        }
        let end = start + egui::vec2(0.0, -400.0);
        h.event(egui::Event::PointerButton {
            pos: end,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: egui::Modifiers::NONE,
        });
        h.run_steps(3);
    }

    #[test]
    fn dropping_the_window_picker_selects_the_window_s_process() {
        fn beta() -> Option<u32> {
            Some(200)
        }
        fn desktop() -> Option<u32> {
            None
        }
        fn rustwtm() -> Option<u32> {
            Some(std::process::id())
        }
        let (backend, _rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        // A search that hides beta.exe: revealing it clears the search.
        h.state_mut().state.processes.search = "alpha".into();
        h.state_mut().state.processes.pointer_process = beta;
        h.run_steps(2);
        drop_window_picker(&mut h);
        let processes = &h.state().state.processes;
        assert_eq!(processes.selected.as_ref().map(|r| r.pid), Some(200));
        assert!(processes.search.is_empty());
        assert!(h.query_all_by_label("beta.exe").next().is_some());

        // Over the bare desktop: nothing selected, and it says why.
        h.state_mut().state.processes.selected = None;
        h.state_mut().state.processes.pointer_process = desktop;
        h.run_steps(2);
        drop_window_picker(&mut h);
        assert!(h.state().state.processes.selected.is_none());
        assert!(h.query_by_label("No window there.").is_some());

        // Released over RustWTM itself: a change of mind, nothing happens.
        h.state_mut().state.processes.pointer_process = rustwtm;
        h.run_steps(2);
        drop_window_picker(&mut h);
        assert!(h.state().state.processes.selected.is_none());
        assert!(h.query_by_label("No window there.").is_none());
    }

    #[test]
    fn windows_panel_lists_visible_windows_and_switches_to_one() {
        use wtm_core::control::WindowInfo;
        let window = |handle, title: &str, class: &str, visible, hung| WindowInfo {
            handle,
            tid: 900,
            title: title.into(),
            class: class.into(),
            visible,
            minimized: false,
            hung,
        };
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        d.windows = Some((
            alpha.clone(),
            Some(Ok(crate::windows_view::WindowList::from(vec![
                // Hidden and hung, as a suspended app's windows are.
                window(0x10, "Helper sink", "AlphaSink", false, true),
                window(0x20, "Quarterly report", "AlphaMain", true, false),
                window(0x30, "Export options", "AlphaDialog", true, true),
            ]))),
        ));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 1600.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha.clone());
        h.run_steps(2);
        for text in [
            "3 windows, 2 visible",
            "Quarterly report",
            "Export options",
            "AlphaMain",
        ] {
            assert!(
                h.query_all_by_label_contains(text).next().is_some(),
                "{text}"
            );
        }
        // The toolbar's filter chip and the one visible hung window.
        assert_eq!(h.query_all_by_label("Not responding").count(), 2);
        // Hidden windows only when asked for.
        assert!(h.query_by_label("Helper sink").is_none());
        h.get_by_label("Show hidden windows").click();
        h.run_steps(2);
        assert!(h.query_by_label("Helper sink").is_some());
        assert!(h.query_by_label("Hidden").is_some());
        assert_eq!(h.query_all_by_label("Not responding").count(), 2);

        // The topmost visible window is first.
        h.get_all_by_label("Switch to").next().unwrap().click();
        h.run_steps(2);
        let sent: Vec<String> = rx.try_iter().map(describe_command).collect();
        assert!(
            sent.iter().any(|c| c == "switch to window 0x20 of 100"),
            "{sent:?}"
        );
        // Titles never reach the command log.
        assert!(sent.iter().all(|c| !c.contains("Quarterly")));

        h.get_by_label("Filter by title or class").click();
        h.run_steps(2);
        h.get_by_label("Filter by title or class")
            .type_text("dialog");
        h.run_steps(2);
        assert!(h.query_by_label("Quarterly report").is_none());
        assert!(h.query_by_label("Export options").is_some());
    }

    #[test]
    fn windows_panel_says_what_an_empty_list_means() {
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        d.windows = Some((
            alpha.clone(),
            Some(Ok(crate::windows_view::WindowList {
                switched: Some(wtm_core::control::SwitchOutcome::Gone),
                ..Default::default()
            })),
        ));
        let (backend, _rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 1600.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha);
        h.run_steps(2);
        assert!(
            h.query_by_label_contains("No windows on this desktop")
                .is_some()
        );
        assert!(h.query_by_label("That window has closed.").is_some());
    }

    #[test]
    fn memory_map_panel_totals_kinds_and_lists_allocations() {
        use wtm_core::control::{Allocation, MemoryKind, MemoryMap, Usage};
        let allocation = |kind, base, committed, executable, name: Option<&str>| Allocation {
            base,
            kind,
            reserved: committed * 4,
            committed,
            regions: 2,
            protection: if executable { 0x20 } else { 0x04 },
            executable,
            name: name.map(Into::into),
            usage: Vec::new(),
        };
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        d.memory_map = Some((
            alpha.clone(),
            Some(Ok(crate::memory_map_view::MemoryList::from(MemoryMap {
                allocations: vec![
                    allocation(
                        MemoryKind::Image,
                        0x7FF6_0000_0000,
                        3 << 20,
                        true,
                        Some(r"C:\Apps\alphacore.dll"),
                    ),
                    Allocation {
                        usage: vec![Usage::Heap {
                            default: true,
                            wow64: false,
                        }],
                        ..allocation(MemoryKind::Private, 0x1_0000, 8 << 20, false, None)
                    },
                    allocation(MemoryKind::Private, 0x2_0000, 1 << 20, true, None),
                    Allocation {
                        usage: vec![Usage::Stack {
                            tid: 5120,
                            wow64: false,
                        }],
                        ..allocation(MemoryKind::Private, 0x3_0000, 64 << 10, false, None)
                    },
                ],
                ..MemoryMap::default()
            }))),
        ));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 1400.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.state_mut().state.processes.selected = Some(alpha.clone());
        h.run_steps(2);
        for text in [
            // The file name; the path is on hover.
            "alphacore.dll",
            "0x7FF600000000",
            "9.1 MiB",
            "Private executable memory: 1.0 MiB in 1 allocations",
            "RX",
            // Heaps and stacks by name, and their totals.
            "Default heap",
            "Stack of thread 5120",
            "Heaps: 8.0 MiB · Thread stacks: 64.0 KiB",
        ] {
            assert!(
                h.query_all_by_label_contains(text).next().is_some(),
                "{text}"
            );
        }
        h.get_by_label("alphacore.dll").hover();
        h.run();
        assert!(h.query_by_label(r"Image: C:\Apps\alphacore.dll").is_some());
        // Most committed first.
        let y = |n: &str| h.get_by_label(n).rect().min.y;
        assert!(y("0x10000") < y("0x7FF600000000") && y("0x7FF600000000") < y("0x20000"));
        h.get_by_label("Filter by type or name").click();
        h.run_steps(2);
        h.get_by_label("Filter by type or name").type_text("alpha");
        h.run_steps(2);
        assert!(h.query_by_label("0x10000").is_none());
        assert!(h.query_by_label("0x7FF600000000").is_some());

        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Memory map")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "memory map Some(100)")
        );
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Hide")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "memory map None")
        );
    }

    #[test]
    fn find_handle_or_dll_searches_and_shows_only_running_processes() {
        use egui_kittest::kittest::NodeT;
        use wtm_core::find::{FindHit, FindProgress, HitKind};
        let mut d = data();
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        let gone = ProcessRef {
            pid: 4242,
            create_time: 7,
            name: "gone.exe".into(),
        };
        d.find = Some(crate::find_view::FindState {
            generation: 1,
            query: "contoso".into(),
            hits: vec![
                FindHit {
                    process: alpha.clone(),
                    kind: HitKind::Dll,
                    name: r"C:\Program Files\Contoso\contoso.dll".into(),
                },
                FindHit {
                    process: gone.clone(),
                    kind: HitKind::Handle("File".into()),
                    name: r"C:\Users\ada\contoso-notes.txt".into(),
                },
            ],
            progress: FindProgress {
                searched: 865,
                total: 865,
                unreadable: 231,
                incomplete: 2,
                hits: 2,
                done: true,
                ..FindProgress::default()
            },
            ..Default::default()
        });
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        h.get_by_label("Find handle or DLL").click();
        h.run_steps(2);
        for text in [
            "Results for \"contoso\"",
            "Searched 865 of 865 processes",
            "231 could not be opened",
            "Names were not fully read in 2 processes.",
            r"C:\Program Files\Contoso\contoso.dll",
            "DLL",
        ] {
            assert!(
                h.query_all_by_label_contains(text).next().is_some(),
                "{text}"
            );
        }

        // Too short a text cannot be searched; three characters can.
        let field = "Text in a file, key, object or DLL name";
        h.get_by_label(field).click();
        h.run_steps(2);
        h.get_by_label(field).type_text("ab");
        h.run_steps(2);
        assert!(h.get_by_label("Search").accesskit_node().is_disabled());
        h.get_by_label(field).type_text("c");
        h.run_steps(2);
        h.get_by_label("Search").click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "find Some(\"abc\")")
        );

        // A process that has exited is not selected; a running one is.
        h.get_by_label("gone.exe (4242)").click();
        h.run_steps(2);
        assert!(h.query_by_label("That process has exited.").is_some());
        assert!(h.state().state.processes.selected.is_none());
        // The pointer moves there first, away from the last link's tooltip.
        h.get_by_label("alpha.exe (100)").hover();
        h.run_steps(2);
        let _ = rx.try_iter().count();
        h.get_by_label("alpha.exe (100)").click();
        h.run_steps(2);
        assert_eq!(h.state().state.processes.selected.as_ref(), Some(&alpha));
        assert!(!h.state().state.processes.find.open);
        // Like every other way of choosing a process, it loads its details.
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "inspect 100"),
            "a Find hit loads the inspector"
        );

        // A search stopped part way never says that nothing matched.
        let none = "No process has a matching handle or DLL.";
        h.state().backend.data().find = Some(crate::find_view::FindState {
            generation: 2,
            query: "zzz".into(),
            progress: FindProgress {
                searched: 50,
                total: 865,
                done: true,
                ..FindProgress::default()
            },
            ..Default::default()
        });
        h.state_mut().state.processes.find.open = true;
        h.run_steps(2);
        assert!(h.query_by_label("Searched 50 of 865 processes").is_some());
        assert!(h.query_by_label(none).is_none());
        h.state()
            .backend
            .data()
            .find
            .as_mut()
            .unwrap()
            .progress
            .searched = 865;
        h.run_steps(2);
        assert!(h.query_by_label(none).is_some());
    }

    #[test]
    fn game_mode_shows_on_the_overview_and_in_the_status_bar() {
        let mut d = data();
        d.status.as_mut().unwrap().game = Some(wtm_ipc::GameStatus {
            name: "game.exe".into(),
            calmed: 3,
        });
        let (backend, _rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        assert!(
            h.query_by_label_contains(
                "Game mode: game.exe is in front; 3 background apps calmed until it ends"
            )
            .is_some()
        );
        assert!(h.query_by_label("▶ Game mode").is_some());
    }

    #[test]
    fn restarting_explorer_is_confirmed_first() {
        crate::processes::TEST_DESKTOP.set(Some(4242));
        let mut d = data();
        let mut snap = (**d.snapshot.as_ref().unwrap()).clone();
        snap.processes
            .push(crate::ui_tests::proc(4242, 4, "explorer.exe", 0.0));
        d.snapshot = Some(std::sync::Arc::new(snap));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        h.get_by_label("explorer.exe").click_secondary();
        h.run_steps(2);
        h.get_by_label("Restart Windows Explorer").click();
        h.run_steps(2);
        assert!(h.state().state.confirm_explorer, "asked first");
        h.run_steps(2);
        assert!(h.query_by_label("Restart Windows Explorer?").is_some());
        assert!(
            !rx.try_iter()
                .map(describe_command)
                .any(|c| c == "restart explorer")
        );
        h.get_by_label("Cancel").click();
        h.run_steps(2);
        assert!(!h.state().state.confirm_explorer);
        h.state_mut().state.confirm_explorer = true;
        h.run_steps(2);
        h.get_by_label("Restart").click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "restart explorer")
        );
    }

    #[test]
    fn programs_are_blocked_from_and_given_back_the_network() {
        let mut d = data();
        let alpha = crate::ui_tests::proc(100, 0, "alpha.exe", 20.0);
        d.image_paths
            .insert((alpha.pid, alpha.create_time), "C:/Apps/alpha.exe".into());
        d.firewall = Some(Ok(vec!["C:/Apps/beta.exe".into()]));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Network,
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        assert!(h.query_all_by_label("beta.exe").next().is_some());
        h.get_by_label("Unblock").click();
        h.run_steps(2);
        let sent: Vec<String> = rx.try_iter().map(describe_command).collect();
        assert!(
            sent.contains(&"firewall C:/Apps/beta.exe false".to_owned()),
            "{sent:?}"
        );

        // From the process menu: its known program file is blocked.
        h.state_mut().state.tab = Tab::Processes;
        h.run_steps(2);
        h.get_by_label_contains("alpha.exe").click_secondary();
        h.run_steps(2);
        h.get_by_label("Block network access").scroll_to_me();
        h.run_steps(3);
        h.get_by_label("Block network access").click();
        h.run_steps(3);
        // Asked first: the program stays offline until unblocked. Only data
        // loads (service names for the process list) may be sent meanwhile.
        assert!(rx.try_iter().all(|c| matches!(c, UiCommand::Load(_))));
        assert!(
            h.query_by_label_contains("Block network access for alpha.exe?")
                .is_some()
        );
        h.get_all_by_label("Block network access")
            .last()
            .unwrap()
            .click();
        h.run_steps(2);
        let sent: Vec<String> = rx.try_iter().map(describe_command).collect();
        assert!(
            sent.contains(&"firewall C:/Apps/alpha.exe true".to_owned()),
            "{sent:?}"
        );
    }

    #[test]
    fn end_reasons_explain_why_a_process_stays() {
        let base = wtm_core::EndReport {
            deleting: false,
            exited: false,
            threads: 3,
            protection: None,
            critical: false,
            can_end: Some(true),
            open_error: None,
            holders: vec![],
            holders_known: true,
            guards: vec![],
        };
        let texts = |r: &wtm_core::EndReport, elevated| -> Vec<String> {
            end_reasons(r, elevated)
                .into_iter()
                .map(|(_, t)| t)
                .collect()
        };
        assert_eq!(
            texts(&base, true),
            ["Nothing stops it: it can be ended normally."]
        );
        assert!(!end_reasons(&base, true)[0].0, "not a problem");

        let zombie = wtm_core::EndReport {
            deleting: true,
            threads: 0,
            holders: vec![wtm_core::Holder {
                pid: 42,
                name: "backup.exe".into(),
                handles: 2,
            }],
            ..base.clone()
        };
        assert_eq!(
            texts(&zombie, true),
            [
                "Windows is already ending it, but these keep it open: backup.exe (PID 42, 2 handles). Closing them lets it go."
            ]
        );

        let guarded = wtm_core::EndReport {
            can_end: Some(false),
            protection: Some("light protection, Antimalware".into()),
            guards: vec![("vgk.sys".into(), "Riot Vanguard anti-cheat".into())],
            holders_known: false,
            ..base.clone()
        };
        let t = texts(&guarded, false);
        assert_eq!(
            t[0],
            "Windows protects it (light protection, Antimalware); no program may end it."
        );
        assert_eq!(
            t[1],
            "The right to end it is withheld; loaded drivers known to do this: Riot Vanguard anti-cheat."
        );
        assert_eq!(
            t[2],
            "Run as administrator to also see which programs hold it open."
        );

        let denied = wtm_core::EndReport {
            can_end: None,
            open_error: Some("Access is denied.".into()),
            critical: true,
            ..base
        };
        let t = texts(&denied, false);
        assert!(t[0].contains("critical system process"));
        assert!(t[1].ends_with("Restart RustWTM as administrator and try again."));
    }

    #[test]
    fn hung_programs_are_flagged_and_their_wait_chain_shown() {
        use wtm_core::{Chain, Link, LinkStatus, WaitKind, WaitReport};
        let mut d = data();
        d.hung.insert(100, "Alpha - Document".into());
        let alpha = ProcessRef::from(&crate::ui_tests::proc(100, 0, "alpha.exe", 20.0));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    check_updates: false,
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        // The Overview warns and offers to find out why.
        assert!(
            h.query_by_label_contains("alpha.exe is not responding")
                .is_some()
        );
        h.get_by_label("Why?").click();
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Processes);
        let sent: Vec<String> = rx.try_iter().map(describe_command).collect();
        assert!(sent.contains(&"wait chain 100".to_owned()), "{sent:?}");

        // The details panel shows the result: a deadlock between two threads.
        h.state().backend.data().wait_report = Some((
            alpha.clone(),
            Some(Ok(WaitReport {
                chains: vec![Chain {
                    links: vec![
                        Link::Thread {
                            pid: 100,
                            tid: 7,
                            status: LinkStatus::Blocked,
                        },
                        Link::Object {
                            kind: WaitKind::Mutex,
                            name: "Lock".into(),
                            status: LinkStatus::Owned,
                        },
                        Link::Thread {
                            pid: 100,
                            tid: 8,
                            status: LinkStatus::Blocked,
                        },
                    ],
                    cycle: true,
                }],
                threads: 12,
                analyzed: 2,
                skipped: 1,
                complete: false,
                busy: false,
            })),
        ));
        h.run_steps(2);
        assert!(
            h.query_by_label("Not responding: \"Alpha - Document\"")
                .is_some()
        );
        assert!(h.query_by_label_contains("Deadlock").is_some());
        assert!(
            h.query_by_label("12 threads, 2 blocked, 1 with a wait chain")
                .is_some()
        );
        assert!(
            h.query_by_label("1 threads could not be analyzed in time")
                .is_some()
        );
        assert!(
            h.query_by_label(
                "thread 7 (PID 100) blocked  →  mutex \"Lock\"  →  thread 8 (PID 100) blocked"
            )
            .is_some()
        );
        h.get_by_label("Analyze wait chain").click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .map(describe_command)
                .any(|c| c == "wait chain 100")
        );

        // No place was free: that is not "nothing is blocked".
        let busy = "Earlier analyses are still waiting on programs that do not answer. Try again in a minute.";
        let partial = "The analysis stopped before it finished; these counts are partial.";
        let empty = WaitReport {
            chains: Vec::new(),
            threads: 0,
            analyzed: 0,
            skipped: 0,
            complete: false,
            busy: true,
        };
        h.state().backend.data().wait_report = Some((alpha.clone(), Some(Ok(empty.clone()))));
        h.run_steps(2);
        assert!(h.query_by_label(busy).is_some());
        assert!(
            h.query_by_label("0 threads, 0 blocked, 0 with a wait chain")
                .is_none()
        );
        // Cut short before any thread was counted.
        h.state().backend.data().wait_report = Some((
            alpha.clone(),
            Some(Ok(WaitReport {
                busy: false,
                ..empty
            })),
        ));
        h.run_steps(2);
        assert!(h.query_by_label(partial).is_some());
        assert!(h.query_by_label(busy).is_none());

        // While an analysis runs the button waits.
        h.state().backend.data().wait_report = Some((alpha, None));
        h.run_steps(2);
        assert!(h.query_by_label("Analyzing…").is_some());
    }

    #[test]
    fn app_sends_commands_for_clicks_on_synthetic_data() {
        let (backend, rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Processes,
                    // Its command list is compared exactly.
                    check_updates: false,
                    frozen_now: Some(Instant::now()),
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        let mut sent = Vec::new();
        let step = |h: &mut Harness<'_, App>, sent: &mut Vec<String>| {
            h.run_steps(2);
            sent.extend(rx.try_iter().map(describe_command));
            sent.clone()
        };
        step(&mut h, &mut sent);
        // The status bar shows the backend's message.
        assert!(h.query_by_label("ready").is_some());

        // Select a process, then use the buttons of its details panel.
        h.get_by_label("alpha.exe").click();
        step(&mut h, &mut sent);
        h.get_by_label("Refresh").click();
        step(&mut h, &mut sent);
        h.get_by_label("More actions").click();
        step(&mut h, &mut sent);
        h.get_by_label("Suspend").click();
        step(&mut h, &mut sent);
        // Suspending is confirmed in a dialog first.
        h.run();
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Suspend")
            .last()
            .unwrap()
            .click();
        let s = step(&mut h, &mut sent);
        // A selection also loads the ports for the details panel; the
        // process list loads the services that service hosts name.
        assert_eq!(
            s,
            [
                "load Services",
                "inspect 100",
                "load Network",
                "inspect 100",
                "control 100 Suspend"
            ]
        );

        // Account, command line and file location.
        assert!(h.query_by_label(r"User: PC\user").is_some());
        h.get_by_label("Copy command line").click();
        step(&mut h, &mut sent);
        h.get_all_by_label("Open file location")
            .next()
            .unwrap()
            .click();
        let s = step(&mut h, &mut sent);
        assert_eq!(s.last().map(String::as_str), Some("open 100"));

        // End task asks first; the dialog's own button sends the command.
        h.get_by_label("End task").click();
        step(&mut h, &mut sent);
        assert!(h.state().state.confirm.is_some());
        // The dialog appears on the frame after the request.
        h.run();
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "End task")
            .last()
            .unwrap()
            .click();
        let s = step(&mut h, &mut sent);
        assert_eq!(s.last().map(String::as_str), Some("control 100 Kill"));
        assert!(h.state().state.confirm.is_none());
        // Escape dismisses the dialog.
        let alpha = h.state().state.processes.selected.clone().unwrap();
        // Ending every process of an app asks once for all of them.
        h.state_mut().state.confirm_many =
            Some((vec![alpha.clone(), alpha.clone()], Command::Kill));
        h.run();
        h.run();
        h.get_by_label("End task all").click();
        let s = step(&mut h, &mut sent);
        assert_eq!(s.iter().filter(|c| *c == "control 100 Kill").count(), 3);
        // Suspending different programs loses no data, and says what it does.
        let beta = ProcessRef::from(&crate::ui_tests::proc(200, 4, "beta.exe", 0.5));
        h.state_mut().state.confirm_many = Some((vec![alpha.clone(), beta], Command::Suspend));
        h.run();
        h.run();
        assert!(
            h.query_by_label_contains("do no work until they are resumed")
                .is_some()
        );
        assert!(h.query_by_label_contains("Unsaved data").is_none());
        h.state_mut().state.confirm_many = Some((vec![alpha.clone()], Command::Kill));
        h.run();
        h.run();
        h.get_by_label("Cancel").click();
        h.run();
        assert!(h.state().state.confirm_many.is_none());
        h.state_mut().state.confirm = Some((alpha.clone(), Command::KillTree));
        step(&mut h, &mut sent);
        h.key_press(egui::Key::Escape);
        step(&mut h, &mut sent);
        assert!(h.state().state.confirm.is_none());

        // Failed details and a process that has gone away.
        h.state().backend.data().details = Some((alpha, Err("access denied".into())));
        step(&mut h, &mut sent);
        assert!(h.query_by_label("access denied").is_some());
        h.state_mut().state.processes.selected = Some(ProcessRef {
            pid: 999,
            create_time: 1,
            name: "gone.exe".into(),
        });
        step(&mut h, &mut sent);
        assert!(h.query_by_label("This process has exited.").is_some());
        // Details of another process are not shown for this one.
        h.state_mut().state.processes.selected = Some(ProcessRef::from(&crate::ui_tests::proc(
            200, 4, "beta.exe", 0.5,
        )));
        step(&mut h, &mut sent);
        assert!(h.query_by_label("loading…").is_some());

        // App history: choosing an app reloads the summary and its series.
        sent.clear();
        nav_to(&mut h, "App history");
        step(&mut h, &mut sent);
        h.get_by_label("alpha.exe").click();
        let s = step(&mut h, &mut sent);
        assert_eq!(s, ["history 24", "history 24", "series alpha.exe 24"]);

        // Startup apps: toggle the selected entry.
        sent.clear();
        nav_to(&mut h, "Startup apps");
        step(&mut h, &mut sent);
        h.get_by_label("Updater").click();
        step(&mut h, &mut sent);
        h.get_by_label("Disable").click();
        let s = step(&mut h, &mut sent);
        assert_eq!(s, ["load Startup", "startup Updater false"]);

        // Services: stop a running one, change its startup type, start a
        // stopped one.
        sent.clear();
        nav_to(&mut h, "Services");
        step(&mut h, &mut sent);
        h.get_by_label("Print Spooler").click();
        step(&mut h, &mut sent);
        h.get_by_label("Stop").click();
        step(&mut h, &mut sent);
        // Stopping, restarting and disabling are asked first.
        assert!(
            h.query_by_label_contains("Stop the service \"Print Spooler\"?")
                .is_some()
        );
        h.get_all_by_label("Stop").last().unwrap().click();
        step(&mut h, &mut sent);
        h.get_by_label("Restart").click();
        step(&mut h, &mut sent);
        h.get_by_label("Cancel").click();
        step(&mut h, &mut sent);
        h.get_by_label("Startup type").click();
        step(&mut h, &mut sent);
        h.get_by_label("Disabled").click();
        step(&mut h, &mut sent);
        h.get_all_by_label("Disable").last().unwrap().click();
        step(&mut h, &mut sent);
        h.get_all_by_label("Fax").next().unwrap().click();
        step(&mut h, &mut sent);
        h.get_by_label("Start").click();
        let s = step(&mut h, &mut sent);
        assert_eq!(
            s,
            [
                "load Services",
                "service Spooler Stop",
                "service Spooler StartType(Disabled)",
                "service Fax Start",
            ]
        );
    }

    #[test]
    fn page_reloads_follow_the_clock_a_test_can_freeze() {
        let start = Instant::now();
        let (backend, rx) = Backend::offline(data());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState {
                    tab: Tab::Services,
                    check_updates: false,
                    frozen_now: Some(start),
                    ..Default::default()
                },
                tray: None,
                frames: Default::default(),
            });
        let sent = |h: &mut Harness<'_, App>| {
            h.run_steps(2);
            rx.try_iter().map(describe_command).collect::<Vec<_>>()
        };
        assert_eq!(sent(&mut h), ["load Services"]);
        // Held still, however long the runner takes: no reload.
        assert!(sent(&mut h).is_empty());
        // Five seconds on, Services reloads.
        h.state_mut().state.frozen_now = Some(start + Duration::from_secs(6));
        assert_eq!(sent(&mut h), ["load Services"]);
    }

    #[test]
    fn settings_tab_validates_toggles_and_saves() {
        let mut d = data();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        d.config = Some(Ok((
            r"C:\ProgramData\RustWTM\config.toml".into(),
            wtm_policy::DEFAULT_CONFIG_TOML.into(),
        )));
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state: UiState::default(),
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        nav_to(&mut h, "Settings");
        h.run_steps(2);
        assert!(
            h.query_by_label("Pop up when the CPU stays above")
                .is_some()
        );
        h.get_by_label("Service settings").click();
        h.run_steps(2);
        assert!(h.query_by_label_contains("Valid configuration").is_some());
        assert!(h.query_by_label_contains("unsaved").is_none());

        h.get_by_label("Enforcing").click();
        h.run_steps(2);
        assert!(h.query_by_label_contains("unsaved").is_some());
        h.get_by_label("Slow down the busiest apps when the CPU is overloaded")
            .click();
        h.run_steps(2);
        h.get_by_label("Keep one core free for RustWTM when the CPU is overloaded")
            .click();
        h.run_steps(2);
        h.get_by_label("Save").click();
        h.run_steps(2);
        let sent: Vec<UiCommand> = rx.try_iter().collect();
        assert!(
            sent.iter()
                .any(|c| matches!(c, UiCommand::Load(Panel::Config)))
        );
        let saved = sent.iter().find_map(|c| match c {
            UiCommand::SaveConfig { toml, .. } => Some(toml.clone()),
            _ => None,
        });
        let saved = saved.expect("Save sends the edited text");
        let parsed = wtm_policy::Config::from_toml(&saved).unwrap();
        assert!(!parsed.dry_run && !parsed.governor.enabled);
        assert!(!parsed.reserve.rescue_core);
        assert!(
            saved.contains("# Log what would be done"),
            "comments are kept"
        );

        // Discarding asks the service for its text again.
        h.get_by_label("Discard changes").click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .any(|c| matches!(c, UiCommand::Load(Panel::Config)))
        );
    }

    #[test]
    fn settings_config_file_page_fills_the_window() {
        let mut d = data();
        d.config = Some(Ok((
            "config.toml".into(),
            wtm_policy::DEFAULT_CONFIG_TOML.into(),
        )));
        let (backend, _rx) = Backend::offline(d);
        let state = UiState {
            tab: Tab::Settings,
            ..Default::default()
        };
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1000.0, 640.0])
            .build_eframe(|_| App {
                backend,
                state,
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        h.get_by_label("config.toml").click();
        h.run_steps(2);
        let editor =
            h.get_by_role_and_label(egui::accesskit::Role::MultilineTextInput, "config.toml");
        let rect = editor.rect();
        assert!(rect.min.y < 300.0, "editor starts near the top: {rect:?}");
        assert!(rect.height() > 300.0, "and fills the page: {rect:?}");
        assert!(
            h.query_by_label("More below").is_some(),
            "the long default config continues below"
        );
    }

    #[test]
    fn settings_tab_shows_errors_and_needs_admin_to_save() {
        let mut d = data();
        d.config = Some(Err("service not running".into()));
        let (backend, rx) = Backend::offline(d);
        let mut state = UiState {
            tab: Tab::Settings,
            ..Default::default()
        };
        state.config.page = crate::settings::Page::Service;
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state,
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        assert!(h.query_by_label("service not running").is_some());
        h.get_by_label("Retry").click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .any(|c| matches!(c, UiCommand::Load(Panel::Config)))
        );
    }

    #[test]
    fn limits_tab_lists_edits_and_removes_app_limits() {
        let mut d = data();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        let text =
            "dry_run = true\n[[limit]]\nname = \"beta.exe\"\ncpu_cores = 2.0\nmemory_gb = 8.0\n";
        d.config = Some(Ok(("config.toml".into(), text.into())));
        let (backend, rx) = Backend::offline(d);
        let state = UiState {
            tab: Tab::Limits,
            ..Default::default()
        };
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(|_| App {
                backend,
                state,
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        assert!(h.query_by_label_contains("2 cores, 8 GiB").is_some());
        assert!(h.query_by_label("1 (1 outside)").is_some());
        // 3.5% of 8 CPUs against a 2-core budget; 1 GiB of 8 GB.
        assert!(h.query_by_label_contains("0.28 cores (14%)").is_some());
        assert!(h.query_by_label_contains("1.0 GiB (12%)").is_some());
        assert!(h.query_by_label_contains("Monitoring only:").is_some());
        // What was saved, loaded back as the service does after saving.
        let saved = |h: &mut Harness<'_, App>, rx: &std::sync::mpsc::Receiver<UiCommand>| {
            let text = rx.try_iter().find_map(|c| match c {
                UiCommand::SaveConfig { toml: t, .. } => Some(t),
                _ => None,
            })?;
            h.state().backend.data().config = Some(Ok(("config.toml".into(), text.clone())));
            h.run_steps(2);
            Some(wtm_policy::Config::from_toml(&text).unwrap())
        };

        h.get_by_label("Edit").click();
        h.run_steps(2);
        assert!(h.query_by_label("Change limit").is_some());
        h.get_by_label("Each instance separately").click();
        h.run_steps(1);
        h.get_by_label("Save limit").click();
        h.run_steps(2);
        let c = saved(&mut h, &rx).expect("saved");
        assert_eq!(c.limits.len(), 1);
        assert_eq!(c.limits[0].scope, wtm_policy::LimitScope::Each);
        // Loaded with the change: the form is done.
        assert!(h.query_by_label("Change limit").is_none());

        h.get_by_label("Remove").click();
        h.run_steps(2);
        assert!(saved(&mut h, &rx).expect("saved").limits.is_empty());

        // A new limit from the form.
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap()
            .click();
        h.run();
        h.get_all_by_role(egui::accesskit::Role::TextInput)
            .next()
            .unwrap()
            .type_text("node.exe");
        h.run_steps(2);
        h.get_by_label("Save limit").click();
        h.run_steps(2);
        let c = saved(&mut h, &rx).expect("saved");
        assert_eq!(c.limits.len(), 1);
        assert_eq!(c.limits[0].name, "node.exe");

        // Back to the first configuration.
        h.state().backend.data().config = Some(Ok(("config.toml".into(), text.into())));
        h.run_steps(2);

        // Picking a running app fills in its name; the existing entry is replaced.
        h.get_by_role_and_label(egui::accesskit::Role::ComboBox, "or a running app")
            .click();
        h.run_steps(2);
        h.get_by_label_contains("beta.exe  (").click();
        h.run_steps(2);
        h.get_by_label("Save limit").click();
        h.run_steps(2);
        let c = saved(&mut h, &rx).expect("saved");
        assert_eq!(c.limits.len(), 1);
        assert_eq!(c.limits[0].name, "beta.exe");
        assert_eq!(c.limits[0].memory_gb, None);
    }

    #[test]
    fn limits_tab_handles_missing_and_invalid_configuration() {
        for config in [
            None,
            Some(Err("service not running".to_owned())),
            Some(Ok(("c".to_owned(), "dry_run = 3".to_owned()))),
            Some(Ok(("c".to_owned(), String::new()))),
        ] {
            let mut d = data();
            d.config = config;
            let (backend, rx) = Backend::offline(d);
            let state = UiState {
                tab: Tab::Limits,
                ..Default::default()
            };
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([1400.0, 900.0])
                .build_eframe(|_| App {
                    backend,
                    state,
                    tray: None,
                    frames: Default::default(),
                });
            h.run_steps(2);
            if let Some(retry) = h.query_by_label("Retry") {
                retry.click();
                h.run_steps(2);
            }
            assert!(
                rx.try_iter()
                    .any(|c| matches!(c, UiCommand::Load(Panel::Config)))
            );
        }
    }

    fn overview_app(d: Data) -> (Harness<'static, App>, std::sync::mpsc::Receiver<UiCommand>) {
        let (backend, rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 1000.0])
            .build_eframe(|_| App {
                backend,
                state: UiState::default(),
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(2);
        (h, rx)
    }

    #[test]
    fn overview_recovers_after_a_zero_width_native_startup_layout() {
        let (mut h, rx) = overview_app(data());
        for width in [0.0, 1.0, 3.0, 4.0, 16.0, 72.0, 820.0] {
            h.set_size(egui::vec2(width, 500.0));
            h.run_steps(2);
        }
        h.set_size(egui::vec2(1400.0, 1000.0));
        h.run_steps(3);
        h.get_by_label_contains("CPU:").click();
        h.run_steps(3);
        assert_eq!(h.state().state.tab, Tab::Performance);
        assert!(
            rx.try_iter()
                .all(|command| !matches!(command, UiCommand::Control { .. }))
        );
    }

    #[test]
    fn every_page_survives_a_transient_zero_width_startup_layout() {
        let (mut h, _) = overview_app(data());
        crate::inventory::set_test_inventory(&h.ctx, Some(Ok(b"[]")));
        h.state_mut().state.autostart = Some(false);
        h.state_mut().state.prefer_administrator = Some(false);
        for (tab, _, _) in NAV {
            h.state_mut().state.tab = tab;
            h.set_size(egui::vec2(0.0, 500.0));
            h.run_steps(2);
            h.set_size(egui::vec2(1300.0, 850.0));
            h.run_steps(2);
        }
    }

    fn saved_config(rx: &std::sync::mpsc::Receiver<UiCommand>) -> Option<wtm_policy::Config> {
        rx.try_iter().find_map(|c| match c {
            UiCommand::SaveConfig { toml: t, .. } => {
                Some(wtm_policy::Config::from_toml(&t).unwrap())
            }
            _ => None,
        })
    }

    #[test]
    fn overview_turns_protection_on_and_picks_a_level() {
        let mut d = data();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        d.config = Some(Ok((
            "config.toml".into(),
            "dry_run = true\nblock = [\"x.exe\"]\n[[limit]]\nname = \"beta.exe\"\ncpu_cores = 1.5\n".into(),
        )));
        let (mut h, rx) = overview_app(d);
        assert_eq!(h.state().state.tab, Tab::Overview);
        assert!(h.query_by_label_contains("Monitoring only").is_some());
        assert!(
            h.query_by_label_contains("alpha.exe is in use and never throttled")
                .is_some()
        );
        assert!(h.query_by_label_contains("1 programs blocked").is_some());
        assert!(
            h.query_by_label_contains("1 app limits covering 1 processes")
                .is_some()
        );
        assert!(
            h.query_by_label_contains("Governor: priority below normal")
                .is_some()
        );

        h.get_by_label("Turn protection on").click();
        h.run_steps(2);
        let enforced = saved_config(&rx).expect("saved");
        assert!(!enforced.dry_run);
        assert!(!enforced.memory_guard.enabled);

        h.get_by_label("Strict").click();
        h.run_steps(2);
        let c = saved_config(&rx).expect("saved");
        assert_eq!(
            wtm_policy::Preset::of(&c.governor),
            Some(wtm_policy::Preset::Strict)
        );
        // The current level does nothing when clicked again.
        h.get_by_label("Balanced").click();
        h.run_steps(2);
        assert!(saved_config(&rx).is_none());

        // Quick actions on the busiest app, behind its "⋯" menu.
        h.get_all_by_label("⋯").next().unwrap().click();
        h.run_steps(2);
        h.get_by_label("Efficiency mode").click();
        h.run_steps(2);
        assert!(rx.try_iter().any(|c| matches!(
            c,
            UiCommand::Control {
                command: Command::EcoQos(wtm_core::control::EcoQos::On),
                ..
            }
        )));
        h.get_all_by_label("⋯").next().unwrap().click();
        h.run_steps(2);
        h.get_by_label("Free memory").click();
        h.run_steps(2);
        assert!(rx.try_iter().any(|c| matches!(
            c,
            UiCommand::Control {
                command: Command::TrimMemory,
                ..
            }
        )));
        assert!(
            h.query_by_label_contains("1 process limited right now")
                .is_some()
        );
        assert!(
            h.query_by_label_contains("memory guard above 90% RAM")
                .is_none()
        );
        h.get_all_by_label("Details").next().unwrap().click();
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Processes);
        assert!(h.state().state.processes.selected.is_some());
    }

    #[test]
    fn overview_explains_missing_service_and_bad_configs() {
        // Local mode: no service.
        let (h, _rx) = overview_app(data());
        assert!(
            h.query_by_label_contains("service is not running")
                .is_some()
        );
        drop(h);

        let mut d = data();
        d.mode = Mode::Service {
            admin: false,
            verified: true,
        };
        d.config = Some(Ok((
            "c".into(),
            "dry_run = false\n[governor]\nhigh_cpu_percent = 85.0\n".into(),
        )));
        // Already elevated: a restart would change nothing, so none is
        // offered (the status bar's own button hides too).
        d.elevated = true;
        let (mut h, rx) = overview_app(d);
        assert!(h.query_by_label_contains("Protection is on").is_some());
        assert!(h.query_by_label("Custom (edited in Settings)").is_some());
        assert!(
            h.query_by_label("Changing it needs administrator rights.")
                .is_some()
        );
        assert!(h.query_by_label("Restart as administrator").is_none());
        // Not elevated: offered here and in the status bar.
        h.state().backend.data().elevated = false;
        h.run_steps(2);
        rx.try_iter().for_each(drop);
        h.get_all_by_label("Restart as administrator")
            .next()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(
            rx.try_iter()
                .any(|c| matches!(c, UiCommand::RestartElevated))
        );
        h.get_all_by_label("⋯").next().unwrap().click();
        h.run_steps(2);
        h.get_by_label("Limit…").click();
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Limits);
        drop(h);

        let mut d = data();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        d.config = Some(Ok(("c".into(), "dry_run = 3".into())));
        let (h, _rx) = overview_app(d);
        assert!(
            h.query_by_label_contains("configuration is invalid")
                .is_some()
        );
        drop(h);

        // No snapshot and no events yet.
        let mut d = data();
        d.snapshot = None;
        d.events.clear();
        let (h, _rx) = overview_app(d);
        assert!(h.query_by_label_contains("Nothing yet").is_some());
    }

    #[test]
    fn about_tab_is_reachable() {
        let (mut h, _rx) = overview_app(data());
        nav_to(&mut h, "About");
        h.run_steps(2);
        assert!(
            h.query_by_label("Maintained by OXOGNET OÜ, Estonia.")
                .is_some()
        );
    }

    #[test]
    fn delete_in_search_does_not_offer_to_end_the_selected_process() {
        let (mut h, _rx) = kill_app(Tab::Processes);
        h.state_mut().state.processes.selected = Some(ProcessRef::from(&crate::ui_tests::proc(
            100,
            4,
            "alpha.exe",
            20.0,
        )));
        h.run_steps(2);
        // Control: Delete from the table still asks before ending anything.
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        assert!(h.state().state.confirm.is_some());
        h.get_by_label("Cancel").click();
        h.run_steps(2);

        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::F);
        h.run_steps(2);
        h.key_press(egui::Key::Delete);
        h.run_steps(2);
        assert!(
            h.state().state.confirm.is_none(),
            "Delete belongs to the search field while editing"
        );
    }

    #[test]
    fn ctrl_tab_goes_through_the_pages_and_escape_closes_the_details() {
        let (mut h, _rx) = kill_app(Tab::Processes);
        h.run();
        h.get_by_label("alpha.exe").click();
        h.run_steps(2);
        assert!(h.state().state.processes.selected.is_some());
        h.key_press(egui::Key::Escape);
        h.run_steps(2);
        assert!(h.state().state.processes.selected.is_none());
        h.key_press_modifiers(egui::Modifiers::COMMAND, egui::Key::Tab);
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Performance);
        h.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Tab,
        );
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Processes);
        // From the first page back to the last.
        h.state_mut().state.tab = Tab::Overview;
        h.key_press_modifiers(
            egui::Modifiers::COMMAND | egui::Modifiers::SHIFT,
            egui::Key::Tab,
        );
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::About);
    }

    #[test]
    fn event_search_and_full_message_details_work_in_compact_and_wide_themes() {
        use crate::event_rows::Source::Service;
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            for size in [[820.0, 500.0], [1440.0, 1000.0]] {
                let mut d = data();
                d.events[0].message =
                    "A detailed diagnostic with a path C:\\Apps\\alpha.exe and a reason. "
                        .repeat(6);
                let message = d.events[0].message.clone();
                let mut h = Harness::builder()
                    .allow_missing_glyphs()
                    .with_size(size)
                    .build_ui_state(
                        |ui, (d, view): &mut (Data, EventsView)| {
                            crate::theme::apply(ui.ctx());
                            ui.ctx().set_theme(theme);
                            let _ = events(ui, d, view);
                        },
                        (d, EventsView::default()),
                    );
                h.run();
                for query in ["ALPHA.EXE", "100", "detailed diagnostic"] {
                    h.state_mut().1.search = query.into();
                    h.run();
                    assert!(h.query_by_label("1 of 1 event").is_some());
                }
                h.state_mut().1.search = "no-such-event".into();
                h.run();
                assert!(h.query_by_label("0 of 1 event").is_some());
                h.get_by_label("Clear search").click();
                h.run();
                assert!(h.state().1.search.is_empty());
                h.get_by_label(&message).focus();
                h.run();
                h.key_press(egui::Key::Enter);
                h.run();
                assert_eq!(h.state().1.selected, Some((Service, 1, 1_700_000_000_000)));
                assert!(h.query_by_label("Event details").is_some());
                h.get_by_label("Copy message").click();
                h.run_steps(1);
                assert!(h.output().platform_output.commands.iter().any(|command|
                    matches!(command, egui::OutputCommand::CopyText(text) if text == &message)),
                    "copy emits the entire message rather than its clipped table text");
                h.run();
                assert!(h.query_by_label("Event details").is_some());
                h.state_mut().1.search = "no-such-event".into();
                h.run();
                assert!(
                    h.query_by_label("Event details").is_some(),
                    "filtering keeps the open diagnostic"
                );
                h.get_by_label("Clear search").click();
                h.run();
                h.get_by_label("Close details").click();
                h.run();
                assert_eq!(h.state().1.selected, None);
                h.state_mut().1.selected = Some((Service, 1, 1_700_000_000_000));
                h.state_mut().0.events[0].id = 2;
                h.run();
                assert_eq!(
                    h.state().1.selected,
                    None,
                    "eviction also clears details in a nonempty buffer"
                );
                h.state_mut().1.selected = Some((Service, 2, 1_700_000_000_000));
                h.state_mut().0.events[0].unix_ms += 1;
                h.run();
                assert_eq!(
                    h.state().1.selected,
                    None,
                    "reused IDs after a restart cannot replace an open diagnostic"
                );
                h.state_mut().1.selected = Some((Service, 2, 1_700_000_000_001));
                h.state_mut().0.events.clear();
                h.run();
                assert_eq!(
                    h.state().1.selected,
                    None,
                    "evicted events leave no stale detail"
                );
                assert!(h.query_by_label("No events yet.").is_some());
            }
        }
    }

    /// The Events page with the intents it asked for, as text.
    fn events_page(d: Data) -> Harness<'static, (Data, EventsView, Vec<String>)> {
        Harness::builder()
            .allow_missing_glyphs()
            .with_size([1100.0, 700.0])
            .build_ui_state(
                |ui, (d, view, asked): &mut (Data, EventsView, Vec<String>)| {
                    for intent in events(ui, d, view) {
                        asked.push(match intent {
                            Intent::ShowContainers => "containers".into(),
                            Intent::ShowSensors => "sensors".into(),
                            Intent::Reveal(p) => format!("reveal {} {}", p.pid, p.name),
                            _ => "other".into(),
                        });
                    }
                },
                (d, EventsView::default(), Vec::new()),
            )
    }

    #[test]
    fn events_list_container_alerts_and_sensor_changes_with_their_source() {
        use crate::container_alerts::{Kind, Notice, Resource};
        use crate::event_rows::Source;
        let mut d = data();
        d.events.push_back(wtm_ipc::Event {
            id: 2,
            unix_ms: 1_700_000_000_500,
            level: EventLevel::Warn,
            pid: None,
            name: None,
            message: "Cooling CPU Fan: back on hardware automatic, its temperature sensor is missing or stale".into(),
            notify: false,
        });
        d.container_alerts.notices.push_back(Notice {
            at: std::time::UNIX_EPOCH + Duration::from_millis(1_700_000_000_200),
            name: "web-0".into(),
            kind: Kind::Above {
                resource: Resource::Memory,
                share: 95.0,
                docker: None,
                lasted: Duration::from_secs(60),
            },
        });
        let mut h = events_page(d);
        h.run();
        assert!(h.query_by_label("3 of 3 events").is_some());
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Docker")
            .click();
        h.run();
        assert_eq!(h.state().1.source, Some(Source::Docker));
        assert!(h.query_by_label("1 of 3 events").is_some());
        let notice = h.state().0.container_alerts.notices[0].text();
        h.get_by_label(&notice).click();
        h.run();
        assert!(
            h.query_by_label_contains("Noticed by this window's Docker reader")
                .is_some()
        );
        h.get_by_label("Show in Containers").click();
        h.run();
        assert_eq!(h.state().2, ["containers"]);
        assert!(h.query_by_label("Show process").is_none());

        // A cooling change from the service opens Sensors & cooling.
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Service")
            .click();
        h.run();
        assert!(h.query_by_label("2 of 3 events").is_some());
        assert!(
            h.query_by_label("Event details").is_some(),
            "filtering keeps the open detail"
        );
        h.get_by_label_contains("Cooling CPU Fan").click();
        h.run();
        assert!(
            h.query_by_label_contains("lasted about six seconds")
                .is_some()
        );
        assert!(
            h.query_by_label_contains("Logged by the RustWTM service")
                .is_some()
        );
        h.get_by_label("Show sensors").click();
        h.run();
        assert_eq!(h.state().2, ["containers", "sensors"]);

        // A governor decision about a process that still runs.
        h.get_by_label("Governor: priority below normal").click();
        h.run();
        h.get_by_label("Show process").click();
        h.run();
        assert_eq!(h.state().2.last().unwrap(), "reveal 100 alpha.exe");
        assert!(h.query_by_label("Show sensors").is_none());
    }

    #[test]
    fn events_list_temperature_alerts_and_lead_to_the_sensors() {
        use crate::temperature_alerts::{Kind, Notice};
        let mut d = data();
        d.temperature_alerts.notices.push_back(Notice {
            at: std::time::UNIX_EPOCH + Duration::from_millis(1_700_000_000_200),
            device: "GeForce".into(),
            kind: Kind::Hot {
                celsius: 91.0,
                limit: 85.0,
                lasted: Duration::from_secs(60),
            },
        });
        let text = d.temperature_alerts.notices[0].text();
        let mut h = events_page(d);
        h.run();
        h.get_by_role_and_label(egui::accesskit::Role::Button, "Sensors")
            .click();
        h.run();
        assert!(h.query_by_label("1 of 2 events").is_some());
        h.get_by_label(&text).click();
        h.run();
        assert!(
            h.query_by_label_contains("Noticed by this window's temperature alerts")
                .is_some()
        );
        // That is about the service's own sensor lines.
        assert!(
            h.query_by_label_contains("lasted about six seconds")
                .is_none()
        );
        h.get_by_label("Show sensors").click();
        h.run();
        assert_eq!(h.state().2, ["sensors"]);
    }

    #[test]
    fn an_event_about_an_ended_process_does_not_reveal_a_new_one_with_its_pid() {
        let mut d = data();
        d.events[0].name = Some("ended.exe".into());
        let mut h = events_page(d);
        h.run();
        h.get_by_label("Governor: priority below normal").click();
        h.run();
        assert!(h.query_by_label("Show process").is_none());
        assert!(
            h.query_by_label("The process is no longer running.")
                .is_some()
        );
    }

    #[test]
    fn container_alerts_alone_fill_the_events_page_and_the_chart_markers() {
        let mut d = timeline_fixture(true);
        d.container_alerts
            .notices
            .push_back(crate::container_alerts::Notice {
                at: std::time::UNIX_EPOCH + Duration::from_millis(1_700_000_250_000),
                name: "web-0".into(),
                kind: crate::container_alerts::Kind::Stopped,
            });
        let text = d.container_alerts.notices[0].text();
        let (mut h, _) = overview_app(d);
        h.state_mut().state.tab = Tab::Performance;
        h.run_steps(3);
        h.get_by_label("Recent events in view (1)").click();
        h.run_steps(2);
        h.get_by_label_contains(&format!("Docker · {text}")).click();
        h.run_steps(2);
        assert_eq!(h.state().state.charts.cursor, Some(1_700_000_250_000));
        h.state_mut().state.tab = Tab::Events;
        h.run_steps(2);
        assert!(h.query_by_label("No events yet.").is_none());
        assert!(h.query_by_label(&text).is_some());
    }

    #[test]
    fn event_search_matches_the_displayed_translation() {
        let _language = crate::i18n::scope(crate::i18n::Language::Turkish);
        let mut d = data();
        d.events[0].message =
            "Governor: priority BelowNormal (system CPU 98%, process at 40.0% (step 1/3))".into();
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 500.0])
            .build_ui_state(
                |ui, (d, view): &mut (Data, EventsView)| {
                    let _ = events(ui, d, view);
                },
                (d, EventsView::default()),
            );
        let translated = crate::i18n::message(&h.state().0.events[0].message).into_owned();
        assert_ne!(
            translated,
            h.state().0.events[0].message,
            "fixture must exercise translated text"
        );
        h.state_mut().1.search = translated.to_lowercase();
        h.run();
        assert!(
            h.query_by_label(&crate::i18n::format(
                "{0} of {1} events",
                &["1".into(), "1".into()]
            ))
            .is_some()
        );
        h.state_mut().1.level = Some(EventLevel::Error);
        h.run();
        assert!(
            h.query_by_label(&crate::i18n::format(
                "{0} of {1} events",
                &["0".into(), "1".into()]
            ))
            .is_some()
        );
    }

    #[test]
    fn events_filter_by_level_and_stale_data_is_flagged_in_the_status_bar() {
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1000.0, 600.0])
            .build_ui_state(
                |ui, (d, view): &mut (Data, EventsView)| {
                    events(ui, d, view);
                    mode_badge(
                        ui,
                        Mode::Service {
                            admin: true,
                            verified: true,
                        },
                        crate::backend::ServiceProblem::NotRunning,
                        Some(Some(Duration::from_secs(42))),
                    );
                },
                (data(), EventsView::default()),
            );
        h.run();
        let count = h.state().0.events.len();
        let total = count.to_string();
        let noun = if count == 1 { "event" } else { "events" };
        assert!(
            h.query_by_label(&format!("{total} of {total} {noun}"))
                .is_some()
        );
        assert!(h.query_by_label("● Service · no data for 42 s").is_some());
        h.get_by_label("Errors").click();
        h.run();
        assert_eq!(h.state().1.level, Some(EventLevel::Error));
        assert!(h.query_by_label("No events of this kind").is_some());
        h.get_by_label("All events").click();
        h.run();
        assert!(h.query_by_label("No events of this kind").is_none());
    }

    #[test]
    fn process_details_can_be_closed_and_themes_can_be_changed() {
        let (mut h, _rx) = kill_app(Tab::Processes);
        h.run();
        h.get_by_label("alpha.exe").click();
        h.run_steps(2);
        assert!(h.state().state.processes.selected.is_some());
        h.get_by_label("Close details").click();
        h.run_steps(2);
        assert!(h.state().state.processes.selected.is_none());
        nav_to(&mut h, "Settings");
        h.run_steps(2);
        h.get_by_label("Light").click();
        h.run_steps(2);
        assert_eq!(h.ctx.theme(), egui::Theme::Light);
        h.get_by_label("Dark").click();
        h.run_steps(2);
        assert_eq!(h.ctx.theme(), egui::Theme::Dark);
        h.get_by_label("System").click();
        h.run_steps(2);
        assert_eq!(
            h.ctx.options(|o| o.theme_preference),
            egui::ThemePreference::System
        );
    }

    #[test]
    fn process_resource_cards_navigate_and_the_preference_survives_restart() {
        for (label, resource) in [
            ("CPU: 42%", crate::overview::Resource::Cpu),
            ("Memory: 8.0 GiB", crate::overview::Resource::Memory),
            ("GPU: 12%", crate::overview::Resource::Gpu),
        ] {
            let (mut h, rx) = kill_app(Tab::Processes);
            h.run_steps(2);
            h.get_by_role_and_label(egui::accesskit::Role::Button, label)
                .click();
            h.run_steps(2);
            assert_eq!(h.state().state.tab, Tab::Performance);
            assert!(
                rx.try_iter()
                    .all(|c| !matches!(c, UiCommand::Control { .. }))
            );
            // The navigation focus is consumed by the Performance renderer.
            assert_eq!(h.state().state.performance_focus, None, "{resource:?}");
        }
        let (mut h, _) = kill_app(Tab::Settings);
        h.run_steps(2);
        h.get_by_label("Show resource cards above processes")
            .click();
        h.run_steps(2);
        assert!(!h.state().state.resource_strip);
        let encoded = serde_json::to_string(&h.state().state.prefs()).unwrap();
        let mut restored = UiState::default();
        restored.apply(serde_json::from_str(&encoded).unwrap());
        assert!(!restored.resource_strip);
        let old: Prefs = serde_json::from_str("{}").unwrap();
        assert!(old.resource_strip, "older preferences receive the default");
    }

    #[test]
    fn process_resource_cards_wait_for_a_sample_and_keep_selection_on_navigation() {
        let (mut h, _) = kill_app(Tab::Processes);
        h.state().backend.data().snapshot = None;
        h.run_steps(2);
        assert!(h.query_by_label("Loading processes…").is_some());
        assert!(h.query_by_label("CPU: 42%").is_none());
        h.state().backend.data().snapshot = Some(std::sync::Arc::new(crate::ui_tests::snapshot()));
        h.run_steps(2);
        h.get_by_label("alpha.exe").click();
        h.run_steps(2);
        let selected = h.state().state.processes.selected.clone();
        assert!(h.query_by_label("Process inspector").is_some());
        h.get_by_role_and_label(egui::accesskit::Role::Button, "CPU: 42%")
            .click();
        h.run_steps(2);
        assert_eq!(h.state().state.processes.selected, selected);
    }

    #[test]
    fn compact_process_inspection_keeps_filters_and_actions_reachable() {
        let (backend, rx) = Backend::offline(data());
        let selected = ProcessRef::from(&crate::ui_tests::snapshot().processes[2]);
        let mut state = UiState {
            tab: Tab::Processes,
            check_updates: false,
            ..Default::default()
        };
        state.processes.selected = Some(selected.clone());
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 500.0])
            .build_eframe(|_| App {
                backend,
                state,
                tray: None,
                frames: Default::default(),
            });
        h.run_steps(3);
        h.get_by_label("All processes").click();
        h.run_steps(2);
        h.get_by_label("High CPU").click();
        h.run_steps(2);
        assert_eq!(
            h.state().state.processes.filter,
            crate::processes::QuickFilter::Cpu
        );
        assert_eq!(h.state().state.processes.selected.as_ref(), Some(&selected));
        let action = h.get_by_label("More actions");
        assert!(action.rect().max.y < 440.0);
        action.click();
        h.run_steps(2);
        h.get_by_label("Suspend").click();
        h.run_steps(2);
        // Suspending freezes the program, so it is confirmed first.
        assert!(!rx.try_iter().any(|c| matches!(
            c,
            UiCommand::Control {
                command: Command::Suspend,
                ..
            }
        )));
        assert_eq!(
            h.state().state.confirm.as_ref().map(|c| c.1),
            Some(Command::Suspend)
        );
        // The dialog appears on the frame after the request.
        h.run();
        h.get_all_by_role_and_label(egui::accesskit::Role::Button, "Suspend")
            .last()
            .unwrap()
            .click();
        h.run_steps(2);
        assert!(rx.try_iter().any(|c| matches!(c, UiCommand::Control { target, command: Command::Suspend } if target == selected)));
    }

    #[test]
    fn navigation_collapses_to_icons_by_choice_or_on_narrow_windows() {
        let (mut h, _rx) = overview_app(data());
        assert!(
            h.query_by_label("RustWTM").is_some(),
            "labels shown on wide windows"
        );
        h.get_by_label("«").click();
        h.run_steps(2);
        assert_eq!(h.state().state.nav_collapsed, Some(true));
        // Painted icons retain their full accessible names when collapsed.
        nav_to(&mut h, "Settings");
        h.run_steps(2);
        assert_eq!(h.state().state.tab, Tab::Settings);
        h.get_by_label("»").click();
        h.run_steps(2);
        assert_eq!(h.state().state.nav_collapsed, Some(false));
        drop(h);

        let (backend, _rx) = Backend::offline(data());
        let h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([900.0, 700.0])
            .build_eframe(|_| App {
                backend,
                state: UiState::default(),
                tray: None,
                frames: Default::default(),
            });
        let mut h = h;
        h.run_steps(2);
        assert!(
            h.query_by_label("»").is_some(),
            "narrow windows start collapsed"
        );
    }

    #[test]
    fn pinned_settings_button_stays_at_bottom_left_on_short_and_tall_windows() {
        use crate::preferences::{Density, Display};
        use egui_kittest::kittest::NodeT;
        for (size, collapsed, density, scale) in [
            ([1200.0, 520.0], Some(false), Density::Standard, 100),
            ([1200.0, 1000.0], Some(false), Density::Standard, 100),
            ([900.0, 520.0], Some(true), Density::Standard, 100),
            ([1200.0, 520.0], Some(false), Density::Comfortable, 125),
        ] {
            let (backend, _rx) = Backend::offline(data());
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size(size)
                .build_eframe(move |_| App {
                    backend,
                    state: UiState {
                        language: crate::i18n::Language::English,
                        tab: Tab::Overview,
                        nav_collapsed: collapsed,
                        display: Display {
                            density,
                            scale,
                            ..Display::default()
                        },
                        ..UiState::default()
                    },
                    tray: None,
                    frames: Default::default(),
                });
            h.run_steps(3);
            let bottom = h.ctx.content_rect().bottom();
            let settings = h
                .get_all_by_role(egui::accesskit::Role::Button)
                .find(|n| n.accesskit_node().label().as_deref() == Some("Settings"))
                .expect("pinned Settings button");
            let rect = settings.rect();
            assert!(rect.min.x <= 8.0, "anchored left: {rect:?}");
            assert!(
                rect.max.y >= bottom - 16.0 && rect.max.y <= bottom + 1.0,
                "anchored bottom on {size:?} (bottom={bottom}): {rect:?}"
            );
            if collapsed == Some(true) {
                assert!(
                    rect.max.x <= NAV_RAIL + 1.0,
                    "fits collapsed rail: {rect:?}"
                );
            }
            settings.click();
            h.run_steps(2);
            assert_eq!(h.state().state.tab, Tab::Settings);
        }
    }

    #[test]
    fn language_picker_changes_immediately_and_keeps_the_old_choice_on_save_failure() {
        use crate::i18n::{Language, scope};
        let mut h = Harness::builder().allow_missing_glyphs().build_ui_state(
            |ui, state: &mut UiState| {
                let _language = scope(state.language);
                language_settings(ui, state, |language| {
                    if language == Language::French {
                        Err(std::io::Error::new(
                            std::io::ErrorKind::PermissionDenied,
                            "denied",
                        ))
                    } else {
                        Ok(())
                    }
                });
            },
            UiState {
                language: Language::English,
                ..UiState::default()
            },
        );
        // The list scrolls: bring each choice into view before clicking it.
        let choose = |h: &mut Harness<'_, UiState>, name: &str| {
            h.get_by_role(egui::accesskit::Role::ComboBox).click();
            h.run();
            h.get_by_label(name).scroll_to_me();
            h.run();
            h.get_by_label(name).click();
            h.run();
        };
        choose(&mut h, "Türkçe");
        assert_eq!(h.state().language, Language::Turkish);
        assert!(h.query_by_label("Dil").is_some());
        choose(&mut h, "Français");
        assert_eq!(h.state().language, Language::Turkish);
        assert!(h.query_by_label("Dil kaydedilemedi: denied").is_some());
    }

    #[test]
    fn every_page_renders_in_every_language() {
        use crate::i18n::{Language, scope};
        for language in Language::TRANSLATED {
            let _language = scope(language);
            let mut d = data();
            d.hardware = crate::sensors::fixture();
            let (backend, _rx) = Backend::offline(d);
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([1320.0, 900.0])
                .build_eframe(|cc| {
                    crate::theme::install_fonts(&cc.egui_ctx);
                    App {
                        backend,
                        state: UiState {
                            language,
                            autostart: Some(false),
                            check_updates: false,
                            ..UiState::default()
                        },
                        tray: None,
                        frames: Default::default(),
                    }
                });
            for (tab, _, _) in NAV {
                h.state_mut().state.tab = tab;
                h.run_steps(2);
                assert!(
                    h.query_by_label(tab.subtitle()).is_none(),
                    "{language:?} {tab:?}"
                );
                // The field may start the translation; match its longest literal part.
                let received = crate::i18n::tr("Data measured {0}s ago");
                let literal = received.split("{0}").max_by_key(|p| p.len()).unwrap();
                assert_eq!(
                    h.query_by_label_contains(literal).is_some(),
                    !matches!(tab, Tab::Hardware | Tab::InstalledApps),
                    "{language:?} {tab:?}"
                );
            }
            h.state_mut().backend.data().sample_error =
                Some("The service has not supplied a sample.".into());
            h.run_steps(2);
            assert!(
                h.query_by_label(crate::i18n::tr("Monitoring data is out of date"))
                    .is_some()
            );
            assert!((200.0..=280.0).contains(&nav_width(&h.ctx)));
        }
    }

    #[cfg(feature = "visual-tests")]
    #[test]
    #[ignore = "bounded, opt-in native render of the process header menu"]
    fn render_process_context_review() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/process-context-review");
        std::fs::create_dir_all(&root).unwrap();
        for (name, theme, size) in [
            ("light", egui::Theme::Light, [1440.0, 900.0]),
            ("dark-compact", egui::Theme::Dark, [820.0, 620.0]),
        ] {
            let mut d = data();
            let p = d
                .snapshot
                .as_ref()
                .unwrap()
                .processes
                .iter()
                .find(|p| p.pid == 100)
                .unwrap();
            let path = r"C:\Example\alpha.exe".to_owned();
            d.image_paths.insert((p.pid, p.create_time), path.clone());
            d.descriptions.insert(path, Some("Example Editor".into()));
            let (backend, _commands) = Backend::offline(d);
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size(size)
                .with_theme(theme)
                .build_eframe(|cc| {
                    crate::theme::install_fonts(&cc.egui_ctx);
                    crate::theme::apply(&cc.egui_ctx);
                    cc.egui_ctx.set_theme(theme);
                    App {
                        backend,
                        state: UiState {
                            tab: Tab::Processes,
                            check_updates: false,
                            ..Default::default()
                        },
                        tray: None,
                        frames: Default::default(),
                    }
                });
            crate::inventory::set_test_inventory(&h.ctx, Some(Ok(b"[]")));
            h.run_steps(3);
            assert!(h.query_by_label("Example Editor  alpha.exe").is_some());
            for option in ["Row separators", "Column separators"] {
                egui::Popup::close_all(&h.ctx);
                h.run_steps(2);
                h.get_by_label("Name").click_secondary();
                h.run_steps(2);
                h.get_by_label("Appearance").hover();
                h.run_steps(3);
                h.get_by_label(option).scroll_to_me();
                h.run_steps(2);
                h.get_by_label(option).click();
                h.run_steps(2);
            }
            egui::Popup::close_all(&h.ctx);
            h.run_steps(2);
            h.get_by_label("Name").click_secondary();
            h.run_steps(2);
            assert!(h.query_by_label("Sort ascending").is_some());
            let last = h.get_by_label("Appearance").rect();
            assert!(
                last.min.y >= 0.0 && last.max.y <= size[1],
                "context menu fits {name}: {last:?}"
            );
            let path = root.join(format!("{name}.png"));
            h.render().expect("GPU render").save(&path).unwrap();
            println!("Rendered {}", path.display());
            if name == "light" {
                h.key_press(egui::Key::Escape);
                h.event(egui::Event::PointerMoved(egui::pos2(12.0, 12.0)));
                h.run_steps(3);
                let path = root.join("light-table.png");
                h.render().expect("GPU render").save(&path).unwrap();
                println!("Rendered {}", path.display());
            }
            if name == "dark-compact" {
                egui::Popup::close_all(&h.ctx);
                h.run_steps(2);
                h.get_by_label("Example Editor  alpha.exe")
                    .click_secondary();
                h.run_steps(3);
                for label in ["Details", "Diagnostics"] {
                    let rect = h.get_by_label(label).rect();
                    assert!(
                        rect.min.y >= 0.0 && rect.max.y <= size[1],
                        "process menu fits: {label} {rect:?}"
                    );
                    assert_eq!(
                        h.ctx.layer_id_at(rect.center()).map(|layer| layer.order),
                        Some(egui::Order::Foreground),
                        "process action is inside the popup: {label}"
                    );
                }
                let path = root.join("dark-compact-process.png");
                h.render().expect("GPU render").save(&path).unwrap();
                println!("Rendered {}", path.display());
            }
        }
    }

    #[cfg(feature = "visual-tests")]
    #[test]
    #[ignore = "bounded native review of headerless workspaces and full-width settings"]
    fn render_headerless_workspace_review() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/headerless-workspace-review");
        std::fs::create_dir_all(&root).unwrap();
        for (tab, page, theme, size, name) in [
            (
                Tab::Settings,
                crate::settings::Page::Appearance,
                egui::Theme::Light,
                [1920.0, 1000.0],
                "appearance-wide-light",
            ),
            (
                Tab::Settings,
                crate::settings::Page::Service,
                egui::Theme::Dark,
                [1440.0, 900.0],
                "service-wide-dark",
            ),
            (
                Tab::Settings,
                crate::settings::Page::File,
                egui::Theme::Light,
                [820.0, 620.0],
                "file-compact-light",
            ),
            (
                Tab::Processes,
                crate::settings::Page::Appearance,
                egui::Theme::Dark,
                [1440.0, 900.0],
                "processes-wide-dark",
            ),
        ] {
            let mut data = data();
            data.mode = Mode::Service {
                admin: true,
                verified: true,
            };
            data.elevated = true;
            data.config = Some(Ok((
                "config.toml".into(),
                wtm_policy::DEFAULT_CONFIG_TOML.into(),
            )));
            let (backend, _commands) = Backend::offline(data);
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size(size)
                .with_theme(theme)
                .build_eframe(|cc| {
                    crate::theme::install_fonts(&cc.egui_ctx);
                    crate::theme::apply(&cc.egui_ctx);
                    cc.egui_ctx.set_theme(theme);
                    let mut state = UiState {
                        tab,
                        autostart: Some(false),
                        prefer_administrator: Some(false),
                        check_updates: false,
                        ..Default::default()
                    };
                    state.config.page = page;
                    App {
                        backend,
                        state,
                        tray: None,
                        frames: Default::default(),
                    }
                });
            crate::inventory::set_test_inventory(&h.ctx, Some(Ok(b"[]")));
            h.run_steps(3);
            assert!(h.query_by_label(tab.subtitle()).is_none());
            if tab == Tab::Processes {
                let rect = h.get_by_label("Inspector").rect();
                assert!(
                    rect.min.y > size[1] * 0.8 && rect.max.y <= size[1],
                    "Inspector is reachable in the footer: {rect:?}"
                );
            }
            let path = root.join(format!("{name}.png"));
            h.render().expect("GPU render").save(&path).unwrap();
            println!("Rendered {}", path.display());
        }
    }

    #[cfg(feature = "visual-tests")]
    #[test]
    #[ignore = "bounded native review of table density and appearance controls"]
    fn render_table_pages_review() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/table-pages-review");
        std::fs::create_dir_all(&root).unwrap();
        for (tab, theme, size, density, name) in [
            (
                Tab::InstalledApps,
                egui::Theme::Light,
                [1440.0, 900.0],
                crate::preferences::Density::Compact,
                "applications-compact-light",
            ),
            (
                Tab::Containers,
                egui::Theme::Dark,
                [1440.0, 900.0],
                crate::preferences::Density::Comfortable,
                "containers-comfortable-dark",
            ),
            (
                Tab::Settings,
                egui::Theme::Light,
                [820.0, 620.0],
                crate::preferences::Density::Standard,
                "appearance-compact-light",
            ),
            (
                Tab::Startup,
                egui::Theme::Dark,
                [820.0, 620.0],
                crate::preferences::Density::Standard,
                "startup-compact-dark",
            ),
        ] {
            let mut data = data();
            data.docker = std::sync::Arc::new(crate::containers::fixture());
            if tab == Tab::Startup {
                let entries = data.startup.as_mut().unwrap();
                let mut backup = entries[0].clone();
                backup.name = "Backup agent".into();
                backup.command = r"C:\Tools\backup.exe --background".into();
                backup.enabled = false;
                let mut helper = entries[0].clone();
                helper.name = "Hardware helper".into();
                helper.command = r"C:\Tools\hardware.exe /quiet".into();
                helper.scope = wtm_core::startup::StartupScope::AllUsers;
                entries.extend([backup, helper]);
            }
            let (backend, _commands) = Backend::offline(data);
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size(size)
                .with_theme(theme)
                .build_eframe(|cc| {
                    crate::theme::install_fonts(&cc.egui_ctx);
                    crate::theme::apply(&cc.egui_ctx);
                    cc.egui_ctx.set_theme(theme);
                    let mut state = UiState {
                        tab,
                        installed_apps: crate::installed_apps::fixture(),
                        autostart: Some(false),
                        prefer_administrator: Some(false),
                        check_updates: false,
                        ..Default::default()
                    };
                    state.display.density = density;
                    state.config.page = crate::settings::Page::Appearance;
                    App {
                        backend,
                        state,
                        tray: None,
                        frames: Default::default(),
                    }
                });
            crate::inventory::set_test_inventory(&h.ctx, Some(Ok(b"[]")));
            h.state_mut().state.tab = Tab::Settings;
            h.run_steps(3);
            for label in ["Row separators", "Column separators"] {
                h.get_by_label(label).click();
                h.run_steps(2);
            }
            h.state_mut().state.tab = tab;
            h.run_steps(3);
            if tab == Tab::Containers {
                h.get_by_label("12.5%").click();
                h.run_steps(2);
            }
            if tab == Tab::Settings {
                for label in ["Row separators", "Column separators"] {
                    let rect = h.get_by_label(label).rect();
                    assert!(
                        rect.min.y >= 0.0 && rect.max.y <= size[1],
                        "appearance control fits: {label}"
                    );
                }
            }
            h.event(egui::Event::PointerMoved(egui::pos2(0.0, 0.0)));
            h.run_steps(2);
            let path = root.join(format!("{name}.png"));
            h.render().expect("GPU render").save(&path).unwrap();
            println!("Rendered {}", path.display());
            if tab == Tab::Startup {
                h.get_by_role_and_label(egui::accesskit::Role::Button, "Disabled")
                    .click();
                h.run_steps(2);
                assert!(h.query_by_label("Backup agent").is_some());
                assert!(h.query_by_label("Updater").is_none());
                let path = root.join("startup-disabled-compact-dark.png");
                h.render().expect("GPU render").save(&path).unwrap();
                println!("Rendered {}", path.display());
            }
        }
    }

    /// New product workspaces use synthetic data and never start a native query.
    #[test]
    fn render_product_expansion_review() {
        // Headless coverage remains complete. Keep native driver allocations
        // bounded on the developer desktop; full GPU matrices belong in a VM.
        #[cfg(feature = "visual-tests")]
        let capture_limit = if std::env::var("RUSTWTM_VISUAL_VM").as_deref() == Ok("1") {
            usize::MAX
        } else {
            4
        };
        #[cfg(feature = "visual-tests")]
        let mut captures = 0;
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../target/product-expansion-review");
        std::fs::create_dir_all(&root).unwrap();
        let only = std::env::var("WTM_EXPANSION_LANGS").ok();
        let pages = std::env::var("WTM_EXPANSION_PAGES").ok();
        let cases = std::env::var("WTM_EXPANSION_CASES").ok();
        for language in crate::i18n::Language::TRANSLATED {
            let code = language.code();
            let wanted = only
                .as_ref()
                .map_or(["en", "tr", "de", "fr", "es"].contains(&code), |o| {
                    o.split(',').any(|c| c == code)
                });
            if !wanted {
                continue;
            }
            let _language = crate::i18n::scope(language);
            for (tone, theme) in [("light", egui::Theme::Light), ("dark", egui::Theme::Dark)] {
                for (width, size) in [("wide", [1440.0, 1000.0]), ("compact", [820.0, 640.0])] {
                    for page in [
                        "disk",
                        "disk-details",
                        "gpu",
                        "memory",
                        "network",
                        "battery",
                        "store",
                        "updates",
                        "update-review",
                        "incidents",
                        "file-owners",
                        "rules",
                        "welcome",
                        "shortcuts",
                    ] {
                        if pages
                            .as_ref()
                            .is_some_and(|wanted| !wanted.split(',').any(|p| p == page))
                        {
                            continue;
                        }
                        if cases.as_ref().is_some_and(|wanted| {
                            let case = format!("{tone}:{width}:{page}");
                            !wanted.split(',').any(|c| c == case)
                        }) {
                            continue;
                        }
                        #[cfg(feature = "visual-tests")]
                        {
                            if captures >= capture_limit {
                                println!(
                                    "Local GPU review bounded at {capture_limit} captures. Run the complete matrix only in a disposable VM with RUSTWTM_VISUAL_VM=1; regular headless tests retain full coverage."
                                );
                                return;
                            }
                            captures += 1;
                        }
                        let mut d = data();
                        d.config = Some(Ok(("synthetic fixture".into(), String::new())));
                        let (backend, _commands) = Backend::offline(d);
                        let mut state = UiState {
                            language,
                            check_updates: false,
                            ..Default::default()
                        };
                        match page {
                            "disk" | "disk-details" | "gpu" | "memory" | "network" | "battery" => {
                                state.tab = Tab::Hardware;
                                state.hardware_devices = true;
                                state.devices = crate::devices::View::fixture_for(match page {
                                    "disk" => "Disk",
                                    "disk-details" => "DiskDetails",
                                    "gpu" => "GPU",
                                    "memory" => "Memory",
                                    "network" => "Network",
                                    _ => "Battery",
                                });
                            }
                            "store" | "updates" | "update-review" => {
                                state.tab = Tab::InstalledApps;
                                state.applications_page = if page == "store" { 1 } else { 2 };
                                state.packages =
                                    crate::packages::View::fixture(page == "update-review");
                            }
                            "incidents" => {
                                state.tab = Tab::History;
                                state.history_incidents = true;
                                state.incidents = crate::incidents::View::fixture();
                            }
                            "file-owners" => {
                                state.tab = Tab::Disks;
                                state.disks_locks = true;
                                state.file_locks = crate::file_locks::View::fixture();
                            }
                            "rules" => {
                                state.tab = Tab::Governor;
                                state.governor_rules = true;
                                state.rules = crate::rules::View::fixture();
                            }
                            "welcome" => state.experience.guide = true,
                            "shortcuts" => state.experience.help = true,
                            _ => unreachable!(),
                        }
                        let mut h = Harness::builder()
                            .allow_missing_glyphs()
                            .with_size(size)
                            .with_theme(theme)
                            .build_eframe(|cc| {
                                crate::theme::install_fonts(&cc.egui_ctx);
                                crate::theme::apply(&cc.egui_ctx);
                                cc.egui_ctx.set_theme(theme);
                                App {
                                    backend,
                                    state,
                                    tray: None,
                                    frames: Default::default(),
                                }
                            });
                        h.run_steps(3);
                        let path = root.join(format!("{code}-{tone}-{width}-{page}.png"));
                        #[cfg(feature = "visual-tests")]
                        {
                            h.render().expect("GPU render").save(&path).unwrap();
                            println!("Rendered {}", path.display());
                        }
                        #[cfg(not(feature = "visual-tests"))]
                        let _ = path;
                    }
                }
            }
        }
    }

    fn reveal_task_manager_control(h: &mut Harness<'_, App>) -> egui::Rect {
        // Later settings may extend the page below this card. Ask the actual
        // accessible control to scroll into view instead of scrolling to the end.
        // The switch and its row carry the name; after a scroll to the end
        // both can be in the tree, and either one locates the card.
        let label = crate::i18n::tr("Use RustWTM for Ctrl+Shift+Esc");
        h.get_all_by_label(label).next().unwrap().scroll_to_me();
        h.run_steps(20);
        h.get_all_by_label(label).next().unwrap().rect()
    }

    #[test]
    fn task_manager_control_is_reachable_in_compact_settings() {
        let mut d = data();
        d.mode = Mode::Service {
            admin: true,
            verified: true,
        };
        d.elevated = true;
        d.task_manager = Some(Ok(wtm_core::task_manager::State::Windows));
        let (backend, _rx) = Backend::offline(d);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([820.0, 500.0])
            .with_theme(egui::Theme::Dark)
            .build_eframe(|cc| {
                crate::theme::install_fonts(&cc.egui_ctx);
                crate::theme::apply(&cc.egui_ctx);
                App {
                    backend,
                    state: UiState {
                        tab: Tab::Settings,
                        autostart: Some(false),
                        prefer_administrator: Some(false),
                        check_updates: false,
                        ..Default::default()
                    },
                    tray: None,
                    frames: Default::default(),
                }
            });
        h.run_steps(3);
        let checkbox = reveal_task_manager_control(&mut h);
        assert!(
            checkbox.min.y >= 0.0 && checkbox.max.y < 500.0,
            "integration setting is reachable: {checkbox:?}"
        );
    }

    /// Reproducible product screenshots, without connecting to or controlling
    /// the host. Run with `--features visual-tests render_release_review`.
    #[cfg(feature = "visual-tests")]
    #[test]
    fn render_release_review() {
        fn capture(h: &mut Harness<'_, App>, path: &std::path::Path) {
            // Each fixture represents a current snapshot. GPU capture duration
            // must not accidentally dim later pages as stale/offline.
            h.state().backend.data().sample_received_at = Some(Instant::now());
            h.run_steps(2);
            h.render().expect("GPU render").save(path).unwrap();
        }
        let root = std::env::var_os("WTM_REVIEW_OUTPUT")
            .map(std::path::PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/visual-review")
            });
        let dpi = std::env::var("WTM_REVIEW_DPI")
            .ok()
            .map(|v| v.parse::<f32>().expect("numeric WTM_REVIEW_DPI"))
            .unwrap_or(1.0);
        assert!((1.0..=2.0).contains(&dpi));
        let root = if dpi == 1.0 {
            root
        } else {
            root.join(format!("dpi-{dpi}"))
        };
        // `WTM_REVIEW_LANGS=en,de` renders only those languages.
        let only = std::env::var("WTM_REVIEW_LANGS").ok();
        for language in crate::i18n::Language::TRANSLATED {
            let code = language.code();
            let wanted = only
                .as_ref()
                .map_or(["en", "tr", "de", "fr", "es"].contains(&code), |o| {
                    o.split(',').any(|c| c == code)
                });
            if !wanted {
                continue;
            }
            let _language = crate::i18n::scope(language);
            let out = root.join("locales").join(code);
            std::fs::create_dir_all(&out).unwrap();
            // `WTM_REVIEW_THEMES=frappe` renders only those themes; dark and
            // light are the default.
            let themes = std::env::var("WTM_REVIEW_THEMES").unwrap_or_else(|_| "dark,light".into());
            for (theme_name, theme, app_theme) in [
                ("dark", egui::Theme::Dark, None),
                ("light", egui::Theme::Light, None),
                (
                    "frappe",
                    egui::Theme::Dark,
                    Some(crate::theme::AppTheme::Frappe),
                ),
            ] {
                if !themes.split(',').any(|name| name == theme_name) {
                    continue;
                }
                for (size_name, size) in [("wide", [1440.0, 1000.0]), ("compact", [820.0, 500.0])] {
                    for tab in [
                        Tab::Overview,
                        Tab::Containers,
                        Tab::Processes,
                        Tab::Performance,
                        Tab::Disks,
                        Tab::Sensors,
                        Tab::Hardware,
                        Tab::InstalledApps,
                        Tab::Settings,
                        Tab::Governor,
                        Tab::Limits,
                        Tab::Cores,
                        Tab::AppPower,
                        Tab::Events,
                        Tab::Services,
                        Tab::Startup,
                        Tab::Users,
                        Tab::Network,
                        Tab::Ports,
                        Tab::Toolkit,
                        Tab::History,
                        Tab::KillList,
                        Tab::About,
                    ] {
                        if std::env::var("WTM_REVIEW_TABS").ok().is_some_and(|only| {
                            !only.split(',').any(|name| name == format!("{tab:?}"))
                        }) {
                            continue;
                        }
                        // Pages people see first show a lifelike PC.
                        let demo = matches!(tab, Tab::Overview | Tab::Processes | Tab::Performance);
                        let mut d = if demo {
                            super::demo_media::data()
                        } else {
                            data()
                        };
                        d.docker = std::sync::Arc::new(crate::containers::fixture());
                        d.hardware = crate::sensors::fixture();
                        d.cpu_topology = Some(crate::ui_tests::hybrid_topology());
                        let sensors = crate::sensors::SensorsView::review_fixture(&d.hardware);
                        d.mode = Mode::Service {
                            admin: true,
                            verified: true,
                        };
                        d.elevated = true;
                        d.config = Some(Ok((
                            "config.toml".into(),
                            wtm_policy::DEFAULT_CONFIG_TOML.into(),
                        )));
                        if tab == Tab::Cores {
                            d.config = Some(Ok((
                                "config.toml".into(),
                                format!(
                                    "{}{}",
                                    wtm_policy::DEFAULT_CONFIG_TOML,
                                    crate::cores_view::REVIEW_ENTRIES
                                ),
                            )));
                            if let Some(s) = d.status.as_mut() {
                                s.placement = Some(crate::cores_view::fixture());
                            }
                        }
                        if tab == Tab::AppPower {
                            d.config = Some(Ok((
                                "config.toml".into(),
                                format!(
                                    "{}{}",
                                    wtm_policy::DEFAULT_CONFIG_TOML
                                        .replace("dry_run = true", "dry_run = false"),
                                    crate::app_power_view::REVIEW_ENTRIES
                                        .replace("dry_run = false\n", "")
                                ),
                            )));
                            if let Some(s) = d.status.as_mut() {
                                s.dry_run = false;
                                *s.power = crate::app_power_view::fixture();
                            }
                        }
                        d.telegram = Some(Ok(wtm_policy::TelegramConfig::default()));
                        d.task_manager = Some(Ok(wtm_core::task_manager::State::Windows));
                        if tab == Tab::Performance {
                            // The steps below open the page of all adapters.
                            let snap = std::sync::Arc::make_mut(d.snapshot.as_mut().unwrap());
                            snap.system.net_adapters.clear();
                        }
                        if !demo {
                            let mut snap = d.snapshot.as_deref().unwrap().clone();
                            snap.system.core_percent =
                                vec![95.0, 70.0, 10.0, 0.0, 45.0, 8.0, 14.0, 4.0];
                            d.history.cores = snap
                                .system
                                .core_percent
                                .iter()
                                .map(|&load| {
                                    (0..crate::backend::CORE_HISTORY_LEN)
                                        .map(|i| {
                                            (load + (i as f32 * 0.2).sin() * 5.0).clamp(0.0, 100.0)
                                        })
                                        .collect()
                                })
                                .collect();
                            d.history.core_kernel = d
                                .history
                                .cores
                                .iter()
                                .map(|series| series.iter().map(|load| load * 0.3).collect())
                                .collect();
                            d.snapshot = Some(std::sync::Arc::new(snap));
                            // Give every graph a full, deterministic history for review.
                            d.history.times.clear();
                            d.history.cpu.clear();
                            d.history.memory.clear();
                            d.history.gpu.clear();
                            d.history.io_read.clear();
                            d.history.io_write.clear();
                            d.history.net_rx.clear();
                            d.history.net_tx.clear();
                            for i in 0..crate::backend::HISTORY_LEN {
                                d.history
                                    .times
                                    .push_back(1_700_000_000_000 + i as u64 * 1000);
                                d.history
                                    .cpu
                                    .push_back(30.0 + (i as f32 * 0.09).sin() * 18.0);
                                d.history
                                    .memory
                                    .push_back(50.0 + (i as f32 * 0.02).sin() * 3.0);
                                d.history
                                    .gpu
                                    .push_back(12.0 + (i as f32 * 0.12).sin() * 8.0);
                                d.history
                                    .io_read
                                    .push_back(1000.0 + (i as f32 * 0.07).sin() * 800.0);
                                d.history.io_write.push_back(400.0);
                                d.history
                                    .net_rx
                                    .push_back(2048.0 + (i as f32 * 0.1).sin() * 1800.0);
                                d.history.net_tx.push_back(512.0);
                            }
                        }
                        if tab == Tab::Processes {
                            let p = &d.snapshot.as_ref().unwrap().processes[0];
                            let times = d
                                .history
                                .times
                                .iter()
                                .skip(crate::backend::HISTORY_LEN - 120)
                                .copied()
                                .collect();
                            d.process_history.insert(
                                (p.pid, p.create_time),
                                crate::backend::ProcessHistory {
                                    times,
                                    cpu: (0..120)
                                        .map(|i| 12.0 + (i as f32 * 0.16).sin() * 5.0)
                                        .collect(),
                                    memory: (0..120)
                                        .map(|i| {
                                            p.private_working_set as f32
                                                + (i as f32 * 0.03).sin() * 1_000_000.0
                                        })
                                        .collect(),
                                    ..Default::default()
                                },
                            );
                            d.foreground_pid = Some(p.pid);
                        }
                        if tab == Tab::Overview {
                            d.memory_composition = Some(wtm_sys::memory::Composition {
                                total: 16 << 30,
                                available: 8 << 30,
                                installed: Some(16 << 30),
                                paged_pool: 600 << 20,
                                nonpaged_pool: 300 << 20,
                                modified: Some(400 << 20),
                                standby: Some(5 << 30),
                                free: Some((2 << 30) + (600 << 20)),
                            });
                        }
                        let (backend, _rx) = Backend::offline(d);
                        let mut h = Harness::builder()
                            .allow_missing_glyphs()
                            .with_size(size)
                            .with_pixels_per_point(dpi)
                            .with_theme(theme)
                            .build_eframe(|cc| {
                                crate::theme::install_fonts(&cc.egui_ctx);
                                cc.egui_ctx.add_font_provider(std::sync::Arc::new(
                                    egui_system_font_provider::SystemFontProvider::new(),
                                ));
                                crate::theme::apply(&cc.egui_ctx);
                                cc.egui_ctx.set_theme(theme);
                                if let Some(app_theme) = app_theme {
                                    app_theme.apply(&cc.egui_ctx);
                                }
                                App {
                                    backend,
                                    state: UiState {
                                        tab,
                                        language,
                                        sensors,
                                        installed_apps: crate::installed_apps::fixture(),
                                        autostart: Some(false),
                                        prefer_administrator: Some(false),
                                        check_updates: false,
                                        disks: crate::disks_tab::review_fixture(),
                                        app_power: crate::app_power_view::review_view(),
                                        ..UiState::default()
                                    },
                                    tray: None,
                                    frames: Default::default(),
                                }
                            });
                        if tab == Tab::Hardware {
                            crate::inventory::set_test_inventory(&h.ctx, Some(Ok(br#"[
                                {"kind":"System","fields":["Manufacturer: Example Systems","Model: Workstation","SystemType: x64-based PC"]},
                                {"kind":"BIOS","fields":["Manufacturer: Example Firmware","SMBIOSBIOSVersion: 3.10","ReleaseDate: 2026-08-01"]},
                                {"kind":"CPU","fields":["Name: Example 16-core processor","Manufacturer: Example CPU","NumberOfCores: 16","NumberOfLogicalProcessors: 32","MaxClockSpeed: 5200","L2CacheSize: 16384","L3CacheSize: 131072"]},
                                {"kind":"Motherboard","fields":["Manufacturer: Example Boards","Product: Pro Mainboard","Version: Rev 2"]},
                                {"kind":"RAM","fields":["Manufacturer: Example Memory","PartNumber: DDR5-32","Capacity: 34359738368","SMBIOSMemoryType: 34","FormFactor: 8","ConfiguredClockSpeed: 5600","DeviceLocator: DIMM A1"]},
                                {"kind":"RAM","fields":["Manufacturer: Example Memory","PartNumber: DDR5-32","Capacity: 34359738368","SMBIOSMemoryType: 34","FormFactor: 8","ConfiguredClockSpeed: 5600","DeviceLocator: DIMM B1"]},
                                {"kind":"Disk","fields":["Index: 0","Model: Example NVMe SSD","Size: 2199023255552","InterfaceType: SCSI","FirmwareRevision: 2.0"]},
                                {"kind":"Disk","fields":["Index: 1","Model: Example archive HDD","Size: 4398046511104","InterfaceType: IDE","FirmwareRevision: CC43"]},
                                {"kind":"GPU","fields":["Name: Example graphics adapter","AdapterCompatibility: Example GPU","DriverVersion: 32.1"]}
                            ]"#)));
                        }
                        h.run_steps(3);
                        assert_eq!(
                            h.ctx.global_style().visuals.dark_mode,
                            theme == egui::Theme::Dark
                        );
                        assert!(h.query_by_label(tab.subtitle()).is_none());
                        let path = out.join(format!("{theme_name}-{size_name}-{tab:?}.png"));
                        capture(&mut h, &path);
                        println!("Rendered {}", path.display());
                        if tab == Tab::Performance {
                            h.state_mut().state.performance.page =
                                crate::performance_view::Page::Cpu;
                            h.run_steps(3);
                            capture(
                                &mut h,
                                &out.join(format!("{theme_name}-{size_name}-PerformanceCpu.png")),
                            );
                            // A disk's recorded day: a rhythm, and three hours
                            // the service did not run.
                            let disk = h.state().backend.data().snapshot.as_ref().and_then(|s| {
                                s.system.disks.iter().find_map(wtm_core::DiskUsage::number)
                            });
                            if let Some(number) = disk {
                                let device = crate::performance_view::disk_id(number);
                                let now = std::time::SystemTime::now();
                                let minute =
                                    now.duration_since(std::time::UNIX_EPOCH).unwrap().as_secs()
                                        as i64
                                        / 60;
                                let minutes = (minute - 1440..minute)
                                    .filter(|m| !(minute - 600..minute - 420).contains(m))
                                    .map(|m| {
                                        let phase =
                                            (m % 1440) as f32 / 1440.0 * std::f32::consts::TAU;
                                        let busy = 20.0 + 15.0 * phase.sin();
                                        let spike = if m % 45 == 0 { 3.0 } else { 1.4 };
                                        wtm_ipc::DeviceMinute {
                                            minute: m,
                                            values: [
                                                Some((busy, (busy * spike).min(100.0))),
                                                Some((busy * 2e5, busy * 2e5 * spike)),
                                                Some((busy * 1e5, busy * 1e5 * spike)),
                                            ],
                                        }
                                    })
                                    .collect();
                                h.state().backend.data().device_history =
                                    Some(crate::device_history::Loaded {
                                        device: device.clone(),
                                        hours: 24,
                                        result: Ok(Some(wtm_ipc::DeviceHistory {
                                            label: "Example NVMe SSD 2TB".into(),
                                            minutes,
                                        })),
                                        at: now,
                                    });
                                h.state_mut().state.performance.page =
                                    crate::performance_view::Page::Disk;
                                h.state_mut().state.performance.device = Some(device);
                                h.run_steps(3);
                                h.get_by_label(crate::i18n::tr("Recorded history"))
                                    .scroll_to_me();
                                h.run_steps(10);
                                capture(
                                    &mut h,
                                    &out.join(format!(
                                        "{theme_name}-{size_name}-PerformanceDiskHistory.png"
                                    )),
                                );
                                h.state().backend.data().device_history = None;
                                h.state_mut().state.performance.device = None;
                            }
                            h.state_mut().state.performance.page =
                                crate::performance_view::Page::All;
                        }
                        if tab == Tab::InstalledApps {
                            h.get_by_label("Example Editor").click();
                            h.run_steps(3);
                            capture(
                                &mut h,
                                &out.join(format!(
                                    "{theme_name}-{size_name}-InstalledAppsSelected.png"
                                )),
                            );
                            h.get_by_label(crate::i18n::tr("Uninstall…")).click();
                            h.run_steps(3);
                            capture(
                                &mut h,
                                &out.join(format!(
                                    "{theme_name}-{size_name}-InstalledAppsConfirmation.png"
                                )),
                            );
                            h.get_by_label(crate::i18n::tr("Cancel")).click();
                            h.run_steps(2);
                        }
                        if tab == Tab::Containers {
                            use crate::container_alerts::{Kind, Notice, Resource};
                            let at = std::time::SystemTime::now();
                            let notice = |name: &str, kind| Notice {
                                at,
                                name: name.into(),
                                kind,
                            };
                            {
                                let mut data = h.state().backend.data();
                                let watch = &mut data.container_alerts;
                                watch.notices.extend([
                                    notice(
                                        "web-1",
                                        Kind::Above {
                                            resource: Resource::Cpu,
                                            share: 86.0,
                                            docker: Some(344.0),
                                            lasted: Duration::from_secs(75),
                                        },
                                    ),
                                    notice("web-1", Kind::Back(Resource::Cpu)),
                                    notice(
                                        "database-3",
                                        Kind::Above {
                                            resource: Resource::Memory,
                                            share: 93.0,
                                            docker: None,
                                            lasted: Duration::from_secs(60),
                                        },
                                    ),
                                ]);
                            }
                            h.state_mut().state.container_alerts.enabled = true;
                            h.run_steps(3);
                            capture(
                                &mut h,
                                &out.join(format!("{theme_name}-{size_name}-ContainerAlerts.png")),
                            );
                            h.state().backend.data().container_alerts.notices.clear();
                            h.state_mut().state.container_alerts.enabled = false;
                            h.run_steps(2);
                        }
                        if tab == Tab::Containers {
                            h.state().backend.data().container_history =
                                crate::container_history::fixture(std::time::SystemTime::now());
                            h.state_mut().state.containers.selected = Some(format!("{:064x}", 0));
                            h.run_steps(3);
                            h.get_by_label(crate::i18n::tr("Last 24 hours"))
                                .scroll_to_me();
                            h.run_steps(3);
                            capture(
                                &mut h,
                                &out.join(format!("{theme_name}-{size_name}-ContainerHistory.png")),
                            );
                            h.state().backend.data().container_history = Default::default();
                            h.state_mut().state.containers.selected = None;
                            h.run_steps(2);
                        }
                        if tab == Tab::Settings {
                            h.state_mut().state.config.page = crate::settings::Page::Window;
                            h.run_steps(3);
                            h.get_all_by_label(crate::i18n::tr(
                                "Notify when a container stays above",
                            ))
                            .next()
                            .unwrap()
                            .scroll_to_me();
                            h.run_steps(3);
                            capture(
                                &mut h,
                                &out.join(format!("{theme_name}-{size_name}-SettingsWindow.png")),
                            );
                            h.state_mut().state.config.page = Default::default();
                            h.run_steps(2);
                        }
                        if tab == Tab::Overview {
                            let layout = h.state().state.overview_layout.clone();
                            h.state_mut().state.overview_editor =
                                Some(crate::overview_layout::Editor::new(&layout));
                            h.run_steps(3);
                            capture(
                                &mut h,
                                &out.join(format!("{theme_name}-{size_name}-OverviewLayout.png")),
                            );
                            h.state_mut().state.overview_editor = None;
                            h.run_steps(2);
                        }
                        if tab == Tab::About {
                            h.state_mut().state.support_bundle = Some(Default::default());
                            h.run_steps(3);
                            capture(
                                &mut h,
                                &out.join(format!("{theme_name}-{size_name}-SupportBundle.png")),
                            );
                            h.state_mut().state.support_bundle = None;
                            h.run_steps(2);
                        }
                        if std::env::var_os("WTM_REVIEW_BOTTOMS").is_some()
                            && h.query_by_label(crate::i18n::tr("More below")).is_some()
                        {
                            for (delta, suffix) in [(-100_000.0, Some("Bottom")), (100_000.0, None)]
                            {
                                let viewport = h.ctx.content_rect();
                                h.event(egui::Event::PointerMoved(egui::pos2(
                                    viewport.right() - 28.0,
                                    viewport.center().y,
                                )));
                                h.event(egui::Event::MouseWheel {
                                    unit: egui::MouseWheelUnit::Point,
                                    delta: egui::vec2(0.0, delta),
                                    modifiers: egui::Modifiers::NONE,
                                    phase: egui::TouchPhase::Move,
                                    source: egui::MouseWheelSource::Unknown,
                                });
                                h.run_steps(20);
                                if let Some(suffix) = suffix {
                                    let path = out.join(format!(
                                        "{theme_name}-{size_name}-{tab:?}{suffix}.png"
                                    ));
                                    capture(&mut h, &path);
                                    println!("Rendered {}", path.display());
                                }
                            }
                        }
                        if matches!(tab, Tab::Limits | Tab::KillList) {
                            let config = if tab == Tab::Limits {
                                "dry_run = true\n[[limit]]\nname = \"alpha.exe\"\ncpu_cores = 2.0\nmemory_gb = 8.0\n"
                            } else {
                                KILL_CONFIG
                            };
                            {
                                let mut data = h.state().backend.data();
                                data.config = Some(Ok(("config.toml".into(), config.into())));
                                data.kill_list =
                                    wtm_policy::Config::from_toml(config).unwrap().kill;
                            }
                            h.run_steps(3);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-{tab:?}Configured.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            let row = h
                                .get_all_by_label(crate::i18n::tr("Remove"))
                                .next()
                                .unwrap()
                                .rect();
                            h.event(egui::Event::PointerMoved(egui::pos2(
                                size[0] * 0.6,
                                row.center().y,
                            )));
                            h.event(egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: egui::vec2(-100_000.0, 0.0),
                                modifiers: egui::Modifiers::NONE,
                                phase: egui::TouchPhase::Move,
                                source: egui::MouseWheelSource::Unknown,
                            });
                            h.run_steps(20);
                            let remove = h
                                .get_all_by_label(crate::i18n::tr("Remove"))
                                .next()
                                .unwrap()
                                .rect();
                            assert!(
                                remove.min.x >= 0.0 && remove.max.x <= size[0],
                                "{code}/{tab:?}: {remove:?}"
                            );
                            let path =
                                out.join(format!("{theme_name}-{size_name}-{tab:?}Actions.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                        }
                        if std::env::var_os("WTM_REVIEW_PRIMARY").is_some() && tab != Tab::Settings
                        {
                            continue;
                        }
                        if tab == Tab::Disks {
                            assert!(h.query_by_label(crate::i18n::tr("Back to disks")).is_some());
                            assert!(
                                h.query_by_label(crate::i18n::tr("Files being read and written"))
                                    .is_none()
                            );
                            for (view, name) in [
                                (crate::disks_tab::ResultView::Largest, "LargestFiles"),
                                (crate::disks_tab::ResultView::Types, "FileTypes"),
                            ] {
                                h.state_mut().state.disks.view = view;
                                h.run_steps(3);
                                let path =
                                    out.join(format!("{theme_name}-{size_name}-Disk{name}.png"));
                                capture(&mut h, &path);
                                println!("Rendered {}", path.display());
                            }
                            h.get_by_label(crate::i18n::tr("Back to disks")).click();
                            h.run_steps(3);
                            assert!(
                                h.query_by_label(crate::i18n::tr("Open disk analysis"))
                                    .is_some()
                            );
                            let path =
                                out.join(format!("{theme_name}-{size_name}-DiskActivity.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                        }
                        if tab == Tab::Processes {
                            h.get_by_label(crate::i18n::tr("Inspector")).click();
                            h.run();
                            h.get_by_label(crate::i18n::tr("Always show inspector"))
                                .click();
                            h.run_steps(3);
                            assert!(
                                h.query_by_label(crate::i18n::tr("System overview"))
                                    .is_some()
                            );
                            h.state().backend.data().sample_received_at = Some(Instant::now());
                            h.run_steps(2);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-WorkspaceSystem.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            h.event(egui::Event::PointerMoved(egui::pos2(
                                size[0] - 80.0,
                                size[1] * 0.6,
                            )));
                            h.event(egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: egui::vec2(0.0, -700.0),
                                modifiers: egui::Modifiers::NONE,
                                phase: egui::TouchPhase::Move,
                                source: egui::MouseWheelSource::Unknown,
                            });
                            h.run_steps(20);
                            let handles = h
                                .get_all_by_role_and_label(
                                    egui::accesskit::Role::Label,
                                    crate::i18n::tr("Handles"),
                                )
                                .max_by(|a, b| a.rect().min.x.total_cmp(&b.rect().min.x))
                                .unwrap();
                            assert!(
                                handles.rect().min.x > size[0] * 0.6
                                    && handles.rect().max.y < size[1] - 40.0,
                                "system counters are reachable in {code}/{size_name}"
                            );
                            h.state().backend.data().sample_received_at = Some(Instant::now());
                            h.run_steps(2);
                            let path = out.join(format!(
                                "{theme_name}-{size_name}-WorkspaceSystemBottom.png"
                            ));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            h.get_by_label(crate::i18n::tr("Inspector")).click();
                            h.run();
                            h.get_by_label(crate::i18n::tr("Adaptive inspector"))
                                .click();
                            h.run_steps(2);
                            let selected = {
                                let data = h.state().backend.data();
                                let rows = &data.snapshot.as_ref().unwrap().processes;
                                // The row the next steps look for.
                                let row = rows.iter().find(|p| p.name == "rust-analyzer.exe");
                                ProcessRef::from(row.unwrap())
                            };
                            h.state_mut().state.processes.selected = Some(selected);
                            h.run_steps(3);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-ProcessInspector.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            let target = {
                                // Inspection changes ordering only; its status
                                // must fit without displacing any table row.
                                let node = h
                                    .query_all_by_label("rust-analyzer.exe")
                                    .min_by(|a, b| a.rect().min.x.total_cmp(&b.rect().min.x))
                                    .unwrap();
                                node.hover();
                                h.run_steps(2);
                                assert!(
                                    h.query_by_label(crate::i18n::tr(
                                        "Order held · values are live"
                                    ))
                                    .is_some()
                                );
                                let path = out.join(format!(
                                    "{theme_name}-{size_name}-ProcessesInspecting.png"
                                ));
                                capture(&mut h, &path);
                                println!("Rendered {}", path.display());
                                h.get_by_label(crate::i18n::tr("Search:")).hover();
                                h.run_steps(2);
                                h.get_by_label(crate::i18n::tr("Columns")).click();
                                h.run_steps(2);
                                // A kittest click queues pointer move, press and
                                // release together. Let the popup process hover
                                // and finish its layout before querying the click
                                // position; GPU fixtures can expose a stale rect.
                                h.get_by_label(crate::i18n::tr("Arrange columns…")).hover();
                                h.run();
                                h.get_by_label(crate::i18n::tr("Arrange columns…")).click();
                                h.run();
                                if h.query_by_label(crate::i18n::tr("Find a column")).is_none() {
                                    let path = out.join(format!(
                                        "{theme_name}-{size_name}-ColumnEditorFailure.png"
                                    ));
                                    capture(&mut h, &path);
                                }
                                assert!(
                                    h.query_by_label(crate::i18n::tr("Find a column")).is_some()
                                );
                                h.state().backend.data().sample_received_at = Some(Instant::now());
                                h.run_steps(2);
                                let path =
                                    out.join(format!("{theme_name}-{size_name}-ColumnEditor.png"));
                                capture(&mut h, &path);
                                println!("Rendered {}", path.display());
                                h.get_by_label(crate::i18n::tr("Cancel")).click();
                                h.run_steps(3);
                                h.get_by_label(crate::i18n::tr("Columns")).click();
                                h.run_steps(2);
                                h.get_by_label(crate::i18n::tr("Column profiles")).hover();
                                h.run_steps(3);
                                h.get_by_label(crate::i18n::tr("Memory profile")).click();
                                h.run_steps(3);
                                assert_eq!(
                                    h.state().state.processes.sort,
                                    crate::processes::Col::Memory
                                );
                                assert!(!egui::Popup::is_any_open(&h.ctx));
                                h.state().backend.data().sample_received_at = Some(Instant::now());
                                h.run_steps(2);
                                let path =
                                    out.join(format!("{theme_name}-{size_name}-MemoryProfile.png"));
                                capture(&mut h, &path);
                                println!("Rendered {}", path.display());
                                h.get_by_label(crate::i18n::tr("Columns")).click();
                                h.run_steps(2);
                                // Hover first, as above: the popup may still move.
                                h.get_by_label(crate::i18n::tr("Restore default columns"))
                                    .hover();
                                h.run();
                                h.get_by_label(crate::i18n::tr("Restore default columns"))
                                    .click();
                                h.run_steps(3);
                                let mut data = h.state().backend.data();
                                let mut snap = data.snapshot.as_deref().unwrap().clone();
                                snap.processes = (0..80)
                                    .map(|i| {
                                        crate::ui_tests::proc(
                                            1000 + i,
                                            0,
                                            &format!("app-{i:03}.exe"),
                                            1.0,
                                        )
                                    })
                                    .collect();
                                snap.system.process_count = snap.processes.len();
                                let target = ProcessRef::from(&snap.processes[60]);
                                data.snapshot = Some(std::sync::Arc::new(snap));
                                data.sample_received_at = Some(Instant::now());
                                data.revision = data.revision.wrapping_add(1);
                                data.details = None;
                                target
                            };
                            let state = &mut h.state_mut().state.processes;
                            state.sort = crate::processes::Col::Pid;
                            state.descending = false;
                            state.selected = Some(target);
                            h.run_steps(20);
                            assert!(
                                h.query_all_by_label("app-060.exe").any(|node| {
                                    let rect = node.rect();
                                    rect.min.x < size[0] * 0.5
                                        && rect.min.y >= 0.0
                                        && rect.max.y < size[1]
                                }),
                                "selected row is visible in the table, beside the details panel"
                            );
                            let path = out
                                .join(format!("{theme_name}-{size_name}-ProcessesSelection.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                        }
                        if tab == Tab::Containers {
                            h.state_mut().state.containers.selected = Some(format!("{:064x}", 0));
                            h.run_steps(3);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-ContainerDetails.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                        }
                        if tab == Tab::Events {
                            {
                                let mut data = h.state().backend.data();
                                data.events[0].message = "CPU protection: the application exceeded its configured budget. The service reduced background priority and will restore it after recovery. ".repeat(3);
                            }
                            h.state_mut().state.events.selected =
                                Some((crate::event_rows::Source::Service, 1, 1_700_000_000_000));
                            h.state_mut().state.events.search = "protection".into();
                            h.run_steps(3);
                            assert!(h.query_by_label(crate::i18n::tr("Event details")).is_some());
                            let path =
                                out.join(format!("{theme_name}-{size_name}-EventDetails.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            // Every source in one list, a container alert open.
                            let key = {
                                let mut data = h.state().backend.data();
                                data.events.push_back(wtm_ipc::Event {
                                    id: 2,
                                    unix_ms: 1_700_000_030_000,
                                    level: EventLevel::Warn,
                                    pid: None,
                                    name: None,
                                    message: "Cooling CPU Fan: back on hardware automatic, its temperature sensor is missing or stale".into(),
                                    notify: false,
                                });
                                data.container_alerts.notices.push_back(
                                    crate::container_alerts::Notice {
                                        at: std::time::UNIX_EPOCH
                                            + Duration::from_millis(1_700_000_060_000),
                                        name: "web-0".into(),
                                        kind: crate::container_alerts::Kind::Above {
                                            resource: crate::container_alerts::Resource::Memory,
                                            share: 94.0,
                                            docker: None,
                                            lasted: Duration::from_secs(60),
                                        },
                                    },
                                );
                                crate::event_rows::rows(&data)
                                    .iter()
                                    .find(|r| r.source == crate::event_rows::Source::Docker)
                                    .map(|r| r.key)
                            };
                            h.state_mut().state.events.selected = key;
                            h.state_mut().state.events.search.clear();
                            h.run_steps(3);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-EventSources.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            {
                                let mut data = h.state().backend.data();
                                data.events.pop_back();
                                data.container_alerts.notices.clear();
                            }
                            h.state_mut().state.events.selected = None;
                        }
                        if tab == Tab::Users {
                            {
                                let mut data = h.state().backend.data();
                                let template =
                                    data.sessions.as_ref().unwrap().as_ref().unwrap()[1].clone();
                                data.sessions = Some(Ok((0..24)
                                    .map(|i| {
                                        let mut session = template.clone();
                                        session.id = 100 + i;
                                        session.user = format!("abcdefghijklmnop{i:04}");
                                        session.domain = "ABCDEFGHIJKLMNO".into();
                                        session.station = format!("rdp-tcp#{i}");
                                        session
                                    })
                                    .collect()));
                            }
                            h.run_steps(3);
                            h.event(egui::Event::PointerMoved(egui::pos2(400.0, 200.0)));
                            h.event(egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: egui::vec2(-3000.0, 0.0),
                                modifiers: egui::Modifiers::NONE,
                                phase: egui::TouchPhase::Move,
                                source: egui::MouseWheelSource::Unknown,
                            });
                            h.run_steps(20);
                            h.event(egui::Event::MouseWheel {
                                unit: egui::MouseWheelUnit::Point,
                                delta: egui::vec2(0.0, -3000.0),
                                modifiers: egui::Modifiers::NONE,
                                phase: egui::TouchPhase::Move,
                                source: egui::MouseWheelSource::Unknown,
                            });
                            h.run_steps(20);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-UsersSessions.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                        }
                        if tab == Tab::Overview {
                            {
                                let mut data = h.state().backend.data();
                                data.elevated = false;
                                data.mode = Mode::Local;
                                data.message = Some((
                                    EventLevel::Warn,
                                    "The requested process could not be controlled. ".repeat(12),
                                ));
                            }
                            h.run_steps(3);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-StatusMessage.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                        }
                        if tab == Tab::Settings {
                            let checkbox = reveal_task_manager_control(&mut h);
                            assert!(
                                checkbox.min.y >= 0.0 && checkbox.max.y < size[1],
                                "integration setting is reachable in {code}/{size_name}"
                            );
                            let path = out.join(format!(
                                "{theme_name}-{size_name}-TaskManagerIntegration.png"
                            ));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            h.state_mut().state.config.page = crate::settings::Page::File;
                            h.run_steps(2);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-SettingsFile.png"));
                            capture(&mut h, &path);
                            for (page, suffix, heading) in [
                                (
                                    crate::settings::Page::Appearance,
                                    "Appearance",
                                    "Language and theme",
                                ),
                                (
                                    crate::settings::Page::Processes,
                                    "Workspace",
                                    "Resource cards and inspector",
                                ),
                                (
                                    crate::settings::Page::Charts,
                                    "Charts",
                                    "Timeline preferences",
                                ),
                                (crate::settings::Page::Service, "Service", "Mode"),
                                (
                                    crate::settings::Page::Telegram,
                                    "Telegram",
                                    "🔔 Telegram bot",
                                ),
                                (crate::settings::Page::Ai, "Ai", "Provider"),
                            ] {
                                h.state_mut().state.config.page = page;
                                h.run_steps(3);
                                assert!(
                                    h.get_by_label(crate::i18n::tr(heading)).rect().max.y < size[1]
                                );
                                let path = out
                                    .join(format!("{theme_name}-{size_name}-Settings{suffix}.png"));
                                capture(&mut h, &path);
                                println!("Rendered {}", path.display());
                                if std::env::var_os("WTM_REVIEW_BOTTOMS").is_some()
                                    && h.query_by_label(crate::i18n::tr("More below")).is_some()
                                {
                                    let viewport = h.ctx.content_rect();
                                    h.event(egui::Event::PointerMoved(egui::pos2(
                                        viewport.right() - 28.0,
                                        viewport.height() * 0.65,
                                    )));
                                    h.event(egui::Event::MouseWheel {
                                        unit: egui::MouseWheelUnit::Point,
                                        delta: egui::vec2(0.0, -100_000.0),
                                        modifiers: egui::Modifiers::NONE,
                                        phase: egui::TouchPhase::Move,
                                        source: egui::MouseWheelSource::Unknown,
                                    });
                                    h.run_steps(20);
                                    let path = out.join(format!(
                                        "{theme_name}-{size_name}-Settings{suffix}Bottom.png"
                                    ));
                                    capture(&mut h, &path);
                                    println!("Rendered {}", path.display());
                                }
                            }
                        }
                        if tab == Tab::Performance {
                            for (page, label, suffix) in [
                                (crate::performance_view::Page::Cpu, "CPU", "PerformanceCpu"),
                                (
                                    crate::performance_view::Page::Memory,
                                    "Memory",
                                    "PerformanceMemory",
                                ),
                                (crate::performance_view::Page::Gpu, "GPU", "PerformanceGpu"),
                                (
                                    crate::performance_view::Page::Network,
                                    "Network",
                                    "PerformanceNetwork",
                                ),
                                (
                                    crate::performance_view::Page::Disk,
                                    "Disk & I/O",
                                    "PerformanceDisk",
                                ),
                            ] {
                                let label = crate::i18n::format(
                                    "{0} performance view",
                                    &[crate::i18n::tr(label).into()],
                                );
                                h.get_by_role_and_label(egui::accesskit::Role::Button, &label)
                                    .click();
                                h.run_steps(3);
                                assert_eq!(h.state().state.performance.page, page);
                                if size_name == "compact" {
                                    h.event(egui::Event::PointerMoved(egui::pos2(
                                        size[0] * 0.7,
                                        size[1] * 0.6,
                                    )));
                                    h.event(egui::Event::MouseWheel {
                                        unit: egui::MouseWheelUnit::Point,
                                        delta: egui::vec2(0.0, -320.0),
                                        modifiers: egui::Modifiers::NONE,
                                        phase: egui::TouchPhase::Move,
                                        source: egui::MouseWheelSource::Unknown,
                                    });
                                    h.run_steps(20);
                                }
                                if page == crate::performance_view::Page::Cpu {
                                    let filter_label = crate::i18n::format(
                                        "{0} tier ({1})",
                                        &["P".into(), "2".into()],
                                    );
                                    let filter = h.get_by_label(&filter_label);
                                    assert!(
                                        filter.rect().min.y >= 0.0
                                            && filter.rect().max.y < size[1] - 40.0
                                    );
                                    filter.click();
                                    h.run_steps(2);
                                    assert!(h.state().state.performance.class.is_some());
                                }
                                if page == crate::performance_view::Page::Gpu {
                                    let label = crate::i18n::tr("Find GPU engine types");
                                    let field = h.get_by_role_and_label(
                                        egui::accesskit::Role::TextInput,
                                        label,
                                    );
                                    assert!(
                                        field.rect().min.y >= 0.0
                                            && field.rect().max.y < size[1] - 40.0
                                    );
                                    field.click();
                                    field.type_text("Video");
                                    h.run_steps(2);
                                    assert_eq!(h.state().state.performance.engine_search, "Video");
                                }
                                h.state().backend.data().sample_received_at = Some(Instant::now());
                                h.run_steps(2);
                                let path =
                                    out.join(format!("{theme_name}-{size_name}-{suffix}.png"));
                                capture(&mut h, &path);
                                println!("Rendered {}", path.display());
                            }
                            h.state_mut().state.performance.class = None;
                            h.state_mut().state.performance.engine_search.clear();
                            h.get_by_label(crate::i18n::tr("All resources")).click();
                            h.run_steps(3);
                            h.get_by_label(crate::i18n::tr("1 min")).click();
                            h.run_steps(2);
                            let graph = crate::i18n::format("{0} history graph", &["CPU".into()]);
                            h.get_by_role_and_label(egui::accesskit::Role::Image, &graph)
                                .click();
                            h.run_steps(2);
                            h.get_by_label(crate::i18n::tr("Zoom in")).click();
                            h.run_steps(2);
                            h.get_by_label(crate::i18n::tr("Previous sample")).click();
                            h.state().backend.data().sample_received_at = Some(Instant::now());
                            h.run_steps(2);
                            let path = out
                                .join(format!("{theme_name}-{size_name}-PerformanceInspect.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            h.get_by_label(crate::i18n::tr("Back to live")).click();
                            h.run_steps(2);
                            {
                                let mut data = h.state().backend.data();
                                let mut i = 0;
                                data.history.times.retain(|_| {
                                    let keep = !(145..166).contains(&i);
                                    i += 1;
                                    keep
                                });
                                let hist = &mut data.history;
                                let first = hist.times[0];
                                for series in [
                                    &mut hist.cpu,
                                    &mut hist.memory,
                                    &mut hist.gpu,
                                    &mut hist.net_rx,
                                    &mut hist.net_tx,
                                    &mut hist.io_read,
                                    &mut hist.io_write,
                                ] {
                                    let mut i = 0;
                                    series.retain(|_| {
                                        let keep = !(145..166).contains(&i);
                                        i += 1;
                                        keep
                                    });
                                }
                                data.events.clear();
                                data.events.push_back(wtm_ipc::Event {
                                    id: 99,
                                    unix_ms: first + 155_000,
                                    level: EventLevel::Warn,
                                    pid: None,
                                    name: None,
                                    message: "Recorded event during a sampling gap.".into(),
                                    notify: false,
                                });
                                data.sample_received_at = Some(Instant::now());
                            }
                            h.get_by_label(crate::i18n::tr("5 min")).click();
                            h.run_steps(2);
                            h.get_by_label(&crate::i18n::format(
                                "Recent events in view ({0})",
                                &["1".into()],
                            ))
                            .click();
                            h.run_steps(2);
                            h.get_by_label_contains(crate::i18n::tr(
                                "Recorded event during a sampling gap.",
                            ))
                            .click();
                            h.run_steps(2);
                            assert!(
                                h.query_by_label(crate::i18n::tr(
                                    "No recorded sample at this time."
                                ))
                                .is_some()
                            );
                            h.state().backend.data().sample_received_at = Some(Instant::now());
                            h.run_steps(2);
                            let path =
                                out.join(format!("{theme_name}-{size_name}-PerformanceGap.png"));
                            capture(&mut h, &path);
                            println!("Rendered {}", path.display());
                            h.get_by_label(crate::i18n::tr("Back to live")).click();
                            h.run_steps(2);
                            {
                                let mut data = h.state().backend.data();
                                data.sample_received_at =
                                    Some(Instant::now() - Duration::from_secs(42));
                                data.sample_error =
                                    Some("The service has not supplied a sample.".into());
                            }
                            h.run_steps(2);
                            assert!(
                                h.query_by_label(crate::i18n::tr("Monitoring data is out of date"))
                                    .is_some()
                            );
                            let path =
                                out.join(format!("{theme_name}-{size_name}-MonitoringStale.png"));
                            capture(&mut h, &path);
                        }
                    }
                }
            }
            // Keep native GPU review contexts in one test; parallel review tests
            // exited with a native access violation on the development machine.
            if std::env::var("WTM_REVIEW_SKIP_POWER").as_deref() != Ok("1")
                && std::env::var("WTM_REVIEW_TABS").ok().is_none_or(|only| {
                    only.split(',')
                        .any(|tab| matches!(tab, "Performance" | "Sensors"))
                })
            {
                crate::power_controls::tests::render_power_review(&out);
            }
        }
    }

    #[test]
    fn monitoring_health_shows_waiting_age_failure_and_recovery_in_all_languages() {
        use crate::i18n::{Language, scope};
        for language in Language::TRANSLATED {
            let now = Instant::now();
            let mut h = Harness::builder()
                .allow_missing_glyphs()
                .with_size([760.0, 150.0])
                .build_ui_state(
                    move |ui, state: &mut (Data, Instant)| {
                        let _language = scope(language);
                        data_age(ui, &state.0, state.1);
                        stale_banner(ui, &state.0, state.1);
                    },
                    (Data::default(), now),
                );
            let _language = scope(language);
            assert!(
                h.query_by_label(crate::i18n::tr("Waiting for monitoring data…"))
                    .is_some()
            );
            h.state_mut().0 = data();
            h.state_mut().0.sample_received_at = Some(now);
            h.state_mut().1 = now + Duration::from_secs(2);
            h.run();
            assert!(
                h.query_by_label(&crate::i18n::format(
                    "Data measured {0}s ago",
                    &["2".into()]
                ))
                .is_some()
            );
            assert!(
                h.query_by_label(crate::i18n::tr("Monitoring data is out of date"))
                    .is_none()
            );
            h.state_mut().1 = now + Duration::from_secs(6);
            h.run();
            assert!(
                h.query_by_label(crate::i18n::tr("Monitoring data is out of date"))
                    .is_some()
            );
            h.state_mut().0.sample_received_at = Some(now + Duration::from_secs(6));
            h.state_mut().0.sample_error = Some("native diagnostic".into());
            h.run();
            assert!(h.query_by_label("native diagnostic").is_some());
            assert!(
                h.query_by_label(crate::i18n::tr("Monitoring data is out of date"))
                    .is_some()
            );
            h.state_mut().0.sample_error = None;
            h.run();
            assert!(
                h.query_by_label(crate::i18n::tr("Monitoring data is out of date"))
                    .is_none()
            );
        }
    }

    #[test]
    fn performance_labels_relative_cpu_tiers_and_omits_ambiguous_group_labels() {
        let mut d = data();
        d.cpu_topology = Some(crate::ui_tests::hybrid_topology());
        let mut snap = d.snapshot.as_deref().unwrap().clone();
        snap.system.core_percent = vec![10.0; 8];
        d.snapshot = Some(std::sync::Arc::new(snap));
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1200.0, 1600.0])
            .build_ui_state(|ui, d: &mut Data| performance(ui, d), d);
        h.run();
        assert!(h.query_by_label_contains("CPU 0 · P:").is_some());
        assert!(h.query_by_label_contains("CPU 7 · LP-E:").is_some());
        h.state_mut().cpu_topology.as_mut().unwrap().cpus[7].group = 1;
        h.run();
        assert!(h.query_by_label_contains("CPU 0 · P:").is_none());
        for c in &mut h.state_mut().cpu_topology.as_mut().unwrap().cpus {
            c.group = 0;
            c.efficiency_class = 0;
        }
        h.run();
        assert!(h.query_by_label_contains("CPU 0 ·").is_none());
        assert!(h.query_by_label_contains("CPU 0:").is_some());
    }
}

/// Frame cost with a busy machine's worth of data, per page. Run with
/// `cargo test -p wtm-gui --release frame_cost -- --ignored --nocapture`.
#[cfg(test)]
mod bench {
    use super::*;
    use egui_kittest::Harness;

    use crate::backend::Backend;
    use crate::ui_tests::{data, proc};
    use std::sync::Arc;

    /// The fixed process-list sizes measured (see docs/0.13.0-review.md).
    const SIZES: [u32; 2] = [1_000, 10_000];
    const FRAMES: u32 = 100;

    fn busy_data(processes: u32) -> Data {
        let mut d = data();
        let mut snap = d.snapshot.as_deref().unwrap().clone();
        snap.processes = (0..processes)
            .map(|i| {
                let pid = 1000 + i * 4;
                let parent = if i < 50 { 4 } else { 1000 + (i % 50) * 4 };
                let mut p = proc(
                    pid,
                    parent,
                    &format!("app{}.exe", i % 300),
                    (i % 97) as f32 / 10.0,
                );
                p.io_read_rate = f64::from(i % 13) * 4096.0;
                p.session_id = i % 3;
                p
            })
            .collect();
        for p in &snap.processes {
            let key = (p.pid, p.create_time);
            let path = format!(r"C:\Program Files\Vendor {}\{}", p.pid % 40, p.name);
            d.command_lines
                .insert(key, format!("\"{path}\" --instance {} --flag", p.pid));
            d.image_paths.insert(key, path);
        }
        d.connections = Some(Ok((0..600u16)
            .map(|i| wtm_core::Connection {
                protocol: if i % 3 == 0 {
                    wtm_core::Protocol::Udp
                } else {
                    wtm_core::Protocol::Tcp
                },
                local: std::net::SocketAddr::from(([127, 0, 0, 1], 10_000 + i)),
                remote: (i % 2 == 0)
                    .then(|| std::net::SocketAddr::from(([10, 0, 0, (i % 250) as u8], 443))),
                state: (i % 3 != 0).then_some(if i % 2 == 0 {
                    wtm_core::TcpState::Established
                } else {
                    wtm_core::TcpState::Listen
                }),
                pid: 1000 + u32::from(i) * 4,
            })
            .collect()));
        for i in 0..200 {
            d.events.push_back(wtm_ipc::Event {
                id: i + 2,
                unix_ms: 1_700_000_000_000 + i * 1000,
                level: EventLevel::Info,
                pid: Some(1000),
                name: Some("app0.exe".into()),
                message: format!("Custom note number {i} from a rule"),
                notify: i % 2 == 0,
            });
        }
        d.snapshot = Some(Arc::new(snap));
        d
    }

    /// Median frame time, which other load on the machine skews less than
    /// the mean. With `fresh`, every frame sees a new data revision,
    /// as when a sample arrives: nothing cached from the previous frame holds.
    fn per_frame(
        processes: u32,
        fresh: bool,
        language: crate::i18n::Language,
        setup: impl FnOnce(&mut UiState),
    ) -> Duration {
        let (backend, _rx) = Backend::offline(busy_data(processes));
        let mut state = UiState {
            language,
            ..Default::default()
        };
        setup(&mut state);
        let mut h = Harness::builder()
            .allow_missing_glyphs()
            .with_size([1400.0, 900.0])
            .build_eframe(move |_| App {
                backend,
                state,
                tray: None,
                frames: Default::default(),
            });
        for _ in 0..10 {
            h.step();
        }
        let mut frames: Vec<Duration> = (0..FRAMES)
            .map(|_| {
                if fresh {
                    let mut data = h.state_mut().backend.data();
                    data.revision = data.revision.wrapping_add(1);
                }
                let start = Instant::now();
                h.step();
                start.elapsed()
            })
            .collect();
        frames.sort_unstable();
        frames[frames.len() / 2]
    }

    #[test]
    #[ignore = "benchmark"]
    fn frame_cost() {
        use crate::i18n::Language::{English, Turkish};
        use crate::processes::ViewMode;
        type Case = (&'static str, crate::i18n::Language, fn(&mut UiState));
        let cases: [Case; 10] = [
            ("Overview", English, |s| s.tab = Tab::Overview),
            ("Processes list", English, |s| s.tab = Tab::Processes),
            ("Processes list, by name", English, |s| {
                s.tab = Tab::Processes;
                s.processes.sort = crate::processes::Col::Name;
            }),
            ("Processes search", English, |s| {
                s.tab = Tab::Processes;
                s.processes.search = "vendor 1".into();
            }),
            ("Processes tree", English, |s| {
                s.tab = Tab::Processes;
                s.processes.mode = ViewMode::Tree;
            }),
            ("Processes apps", English, |s| {
                s.tab = Tab::Processes;
                s.processes.mode = ViewMode::Apps;
            }),
            ("Network", English, |s| s.tab = Tab::Network),
            ("Ports", English, |s| s.tab = Tab::Ports),
            ("Disks", English, |s| s.tab = Tab::Disks),
            ("Events (Turkish)", Turkish, |s| s.tab = Tab::Events),
        ];
        for processes in SIZES {
            println!("{processes} processes:");
            for (name, language, setup) in cases {
                let still = per_frame(processes, false, language, setup);
                let fresh = per_frame(processes, true, language, setup);
                println!(
                    "  {name:<28} {:>9.1} us/frame, {:>9.1} with new data",
                    still.as_secs_f64() * 1e6,
                    fresh.as_secs_f64() * 1e6
                );
            }
        }
    }
}
