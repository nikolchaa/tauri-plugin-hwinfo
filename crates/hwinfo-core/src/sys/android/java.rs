//! The Android framework services only Java can reach: battery and display.
//!
//! The Tauri runtime registers the JVM and the application context with
//! `ndk-context` when the app starts, so these calls need no Kotlin layer and
//! run from the scan's own worker thread. Every call is fallible: a missing
//! method, a `null` result or a thrown exception becomes an `Err` the caller
//! turns into a scan warning, and pending exceptions are cleared before the
//! thread detaches.

#[cfg(feature = "battery")]
use jni::objects::JString;
use jni::objects::{JObject, JValue};
use jni::{JNIEnv, JavaVM};

#[cfg(feature = "battery")]
use crate::models::{Battery, BatteryState};
#[cfg(feature = "battery")]
use crate::scan::clean;
use crate::sys::DisplayNative;

type JniResult<T> = jni::errors::Result<T>;

/// Run `f` with a JNI environment attached to this thread and the
/// application context.
fn with_context<T>(f: impl FnOnce(&mut JNIEnv, &JObject) -> JniResult<T>) -> Result<T, String> {
    // `android_context()` panics when nothing registered a context, which
    // only happens outside a Tauri app (a bare `scan_blocking` binary).
    let context = std::panic::catch_unwind(ndk_context::android_context)
        .map_err(|_| "no Android application context is registered".to_string())?;
    if context.vm().is_null() || context.context().is_null() {
        return Err("no Android application context is registered".into());
    }

    // SAFETY: the pointer is the process's JavaVM, registered by the runtime
    // and valid for the life of the process.
    let vm = unsafe { JavaVM::from_raw(context.vm().cast()) }.map_err(|e| e.to_string())?;
    let mut env = vm
        .attach_current_thread()
        .map_err(|e| format!("could not attach to the JVM: {e}"))?;
    // SAFETY: a global reference to the application context, held by the
    // runtime for the life of the process. Wrapping it does not take
    // ownership, so it is never deleted here.
    let app = unsafe { JObject::from_raw(context.context().cast()) };

    let result = env.with_local_frame(64, |env| f(env, &app));

    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
    result.map_err(|e| e.to_string())
}

fn string<'a>(env: &mut JNIEnv<'a>, value: &str) -> JniResult<JObject<'a>> {
    Ok(env.new_string(value)?.into())
}

#[cfg(feature = "battery")]
fn int_extra(env: &mut JNIEnv, intent: &JObject, name: &str, default: i32) -> JniResult<i32> {
    let key = string(env, name)?;
    env.call_method(
        intent,
        "getIntExtra",
        "(Ljava/lang/String;I)I",
        &[JValue::Object(&key), JValue::Int(default)],
    )?
    .i()
}

#[cfg(feature = "battery")]
fn string_extra(env: &mut JNIEnv, intent: &JObject, name: &str) -> JniResult<Option<String>> {
    let key = string(env, name)?;
    let value = env
        .call_method(
            intent,
            "getStringExtra",
            "(Ljava/lang/String;)Ljava/lang/String;",
            &[JValue::Object(&key)],
        )?
        .l()?;
    if value.is_null() {
        return Ok(None);
    }
    let value = JString::from(value);
    let text: String = env.get_string(&value)?.into();
    Ok(clean(text))
}

fn system_service<'a>(
    env: &mut JNIEnv<'a>,
    context: &JObject,
    name: &str,
) -> JniResult<JObject<'a>> {
    let key = string(env, name)?;
    env.call_method(
        context,
        "getSystemService",
        "(Ljava/lang/String;)Ljava/lang/Object;",
        &[JValue::Object(&key)],
    )?
    .l()
}

/// Constants from `android.os.BatteryManager`.
#[cfg(feature = "battery")]
const STATUS_CHARGING: i32 = 2;
#[cfg(feature = "battery")]
const STATUS_DISCHARGING: i32 = 3;
#[cfg(feature = "battery")]
const STATUS_FULL: i32 = 5;

/// The device battery, from the sticky `ACTION_BATTERY_CHANGED` broadcast.
///
/// Fields Android does not publish to apps (design capacity, energy, pack
/// vendor) stay `null`. The charge rate is left out too: `CURRENT_NOW` is in
/// microamps on some devices and milliamps on others, with either sign
/// convention, so it cannot be turned into watts reliably.
#[cfg(feature = "battery")]
pub fn battery(sdk: Option<u32>) -> Result<Vec<Battery>, String> {
    with_context(|env, context| {
        let filter = {
            let action = string(env, "android.intent.action.BATTERY_CHANGED")?;
            env.new_object(
                "android/content/IntentFilter",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&action)],
            )?
        };
        // A null receiver only reads the last sticky broadcast; nothing is
        // registered, so there is nothing to unregister. System broadcasts
        // need no RECEIVER_EXPORTED flag, even from Android 14.
        let intent = env
            .call_method(
                context,
                "registerReceiver",
                "(Landroid/content/BroadcastReceiver;Landroid/content/IntentFilter;)Landroid/content/Intent;",
                &[JValue::Object(&JObject::null()), JValue::Object(&filter)],
            )?
            .l()?;
        if intent.is_null() {
            return Ok(Vec::new());
        }

        let present = {
            let key = string(env, "present")?;
            env.call_method(
                &intent,
                "getBooleanExtra",
                "(Ljava/lang/String;Z)Z",
                &[JValue::Object(&key), JValue::Bool(0)],
            )?
            .z()?
        };
        if !present {
            // TV boxes and other mains-powered devices.
            return Ok(Vec::new());
        }

        let level = int_extra(env, &intent, "level", -1)?;
        let scale = int_extra(env, &intent, "scale", -1)?;
        let status = int_extra(env, &intent, "status", -1)?;
        let millivolts = int_extra(env, &intent, "voltage", -1)?;
        let tenths_celsius = int_extra(env, &intent, "temperature", i32::MIN)?;
        let technology = string_extra(env, &intent, "technology")?;
        // `BatteryManager.EXTRA_CYCLE_COUNT`, API 34.
        let cycles = if sdk.is_some_and(|v| v >= 34) {
            int_extra(env, &intent, "android.os.extra.CYCLE_COUNT", -1)?
        } else {
            -1
        };

        let state = match status {
            STATUS_CHARGING => BatteryState::Charging,
            STATUS_DISCHARGING => BatteryState::Discharging,
            STATUS_FULL => BatteryState::Full,
            // `NOT_CHARGING` (plugged in but held, e.g. by a charge limit)
            // and `UNKNOWN` have no equivalent.
            _ => BatteryState::Unknown,
        };

        // `computeChargeTimeRemaining`, API 28: milliseconds, or -1 when the
        // system has no estimate or the device is not charging.
        let millis_to_full = if state == BatteryState::Charging && sdk.is_some_and(|v| v >= 28) {
            let manager = system_service(env, context, "batterymanager")?;
            if manager.is_null() {
                -1
            } else {
                env.call_method(&manager, "computeChargeTimeRemaining", "()J", &[])?
                    .j()?
            }
        } else {
            -1
        };

        Ok(vec![Battery {
            vendor: None,
            model: None,
            technology: technology.map(|t| technology_name(&t)),
            state,
            charge_percent: if level >= 0 && scale > 0 {
                level as f32 * 100.0 / scale as f32
            } else {
                0.0
            },
            health_percent: None,
            energy_wh: None,
            energy_full_wh: None,
            energy_full_design_wh: None,
            energy_rate_w: None,
            voltage_v: (millivolts > 0).then(|| millivolts as f32 / 1000.0),
            temperature_c: (tenths_celsius != i32::MIN).then(|| tenths_celsius as f32 / 10.0),
            cycle_count: u32::try_from(cycles).ok(),
            seconds_to_full: u64::try_from(millis_to_full).ok().map(|ms| ms / 1000),
            seconds_to_empty: None,
            serial: None,
        }])
    })
}

#[cfg(feature = "battery")]
/// Android's technology strings, spelt the way the desktop backends spell them.
fn technology_name(raw: &str) -> String {
    match raw.to_ascii_lowercase().as_str() {
        "li-ion" | "liion" | "li ion" => "lithium-ion".into(),
        "li-poly" | "lipo" | "li-polymer" => "lithium-polymer".into(),
        "nimh" | "ni-mh" => "nickel-metal-hydride".into(),
        "nicd" | "ni-cd" => "nickel-cadmium".into(),
        _ => raw.to_string(),
    }
}

/// The built-in display: its current mode and refresh rate.
pub fn display() -> Result<Option<DisplayNative>, String> {
    with_context(|env, context| {
        let manager = system_service(env, context, "display")?;
        if manager.is_null() {
            return Ok(None);
        }
        // `Display.DEFAULT_DISPLAY` is 0: the device's own panel.
        let display = env
            .call_method(
                &manager,
                "getDisplay",
                "(I)Landroid/view/Display;",
                &[JValue::Int(0)],
            )?
            .l()?;
        if display.is_null() {
            return Ok(None);
        }

        let refresh = env
            .call_method(&display, "getRefreshRate", "()F", &[])?
            .f()?;
        let mode = env
            .call_method(&display, "getMode", "()Landroid/view/Display$Mode;", &[])?
            .l()?;
        let (width, height) = if mode.is_null() {
            (None, None)
        } else {
            let w = env
                .call_method(&mode, "getPhysicalWidth", "()I", &[])?
                .i()?;
            let h = env
                .call_method(&mode, "getPhysicalHeight", "()I", &[])?
                .i()?;
            (u32::try_from(w).ok(), u32::try_from(h).ok())
        };

        // Tauri's monitor reports 1.0 on Android; the density is the real scale.
        let density = {
            let resources = env
                .call_method(
                    context,
                    "getResources",
                    "()Landroid/content/res/Resources;",
                    &[],
                )?
                .l()?;
            let metrics = env
                .call_method(
                    &resources,
                    "getDisplayMetrics",
                    "()Landroid/util/DisplayMetrics;",
                    &[],
                )?
                .l()?;
            env.get_field(&metrics, "density", "F")?.f()?
        };

        Ok(Some(DisplayNative {
            width,
            height,
            scale_factor: (density > 0.0).then(|| f64::from(density)),
            refresh_rate_hz: (refresh > 0.0).then(|| (f64::from(refresh) * 100.0).round() / 100.0),
            is_internal: Some(true),
            is_primary: Some(true),
            ..Default::default()
        }))
    })
}

#[cfg(all(test, feature = "battery"))]
mod tests {
    use super::technology_name;

    #[test]
    fn technology_matches_the_desktop_spelling() {
        assert_eq!(technology_name("Li-ion"), "lithium-ion");
        assert_eq!(technology_name("Li-poly"), "lithium-polymer");
        assert_eq!(technology_name("Something new"), "Something new");
    }
}
