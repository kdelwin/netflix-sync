//! Ventana de Voz (egui). Mismo diseño que la versión web: oscuro, rojo, íconos de línea.

use std::path::PathBuf;
use std::time::Duration;

use eframe::egui::{self, Align, Align2, Color32, CornerRadius, FontId, Layout, Margin, RichText, Sense, Stroke, Vec2};
use egui_phosphor::regular as icon;

use crate::call::{Cmd, Conn};
use crate::{Session, start_session};

const BG: Color32 = Color32::from_rgb(0x0f, 0x0f, 0x10);
const PANEL: Color32 = Color32::from_rgb(0x17, 0x17, 0x1a);
const PANEL2: Color32 = Color32::from_rgb(0x20, 0x20, 0x24);
const LINE: Color32 = Color32::from_rgb(0x2a, 0x2a, 0x2f);
const RED: Color32 = Color32::from_rgb(0xe5, 0x09, 0x14);
const GREEN: Color32 = Color32::from_rgb(0x22, 0xc5, 0x5e);
const AMBER: Color32 = Color32::from_rgb(0xf5, 0x9e, 0x0b);
const TEXT: Color32 = Color32::from_rgb(0xf4, 0xf4, 0xf5);
const MUTED: Color32 = Color32::from_rgb(0xa1, 0xa1, 0xaa);
const DIM: Color32 = Color32::from_rgb(0x71, 0x71, 0x7a);
const WEB: &str = "https://netflix-sync-kdelwin.onrender.com";

pub fn run() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Voz")
            .with_inner_size([420.0, 640.0])
            .with_min_inner_size([360.0, 480.0])
            .with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).unwrap_or_default()),
        ..Default::default()
    };
    eframe::run_native("Voz", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

struct App {
    rt: tokio::runtime::Runtime,
    name: String,
    room: String,
    error: String,
    session: Option<Session>,
    muted: bool,
    toast: Option<(String, std::time::Instant)>,
}

fn config_path() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA").or_else(|| std::env::var_os("HOME"))?;
    let dir = PathBuf::from(base).join("VozNativo");
    std::fs::create_dir_all(&dir).ok()?;
    Some(dir.join("config.json"))
}

fn gen_code() -> String {
    const C: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    (0..6).map(|_| C[rand::random_range(0..C.len())] as char).collect()
}

fn initials(n: &str) -> String {
    n.split_whitespace().filter_map(|w| w.chars().next()).take(2).collect::<String>().to_uppercase()
}

fn color_for(name: &str) -> Color32 {
    let mut h: u32 = 0;
    for c in name.chars() {
        h = (h.wrapping_mul(31).wrapping_add(c as u32)) % 360;
    }
    let (r, g, b) = hsl(h as f32, 0.45, 0.35);
    Color32::from_rgb(r, g, b)
}

fn hsl(h: f32, s: f32, l: f32) -> (u8, u8, u8) {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let x = c * (1.0 - ((h / 60.0) % 2.0 - 1.0).abs());
    let m = l - c / 2.0;
    let (r, g, b) = match h as u32 {
        0..=59 => (c, x, 0.0),
        60..=119 => (x, c, 0.0),
        120..=179 => (0.0, c, x),
        180..=239 => (0.0, x, c),
        240..=299 => (x, 0.0, c),
        _ => (c, 0.0, x),
    };
    (((r + m) * 255.0) as u8, ((g + m) * 255.0) as u8, ((b + m) * 255.0) as u8)
}

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut fonts = egui::FontDefinitions::default();
        egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
        cc.egui_ctx.set_fonts(fonts);

        let mut style = (*cc.egui_ctx.global_style()).clone();
        style.visuals = egui::Visuals::dark();
        style.visuals.panel_fill = BG;
        style.visuals.window_fill = PANEL;
        style.visuals.extreme_bg_color = PANEL2;
        style.visuals.selection.bg_fill = RED;
        style.visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
        style.visuals.widgets.hovered.corner_radius = CornerRadius::same(10);
        style.visuals.widgets.active.corner_radius = CornerRadius::same(10);
        style.spacing.button_padding = Vec2::new(12.0, 8.0);
        cc.egui_ctx.set_global_style(style);

        let (mut name, mut room) = (String::new(), String::new());
        if let Some(p) = config_path() {
            if let Ok(t) = std::fs::read_to_string(p) {
                if let Ok(v) = serde_json::from_str::<serde_json::Value>(&t) {
                    name = v["name"].as_str().unwrap_or("").to_string();
                    room = v["room"].as_str().unwrap_or("").to_string();
                }
            }
        }
        Self {
            rt: tokio::runtime::Runtime::new().expect("tokio"),
            name,
            room,
            error: String::new(),
            session: None,
            muted: false,
            toast: None,
        }
    }

    fn save(&self) {
        if let Some(p) = config_path() {
            let _ = std::fs::write(p, serde_json::json!({ "name": self.name, "room": self.room }).to_string());
        }
    }

    fn join(&mut self) {
        self.room = self.room.trim().to_uppercase();
        if self.room.is_empty() {
            self.error = "Escribe o genera un código de sala.".into();
            return;
        }
        let name = if self.name.trim().is_empty() { "Invitado".to_string() } else { self.name.trim().to_string() };
        self.save();
        match start_session(&self.rt, name, self.room.clone()) {
            Ok(s) => {
                self.error.clear();
                self.muted = false;
                self.session = Some(s);
            }
            Err(e) => self.error = format!("No se pudo usar el audio: {e}"),
        }
    }

    fn leave(&mut self) {
        if let Some(s) = self.session.take() {
            let _ = s.cmds.send(Cmd::Leave);
        }
    }

    fn join_screen(&mut self, ui: &mut egui::Ui) {
        ui.add_space(40.0);
        ui.vertical_centered(|ui| {
            egui::Frame::new()
                .fill(PANEL)
                .stroke(Stroke::new(1.0, LINE))
                .corner_radius(CornerRadius::same(20))
                .inner_margin(Margin::same(24))
                .show(ui, |ui| {
                    ui.set_width(320.0);
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::CHAT_CIRCLE_DOTS).size(30.0).color(RED));
                        ui.label(RichText::new("Voz").size(26.0).strong().color(TEXT));
                    });
                    ui.label(RichText::new("Llamadas de voz con tus amigos usando un código de sala.").color(MUTED));
                    ui.add_space(14.0);

                    ui.label(RichText::new("Tu nombre").color(MUTED).size(13.0));
                    field(ui, icon::USER, &mut self.name, "Kevin");
                    ui.add_space(8.0);
                    ui.label(RichText::new("Código de sala").color(MUTED).size(13.0));
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(icon::HASH).size(18.0).color(DIM));
                        let r = ui.add(egui::TextEdit::singleline(&mut self.room).hint_text("ABC123").desired_width(220.0).font(FontId::proportional(16.0)));
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            self.join();
                        }
                        if ui.add(egui::Button::new(RichText::new(icon::SHUFFLE).size(16.0))).on_hover_text("Generar código").clicked() {
                            self.room = gen_code();
                        }
                    });
                    ui.add_space(18.0);
                    let btn = egui::Button::new(RichText::new(format!("{}  Entrar a la llamada", icon::PHONE)).size(16.0).strong().color(Color32::WHITE))
                        .fill(RED)
                        .corner_radius(CornerRadius::same(12))
                        .min_size(Vec2::new(ui.available_width(), 44.0));
                    if ui.add(btn).clicked() {
                        self.join();
                    }
                    if !self.error.is_empty() {
                        ui.add_space(8.0);
                        ui.label(RichText::new(&self.error).color(Color32::from_rgb(0xf8, 0x71, 0x71)));
                    }
                    ui.add_space(8.0);
                    ui.label(RichText::new(format!("{}  Cancelación de eco activada", icon::CHECK_CIRCLE)).size(12.0).color(DIM));
                    });
                });
        });
    }

    fn call_screen(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        let Some(s) = &self.session else { return };
        let v = s.view.lock().unwrap().clone();
        if v.ended {
            self.session = None;
            return;
        }
        let bus = s.bus.clone();
        let (mut toggle_mute, mut leave, mut invite) = (false, false, false);

        // ---- Controles (abajo) ----
        egui::Panel::bottom("controles")
            .frame(egui::Frame::new().fill(PANEL).inner_margin(Margin::same(14)))
            .show(ui, |ui| {
                ui.columns(2, |cols| {
                    cols[0].with_layout(Layout::top_down(Align::Center), |ui| {
                        let (ic, label, fill, fg) = if self.muted {
                            (icon::MICROPHONE_SLASH, "Activar", Color32::from_rgb(0x3f, 0x12, 0x15), Color32::from_rgb(0xf8, 0x71, 0x71))
                        } else {
                            (icon::MICROPHONE, "Silenciar", PANEL2, TEXT)
                        };
                        toggle_mute = round_button(ui, ic, fill, fg).clicked();
                        ui.label(RichText::new(label).size(12.0).color(MUTED));
                    });
                    cols[1].with_layout(Layout::top_down(Align::Center), |ui| {
                        leave = round_button(ui, icon::PHONE_X, RED, Color32::WHITE).clicked();
                        ui.label(RichText::new("Salir").size(12.0).color(MUTED));
                    });
                });
            });

        // ---- Encabezado ----
        egui::Frame::new().fill(PANEL).inner_margin(Margin::symmetric(14, 10)).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(RichText::new(format!("{} {}", icon::HASH, self.room)).size(16.0).strong().color(TEXT));
                    ui.horizontal(|ui| {
                        let col = if v.online { GREEN } else { AMBER };
                        let (r, _) = ui.allocate_exact_size(Vec2::splat(10.0), Sense::hover());
                        ui.painter().circle_filled(r.center(), 4.0, col);
                        ui.label(RichText::new(&v.status).size(13.0).color(MUTED));
                    });
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    invite = ui.add(egui::Button::new(RichText::new(format!("{}  Invitar", icon::LINK)))).on_hover_text("Copiar enlace de la sala").clicked();
                });
            });
        });

        // ---- Personas ----
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            ui.label(RichText::new(format!("{}  EN LA LLAMADA", icon::USERS)).size(12.0).color(DIM));
        });
        ui.add_space(6.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.spacing_mut().item_spacing.y = 8.0;
            let me_name = if self.name.trim().is_empty() { "Invitado" } else { self.name.trim() };
            let me_speaking = bus.is_speaking("me") && !self.muted;
            person_card(ui, me_name, &initials(me_name), color_for(me_name), if me_speaking { "Hablando" } else { "Tú" }, me_speaking, self.muted, false);
            for p in &v.people {
                let tag = match p.conn {
                    Conn::Connecting => "Conectando…",
                    Conn::Connected => "En la llamada",
                    Conn::Unstable => "Conexión inestable",
                    Conn::Failed => "Sin conexión",
                };
                let bot_talking_from_here = v.bot.as_ref().is_some_and(|b| b.speaking && b.host_name == p.name);
                let speaking = bus.is_speaking(&p.id) && !bot_talking_from_here;
                person_card(ui, &p.name, &initials(&p.name), color_for(&p.name), if speaking { "Hablando" } else { tag }, speaking, p.muted, false);
            }
            if let Some(b) = &v.bot {
                let tag = if b.speaking { "Hablando".to_string() } else { format!("Lo invitó {}", b.host_name) };
                person_card(ui, "Jarvis", icon::ROBOT, Color32::from_rgb(0x9b, 0x1c, 0x6e), &tag, b.speaking, false, true);
            }
            if let Some(e) = &v.error {
                ui.horizontal(|ui| {
                    ui.add_space(14.0);
                    ui.label(RichText::new(format!("{}  {e}", icon::WARNING)).color(AMBER).size(12.0));
                });
            }
        });

        if invite {
            ctx.copy_text(format!("{WEB}/?sala={}", self.room));
            self.toast = Some(("Enlace copiado".into(), std::time::Instant::now()));
        }
        if toggle_mute {
            self.muted = !self.muted;
            if let Some(s) = &self.session {
                let _ = s.cmds.send(Cmd::Mute(self.muted));
            }
        }
        if leave {
            self.leave();
        }
    }
}

fn field(ui: &mut egui::Ui, ic: &str, value: &mut String, hint: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(ic).size(18.0).color(DIM));
        ui.add(egui::TextEdit::singleline(value).hint_text(hint).desired_width(ui.available_width()).font(FontId::proportional(16.0)));
    });
}

fn round_button(ui: &mut egui::Ui, ic: &str, fill: Color32, fg: Color32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(56.0), Sense::click());
    let hover = resp.hovered();
    let f = if hover { fill.gamma_multiply(1.25) } else { fill };
    ui.painter().circle(rect.center(), 28.0, f, Stroke::new(1.0, LINE));
    ui.painter().text(rect.center(), Align2::CENTER_CENTER, ic, FontId::proportional(24.0), fg);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

#[allow(clippy::too_many_arguments)]
fn person_card(ui: &mut egui::Ui, name: &str, avatar_text: &str, color: Color32, tag: &str, speaking: bool, muted: bool, is_bot: bool) {
    egui::Frame::new()
        .fill(PANEL)
        .stroke(Stroke::new(1.0, LINE))
        .corner_radius(CornerRadius::same(14))
        .inner_margin(Margin::same(10))
        .outer_margin(Margin::symmetric(14, 0))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) = ui.allocate_exact_size(Vec2::splat(46.0), Sense::hover());
                let c = rect.center();
                if speaking {
                    ui.painter().circle_stroke(c, 22.0, Stroke::new(2.5, GREEN));
                }
                ui.painter().circle_filled(c, 19.0, color);
                let size = if is_bot { 20.0 } else { 15.0 };
                ui.painter().text(c, Align2::CENTER_CENTER, avatar_text, FontId::proportional(size), Color32::WHITE);
                ui.add_space(6.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(name).strong().color(TEXT));
                    ui.label(RichText::new(tag).size(12.0).color(if speaking { GREEN } else { DIM }));
                });
                if muted {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(RichText::new(icon::MICROPHONE_SLASH).size(16.0).color(Color32::from_rgb(0xf8, 0x71, 0x71)));
                    });
                }
            });
        });
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if std::env::var_os("VOZ_AUTOENTRAR").is_some() && self.session.is_none() && self.error.is_empty() && !self.toast.as_ref().is_some_and(|t| t.0 == "auto") {
            self.toast = Some(("auto".into(), std::time::Instant::now() - Duration::from_secs(5)));
            self.join();
        }
        if self.session.is_some() {
            self.call_screen(&ctx, ui);
        } else {
            self.join_screen(ui);
        }
        if let Some((t, at)) = &self.toast {
            if at.elapsed() < Duration::from_secs(2) {
                egui::Area::new(egui::Id::unique("toast")).anchor(Align2::CENTER_BOTTOM, [0.0, -110.0]).show(&ctx, |ui| {
                    egui::Frame::new().fill(PANEL2).corner_radius(CornerRadius::same(10)).inner_margin(Margin::symmetric(14, 8)).show(ui, |ui| {
                        ui.label(RichText::new(t).color(TEXT));
                    });
                });
            } else {
                self.toast = None;
            }
        }
        ctx.request_repaint_after(Duration::from_millis(100));
    }

    fn on_exit(&mut self) {
        self.leave();
        std::thread::sleep(Duration::from_millis(300));
    }
}
