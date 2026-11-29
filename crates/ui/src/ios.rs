use crate::platform::{Os, Platform, Radio, ios_radio};
use block2::RcBlock;
use eframe::egui_wgpu::{WgpuConfiguration, WgpuSetup, WgpuSetupCreateNew, wgpu};
use objc2::rc::Retained;
use objc2::runtime::{NSObject, ProtocolObject};
use objc2::{AnyThread, MainThreadMarker, define_class, msg_send};
use objc2_core_bluetooth::{CBCentralManager, CBCentralManagerDelegate, CBManager};
use objc2_foundation::{
    NSDictionary, NSNotification, NSNotificationCenter, NSObjectProtocol, NSOperationQueue, NSURL,
    NSValue,
};
use objc2_ui_kit::{
    NSValueUIGeometryExtensions, UIApplication, UIApplicationOpenSettingsURLString,
    UIKeyboardFrameEndUserInfoKey, UIKeyboardWillChangeFrameNotification, UIWindow, UIWindowScene,
};
use std::path::PathBuf;
use std::ptr::NonNull;
use std::sync::Arc;
use std::sync::atomic::{AtomicIsize, AtomicU32, Ordering};

static RADIO_STATE: AtomicIsize = AtomicIsize::new(-1);
static KEYBOARD_TOP: AtomicU32 = AtomicU32::new(u32::MAX);

define_class!(
    #[unsafe(super(NSObject))]
    #[thread_kind = AnyThread]
    #[name = "BatteryControlRadioWatch"]
    struct RadioWatch;

    unsafe impl NSObjectProtocol for RadioWatch {}

    unsafe impl CBCentralManagerDelegate for RadioWatch {
        #[unsafe(method(centralManagerDidUpdateState:))]
        fn did_update_state(&self, central: &CBCentralManager) {
            RADIO_STATE.store(unsafe { central.state() }.0, Ordering::Release);
        }
    }
);

impl RadioWatch {
    fn new() -> Retained<Self> {
        let this = Self::alloc().set_ivars(());
        unsafe { msg_send![super(this), init] }
    }
}

fn watch_bluetooth() {
    let watch = RadioWatch::new();
    let manager = unsafe {
        CBCentralManager::initWithDelegate_queue(
            CBCentralManager::alloc(),
            Some(ProtocolObject::from_ref(&*watch)),
            None,
        )
    };
    std::mem::forget(manager);
    std::mem::forget(watch);
}

fn watch_keyboard() {
    let block = RcBlock::new(|note: NonNull<NSNotification>| {
        let note = unsafe { note.as_ref() };
        let Some(info) = note.userInfo() else { return };
        let key: &NSObject = unsafe { UIKeyboardFrameEndUserInfoKey }.as_ref();
        let Some(value) = info.objectForKey(key) else { return };
        let Ok(value) = value.downcast::<NSValue>() else { return };
        let frame = unsafe { value.CGRectValue() };
        KEYBOARD_TOP.store((frame.origin.y as f32).to_bits(), Ordering::Release);
    });
    let center = NSNotificationCenter::defaultCenter();
    let token = unsafe {
        center.addObserverForName_object_queue_usingBlock(
            Some(UIKeyboardWillChangeFrameNotification),
            None,
            Some(&NSOperationQueue::mainQueue()),
            &block,
        )
    };
    std::mem::forget(token);
}

fn key_window(mtm: MainThreadMarker) -> Option<Retained<UIWindow>> {
    let app = UIApplication::sharedApplication(mtm);
    app.connectedScenes()
        .into_iter()
        .filter_map(|scene| scene.downcast::<UIWindowScene>().ok())
        .find_map(|scene| scene.keyWindow())
}

pub struct Ios;

impl Ios {
    fn new() -> Self {
        watch_bluetooth();
        watch_keyboard();
        Self
    }
}

impl Platform for Ios {
    fn os(&self) -> Os {
        Os::Ios
    }

    fn system_serial(&self) -> bool {
        false
    }

    fn bluetooth(&self) -> Radio {
        let authorization = unsafe { CBManager::authorization_class() }.0;
        ios_radio(authorization, RADIO_STATE.load(Ordering::Acquire))
    }

    fn open_settings(&self) {
        let Some(mtm) = MainThreadMarker::new() else { return };
        let Some(url) = NSURL::URLWithString(unsafe { UIApplicationOpenSettingsURLString }) else {
            return;
        };
        let app = UIApplication::sharedApplication(mtm);
        unsafe { app.openURL_options_completionHandler(&url, &NSDictionary::new(), None) };
    }

    fn insets(&self) -> [f32; 4] {
        let Some(window) = MainThreadMarker::new().and_then(key_window) else {
            return [0.0; 4];
        };
        let safe = window.safeAreaInsets();
        let height = window.bounds().size.height as f32;
        let keyboard_top = f32::from_bits(KEYBOARD_TOP.load(Ordering::Acquire));
        let keyboard = if keyboard_top.is_finite() { (height - keyboard_top).max(0.0) } else { 0.0 };
        [
            safe.top as f32,
            safe.right as f32,
            (safe.bottom as f32).max(keyboard),
            safe.left as f32,
        ]
    }

    fn data_dir(&self) -> PathBuf {
        std::env::var_os("HOME")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir)
            .join("Library/Application Support/battery_control")
    }
}

fn wgpu_options() -> WgpuConfiguration {
    let mut setup = WgpuSetupCreateNew::without_display_handle();
    setup.device_descriptor = Arc::new(|adapter| wgpu::DeviceDescriptor {
        label: Some("battery control"),
        required_limits: adapter.limits(),
        ..Default::default()
    });
    WgpuConfiguration { wgpu_setup: WgpuSetup::CreateNew(setup), ..Default::default() }
}

pub fn run() -> eframe::Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let demo = args.iter().any(|a| a == "--demo");
    let open = args.iter().find_map(|a| a.strip_prefix("--open=")).map(String::from);
    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    eframe::run_native(
        "battery-control",
        options,
        Box::new(move |cc| {
            egui_bench::install(&cc.egui_ctx);
            let platform = Arc::new(Ios::new());
            let dir = platform.data_dir();
            let _ = battery_control::credentials::set_store(Box::new(
                battery_control::FileStore::new(dir.join("credentials.json")),
            ));
            let store = crate::prefs::Store::in_dir(&dir);
            crate::App::build(cc.egui_ctx.clone(), demo, platform, store)
                .map(|app| app.opening(open))
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
                .map_err(Into::into)
        }),
    )
}
