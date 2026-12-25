#[cfg(target_os = "macos")]
use {
    muninn_menubar_daemon::{
        alerts::{State, percent},
        autostart,
        client::{self, Update},
        config::Config,
        instance_lock,
        popup_manager::{PopupId, PopupManager},
    },
    muninn_protocol::MetricSnapshot,
    std::{
        path::PathBuf,
        process::Command,
        sync::{
            Arc,
            atomic::{AtomicBool, Ordering},
        },
        time::{Duration, Instant},
    },
    tray_icon::{
        MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent,
        menu::{CheckMenuItem, Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    },
    winit::{
        application::ApplicationHandler,
        event::WindowEvent,
        event_loop::{ActiveEventLoop, ControlFlow, EventLoop},
        platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS},
        window::WindowId,
    },
};

#[cfg(target_os = "macos")]
enum Event {
    Update(Update),
    Toggle,
    Login,
    Quit,
}

#[cfg(target_os = "macos")]
struct App {
    home: PathBuf,
    tray: Option<TrayIcon>,
    status: MenuItem,
    metrics: MenuItem,
    agents: MenuItem,
    login: CheckMenuItem,
    toggle: MenuItem,
    active: Arc<AtomicBool>,
    manager: PopupManager,
    open: Option<PopupId>,
    latest: Option<MetricSnapshot>,
    clicked: Option<Instant>,
}

#[cfg(target_os = "macos")]
fn notify(message: &str) {
    if let Err(e) = notify_rust::Notification::new()
        .summary("Muninn")
        .body(message)
        .show()
    {
        eprintln!("notification: {e}")
    }
}

#[cfg(target_os = "macos")]
impl App {
    fn close(&mut self) {
        if let Some(id) = self.open.take() {
            if let Err(e) = self.manager.close(id) {
                eprintln!("popup close: {e}")
            }
            self.active.store(false, Ordering::Relaxed);
            self.toggle.set_text("열기");
        }
    }
    fn push(&mut self) {
        if let (Some(id), Some(snapshot)) = (self.open, &self.latest)
            && self.manager.send(id, snapshot.clone()).is_err()
        {
            self.close()
        }
    }
    fn toggle(&mut self) {
        if self
            .clicked
            .is_some_and(|t| t.elapsed() < Duration::from_millis(250))
        {
            return;
        }
        self.clicked = Some(Instant::now());
        if let Some(id) = self.open {
            let running = self.manager.is_running(id);
            self.close();
            if running {
                return;
            }
        }
        match std::env::current_exe().and_then(|exe| {
            self.manager.spawn(&mut Command::new(
                exe.with_file_name("muninn-menubar-popup"),
            ))
        }) {
            Ok(id) => {
                self.open = Some(id);
                self.toggle.set_text("숨기기");
                self.active.store(true, Ordering::Relaxed);
                self.push();
            }
            Err(e) => notify(&format!("팝업을 열 수 없습니다. {e}")),
        }
    }
    fn update(&mut self, u: Update) {
        self.status.set_text(match u.state {
            State::Connected => "연결됨",
            State::Degraded => "연결 불안정",
            State::Reconnecting => "재연결 중",
            State::Offline => "오프라인",
        });
        let title = if let Some(s) = u.snapshot {
            let temp = s
                .temperature_c
                .map_or_else(|| "N/A".into(), |t| format!("{t:.0}°C"));
            self.metrics.set_text(format!(
                "CPU {:.0}% · RAM {:.0}% · {temp}",
                s.cpu,
                percent(&s.memory)
            ));
            self.agents
                .set_text(s.agents.iter().max_by_key(|a| a.rss_bytes).map_or_else(
                    || "AI 에이전트 없음".into(),
                    |a| {
                        format!(
                            "{} · {:.0}% CPU · {} MiB",
                            a.name,
                            a.cpu_percent,
                            a.rss_bytes >> 20
                        )
                    },
                ));
            let title = format!("{} {:.0}%", if u.overloaded { "!" } else { "●" }, s.cpu);
            self.latest = Some(s);
            self.push();
            title
        } else {
            self.latest = None;
            self.metrics.set_text("CPU — · RAM — · 온도 —");
            self.agents.set_text("AI 에이전트 —");
            match u.state {
                State::Reconnecting => "○ …",
                State::Degraded => "○ !",
                _ => "○ Off",
            }
            .into()
        };
        if let Some(tray) = &self.tray {
            tray.set_title(Some(title))
        }
        if !u.messages.is_empty() {
            notify(&u.messages.join("\n"))
        }
    }
}

#[cfg(target_os = "macos")]
impl ApplicationHandler<Event> for App {
    fn resumed(&mut self, _: &ActiveEventLoop) {
        if self.tray.is_some() {
            return;
        }
        let menu = Menu::with_items(&[
            &self.status,
            &self.metrics,
            &self.agents,
            &PredefinedMenuItem::separator(),
            &self.toggle,
            &self.login,
            &MenuItem::with_id("quit", "종료", true, None),
        ])
        .expect("menu unavailable");
        self.tray = Some(
            TrayIconBuilder::new()
                .with_title("○ …")
                .with_tooltip("Muninn")
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(false)
                .with_menu_on_right_click(true)
                .build()
                .expect("menu bar unavailable"),
        );
    }
    fn window_event(&mut self, _: &ActiveEventLoop, _: WindowId, _: WindowEvent) {}
    fn user_event(&mut self, events: &ActiveEventLoop, event: Event) {
        match event {
            Event::Toggle => self.toggle(),
            Event::Login => {
                if let Err(e) = autostart::set(&self.home, self.login.is_checked()) {
                    self.login.set_checked(autostart::enabled(&self.home));
                    notify(&format!("자동 실행 설정 실패. {e}"));
                }
            }
            Event::Quit => {
                self.close();
                events.exit()
            }
            Event::Update(update) => self.update(update),
        }
    }
    fn about_to_wait(&mut self, events: &ActiveEventLoop) {
        if self.open.is_some_and(|id| !self.manager.is_running(id)) {
            self.close()
        }
        events.set_control_flow(if self.open.is_some() {
            ControlFlow::WaitUntil(Instant::now() + Duration::from_millis(250))
        } else {
            ControlFlow::Wait
        });
    }
}

#[cfg(target_os = "macos")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let _guard = instance_lock::acquire(&std::env::temp_dir().join("muninn.lock"))?;
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("missing HOME")?);
    let config = Config::load(&home.join(".config/muninn/config.txt"))?;
    let events = EventLoop::<Event>::with_user_event()
        .with_activation_policy(ActivationPolicy::Accessory)
        .with_activate_ignoring_other_apps(false)
        .build()?;
    let proxy = events.create_proxy();
    TrayIconEvent::set_event_handler(Some(move |event| {
        if matches!(
            event,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            }
        ) {
            let _ = proxy.send_event(Event::Toggle);
        }
    }));
    let proxy = events.create_proxy();
    MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
        let _ = proxy.send_event(match event.id.as_ref() {
            "toggle" => Event::Toggle,
            "login" => Event::Login,
            "quit" => Event::Quit,
            _ => return,
        });
    })));
    let active = Arc::new(AtomicBool::new(false));
    let popup = active.clone();
    let proxy = events.create_proxy();
    std::thread::Builder::new().spawn(move || {
        client::run(config, &popup, |update| {
            let _ = proxy.send_event(Event::Update(update));
        })
    })?;
    events.run_app(&mut App {
        login: CheckMenuItem::with_id(
            "login",
            "로그인 시 자동 실행",
            true,
            autostart::enabled(&home),
            None,
        ),
        home,
        tray: None,
        status: MenuItem::new("재연결 중", false, None),
        metrics: MenuItem::new("CPU — · RAM — · 온도 —", false, None),
        agents: MenuItem::new("AI 에이전트 —", false, None),
        toggle: MenuItem::with_id("toggle", "열기", true, None),
        active,
        manager: PopupManager::default(),
        open: None,
        latest: None,
        clicked: None,
    })?;
    Ok(())
}

#[cfg(not(target_os = "macos"))]
fn main() {
    eprintln!("macOS required")
}
