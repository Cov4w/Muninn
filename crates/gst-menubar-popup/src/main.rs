use eframe::egui::{self, Color32, RichText, Ui};
use gst_protocol::{MetricSnapshot, Usage, framing::read_snapshot};
use std::sync::{Arc, Mutex};

const GREEN: Color32 = Color32::from_rgb(82, 214, 151);
const ORANGE: Color32 = Color32::from_rgb(255, 166, 75);
const RED: Color32 = Color32::from_rgb(255, 97, 107);
const MUTED: Color32 = Color32::from_rgb(159, 174, 194);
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

fn gauge(ui: &mut Ui, label: &str, value: f32) {
    let (rect, _) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 122.), egui::Sense::hover());
    let center = rect.center() + egui::vec2(0., 2.);
    let painter = ui.painter();
    let arc = |ratio: f32, color| {
        let point = |t| center + egui::Vec2::angled(std::f32::consts::PI * (0.75 + 1.5 * t)) * 54.;
        let points = (0..=72).map(|i| point(ratio * i as f32 / 72.)).collect();
        painter.add(egui::Shape::line(points, egui::Stroke::new(9., color)));
        for t in [0., ratio] {
            painter.circle_filled(point(t), 4.5, color);
        }
    };
    arc(1., Color32::from_rgb(48, 58, 73));
    let color = severity(value, 90.);
    if value > 0. {
        arc((value / 100.).min(1.), color);
    }
    for (text, offset, size, tint) in [
        (label.to_owned(), -16., 13., MUTED),
        (format!("{value:.1}%"), 9., 25., Color32::WHITE),
    ] {
        painter.text(
            center + egui::vec2(0., offset),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(size),
            tint,
        );
    }
}

fn bar(ui: &mut Ui, label: &str, usage: &Usage) {
    let value = percent(usage);
    ui.horizontal(|ui| {
        ui.add_sized(
            [ui.available_width() - 220., 18.],
            egui::Label::new(label).truncate(),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.strong(format!("{value:.1}%"));
            ui.colored_label(MUTED, capacity(usage));
        });
    });
    ui.add(
        egui::ProgressBar::new(value / 100.)
            .fill(severity(value, 90.))
            .desired_height(5.),
    );
    ui.add_space(6.);
}

fn metrics(ui: &mut Ui, s: &MetricSnapshot) {
    ui.columns(2, |cols| {
        gauge(&mut cols[0], "CPU", s.cpu);
        gauge(&mut cols[1], "RAM", percent(&s.memory));
        cols[1].vertical_centered(|ui| {
            ui.colored_label(MUTED, capacity(&s.memory));
        });
    });
    ui.separator();
    bar(ui, "Swap", &s.swap);
    for disk in &s.disks {
        bar(ui, &format!("Disk  {}", disk.mount), &disk.usage);
    }
    ui.horizontal(|ui| {
        ui.label("Temperature");
        if let Some(t) = s.temperature_c {
            ui.colored_label(severity(t, 85.), format!("{t:.1} °C"));
        } else {
            ui.colored_label(MUTED, "N/A");
        }
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Network");
        ui.colored_label(
            GREEN,
            format!("↓ RX {}", format_rate(s.network.rx_bytes_per_sec)),
        );
        ui.colored_label(
            Color32::LIGHT_BLUE,
            format!("↑ TX {}", format_rate(s.network.tx_bytes_per_sec)),
        );
    });
    ui.add_space(6.);
    ui.separator();
    ui.strong(format!("AI agents  ·  {}", s.agents.len()));
    if s.agents.is_empty() {
        ui.colored_label(MUTED, "No active AI agents");
    }
    for a in &s.agents {
        ui.add_space(4.);
        ui.horizontal(|ui| {
            ui.add_sized(
                [ui.available_width() - 165., 18.],
                egui::Label::new(RichText::new(&a.name).strong()).truncate(),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.colored_label(GREEN, format!("RSS  {}", format_bytes(a.rss_bytes)));
            });
        });
        ui.colored_label(
            MUTED,
            format!(
                "PID {}   ·   {} procs   ·   {:.1}% CPU   ·   {}",
                a.root_pid,
                a.process_count,
                a.cpu_percent,
                format_uptime(a.runtime_secs)
            ),
        );
        ui.separator();
    }
}

#[derive(Default)]
struct Dashboard(Arc<Mutex<Option<MetricSnapshot>>>);

impl eframe::App for Dashboard {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }
        let latest = self.0.lock().unwrap();
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(Color32::from_rgb(18, 23, 32))
                    .inner_margin(16),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Gear Server Trace");
                    if let Some(s) = latest.as_ref() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.colored_label(
                                MUTED,
                                format!("Uptime  {}", format_uptime(s.uptime_secs)),
                            );
                        });
                    }
                });
                ui.add_space(8.);
                if let Some(s) = latest.as_ref() {
                    egui::ScrollArea::vertical().show(ui, |ui| metrics(ui, s));
                } else {
                    ui.label("Waiting for a snapshot…");
                }
            });
    }
}
fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_min_inner_size([390., 260.])
            .with_inner_size([420., 540.]),
        ..Default::default()
    };
    eframe::run_native(
        "Gear Server Trace",
        options,
        Box::new(|cc| {
            let ctx = cc.egui_ctx.clone();
            ctx.set_theme(egui::Theme::Dark);
            let app = Dashboard::default();
            let latest = app.0.clone();
            std::thread::spawn(move || {
                let mut input = std::io::stdin().lock();
                while let Ok(Some(mut snapshot)) = read_snapshot(&mut input) {
                    snapshot
                        .agents
                        .sort_by_key(|a| std::cmp::Reverse(a.rss_bytes));
                    *latest.lock().unwrap() = Some(snapshot);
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
}
