use eframe::egui::{self, Color32, RichText, Ui};
use muninn_protocol::{MetricSnapshot, Usage, framing::read_snapshot};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex};

const GREEN: Color32 = Color32::from_rgb(99, 212, 180);
const ORANGE: Color32 = Color32::from_rgb(255, 166, 75);
const RED: Color32 = Color32::from_rgb(255, 97, 107);
const MUTED: Color32 = Color32::from_rgb(164, 177, 188);
const GIB: f64 = (1 << 30) as f64;

fn format_uptime(seconds: u64) -> String {
    let time = format!("{}h {}m", seconds / 3600 % 24, seconds / 60 % 60);
    if seconds >= 86400 {
        format!("{}d {time}", seconds / 86400)
    } else {
        time
    }
}

fn format_bytes(bytes: u64) -> String {
    if bytes >= 1 << 30 {
        format!("{:.2} GiB", bytes as f64 / GIB)
    } else {
        format!("{:.1} MiB", bytes as f64 / 1048576.)
    }
}

fn format_rate(rate: u64) -> String {
    match rate {
        0..1024 => format!("{rate} B/s"),
        1024..1048576 => format!("{:.1} KiB/s", rate as f64 / 1024.),
        _ => format!("{:.1} MiB/s", rate as f64 / 1048576.),
    }
}

fn capacity(u: &Usage) -> String {
    format!(
        "{:.1} / {:.1} GiB",
        u.used_bytes as f64 / GIB,
        u.total_bytes as f64 / GIB
    )
}

fn percent(u: &Usage) -> f32 {
    if u.total_bytes == 0 {
        return 0.;
    }
    100. * u.used_bytes.min(u.total_bytes) as f32 / u.total_bytes as f32
}

fn severity(value: f32, critical: f32) -> Color32 {
    if value >= critical {
        RED
    } else if value >= 75. {
        ORANGE
    } else {
        GREEN
    }
}

const SURFACE: Color32 = Color32::from_rgb(26, 33, 39);
const RULE: Color32 = Color32::from_rgb(54, 65, 74);
const ICE: Color32 = Color32::from_rgb(138, 190, 229);
const SAMPLES: usize = 48;

#[derive(Default)]
struct Feed {
    latest: Option<MetricSnapshot>,
    history: VecDeque<[f32; 2]>,
}

impl Feed {
    fn push(&mut self, mut s: MetricSnapshot) {
        if self
            .latest
            .as_ref()
            .is_some_and(|prev| prev.boot_id != s.boot_id)
        {
            self.history.clear();
        }
        if self.history.len() == SAMPLES {
            self.history.pop_front();
        }
        self.history.push_back([s.cpu, percent(&s.memory)]);
        s.agents.sort_by_key(|a| std::cmp::Reverse(a.rss_bytes));
        self.latest = Some(s);
    }
}

fn format_hms(secs_in_day: u64) -> String {
    format!(
        "{:02}:{:02}:{:02}",
        secs_in_day / 3600 % 24,
        secs_in_day / 60 % 60,
        secs_in_day % 60
    )
}

#[cfg(unix)]
fn sample_time(ms: u64) -> String {
    let sec = (ms / 1000) as libc::time_t;
    let mut tm = std::mem::MaybeUninit::<libc::tm>::uninit();
    // localtime_r writes tm in full when returning non-null.
    if !unsafe { libc::localtime_r(&sec, tm.as_mut_ptr()) }.is_null() {
        let tm = unsafe { tm.assume_init() };
        return format!("{:02}:{:02}:{:02}", tm.tm_hour, tm.tm_min, tm.tm_sec);
    }
    format_hms(ms / 1000)
}

#[cfg(not(unix))]
fn sample_time(ms: u64) -> String {
    format_hms(ms / 1000)
}

fn status_dot(ui: &mut Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8., 14.), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}

fn arrow_icon(ui: &mut Ui, down: bool, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8., 14.), egui::Sense::hover());
    let c = rect.center();
    let pts = if down {
        vec![
            egui::pos2(c.x - 3.5, c.y - 2.0),
            egui::pos2(c.x + 3.5, c.y - 2.0),
            egui::pos2(c.x, c.y + 3.0),
        ]
    } else {
        vec![
            egui::pos2(c.x - 3.5, c.y + 2.5),
            egui::pos2(c.x + 3.5, c.y + 2.5),
            egui::pos2(c.x, c.y - 2.5),
        ]
    };
    ui.painter()
        .add(egui::Shape::convex_polygon(pts, color, egui::Stroke::NONE));
}

fn number(text: impl Into<String>) -> RichText {
    RichText::new(text)
        .monospace()
        .color(Color32::from_gray(235))
}

fn right(ui: &mut Ui, content: impl FnOnce(&mut Ui)) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), content);
}

fn sparkline(ui: &mut Ui, history: &VecDeque<[f32; 2]>, index: usize, color: Color32) {
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 58.), egui::Sense::hover());
    let plot = rect.shrink(3.);
    let painter = ui.painter();
    for y in [plot.top(), plot.center().y, plot.bottom()] {
        painter.hline(plot.x_range(), y, (1., RULE));
    }
    for i in 0..=8 {
        let x = egui::lerp(plot.x_range(), i as f32 / 8.);
        painter.vline(x, plot.bottom() - 3. ..=plot.bottom(), (1., MUTED));
    }
    let step = plot.width() / (SAMPLES - 1) as f32;
    let points: Vec<_> = history
        .iter()
        .enumerate()
        .map(|(i, sample)| {
            egui::pos2(
                plot.right() - step * (history.len() - 1 - i) as f32,
                plot.bottom() - plot.height() * sample[index].clamp(0., 100.) / 100.,
            )
        })
        .collect();
    if let Some(&last) = points.last() {
        painter.circle_filled(last, 3., color);
        if points.len() > 1 {
            painter.add(egui::Shape::line(points, (1.7, color)));
        }
    }
    response.on_hover_text(format!("0–100% · Last {} samples", history.len()));
}

fn hero(ui: &mut Ui, s: &MetricSnapshot, history: &VecDeque<[f32; 2]>) {
    egui::Frame::new()
        .fill(SURFACE)
        .stroke((1., RULE))
        .corner_radius(8)
        .inner_margin(12)
        .show(ui, |ui| {
            ui.spacing_mut().item_spacing.x = 24.;
            ui.columns(2, |cols| {
                for (i, (label, value)) in [("CPU", s.cpu), ("RAM", percent(&s.memory))]
                    .into_iter()
                    .enumerate()
                {
                    let ui = &mut cols[i];
                    ui.spacing_mut().item_spacing.x = 5.;
                    let color = match severity(value, 90.) {
                        GREEN if i == 1 => ICE,
                        other => other,
                    };
                    ui.label(RichText::new(label).color(color).strong());
                    ui.horizontal(|ui| {
                        ui.label(number(format!("{value:.1}")).size(31.));
                        ui.label(number("%").size(17.).color(color));
                    });
                    sparkline(ui, history, i, color);
                    if i == 0 {
                        ui.horizontal(|ui| {
                            ui.colored_label(MUTED, "Temp");
                            if let Some(t) = s.temperature_c {
                                ui.label(number(format!("{t:.1} °C")).color(severity(t, 85.)));
                            } else {
                                ui.colored_label(MUTED, "N/A");
                            }
                        });
                    } else {
                        ui.label(number(capacity(&s.memory)).size(12.));
                    }
                }
            });
        });
}

fn bar(ui: &mut Ui, fraction: f32, color: Color32) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 3.), egui::Sense::hover());
    ui.painter().rect_filled(rect, 1., RULE);
    if fraction > 0. {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(rect.width() * fraction, rect.height())),
            1.,
            color,
        );
    }
}

fn row_label(ui: &mut Ui, text: &str, reserve: f32) {
    let width = ui.available_width() - reserve;
    ui.allocate_ui(egui::vec2(width, 18.), |ui| {
        ui.set_width(width);
        ui.add(egui::Label::new(RichText::new(text).strong()).truncate())
            .on_hover_text(text);
    });
}

fn storage(ui: &mut Ui, label: &str, usage: &Usage) {
    let value = percent(usage);
    ui.horizontal(|ui| {
        row_label(ui, label, 225.);
        right(ui, |ui| {
            ui.add_sized([56., 18.], egui::Label::new(number(format!("{value:.1}%"))));
            ui.label(number(capacity(usage)).color(MUTED));
        });
    });
    bar(ui, value / 100., severity(value, 90.));
    ui.add_space(6.);
}

fn metrics(ui: &mut Ui, s: &MetricSnapshot, history: &VecDeque<[f32; 2]>) {
    hero(ui, s, history);
    ui.add_space(8.);
    ui.horizontal_wrapped(|ui| {
        ui.strong("Network");
        arrow_icon(ui, true, GREEN);
        ui.colored_label(GREEN, "RX");
        ui.label(number(format_rate(s.network.rx_bytes_per_sec)));
        ui.add_space(4.);
        arrow_icon(ui, false, ICE);
        ui.colored_label(ICE, "TX");
        ui.label(number(format_rate(s.network.tx_bytes_per_sec)));
    });
    ui.add_space(5.);
    ui.separator();
    ui.add_space(5.);
    storage(ui, "Swap", &s.swap);
    for disk in &s.disks {
        storage(ui, &format!("Disk  {}", disk.mount), &disk.usage);
    }
    ui.separator();
    ui.add_space(4.);
    ui.horizontal(|ui| {
        ui.heading("AI agents");
        ui.label(number(s.agents.len().to_string()).color(MUTED));
        right(ui, |ui| {
            arrow_icon(ui, true, MUTED);
            ui.colored_label(MUTED, "RSS");
        });
    });
    let Some(first) = s.agents.first() else {
        ui.add_space(12.);
        ui.vertical_centered(|ui| {
            ui.colored_label(MUTED, "No active AI agents");
        });
        return;
    };
    for a in &s.agents {
        ui.add_space(6.);
        ui.horizontal(|ui| {
            row_label(ui, &a.name, 160.);
            right(ui, |ui| {
                ui.label(number(format_bytes(a.rss_bytes)));
            });
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(
                number(format!("PID {}  ·  {} procs", a.root_pid, a.process_count))
                    .size(12.)
                    .color(MUTED),
            );
            ui.label(number(format!("{:.1}% CPU", a.cpu_percent)).size(12.));
            ui.label(number(format_uptime(a.runtime_secs)).size(12.).color(MUTED));
        });
        bar(ui, a.rss_bytes as f32 / first.rss_bytes.max(1) as f32, ICE);
    }
}

struct Dashboard {
    feed: Arc<Mutex<Feed>>,
    #[cfg(target_os = "macos")]
    previous: Option<objc2::rc::Retained<objc2_app_kit::NSRunningApplication>>,
}

impl eframe::App for Dashboard {
    #[cfg(target_os = "macos")]
    fn on_exit(&mut self, _: Option<&eframe::glow::Context>) {
        // Hand back focus before winit destroys the window, unless the user switched apps.
        if let Some(previous) = &self.previous
            && objc2_app_kit::NSRunningApplication::currentApplication().isActive()
            && !previous.isTerminated()
            && !previous.isHidden()
        {
            previous.activateWithOptions(objc2_app_kit::NSApplicationActivationOptions::empty());
        }
    }

    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let feed = self.feed.lock().unwrap();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(15, 20, 25))
                    .inner_margin(16),
            )
            .show(ui, |ui| {
                let latest = feed.latest.as_ref();
                ui.horizontal(|ui| {
                    ui.label(RichText::new("Muninn").size(23.).strong());
                    if let Some(s) = latest {
                        status_dot(ui, GREEN);
                        ui.colored_label(GREEN, "Live");
                        ui.label(number(sample_time(s.timestamp_ms)).size(12.).color(MUTED))
                            .on_hover_text("Last updated (local time)");
                    } else {
                        status_dot(ui, ORANGE);
                        ui.colored_label(ORANGE, "Waiting");
                    }
                    right(ui, |ui| {
                        ui.colored_label(MUTED, "ESC  Close");
                    });
                });
                ui.add_space(5.);
                if let Some(s) = latest {
                    ui.horizontal(|ui| {
                        ui.colored_label(MUTED, "Uptime");
                        ui.label(number(format_uptime(s.uptime_secs)));
                        right(ui, |ui| {
                            ui.colored_label(
                                MUTED,
                                format!("History  {} / {SAMPLES}", feed.history.len()),
                            );
                        });
                    });
                    ui.add_space(10.);
                    egui::ScrollArea::vertical()
                        .auto_shrink([false, false])
                        .show(ui, |ui| metrics(ui, s, &feed.history));
                } else {
                    ui.label("Waiting for a snapshot…");
                }
            });
    }
}
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_min_inner_size([420., 260.])
            .with_inner_size([452., 580.]),
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder.with_activation_policy(ActivationPolicy::Accessory);
        })),
        ..Default::default()
    };
    // winit activates even Accessory apps before the app creator runs.
    let app = Dashboard {
        feed: Default::default(),
        #[cfg(target_os = "macos")]
        previous: objc2_app_kit::NSWorkspace::sharedWorkspace().frontmostApplication(),
    };
    eframe::run_native(
        "Muninn",
        options,
        Box::new(move |cc| {
            let ctx = cc.egui_ctx.clone();
            ctx.set_theme(egui::Theme::Dark);
            let latest = app.feed.clone();
            std::thread::spawn(move || {
                let mut input = std::io::stdin().lock();
                while let Ok(Some(snapshot)) = read_snapshot(&mut input) {
                    latest.lock().unwrap().push(snapshot);
                    ctx.request_repaint();
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            });
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn uptime_rollover() {
        assert_eq!(format_uptime(59), "0h 0m");
        assert_eq!(format_uptime(4320), "1h 12m");
        assert_eq!(format_uptime(86400), "1d 0h 0m");
        assert_eq!(format_uptime(310920), "3d 14h 22m");
    }
    #[test]
    fn binary_units() {
        assert_eq!(format_bytes(1 << 19), "0.5 MiB");
        assert_eq!(format_bytes(1 << 30), "1.00 GiB");
        assert_eq!(format_rate(1023), "1023 B/s");
        assert_eq!(format_rate(1024), "1.0 KiB/s");
        assert_eq!(format_rate(1 << 20), "1.0 MiB/s");
    }
    #[test]
    fn thresholds_and_empty_swap() {
        assert_eq!(percent(&Usage::default()), 0.);
        assert_eq!(
            percent(&Usage {
                used_bytes: 3,
                total_bytes: 2
            }),
            100.
        );
        assert_eq!(severity(74.9, 90.), GREEN);
        assert_eq!(severity(75., 90.), ORANGE);
        assert_eq!(severity(85., 85.), RED);
        assert_eq!(severity(90., 90.), RED);
    }

    #[test]
    fn samples_follow_arrival_and_reset_on_reboot() {
        let mut feed = Feed::default();
        for i in 0..=SAMPLES {
            feed.push(MetricSnapshot {
                cpu: i as f32,
                memory: Usage {
                    used_bytes: i as u64,
                    total_bytes: 200,
                },
                ..Default::default()
            });
        }
        assert_eq!(feed.history.len(), SAMPLES);
        assert_eq!(feed.history[0], [1., 0.5]);
        assert_eq!(feed.history.back(), Some(&[48., 24.]));
        feed.push(MetricSnapshot {
            boot_id: "new".into(),
            ..Default::default()
        });
        assert_eq!(feed.history.len(), 1);
        assert_eq!(format_hms(86_461), "00:01:01");
        assert_eq!(sample_time(86_461_999).len(), 8);
    }

    #[test]
    fn first_sample_fits_minimum_width() {
        let mut feed = Feed::default();
        feed.push(MetricSnapshot {
            agents: vec![muninn_protocol::AgentGroupMetrics {
                name: "long-agent".repeat(12),
                ..Default::default()
            }],
            ..Default::default()
        });
        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(420., 580.),
                )),
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default()
                    .frame(egui::Frame::new().inner_margin(16))
                    .show(ui, |ui| {
                        let width = ui.available_width();
                        metrics(ui, feed.latest.as_ref().unwrap(), &feed.history);
                        assert!(ui.min_rect().width() <= width);
                    });
            },
        );
        output.textures_delta.clear();
        assert!(
            !ctx.tessellate(output.shapes, output.pixels_per_point)
                .is_empty()
        );
    }
}
