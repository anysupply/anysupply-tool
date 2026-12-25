// ANYSUPPLY Tool - a small toolbox: IP Changer, Modbus Poll, SNMP, BACnet, OPC UA.
#![cfg_attr(not(test), windows_subsystem = "windows")]

mod bacnet;
mod ip_changer;
mod modbus;
mod opcua_tool;
mod snmp;
mod ui_util;
mod help;
mod i18n;
mod updater;
mod write_box;

use eframe::egui::{self, Color32, Id, RichText, Rounding, Sense, Shape, Vec2};
use egui::ThemePreference;
use i18n::{tr, trm, Lang};
use ui_util::{ACCENT, OK};

const THEMES: [(ThemePreference, &str, &str); 3] = [
    (ThemePreference::System, "🖥", "System"),
    (ThemePreference::Light, "☀", "Light"),
    (ThemePreference::Dark, "🌙", "Dark"),
];

/// `%APPDATA%ANYSUPPLY Tool	heme.txt`
fn theme_file() -> Option<std::path::PathBuf> {
    ui_util::data_dir("APPDATA").map(|d| d.join("theme.txt"))
}

fn load_theme() -> ThemePreference {
    let s = theme_file().and_then(|p| std::fs::read_to_string(p).ok()).unwrap_or_default();
    THEMES.iter().find(|t| t.2.eq_ignore_ascii_case(s.trim())).map_or(ThemePreference::Dark, |t| t.0)
}

fn save_theme(t: ThemePreference) {
    if let Some(p) = theme_file() {
        let _ = std::fs::create_dir_all(p.parent().unwrap());
        let name = THEMES.iter().find(|x| x.0 == t).map_or("Dark", |x| x.2);
        let _ = std::fs::write(p, name);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tool {
    IpChanger,
    ModbusPoll,
    Bacnet,
    OpcUa,
    Snmp,
}

impl Tool {
    const ALL: [Tool; 5] = [Tool::IpChanger, Tool::ModbusPoll, Tool::Bacnet, Tool::OpcUa, Tool::Snmp];

    fn name(self) -> &'static str {
        match self {
            Tool::IpChanger => "IP Changer (TCP/IPv4)",
            Tool::ModbusPoll => "Modbus Poll",
            Tool::Bacnet => "BACnet/IP Explorer",
            Tool::OpcUa => "OPC UA Client",
            Tool::Snmp => "SNMP Browser",
        }
    }

    fn short(self) -> &'static str {
        match self {
            Tool::IpChanger => "IP Changer",
            Tool::ModbusPoll => "Modbus Poll",
            Tool::Bacnet => "BACnet/IP",
            Tool::OpcUa => "OPC UA",
            Tool::Snmp => "SNMP",
        }
    }

    fn subtitle(self) -> &'static str {
        match self {
            Tool::IpChanger => "Set the IP of this computer",
            Tool::ModbusPoll => "Read and write registers",
            Tool::Bacnet => "Find devices, command points",
            Tool::OpcUa => "Watch and write server values",
            Tool::Snmp => "Network devices, UPS, printers",
        }
    }

    /// Its topic in the guide.
    fn help(self) -> &'static str {
        match self {
            Tool::IpChanger => "ip",
            Tool::ModbusPoll => "modbus",
            Tool::Bacnet => "bacnet",
            Tool::OpcUa => "opcua",
            Tool::Snmp => "snmp",
        }
    }

    fn icon(self) -> &'static str {
        match self {
            Tool::IpChanger => "🌐",
            Tool::ModbusPoll => "🔌",
            Tool::Bacnet => "🏢",
            Tool::OpcUa => "🏭",
            Tool::Snmp => "📡",
        }
    }
}

/// (topic in the guide, name in the Help menu)
fn help_topics() -> Vec<(&'static str, String)> {
    let tools = Tool::ALL.iter().map(|t| (t.help(), format!("{}  {}", t.icon(), tr(t.short()))));
    tools.chain([("general", format!("☰  {}", tr("General")))]).collect()
}

struct Shell {
    tool: Tool,
    ip: Option<ip_changer::IpChanger>,
    modbus: Option<modbus::ModbusPoll>,
    bacnet: Option<bacnet::BacnetTool>,
    opcua: Option<opcua_tool::OpcUaTool>,
    snmp: Option<snmp::SnmpTool>,
    /// False while the page that gets the program ready is shown.
    opened: bool,
    show_about: bool,
    /// Topic of the open guide.
    help: Option<&'static str>,
    title: String,
    theme: ThemePreference,
    theme_applied: Option<ThemePreference>,
    nav_expanded: bool,
    narrow: bool,
    start: Option<f64>,
    switched_at: f64,
    updater: updater::Updater,
    logo: egui::TextureHandle,
    logo_small: egui::TextureHandle,
}

fn language_switch(ui: &mut egui::Ui) {
    let mut lang = i18n::current();
    if ui_util::segmented(ui, &mut lang, &Lang::ALL.map(|l| (l.0, l.2))) {
        i18n::set(lang);
        lang.save();
    }
}

impl Shell {
    fn badge(&self, t: Tool) -> Option<Color32> {
        match t {
            Tool::ModbusPoll => self.modbus.as_ref().filter(|m| m.is_connected()).map(|_| OK),
            Tool::OpcUa => self.opcua.as_ref().filter(|o| o.is_connected()).map(|_| OK),
            _ => None,
        }
    }

    fn switch(&mut self, ctx: &egui::Context, t: Tool) {
        if self.tool != t {
            self.tool = t;
            self.switched_at = ui_util::now(ctx);
        }
    }

    /// Shown the first time, while the program gets what it needs.
    fn prepare(&mut self, ctx: &egui::Context) {
        egui::CentralPanel::default().show(ctx, |ui| {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::TOP), language_switch);
            ui.vertical_centered(|ui| {
                ui.add_space((ui.available_height() * 0.12).max(8.0));
                ui.add(egui::Image::new((self.logo.id(), Vec2::new(220.0, 220.0 / self.logo.aspect_ratio()))));
                ui.add_space(12.0);
                ui.label(RichText::new(tr("Getting the program ready")).size(22.0).strong());
                ui.label(tr("The first time, it downloads what BACnet needs (about 30 MB). After that it opens right away."));
                ui.add_space(20.0);
                bacnet::setup::show(ui);
                ui.add_space(28.0);
                // Setting the IP may be what it takes to get online.
                if ui.button(tr("Open the program now")).clicked() {
                    self.opened = true;
                }
                ui.label(RichText::new(tr("Everything except BACnet already works.")).small().weak());
            });
        });
    }

    fn sidebar(&mut self, ctx: &egui::Context) {
        let frame = egui::Frame::side_top_panel(&ctx.style())
            .fill(ctx.style().visuals.extreme_bg_color)
            .inner_margin(egui::Margin::symmetric(8.0, 10.0));
        let collapsed = egui::SidePanel::left("nav_collapsed").resizable(false).exact_width(60.0).frame(frame);
        let expanded = egui::SidePanel::left("nav_expanded").resizable(false).exact_width(236.0).frame(frame);
        egui::SidePanel::show_animated_between(ctx, self.nav_expanded, collapsed, expanded, |ui, t| {
            // Toggle button.
            let toggle = ui.add(egui::Button::new(RichText::new("☰").size(18.0)).frame(false));
            if toggle.on_hover_text(if self.nav_expanded { tr("Collapse") } else { tr("Expand") }).clicked() {
                self.nav_expanded = !self.nav_expanded;
            }
            ui.add_space(8.0);

            let indicator = ui.painter().add(Shape::Noop);
            let mut target = None;
            for tool in Tool::ALL {
                let selected = tool == self.tool;
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 50.0), Sense::click());
                let hover = ui.ctx().animate_bool_with_time(resp.id, resp.hovered(), 0.15);
                if hover > 0.0 && !selected {
                    ui.painter().rect_filled(rect, Rounding::same(9.0), ACCENT.gamma_multiply(0.10 * hover));
                }
                if selected {
                    target = Some(rect);
                }
                let icon_c = egui::pos2(rect.left() + 22.0, rect.center().y);
                let icon_size = 19.0 + 2.0 * hover;
                let icon_color = if selected { ACCENT } else { ui.visuals().text_color() };
                ui.painter().text(icon_c, egui::Align2::CENTER_CENTER, tool.icon(), egui::FontId::proportional(icon_size), icon_color);
                if let Some(c) = self.badge(tool) {
                    let p = icon_c + Vec2::new(10.0, -10.0);
                    let pulse = (ui_util::now(ctx) as f32 * 0.9).fract();
                    ui.painter().circle_filled(p, 3.0 + 4.0 * pulse, c.gamma_multiply(0.4 * (1.0 - pulse)));
                    ui.painter().circle_filled(p, 3.5, c);
                    ctx.request_repaint();
                }
                if t > 0.05 {
                    let text_color = if selected { ui.visuals().strong_text_color() } else { ui.visuals().text_color() };
                    let x = rect.left() + 44.0 + (1.0 - t) * -12.0;
                    ui.painter().text(
                        egui::pos2(x, rect.center().y - 8.0),
                        egui::Align2::LEFT_CENTER,
                        tr(tool.short()),
                        egui::FontId::proportional(15.5),
                        text_color.gamma_multiply(t),
                    );
                    ui.painter().text(
                        egui::pos2(x, rect.center().y + 9.0),
                        egui::Align2::LEFT_CENTER,
                        tr(tool.subtitle()),
                        egui::FontId::proportional(12.0),
                        ui.visuals().text_color().gamma_multiply(0.7 * t),
                    );
                }
                let resp = if t < 0.5 { resp.on_hover_text(tool.name()) } else { resp };
                if resp.clicked() {
                    self.switch(ctx, tool);
                }
                ui.add_space(2.0);
            }
            // Sliding selection indicator.
            if let Some(r) = target {
                let y = ui.ctx().animate_value_with_time(Id::new("nav_indicator"), r.top(), 0.28);
                let rect = egui::Rect::from_min_size(egui::pos2(r.left(), y), r.size());
                let bar = egui::Rect::from_min_size(egui::pos2(rect.left(), rect.top() + 10.0), Vec2::new(3.5, rect.height() - 20.0));
                ui.painter().set(
                    indicator,
                    Shape::Vec(vec![
                        Shape::rect_filled(rect, Rounding::same(9.0), ACCENT.gamma_multiply(0.22)),
                        Shape::rect_filled(bar, Rounding::same(2.0), ACCENT),
                    ]),
                );
            }

            // Footer: theme switch.
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
                let cur = THEMES.iter().position(|x| x.0 == self.theme).unwrap_or(2);
                if t > 0.5 {
                    // Segmented System | Light | Dark switch with a sliding highlight.
                    let w = ui.available_width().min(186.0);
                    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::hover());
                    let cell = w / 3.0;
                    let vis = ui.visuals().clone();
                    let p = ui.painter();
                    p.rect_filled(rect, Rounding::same(9.0), vis.extreme_bg_color);
                    p.rect_stroke(rect, Rounding::same(9.0), vis.widgets.noninteractive.bg_stroke);
                    let x = ui.ctx().animate_value_with_time(Id::new("theme_seg"), cur as f32, 0.22);
                    let hl = egui::Rect::from_min_size(
                        egui::pos2(rect.left() + x * cell + 2.0, rect.top() + 2.0),
                        Vec2::new(cell - 4.0, rect.height() - 4.0),
                    );
                    p.rect_filled(hl, Rounding::same(7.0), ACCENT.gamma_multiply(0.25));
                    for (i, (pref, icon, name)) in THEMES.iter().enumerate() {
                        let r = egui::Rect::from_min_size(egui::pos2(rect.left() + i as f32 * cell, rect.top()), Vec2::new(cell, rect.height()));
                        let resp = ui.interact(r, Id::new(("theme_btn", i)), Sense::click()).on_hover_text(trm(&format!("{name} theme")));
                        let col = if i == cur {
                            ACCENT
                        } else if resp.hovered() {
                            vis.strong_text_color()
                        } else {
                            vis.weak_text_color()
                        };
                        ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, *icon, egui::FontId::proportional(15.0), col);
                        if resp.clicked() {
                            self.theme = *pref;
                        }
                    }
                } else {
                    let (_, icon, name) = THEMES[cur];
                    if ui.add(egui::Button::new(icon).frame(false)).on_hover_text(trm(&format!("Theme: {name} (click to change)"))).clicked() {
                        self.theme = THEMES[(cur + 1) % 3].0;
                    }
                }
                if t > 0.5 {
                    ui.label(RichText::new(format!("v{}", env!("CARGO_PKG_VERSION"))).small().weak());
                }
                if let Some(text) = self.updater.notice().map(|t| trm(&t)) {
                    let label = if t > 0.5 { format!("⬆  {text}") } else { "⬆".into() };
                    if ui.button(RichText::new(label).color(ACCENT)).on_hover_text(text).clicked() {
                        self.updater.open();
                    }
                }
            });
        });
    }
}

impl eframe::App for Shell {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.theme_applied != Some(self.theme) {
            ctx.set_theme(self.theme);
            if self.theme_applied.is_some() {
                save_theme(self.theme);
                // Cross-fade the page into the new colours.
                self.switched_at = ui_util::now(ctx);
            }
            self.theme_applied = Some(self.theme);
        }
        // Ctrl+Shift+L toggles light / dark.
        if ctx.input_mut(|i| i.consume_key(egui::Modifiers::COMMAND | egui::Modifiers::SHIFT, egui::Key::L)) {
            self.theme = if ctx.theme() == egui::Theme::Dark { ThemePreference::Light } else { ThemePreference::Dark };
        }
        let now = ui_util::now(ctx);
        let start = *self.start.get_or_insert(now);

        if !self.opened {
            self.opened = bacnet::setup::is_ready();
            if !self.opened {
                self.prepare(ctx);
                ui_util::splash(ctx, &self.logo, (now - start) as f32, 1.9);
                return;
            }
        }

        // Create tools lazily, the first time they are opened.
        match self.tool {
            Tool::IpChanger if self.ip.is_none() => self.ip = Some(ip_changer::IpChanger::new(ctx.clone())),
            Tool::ModbusPoll if self.modbus.is_none() => self.modbus = Some(modbus::ModbusPoll::new(ctx.clone())),
            Tool::Bacnet if self.bacnet.is_none() => self.bacnet = Some(bacnet::BacnetTool::new(ctx.clone())),
            Tool::OpcUa if self.opcua.is_none() => self.opcua = Some(opcua_tool::OpcUaTool::new(ctx.clone())),
            Tool::Snmp if self.snmp.is_none() => self.snmp = Some(snmp::SnmpTool::new(ctx.clone())),
            _ => {}
        }
        // Modbus keeps polling in the background even when another tool is shown.
        if let Some(m) = self.modbus.as_mut() {
            m.process_events();
        }

        let title = match (self.tool, &self.modbus) {
            (Tool::ModbusPoll, Some(m)) => format!("ANYSUPPLY Tool — {}", m.title()),
            (t, _) => format!("ANYSUPPLY Tool — {}", t.name()),
        };
        if title != self.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.title = title;
        }

        egui::TopBottomPanel::top("menu_bar")
            .frame(
                egui::Frame::side_top_panel(&ctx.style())
                    .fill(ctx.style().visuals.extreme_bg_color)
                    .inner_margin(egui::Margin::symmetric(10.0, 6.0)),
            )
            .show(ctx, |ui| {
                egui::menu::bar(ui, |ui| {
                    ui.add(egui::Image::new((self.logo_small.id(), Vec2::new(48.0, 22.0))));
                    ui.label(RichText::new(tr("ANYSUPPLY")).strong().color(ACCENT).size(15.0));
                    ui.add_space(8.0);
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.menu_button(tr("Help"), |ui| {
                            ui.label(RichText::new(tr("How to use")).small().weak());
                            for (id, name) in help_topics() {
                                if ui.button(name).clicked() {
                                    self.help = Some(id);
                                    ui.close_menu();
                                }
                            }
                            ui.separator();
                            if ui.button(tr("Check for updates…")).clicked() {
                                self.updater.open();
                                ui.close_menu();
                            }
                            if ui.button(tr("About")).clicked() {
                                self.show_about = true;
                                ui.close_menu();
                            }
                        });
                        language_switch(ui);
                    });
                });
            });

        // A small window needs the room for the tool. The list can still be opened with its button.
        let narrow = ctx.screen_rect().width() < 1000.0;
        if narrow != self.narrow {
            self.narrow = narrow;
            self.nav_expanded = !narrow;
        }
        self.sidebar(ctx);
        let content = ctx.available_rect();

        match self.tool {
            Tool::IpChanger => {
                if let Some(t) = self.ip.as_mut() {
                    t.show(ctx)
                }
            }
            Tool::ModbusPoll => {
                if let Some(t) = self.modbus.as_mut() {
                    t.show(ctx)
                }
            }
            Tool::Bacnet => {
                if let Some(t) = self.bacnet.as_mut() {
                    t.show(ctx)
                }
            }
            Tool::OpcUa => {
                if let Some(t) = self.opcua.as_mut() {
                    t.show(ctx)
                }
            }
            Tool::Snmp => {
                if let Some(t) = self.snmp.as_mut() {
                    t.show(ctx)
                }
            }
        }

        egui::Window::new(tr("About"))
            .id(egui::Id::new("About"))
            .open(&mut self.show_about)
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.vertical_centered(|ui| {
                    ui.add(egui::Image::new((self.logo.id(), Vec2::new(220.0, 220.0 / self.logo.aspect_ratio()))));
                    ui.heading("ANYSUPPLY Tool");
                    ui.label(RichText::new(trm(&format!("Version {}", env!("CARGO_PKG_VERSION")))).weak());
                });
                ui.add_space(6.0);
                for t in Tool::ALL {
                    ui.label(format!("{}  {} — {}", t.icon(), t.name(), tr(t.subtitle())));
                }
            });

        if let Some(topic) = ui_util::take_help(ctx) {
            self.help = Some(topic);
        }
        help::window(ctx, &mut self.help, &help_topics());
        self.updater.window(ctx);

        ui_util::fade_overlay(ctx, content, self.switched_at, 0.3);
        ui_util::show_toasts(ctx);
        ui_util::splash(ctx, &self.logo, (now - start) as f32, 1.9);
    }
}

/// The window and taskbar icon. On macOS the app bundle has it; empty data keeps eframe from
/// replacing it with its own.
fn window_icon() -> egui::IconData {
    if cfg!(target_os = "macos") {
        return egui::IconData::default();
    }
    eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()
}

fn main() -> eframe::Result<()> {
    #[cfg(windows)]
    if let Some(code) = ip_changer::run_helper(&std::env::args().skip(1).collect::<Vec<_>>()) {
        std::process::exit(code);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("ANYSUPPLY Tool")
            .with_icon(window_icon())
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([820.0, 600.0]),
        ..Default::default()
    };
    eframe::run_native(
        "ANYSUPPLY Tool",
        options,
        Box::new(|cc| {
            ui_util::install_fonts(&cc.egui_ctx);
            ui_util::install_themes(&cc.egui_ctx);
            i18n::set(Lang::load());
            bacnet::setup::start(&cc.egui_ctx);
            Ok(Box::new(Shell {
                tool: match std::env::var("ANYSUPPLY_START").unwrap_or_default().as_str() {
                    "modbus" => Tool::ModbusPoll,
                    "bacnet" => Tool::Bacnet,
                    "opcua" => Tool::OpcUa,
                    "snmp" => Tool::Snmp,
                    _ => Tool::IpChanger,
                },
                ip: None,
                modbus: None,
                bacnet: None,
                opcua: None,
                snmp: None,
                opened: false,
                show_about: false,
                help: None,
                title: String::new(),
                theme: load_theme(),
                theme_applied: None,
                nav_expanded: true,
                narrow: false,
                start: None,
                switched_at: -10.0,
                updater: updater::Updater::new(cc.egui_ctx.clone()),
                logo: ui_util::load_png(&cc.egui_ctx, "logo", include_bytes!("../assets/logo.png")),
                logo_small: ui_util::load_png(&cc.egui_ctx, "logo_small", include_bytes!("../assets/mark.png")),
            }))
        }),
    )
}
