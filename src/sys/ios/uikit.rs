//! UIKit reads, which must happen on the main thread.
//!
//! The scan runs on a worker thread, so each read is posted to the main
//! queue and awaited with a timeout. Posting asynchronously and timing out,
//! rather than `dispatch_sync`, means a host that blocks its main thread on a
//! scan gets a warning instead of a deadlock.

use std::sync::mpsc;
use std::time::Duration;

use dispatch2::DispatchQueue;
use objc2::MainThreadMarker;
use objc2_ui_kit::UIScreen;
#[cfg(feature = "battery")]
use objc2_ui_kit::{UIDevice, UIDeviceBatteryState};

#[cfg(feature = "battery")]
use crate::models::{Battery, BatteryState};
use crate::sys::DisplayNative;

const MAIN_THREAD_TIMEOUT: Duration = Duration::from_millis(500);

fn on_main<T, F>(f: F) -> Result<T, String>
where
    T: Send + 'static,
    F: FnOnce(MainThreadMarker) -> T + Send + 'static,
{
    if let Some(mtm) = MainThreadMarker::new() {
        return Ok(f(mtm));
    }

    let (tx, rx) = mpsc::sync_channel(1);
    DispatchQueue::main().exec_async(move || {
        // Work on the main queue runs on the main thread.
        if let Some(mtm) = MainThreadMarker::new() {
            let _ = tx.send(f(mtm));
        }
    });
    rx.recv_timeout(MAIN_THREAD_TIMEOUT)
        .map_err(|_| "the main thread did not answer within 500 ms".to_string())
}

/// The built-in screen: native pixel size and the panel's top refresh rate
/// (120 on ProMotion displays, which vary their rate below that).
pub fn display() -> Result<DisplayNative, String> {
    on_main(|mtm| {
        #[allow(deprecated)] // `mainScreen` is the device's own panel on iPhone.
        let screen = UIScreen::mainScreen(mtm);
        let bounds = screen.nativeBounds();
        let fps = screen.maximumFramesPerSecond();
        DisplayNative {
            width: Some(bounds.size.width.round() as u32).filter(|&w| w > 0),
            height: Some(bounds.size.height.round() as u32).filter(|&h| h > 0),
            refresh_rate_hz: (fps > 0).then_some(fps as f64),
            is_internal: Some(true),
            is_primary: Some(true),
            ..Default::default()
        }
    })
}

/// The device battery from `UIDevice`.
///
/// Monitoring must be switched on for the values to be live. If the app had
/// it off, it is switched back off afterwards, so the scan leaves no trace in
/// the app's own battery notifications.
#[cfg(feature = "battery")]
pub fn battery() -> Result<Vec<Battery>, String> {
    let (level, state) = on_main(|mtm| {
        let device = UIDevice::currentDevice(mtm);
        let was_monitoring = device.isBatteryMonitoringEnabled();
        if !was_monitoring {
            device.setBatteryMonitoringEnabled(true);
        }
        let reading = (device.batteryLevel(), device.batteryState());
        if !was_monitoring {
            device.setBatteryMonitoringEnabled(false);
        }
        reading
    })?;

    // The simulator, and devices that report nothing, answer -1 and Unknown.
    if level < 0.0 && state == UIDeviceBatteryState::Unknown {
        return Err("UIKit reports no battery (the simulator has none)".into());
    }

    let state = match state {
        UIDeviceBatteryState::Charging => BatteryState::Charging,
        UIDeviceBatteryState::Unplugged => BatteryState::Discharging,
        UIDeviceBatteryState::Full => BatteryState::Full,
        _ => BatteryState::Unknown,
    };

    // iOS publishes the charge level and state to apps, and nothing else.
    Ok(vec![Battery {
        vendor: None,
        model: None,
        technology: None,
        state,
        charge_percent: (level.max(0.0) * 100.0).round(),
        health_percent: None,
        energy_wh: None,
        energy_full_wh: None,
        energy_full_design_wh: None,
        energy_rate_w: None,
        voltage_v: None,
        temperature_c: None,
        cycle_count: None,
        seconds_to_full: None,
        seconds_to_empty: None,
        serial: None,
    }])
}
