//! The Android part: JNI entry points of `io.github.reutertu3.oxidefpv.Native` and calls back to Java.
//!
//! Java only does what needs the Android framework: the activity and its two surfaces, the USB permission, the
//! file picker for the key and the copy of a recording to the shared Movies folder. All else runs here.

mod decoder;
mod dvr;
mod ffi;
mod render;

use std::os::fd::{FromRawFd, OwnedFd};
use std::sync::mpsc::{Sender, channel};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use jni::JNIEnv;
use jni::JavaVM;
use jni::objects::{GlobalRef, JByteArray, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jfloat, jint, jstring};
use nusb::MaybeFuture;

use crate::app::{Action, Adapter, Shared, VideoSink, lock};
use crate::link::{self, Worker};
use decoder::Decoder;
use ffi::Window;
use render::Msg;

struct Global {
    shared: Arc<Shared>,
    vm: JavaVM,
    class: GlobalRef,
    ui: Sender<Msg>,
    decoder: Arc<Decoder>,
    adapter: Mutex<Option<Worker>>,
    _udp: Vec<Worker>,
}

static GLOBAL: OnceLock<Global> = OnceLock::new();

fn global() -> Option<&'static Global> {
    GLOBAL.get()
}

/// Calls a static `void` method of `Native` from any thread.
fn call_java(name: &str, sig: &str, args: &[JValue]) {
    let Some(g) = global() else { return };
    let Ok(mut env) = g.vm.attach_current_thread_permanently() else {
        return;
    };
    let class: &JClass = g.class.as_obj().into();
    if let Err(e) = env.call_static_method(class, name, sig, args) {
        log::error!("Java {name}: {e}");
        let _ = env.exception_clear();
    }
}

fn on_video_size(w: u32, h: u32) {
    call_java("onVideoSize", "(II)V", &[JValue::Int(w as i32), JValue::Int(h as i32)]);
}

fn on_recording_saved(path: String) {
    let Some(g) = global() else { return };
    let Ok(mut env) = g.vm.attach_current_thread_permanently() else {
        return;
    };
    let folder = g.shared.settings().record_folder;
    let (Ok(s), Ok(f)) = (env.new_string(&path), env.new_string(&folder)) else {
        return;
    };
    let class: &JClass = g.class.as_obj().into();
    if env
        .call_static_method(
            class,
            "onRecordingSaved",
            "(Ljava/lang/String;Ljava/lang/String;)V",
            &[JValue::Object(&s), JValue::Object(&f)],
        )
        .is_err()
    {
        let _ = env.exception_clear();
    }
}

fn do_action(a: Action) {
    let Some(g) = global() else { return };
    match a {
        Action::PickKey => call_java("pickKey", "()V", &[]),
        Action::PickRecordFolder => call_java("pickRecordFolder", "()V", &[]),
        Action::RequestUsb => call_java("requestUsb", "()V", &[]),
        Action::UseDefaultKey => {
            g.shared.use_default_key();
            g.shared.update(|s| s.key_error = None);
        }
        Action::ToggleRecording => g.decoder.toggle_recording(),
        Action::SettingsChanged => {}
        Action::VideoArea([l, t, r, b], scale) => call_java(
            "setVideoArea",
            "(IIIII)V",
            &[
                JValue::Int(l),
                JValue::Int(t),
                JValue::Int(r),
                JValue::Int(b),
                JValue::Int(i32::from(scale)),
            ],
        ),
        Action::Alarm { sound, vibrate } => {
            log::info!("alarm (sound {sound}, vibration {vibrate})");
            call_java(
                "alarm",
                "(ZZ)V",
                &[JValue::Bool(u8::from(sound)), JValue::Bool(u8::from(vibrate))],
            )
        }
    }
}

fn string(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_init(
    mut env: JNIEnv,
    class: JClass,
    files_dir: JString,
    movies_dir: JString,
) {
    if GLOBAL.get().is_some() {
        // The activity was made again; the threads still run.
        return;
    }
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("oxidefpv"),
    );
    std::panic::set_hook(Box::new(|info| log::error!("panic: {info}")));
    let (Ok(vm), Ok(class)) = (env.get_java_vm(), env.new_global_ref(class)) else {
        return;
    };
    let files_dir = string(&mut env, &files_dir);
    let movies_dir = string(&mut env, &movies_dir);
    log::info!("OxideFPV {} starting, files in {files_dir}", env!("CARGO_PKG_VERSION"));

    let shared = Arc::new(Shared::new(files_dir.into(), movies_dir.into()));
    let decoder = Decoder::start(shared.clone(), on_video_size, on_recording_saved);
    let sink: Arc<dyn VideoSink> = decoder.clone();
    let settings = shared.settings();
    let udp = vec![
        link::start_udp_video(shared.clone(), settings.udp_port, sink),
        link::start_udp_telemetry(shared.clone(), 14550),
    ];
    let (tx, rx) = channel();
    let wake = tx.clone();
    shared.set_wake(Some(Box::new(move || {
        let _ = wake.send(Msg::Wake);
    })));
    let render_shared = shared.clone();
    let _ = std::thread::Builder::new()
        .name("interface".into())
        .spawn(move || render::run(render_shared, rx, do_action));
    let _ = GLOBAL.set(Global {
        shared,
        vm,
        class,
        ui: tx,
        decoder,
        adapter: Mutex::new(None),
        _udp: udp,
    });
}

fn window(env: &JNIEnv, surface: &JObject) -> Option<Window> {
    if surface.is_null() {
        return None;
    }
    // SAFETY: env and surface are valid for this JNI call; the returned window holds its own reference.
    let w = unsafe { ffi::ANativeWindow_fromSurface(env.get_raw(), surface.as_raw()) };
    (!w.is_null()).then(|| Window(w))
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_videoSurface(env: JNIEnv, _: JClass, surface: JObject) {
    if let Some(g) = global() {
        g.decoder.set_window(window(&env, &surface));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_overlaySurface(
    env: JNIEnv,
    _: JClass,
    surface: JObject,
) {
    if let Some(g) = global() {
        let w = window(&env, &surface);
        let gone = w.is_none();
        let (ack, done) = channel();
        let _ = g.ui.send(Msg::Surface(w, Some(ack)));
        if gone {
            // Java destroys the surface after this returns: wait until EGL has let it go.
            let _ = done.recv_timeout(Duration::from_millis(500));
        }
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_touch(
    _: JNIEnv,
    _: JClass,
    action: jint,
    x: jfloat,
    y: jfloat,
) {
    if let Some(g) = global() {
        let _ = g.ui.send(Msg::Touch(action, x, y));
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_metrics(
    _: JNIEnv,
    _: JClass,
    density: jfloat,
    left: jint,
    top: jint,
    right: jint,
    bottom: jint,
    refresh: jfloat,
) {
    if let Some(g) = global() {
        let insets = [left as f32, top as f32, right as f32, bottom as f32];
        let _ = g.ui.send(Msg::Metrics {
            density,
            insets,
            refresh,
        });
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_back(_: JNIEnv, _: JClass) -> jboolean {
    let Some(g) = global() else { return 0 };
    let (tx, rx) = channel();
    let _ = g.ui.send(Msg::Back(tx));
    jboolean::from(rx.recv_timeout(Duration::from_millis(300)).unwrap_or(false))
}

/// Java waits for the user to permit the adapter.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_usbPermission(
    mut env: JNIEnv,
    _: JClass,
    name: JString,
) {
    let name = string(&mut env, &name);
    if let Some(g) = global() {
        log::info!("waiting for USB permission: {name}");
        g.shared.update(|s| {
            if !matches!(s.adapter, Adapter::Running(_) | Adapter::Starting(_)) {
                s.adapter = Adapter::Permission;
            }
        });
    }
}

/// An adapter that Android opened for the app. `fd` stays owned by Java's UsbDeviceConnection; Rust uses a copy.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_usbOpened(
    mut env: JNIEnv,
    _: JClass,
    fd: jint,
    vendor: jint,
    product: jint,
    name: JString,
) {
    let name = string(&mut env, &name);
    let Some(g) = global() else { return };
    let ids = (vendor as u16, product as u16);
    let label = format!("{name} ({:04x}:{:04x})", ids.0, ids.1);
    log::info!("USB adapter {label}, fd {fd}");
    // A new adapter replaces the one before.
    drop(lock(&g.adapter).take());
    if !crate::rtl8812au::IDS.contains(&ids) {
        g.shared.update(|s| s.adapter = Adapter::Unsupported(label));
        return;
    }
    // SAFETY: dup of a descriptor that Java keeps open during this call; the copy is owned here.
    let copy = unsafe { libc::dup(fd) };
    if copy < 0 {
        g.shared
            .update(|s| s.adapter = Adapter::Failed("The USB descriptor cannot be used.".into()));
        return;
    }
    // SAFETY: `copy` is a new descriptor that nothing else owns.
    let owned = unsafe { OwnedFd::from_raw_fd(copy) };
    match nusb::Device::from_fd(owned).wait() {
        Ok(device) => {
            let sink: Arc<dyn VideoSink> = g.decoder.clone();
            *lock(&g.adapter) = Some(link::start_adapter(g.shared.clone(), device, label, sink));
        }
        Err(e) => g.shared.update(|s| s.adapter = Adapter::Failed(format!("USB: {e}"))),
    }
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_usbClosed(_: JNIEnv, _: JClass) {
    let Some(g) = global() else { return };
    log::info!("USB adapter disconnected");
    drop(lock(&g.adapter).take());
    g.shared.update(|s| {
        s.adapter = Adapter::None;
        s.link_message = None;
        s.wfb = Default::default();
    });
}

#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_thermal(_: JNIEnv, _: JClass, status: jint) {
    if let Some(g) = global() {
        log::info!("thermal status {status}");
        g.shared.update(|s| s.thermal = status);
    }
}

/// The folder that the user selected for recordings: a document tree URI and its name.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_setRecordFolder(
    mut env: JNIEnv,
    _: JClass,
    uri: JString,
    name: JString,
) {
    let (uri, name) = (string(&mut env, &uri), string(&mut env, &name));
    if let Some(g) = global() {
        log::info!("recording folder {name}");
        let mut s = g.shared.settings();
        s.record_folder = uri;
        s.record_folder_name = name;
        g.shared.set_settings(s);
        g.shared.wake();
    }
}

/// A key file that the user selected. Returns an error text, or null when it is stored.
#[unsafe(no_mangle)]
pub extern "system" fn Java_io_github_reutertu3_oxidefpv_Native_setKey(
    env: JNIEnv,
    _: JClass,
    key: JByteArray,
) -> jstring {
    let Some(g) = global() else { return std::ptr::null_mut() };
    let bytes = env.convert_byte_array(&key).unwrap_or_default();
    let result = g.shared.store_key(&bytes);
    g.shared.update(|s| s.key_error = result.clone().err());
    match result {
        Ok(()) => std::ptr::null_mut(),
        Err(e) => env.new_string(e).map(|s| s.into_raw()).unwrap_or(std::ptr::null_mut()),
    }
}
