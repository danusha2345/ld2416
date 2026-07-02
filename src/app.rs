//! GUI приборной панели LD2416 на egui.

use std::collections::VecDeque;

use eframe::egui;
use egui::{Color32, RichText, Stroke, Vec2};
use egui_plot::{Bar, BarChart, Line, Plot, PlotPoints, VLine};

use crate::protocol::{self, Report, SensorParams};
use crate::serial::{self, Event, Link};

const MAX_HIST: usize = 240;
const SPORT_MODULI: [u16; 4] = [60, 70, 80, 100];

pub struct App {
    port: String,
    baud: u32,
    ports: Vec<String>,
    link: Option<Link>,
    status: String,

    last: Option<Report>,
    frames: u64,
    dist_hist: VecDeque<f64>,
    energy_ceiling: f32, // растущий потолок оси Y (чтобы бары не прыгали)

    version: String,
    serial_no: String,
    params: Option<SensorParams>, // прочитанные/редактируемые (не хардкод)
}

impl Default for App {
    fn default() -> Self {
        let ports = serial::list_ports();
        let port = if ports.iter().any(|p| p == "/dev/ttyUSB0") {
            "/dev/ttyUSB0".to_string()
        } else {
            ports.first().cloned().unwrap_or_else(|| "/dev/ttyUSB0".into())
        };
        Self {
            port,
            baud: 115200,
            ports,
            link: None,
            status: "не подключено".into(),
            last: None,
            frames: 0,
            dist_hist: VecDeque::with_capacity(MAX_HIST),
            energy_ceiling: 30.0,
            version: String::new(),
            serial_no: String::new(),
            params: None,
        }
    }
}

impl App {
    fn connect(&mut self) {
        self.link = Some(serial::open(&self.port, self.baud));
        self.status = format!("подключение к {} @ {}…", self.port, self.baud);
        self.frames = 0;
        self.dist_hist.clear();
        self.energy_ceiling = 30.0;
    }

    fn disconnect(&mut self) {
        self.link = None; // Drop останавливает поток
        self.status = "отключено".into();
    }

    fn drain_events(&mut self) {
        let mut evs = Vec::new();
        if let Some(link) = &self.link {
            while let Ok(ev) = link.events.try_recv() {
                evs.push(ev);
            }
        }
        for ev in evs {
            match ev {
                Event::Opened => {
                    self.status = format!("подключено к {} @ {}", self.port, self.baud);
                }
                Event::Report(r) => {
                    self.frames += 1;
                    if self.dist_hist.len() == MAX_HIST {
                        self.dist_hist.pop_front();
                    }
                    self.dist_hist.push_back(r.distance_m() as f64);
                    let peak = r
                        .sport_power
                        .iter()
                        .chain(r.static_power.iter())
                        .cloned()
                        .fold(0.0f32, f32::max);
                    self.energy_ceiling = self.energy_ceiling.max(peak);
                    self.last = Some(r);
                }
                Event::Config(reply) => self.apply_reply(reply),
                Event::Error(e) => self.status = format!("ошибка: {e}"),
                Event::Closed => {
                    self.link = None;
                    self.status = "порт закрыт".into();
                }
            }
        }
    }

    fn apply_reply(&mut self, reply: protocol::ConfigReply) {
        use protocol::ConfigReply::*;
        match reply {
            Version(v) => {
                self.version = v.clone();
                self.status = format!("версия ПО: {v}");
            }
            Serial(s) => {
                self.serial_no = s.clone();
                self.status = format!("серийный: {s}");
            }
            Params(p) => {
                self.status = format!(
                    "параметры прочитаны: max {:.1}м, задержка {}с, чувств {}, {}",
                    p.max_distance_m,
                    p.delay_time_s,
                    p.sport_modulus,
                    if p.wall_mount { "стена" } else { "потолок" }
                );
                self.params = Some(p);
            }
            Ack { which, ok } => {
                self.status = format!("{which}: {}", if ok { "OK" } else { "ошибка" });
            }
            Other => {}
        }
    }

    fn send(&self, frame: Vec<u8>) {
        if let Some(link) = &self.link {
            link.send(frame);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain_events();
        if self.link.is_some() {
            ui.ctx().request_repaint(); // живое обновление
        }

        egui::Panel::top("top").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.label("Порт:");
                let ports = self.ports.clone();
                egui::ComboBox::from_id_salt("port")
                    .selected_text(&self.port)
                    .show_ui(ui, |ui| {
                        for p in &ports {
                            ui.selectable_value(&mut self.port, p.clone(), p);
                        }
                    });
                if ui.button("⟳").on_hover_text("обновить список портов").clicked() {
                    self.ports = serial::list_ports();
                }
                ui.label("Скорость:");
                egui::ComboBox::from_id_salt("baud")
                    .selected_text(self.baud.to_string())
                    .show_ui(ui, |ui| {
                        for b in [115200u32, 256000] {
                            ui.selectable_value(&mut self.baud, b, b.to_string());
                        }
                    });

                let connected = self.link.is_some();
                let (label, color) = if connected {
                    ("⏹ Отключить", Color32::from_rgb(200, 80, 80))
                } else {
                    ("▶ Подключить", Color32::from_rgb(80, 170, 90))
                };
                if ui.add(egui::Button::new(RichText::new(label).color(Color32::WHITE)).fill(color)).clicked() {
                    if connected {
                        self.disconnect();
                    } else {
                        self.connect();
                    }
                }
                ui.separator();
                ui.label(&self.status);
            });
            ui.add_space(4.0);
        });

        egui::Panel::bottom("bottom").show(ui, |ui| {
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                ui.label(format!("кадров: {}", self.frames));
                if !self.version.is_empty() {
                    ui.separator();
                    ui.label(format!("ПО: {}", self.version));
                }
                if !self.serial_no.is_empty() {
                    ui.separator();
                    ui.label(format!("SN: {}", self.serial_no));
                }
            });
            ui.add_space(2.0);
        });

        egui::Panel::right("settings").default_size(240.0).resizable(true).show(ui, |ui| {
            ui.add_space(6.0);
            ui.heading("Команды");
            ui.add_enabled_ui(self.link.is_some(), |ui| {
                ui.horizontal(|ui| {
                    if ui.button("Версия ПО").clicked() {
                        self.send(protocol::cmd_read_version());
                    }
                    if ui.button("Серийный").clicked() {
                        self.send(protocol::cmd_read_serial());
                    }
                });
                if ui.button("Прочитать параметры").clicked() {
                    self.send(protocol::cmd_query_params());
                }
            });

            ui.separator();
            ui.heading("Параметры");
            if let Some(p) = &mut self.params {
                ui.add(
                    egui::Slider::new(&mut p.max_distance_m, 0.7..=10.5)
                        .text("макс. дистанция, м")
                        .step_by(0.1),
                );
                ui.add(egui::Slider::new(&mut p.delay_time_s, 0..=600).text("задержка, с"));
                ui.horizontal(|ui| {
                    ui.label("чувствит. движения:");
                    egui::ComboBox::from_id_salt("sport")
                        .selected_text(p.sport_modulus.to_string())
                        .show_ui(ui, |ui| {
                            for m in SPORT_MODULI {
                                ui.selectable_value(&mut p.sport_modulus, m, m.to_string());
                            }
                        });
                });
                ui.horizontal(|ui| {
                    ui.label("монтаж:");
                    ui.selectable_value(&mut p.wall_mount, false, "потолок");
                    ui.selectable_value(&mut p.wall_mount, true, "стена");
                });
                let params = p.clone();
                ui.add_enabled_ui(self.link.is_some(), |ui| {
                    if ui.button("✍ Записать параметры").clicked() {
                        self.send(protocol::cmd_set_params(&params));
                    }
                });
            } else {
                ui.label(
                    RichText::new("нажмите «Прочитать параметры»")
                        .italics()
                        .color(Color32::GRAY),
                );
            }
        });

        egui::CentralPanel::default().show(ui, |ui| {
            self.show_dashboard(ui);
        });
    }
}

impl App {
    fn show_dashboard(&self, ui: &mut egui::Ui) {
        let r = self.last.clone();

        // --- присутствие + дистанция ---
        ui.horizontal(|ui| {
            let (txt, col) = match &r {
                Some(rr) if rr.presence => ("● ЦЕЛЬ", Color32::from_rgb(70, 200, 110)),
                Some(_) => ("○ нет цели", Color32::from_rgb(120, 120, 120)),
                None => ("— нет данных", Color32::from_rgb(120, 120, 120)),
            };
            ui.label(RichText::new(txt).size(28.0).strong().color(col));
            ui.add_space(24.0);
            if let Some(rr) = &r {
                ui.label(RichText::new(format!("{:.2} м", rr.distance_m())).size(40.0).strong());
                ui.add_space(16.0);
                let light = if rr.has_light_sensor() {
                    rr.light.to_string()
                } else {
                    "нет датчика".into()
                };
                ui.label(RichText::new(format!("свет: {light}")).size(16.0).color(Color32::GRAY));
            }
        });
        ui.add_space(4.0);

        // --- радар-вид дистанции ---
        let max_m = self.params.as_ref().map(|p| p.max_distance_m).unwrap_or(7.5);
        self.radar(ui, r.as_ref(), max_m);
        ui.add_space(6.0);

        // --- график дистанции во времени ---
        ui.label(RichText::new("Дистанция во времени, м").strong());
        let pts: PlotPoints = self
            .dist_hist
            .iter()
            .enumerate()
            .map(|(i, &d)| [i as f64, d])
            .collect();
        Plot::new("dist_time")
            .height(120.0)
            .include_y(0.0)
            .include_y(max_m as f64)
            .show_axes([false, true])
            .show(ui, |pu| {
                pu.line(Line::new("дистанция", pts).color(Color32::from_rgb(90, 170, 240)).width(2.0));
            });

        ui.add_space(6.0);
        // --- энергии по дальности (16 gate) ---
        let target = r.as_ref().filter(|x| x.presence).map(|x| x.distance_m());
        let ceil = self.energy_ceiling;
        ui.columns(2, |cols| {
            gate_bars(
                &mut cols[0],
                "Энергия движения по дальности",
                r.as_ref().map(|x| &x.sport_power),
                Color32::from_rgb(240, 150, 70),
                target,
                ceil,
            );
            gate_bars(
                &mut cols[1],
                "Энергия статики по дальности",
                r.as_ref().map(|x| &x.static_power),
                Color32::from_rgb(110, 190, 130),
                target,
                ceil,
            );
        });
        ui.label(
            RichText::new("столбик = сила отражения на этой дистанции; ▏ зелёная линия — цель")
                .size(11.0)
                .color(Color32::GRAY),
        );
    }

    /// Полукруглый радар ±60° с маркером цели на дистанции (угол не измеряется — по оси).
    fn radar(&self, ui: &mut egui::Ui, r: Option<&Report>, max_m: f32) {
        let desired = Vec2::new(ui.available_width(), 300.0);
        let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
        let p = ui.painter_at(rect);
        let origin = egui::pos2(rect.center().x, rect.bottom() - 8.0);
        // −34 сверху: место под подпись дальней границы, чтобы её не срезало клипом
        let radius = (rect.height() - 34.0).min(rect.width() / 2.0 - 8.0);
        let grid = Stroke::new(1.0, Color32::from_gray(70));

        // сектор ±60° (полный размах 120°)
        let (a0, a1) = (-150f32.to_radians(), -30f32.to_radians()); // вверх ±60°
        for k in 0..=6 {
            let rr = radius * k as f32 / 6.0;
            let mut poly = Vec::new();
            let steps = 24;
            for s in 0..=steps {
                let a = a0 + (a1 - a0) * s as f32 / steps as f32;
                poly.push(origin + Vec2::new(a.cos() * rr, a.sin() * rr));
            }
            p.add(egui::Shape::line(poly, grid));
        }
        for k in 0..=6 {
            let a = a0 + (a1 - a0) * k as f32 / 6.0;
            p.line_segment([origin, origin + Vec2::new(a.cos() * radius, a.sin() * radius)], grid);
        }

        // маркер цели: по центральной оси (вверх), радиус ∝ дистанции
        if let Some(rr) = r {
            if rr.presence && max_m > 0.0 {
                let frac = (rr.distance_m() / max_m).clamp(0.0, 1.0);
                let a = -90f32.to_radians();
                let pos = origin + Vec2::new(a.cos() * radius * frac, a.sin() * radius * frac);
                p.circle_filled(pos, 7.0, Color32::from_rgb(70, 200, 110));
                p.circle_stroke(pos, 11.0, Stroke::new(2.0, Color32::from_rgb(70, 200, 110)));
            }
        }
        // подпись дальней границы
        p.text(
            origin + Vec2::new(0.0, -radius - 6.0),
            egui::Align2::CENTER_BOTTOM,
            format!("{max_m:.1} м"),
            egui::FontId::proportional(14.0),
            Color32::GRAY,
        );
    }
}

fn gate_bars(
    ui: &mut egui::Ui,
    title: &str,
    data: Option<&[f32; 16]>,
    color: Color32,
    target_m: Option<f32>,
    ceiling: f32,
) {
    ui.label(RichText::new(title).strong());
    // gate — фиксированные аппаратные бины, ось не зависит от настройки maxDistance
    let step = protocol::GATE_M as f64;
    let bars: Vec<Bar> = (0..16)
        .map(|i| {
            let h = data.map(|d| d[i] as f64).unwrap_or(0.0);
            Bar::new((i as f64 + 0.5) * step, h).width(step * 0.85)
        })
        .collect();
    Plot::new(title)
        .height(140.0)
        .include_x(0.0)
        .include_x(16.0 * step)
        .include_y(0.0)
        .include_y(ceiling as f64)
        .x_axis_label("дистанция, м")
        .show(ui, |pu| {
            pu.bar_chart(BarChart::new(title, bars).color(color));
            if let Some(t) = target_m {
                pu.vline(
                    VLine::new("цель", t as f64)
                        .color(Color32::from_rgb(70, 200, 110))
                        .width(2.0),
                );
            }
        });
}
