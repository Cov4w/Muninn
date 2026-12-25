use eframe::egui;
use gst_protocol::{MetricSnapshot, framing::read_snapshot};
use std::sync::{Arc, Mutex};

#[derive(Default)]
struct Dashboard(Arc<Mutex<Option<MetricSnapshot>>>);

impl eframe::App for Dashboard {
    fn ui(&mut self, ui: &mut egui::Ui, _: &mut eframe::Frame) {
        ui.heading("Gear Server Trace");
        let latest = self.0.lock().unwrap();
        let Some(s) = latest.as_ref() else {
            ui.label("Waiting for a snapshot…");
            return;
        };
        ui.label(format!("Uptime {} s", s.uptime_secs));
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.label(format!("CPU  {:.1}%", s.cpu));
            let mut usage = |name: &str, u: &gst_protocol::Usage| {
                ui.label(format!(
                    "{name}  {} / {} MiB",
                    u.used_bytes >> 20,
                    u.total_bytes >> 20
                ));
            };
            usage("RAM", &s.memory);
            usage("Swap", &s.swap);
            for disk in &s.disks {
                usage(&disk.mount, &disk.usage)
            }
            ui.label(s.temperature_c.map_or_else(
                || "Temperature  N/A".into(),
                |t| format!("Temperature  {t:.1} °C"),
            ));
            ui.label(format!(
                "RX  {} KiB/s    TX  {} KiB/s",
                s.network.rx_bytes_per_sec >> 10,
                s.network.tx_bytes_per_sec >> 10
            ));
            ui.separator();
            for a in &s.agents {
                ui.label(format!(
                    "{} ({})  {:.1}% CPU  {} MiB",
                    a.name,
                    a.root_pid,
                    a.cpu_percent,
                    a.rss_bytes >> 20
                ));
            }
        });
    }
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_inner_size([350., 360.]),
        #[cfg(target_os = "macos")]
        event_loop_builder: Some(Box::new(|builder| {
            use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
            builder.with_activation_policy(ActivationPolicy::Accessory);
        })),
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
                while let Ok(Some(snapshot)) = read_snapshot(&mut input) {
                    *latest.lock().unwrap() = Some(snapshot);
                    ctx.request_repaint();
                }
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            });
            Ok(Box::new(app))
        }),
    )
}
