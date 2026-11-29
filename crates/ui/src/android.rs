use crate::platform::{Platform, Radio, UsbDevice, parse_radio, parse_usb_devices};
use crate::usb::{BulkIn, UsbIo};
use jni::objects::{GlobalRef, JObject, JString, JValue};
use jni::sys::{JNI_VERSION_1_6, jint};
use jni::{JNIEnv, JavaVM};
use std::ffi::c_void;
use std::io;
use std::path::PathBuf;
use std::time::Duration;

fn vm() -> Result<JavaVM, String> {
    let ctx = ndk_context::android_context();
    if ctx.vm().is_null() {
        return Err("no Java VM yet".into());
    }
    unsafe { JavaVM::from_raw(ctx.vm().cast()) }.map_err(|e| e.to_string())
}

fn words(env: &JNIEnv, e: jni::errors::Error) -> String {
    if matches!(e, jni::errors::Error::JavaException) {
        let _ = env.exception_describe();
        let _ = env.exception_clear();
        return "Android refused the request".into();
    }
    e.to_string()
}

fn with_env<R>(f: impl FnOnce(&JNIEnv) -> jni::errors::Result<R>) -> Result<R, String> {
    let vm = vm()?;
    let env = vm.attach_current_thread_permanently().map_err(|e| e.to_string())?;
    f(&env).map_err(|e| words(&env, e))
}

static ACTIVITY: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

fn with_activity<R>(f: impl FnOnce(&JNIEnv, JObject) -> jni::errors::Result<R>) -> Result<R, String> {
    let raw = ACTIVITY.load(std::sync::atomic::Ordering::Acquire) as jni::sys::jobject;
    if raw.is_null() {
        return Err("no Android activity yet".into());
    }
    with_env(|env| f(env, JObject::from(raw)))
}

fn text(env: &JNIEnv, v: JObject) -> jni::errors::Result<String> {
    if v.is_null() {
        return Ok(String::new());
    }
    Ok(env.get_string(JString::from(v))?.into())
}

fn call_text(method: &str) -> Result<String, String> {
    with_activity(|env, a| {
        let v = env.call_method(a, method, "()Ljava/lang/String;", &[])?.l()?;
        text(env, v)
    })
}

fn call_void(method: &str) {
    if let Err(e) = with_activity(|env, a| env.call_method(a, method, "()V", &[]).map(|_| ())) {
        log::warn!("{method}: {e}");
    }
}

fn millis(d: Duration) -> jint {
    d.as_millis().clamp(1, i32::MAX as u128) as jint
}

pub struct Android {
    usb_host: bool,
}

impl Android {
    fn new() -> Self {
        let usb_host = with_activity(|env, a| env.call_method(a, "usbHost", "()Z", &[])?.z())
            .unwrap_or(false);
        Self { usb_host }
    }
}

impl Platform for Android {
    fn bluetooth(&self) -> Radio {
        call_text("bluetoothState").map(|s| parse_radio(&s)).unwrap_or(Radio::Missing)
    }

    fn ask_bluetooth(&self) {
        call_void("askBluetooth");
    }

    fn open_settings(&self) {
        call_void("openSettings");
    }

    fn usb_host(&self) -> bool {
        self.usb_host
    }

    fn system_serial(&self) -> bool {
        false
    }

    fn usb_devices(&self) -> Vec<UsbDevice> {
        call_text("usbDevices").map(|t| parse_usb_devices(&t)).unwrap_or_default()
    }

    fn ask_usb(&self, name: &str) {
        let r = with_activity(|env, a| {
            let n = env.new_string(name)?;
            env.call_method(a, "askUsb", "(Ljava/lang/String;)V", &[JValue::Object(n.into())])
                .map(|_| ())
        });
        if let Err(e) = r {
            log::warn!("askUsb: {e}");
        }
    }

    fn open_usb(&self, name: &str) -> io::Result<Box<dyn UsbIo>> {
        let obj = with_activity(|env, a| {
            let n = env.new_string(name)?;
            let o = env
                .call_method(
                    a,
                    "openUsb",
                    "(Ljava/lang/String;)Lcom/nostrlabs/batterycontrol/Usb;",
                    &[JValue::Object(n.into())],
                )?
                .l()?;
            env.new_global_ref(o)
        })
        .map_err(io::Error::other)?;
        Ok(Box::new(JavaUsb::new(obj).map_err(io::Error::other)?))
    }

    fn insets(&self) -> [f32; 4] {
        let t = call_text("insets").unwrap_or_default();
        let mut out = [0.0; 4];
        for (slot, v) in out.iter_mut().zip(t.split_whitespace()) {
            *slot = v.parse().unwrap_or(0.0);
        }
        out
    }

    fn leave(&self) {
        call_void("leave");
    }

    fn thread_start(&self) {
        if let Ok(vm) = vm() {
            let _ = vm.attach_current_thread_permanently();
        }
    }

    fn data_dir(&self) -> PathBuf {
        match call_text("storageDir") {
            Ok(d) if !d.is_empty() => PathBuf::from(d),
            other => {
                log::error!("no files dir from the activity: {other:?}");
                PathBuf::from("/data/local/tmp")
            }
        }
    }
}

struct JavaUsb {
    obj: GlobalRef,
    iface: u16,
    max_packet: usize,
}

impl JavaUsb {
    fn new(obj: GlobalRef) -> Result<Self, String> {
        let (iface, max_packet) = with_env(|env| {
            let i = env.call_method(obj.as_obj(), "iface", "()I", &[])?.i()?;
            let m = env.call_method(obj.as_obj(), "maxPacket", "()I", &[])?.i()?;
            Ok((i, m))
        })?;
        Ok(Self {
            obj,
            iface: iface.max(0) as u16,
            max_packet: if max_packet > 0 { max_packet as usize } else { 64 },
        })
    }

    fn control(
        &mut self,
        head: (u8, u8, u16, u16),
        data: &[u8],
        len: usize,
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        let (request_type, request, value, index) = head;
        let obj = self.obj.as_obj();
        with_env(|env| {
            let d = JObject::from(env.byte_array_from_slice(data)?);
            let got = env
                .call_method(
                    obj,
                    "control",
                    "(IIII[BII)[B",
                    &[
                        JValue::Int(request_type as jint),
                        JValue::Int(request as jint),
                        JValue::Int(value as jint),
                        JValue::Int(index as jint),
                        JValue::Object(d),
                        JValue::Int(len as jint),
                        JValue::Int(millis(timeout)),
                    ],
                )?
                .l()?;
            if got.is_null() {
                return Ok(Vec::new());
            }
            env.convert_byte_array(got.into_inner())
        })
        .map_err(io::Error::other)
    }
}

impl UsbIo for JavaUsb {
    fn control_out(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        data: &[u8],
        timeout: Duration,
    ) -> io::Result<()> {
        self.control((request_type, request, value, index), data, data.len(), timeout).map(|_| ())
    }

    fn control_in(
        &mut self,
        request_type: u8,
        request: u8,
        value: u16,
        index: u16,
        len: usize,
        timeout: Duration,
    ) -> io::Result<Vec<u8>> {
        self.control((request_type, request, value, index), &[], len, timeout)
    }

    fn bulk_out(&mut self, data: &[u8], timeout: Duration) -> io::Result<()> {
        let obj = self.obj.as_obj();
        with_env(|env| {
            let d = JObject::from(env.byte_array_from_slice(data)?);
            env.call_method(obj, "bulkOut", "([BI)V", &[JValue::Object(d), JValue::Int(millis(timeout))])
                .map(|_| ())
        })
        .map_err(io::Error::other)
    }

    fn bulk_in(&mut self, buf: &mut [u8], timeout: Duration) -> io::Result<BulkIn> {
        let obj = self.obj.as_obj();
        let max = buf.len().min(i32::MAX as usize) as jint;
        let got = with_env(|env| {
            let got = env
                .call_method(obj, "bulkIn", "(II)[B", &[JValue::Int(max), JValue::Int(millis(timeout))])?
                .l()?;
            if got.is_null() {
                return Ok(None);
            }
            env.convert_byte_array(got.into_inner()).map(Some)
        })
        .map_err(io::Error::other)?;
        Ok(match got {
            None => BulkIn::Gone,
            Some(bytes) => {
                let n = bytes.len().min(buf.len());
                buf[..n].copy_from_slice(&bytes[..n]);
                BulkIn::Bytes(n)
            }
        })
    }

    fn interface(&self) -> u16 {
        self.iface
    }

    fn max_packet(&self) -> usize {
        self.max_packet
    }

    fn close(&mut self) {
        let obj = self.obj.as_obj();
        let _ = with_env(|env| env.call_method(obj, "close", "()V", &[]).map(|_| ()));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn JNI_OnLoad(vm: JavaVM, _reserved: *mut c_void) -> jint {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("batterycontrol"),
    );
    match vm.get_env() {
        Ok(env) => match btleplug::platform::init(&env) {
            Ok(()) => log::info!("Bluetooth LE ready"),
            Err(e) => log::error!("Bluetooth LE did not start: {e}"),
        },
        Err(e) => log::error!("no JNI environment on load: {e}"),
    }
    JNI_VERSION_1_6
}

#[unsafe(no_mangle)]
fn android_main(app: android_activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("batterycontrol"),
    );
    ACTIVITY.store(app.activity_as_ptr() as usize, std::sync::atomic::Ordering::Release);
    let opts = eframe::NativeOptions {
        android_app: Some(app),
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };
    let result = eframe::run_native(
        "battery-control",
        opts,
        Box::new(move |cc| {
            egui_bench::install(&cc.egui_ctx);
            let platform = std::sync::Arc::new(Android::new());
            let dir = platform.data_dir();
            log::info!("settings and pairings in {}", dir.display());
            let _ = battery_control::credentials::set_store(Box::new(
                battery_control::FileStore::new(dir.join("credentials.json")),
            ));
            let store = crate::prefs::Store::in_dir(&dir);
            let mode = call_text("extra").unwrap_or_default();
            let demo = mode.starts_with("demo");
            let open = mode.strip_prefix("demo:").map(|d| format!("demo:{d}"));
            crate::App::build(cc.egui_ctx.clone(), demo, platform, store)
                .map(|app| app.opening(open))
                .map(|app| Box::new(app) as Box<dyn eframe::App>)
                .map_err(Into::into)
        }),
    );
    if let Err(e) = result {
        log::error!("the window stopped: {e}");
    }
}
