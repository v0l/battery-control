use crate::sim::{DemoBattery, DemoStation};
use crate::platform::{Platform, Radio};
use battery_control::{
    AuthInput, AuthState, Battery, BatteryStatus, Capabilities, Command as Control, DeviceClass,
    DeviceInfo, Discovered, DiscoverOptions, discover,
};
use futures_util::{FutureExt, StreamExt};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};

const POLL: Duration = Duration::from_secs(2);
const STATUS_LIMIT: Duration = Duration::from_secs(12);
const CONNECT_LIMIT: Duration = Duration::from_secs(40);
const COMMAND_LIMIT: Duration = Duration::from_secs(15);
const PAIR_LIMIT: Duration = Duration::from_secs(60);
const FAILURES_BEFORE_DROP: u32 = 3;
const CLOSE_LIMIT: Duration = Duration::from_secs(4);

pub const DEMO_ID: &str = "demo:pack";
pub const DEMO_STATION_ID: &str = "demo:station";

pub enum Command {
    Scan { serial: bool, demo: bool },
    Connect(String),
    Disconnect,
    Control(Control),
    Pair(AuthInput),
    ForgetPairing,
    Quit,
}

#[derive(Clone)]
pub struct Row {
    pub id: String,
    pub label: String,
    pub backend: String,
    pub class: DeviceClass,
}

pub enum Update {
    Scanning,
    Found { rows: Vec<Row>, radio: Radio },
    Connecting(String),
    Connected { info: DeviceInfo, caps: Capabilities },
    Status(BatteryStatus),
    Pairing(AuthState),
    Notice(String),
    Disconnected,
}

enum Source {
    Real(Box<Discovered>),
    Demo,
    DemoStation,
}

struct Entry {
    row: Row,
    source: Source,
}

struct Ctx {
    out: Out,
    demo: bool,
    platform: Arc<dyn Platform>,
    bridges: Vec<(String, crate::usb_link::Link)>,
}

pub struct Worker {
    tx: UnboundedSender<Command>,
    pub rx: Receiver<Update>,
    handle: Option<JoinHandle<()>>,
}

impl Worker {
    pub fn spawn(ctx: egui::Context, demo: bool, platform: Arc<dyn Platform>) -> Result<Self, String> {
        let attach = platform.clone();
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .on_thread_start(move || attach.thread_start())
            .enable_all()
            .build()
            .map_err(|e| e.to_string())?;
        let (tx, commands) = unbounded_channel();
        let (out, rx) = channel();
        let handle = std::thread::Builder::new()
            .name("battery".into())
            .spawn(move || {
                platform.thread_start();
                let ctx = Ctx { out: Out { tx: out, ctx }, demo, platform, bridges: Vec::new() };
                runtime.block_on(run(commands, ctx))
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { tx, rx, handle: Some(handle) })
    }

    pub fn send(&self, command: Command) {
        let _ = self.tx.send(command);
    }

    pub fn close(&mut self) {
        let _ = self.tx.send(Command::Quit);
        let Some(handle) = self.handle.take() else { return };
        let started = Instant::now();
        while !handle.is_finished() && started.elapsed() < CLOSE_LIMIT {
            std::thread::sleep(Duration::from_millis(20));
        }
        if handle.is_finished() {
            let _ = handle.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.close();
    }
}

#[derive(Clone)]
struct Out {
    tx: Sender<Update>,
    ctx: egui::Context,
}

impl Out {
    fn send(&self, update: Update) {
        let _ = self.tx.send(update);
        self.ctx.request_repaint();
    }
}

enum Event {
    Command(Option<Command>),
    Poll,
    Failed(String),
}

async fn follow(
    battery: &mut dyn Battery,
    commands: &mut UnboundedReceiver<Command>,
    live: &mut BatteryStatus,
    failures: &mut u32,
    out: &Out,
) -> Event {
    let mut updates = battery.updates(POLL);
    loop {
        tokio::select! {
            c = commands.recv() => return Event::Command(c),
            u = updates.next() => match u {
                Some(Ok(first)) => {
                    *failures = 0;
                    live.apply(&first);
                    while let Some(Some(Ok(more))) = updates.next().now_or_never() {
                        live.apply(&more);
                    }
                    out.send(Update::Status(live.clone()));
                }
                Some(Err(e)) => return Event::Failed(e.to_string()),
                None => return Event::Failed("the device stopped reporting".into()),
            },
        }
    }
}

async fn poll_once(battery: &mut dyn Battery, failures: &mut u32, out: &Out) -> Option<String> {
    match tokio::time::timeout(STATUS_LIMIT, battery.status()).await {
        Ok(Ok(status)) => {
            *failures = 0;
            out.send(Update::Status(status));
            None
        }
        Ok(Err(e)) => Some(e.to_string()),
        Err(_) => Some("no answer from the device".into()),
    }
}

async fn run(mut commands: UnboundedReceiver<Command>, mut cx: Ctx) {
    let out = cx.out.clone();
    let out = &out;
    let mut found: Vec<Entry> = Vec::new();
    let mut link: Option<Box<dyn Battery>> = None;
    let mut live = BatteryStatus::default();
    let mut failures = 0u32;
    let mut needs_pairing = false;
    loop {
        let event = match link.as_mut() {
            None => Event::Command(commands.recv().await),
            Some(_) if needs_pairing => Event::Command(commands.recv().await),
            Some(battery) if battery.has_stream() => {
                follow(battery.as_mut(), &mut commands, &mut live, &mut failures, out).await
            }
            Some(_) => tokio::select! {
                c = commands.recv() => Event::Command(c),
                _ = tokio::time::sleep(POLL) => Event::Poll,
            },
        };
        let mut poll = matches!(event, Event::Poll);
        let mut problem = None;
        match event {
            Event::Poll => {}
            Event::Failed(why) => {
                let quiet = why.contains("timed out") && !live.sensors.is_empty();
                if quiet {
                    failures += 1;
                    if failures >= FAILURES_BEFORE_DROP {
                        problem = Some(why);
                    }
                } else {
                    problem = Some(why);
                }
            }
            Event::Command(None | Some(Command::Quit)) => break,
            Event::Command(Some(command)) => match command {
                Command::Quit => break,
                Command::Scan { serial, demo } => {
                    if link.is_none() {
                        cx.demo = demo;
                        found = scan(&mut cx, serial).await;
                    }
                }
                Command::Connect(id) => {
                    drop_link(&mut link).await;
                    live = BatteryStatus::default();
                    link = connect(out, &found, &id).await;
                    failures = 0;
                    needs_pairing = false;
                    if let Some(battery) = link.as_mut()
                        && battery.capabilities().contains(Capabilities::REQUIRES_AUTH)
                    {
                        needs_pairing =
                            !pair(battery.as_mut(), AuthInput::None, out).await;
                    }
                    poll = !needs_pairing && link.as_ref().is_some_and(|b| !b.has_stream());
                }
                Command::Disconnect => {
                    drop_link(&mut link).await;
                    out.send(Update::Disconnected);
                }
                Command::Control(control) => {
                    if let Some(battery) = link.as_mut() {
                        match tokio::time::timeout(COMMAND_LIMIT, battery.execute(control)).await {
                            Ok(outcome) => {
                                if let Some(text) = control_notice(&outcome) {
                                    out.send(Update::Notice(text));
                                }
                            }
                            Err(_) => out.send(Update::Notice("the device did not answer".into())),
                        }
                        poll = !battery.has_stream();
                    }
                }
                Command::Pair(input) => {
                    if let Some(battery) = link.as_mut() {
                        needs_pairing = !pair(battery.as_mut(), input, out).await;
                    }
                }
                Command::ForgetPairing => {
                    if let Some(battery) = link.as_mut() {
                        match battery.forget_auth().await {
                            Ok(()) => {
                                needs_pairing = battery
                                    .capabilities()
                                    .contains(Capabilities::REQUIRES_AUTH);
                                out.send(Update::Notice(
                                    "pairing forgotten on this computer".into(),
                                ));
                            }
                            Err(e) => out.send(Update::Notice(e.to_string())),
                        }
                    }
                }
            },
        }
        if poll
            && problem.is_none()
            && let Some(battery) = link.as_mut()
        {
            problem = poll_once(battery.as_mut(), &mut failures, out).await;
        }
        if let Some(why) = problem {
            failures += 1;
            if failures >= FAILURES_BEFORE_DROP {
                drop_link(&mut link).await;
                out.send(Update::Notice(format!("connection lost: {why}")));
                out.send(Update::Disconnected);
            } else {
                out.send(Update::Notice(why));
                tokio::time::sleep(Duration::from_millis(500)).await;
            }
        }
    }
    drop_link(&mut link).await;
}

pub fn control_notice(outcome: &battery_control::Result<()>) -> Option<String> {
    match outcome {
        Ok(()) => None,
        Err(e @ battery_control::Error::NotConfirmed { .. }) => {
            Some(format!("the device did not switch: {e}"))
        }
        Err(e) => Some(e.to_string()),
    }
}

async fn pair(battery: &mut dyn Battery, input: AuthInput, out: &Out) -> bool {
    match tokio::time::timeout(PAIR_LIMIT, battery.authenticate(input)).await {
        Ok(Ok(state)) => {
            let done = state.is_authed();
            out.send(Update::Pairing(state));
            done
        }
        Ok(Err(e)) => {
            out.send(Update::Notice(e.to_string()));
            false
        }
        Err(_) => {
            out.send(Update::Notice("pairing timed out".into()));
            false
        }
    }
}

async fn drop_link(link: &mut Option<Box<dyn Battery>>) {
    if let Some(mut battery) = link.take() {
        let _ = tokio::time::timeout(Duration::from_secs(3), battery.disconnect()).await;
    }
}

async fn scan(cx: &mut Ctx, serial: bool) -> Vec<Entry> {
    cx.out.send(Update::Scanning);
    let mut entries: Vec<Entry> = Vec::new();
    let mut radio = Radio::Ready;
    if cx.demo {
        tokio::time::sleep(Duration::from_millis(600)).await;
        entries.push(Entry {
            row: Row {
                id: DEMO_ID.into(),
                label: "Demo 16S pack".into(),
                backend: "demo".into(),
                class: DeviceClass::Bms,
            },
            source: Source::Demo,
        });
        entries.push(Entry {
            row: Row {
                id: DEMO_STATION_ID.into(),
                label: "Demo power station".into(),
                backend: "demo".into(),
                class: DeviceClass::PowerStation,
            },
            source: Source::DemoStation,
        });
    } else {
        radio = cx.platform.bluetooth();
        let mut usb = Vec::new();
        if serial && cx.platform.usb_host() {
            let notify = |s: String| cx.out.send(Update::Notice(s));
            usb = crate::usb_link::bridge_all(cx.platform.as_ref(), &mut cx.bridges, &notify);
        }
        let probe_serial = serial && (cx.platform.system_serial() || !usb.is_empty());
        let options = DiscoverOptions {
            bluetooth: radio == Radio::Ready,
            probe_serial,
            serial_ports: usb.iter().map(|(path, _)| path.clone()).collect(),
            ..Default::default()
        };
        match discover(&options).await {
            Ok(devices) => {
                for d in devices {
                    let over = usb.iter().find(|(path, _)| d.id == format!("serial:{path}"));
                    let label = match over {
                        Some((_, adapter)) => format!("{} on {adapter}", d.label),
                        None => d.label.clone(),
                    };
                    entries.push(Entry {
                        row: Row {
                            id: d.id.clone(),
                            label,
                            backend: d.backend.to_string(),
                            class: d.class,
                        },
                        source: Source::Real(Box::new(d)),
                    });
                }
            }
            Err(e) => cx.out.send(Update::Notice(format!("scan failed: {e}"))),
        }
    }
    cx.out.send(Update::Found { rows: entries.iter().map(|e| e.row.clone()).collect(), radio });
    entries
}

async fn connect(out: &Out, found: &[Entry], id: &str) -> Option<Box<dyn Battery>> {
    let Some(entry) = found.iter().find(|e| e.row.id == id) else {
        out.send(Update::Notice("scan again, that device is not in the list".into()));
        out.send(Update::Disconnected);
        return None;
    };
    out.send(Update::Connecting(entry.row.label.clone()));
    let opened: Result<Box<dyn Battery>, String> = match &entry.source {
        Source::Demo => Ok(Box::new(DemoBattery::new())),
        Source::DemoStation => Ok(Box::new(DemoStation::new())),
        Source::Real(device) => {
            match tokio::time::timeout(CONNECT_LIMIT, device.connect(6)).await {
                Ok(Ok(battery)) => Ok(battery),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("timed out connecting".into()),
            }
        }
    };
    match opened {
        Ok(battery) => {
            out.send(Update::Connected {
                info: battery.info().clone(),
                caps: battery.capabilities(),
            });
            Some(battery)
        }
        Err(why) => {
            out.send(Update::Notice(format!("could not connect: {why}")));
            out.send(Update::Disconnected);
            None
        }
    }
}
