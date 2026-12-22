//! Profile save/restore for disaster recovery.
//!
//! Captures configuration stores for the active hardware profile. Image assets,
//! unreferenced macro slots and calibration are explicitly outside its scope.

use std::io::{self, Read, Write};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::key_action::KeyAction;
use monsgeek_keyboard::led::LedParams;
use monsgeek_keyboard::magnetism::TriggerSettings;
use monsgeek_keyboard::settings::{KeyboardOptions, PollingRate, SleepTimeSettings};
use monsgeek_keyboard::{DksConfig, KeyboardInterface};
use monsgeek_transport::Transport;
use monsgeek_transport::protocol::{KeymatrixLayer, MacroSlot, magnetism as mag};
use std::collections::{BTreeMap, BTreeSet};

const PROFILE_VERSION: u8 = 2;

// ---------------------------------------------------------------------------
// JSON schema types
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeyboardProfile {
    pub version: u8,
    pub device: String,
    pub firmware: String,
    pub saved_at: String,
    pub polling_rate_hz: u16,
    pub debounce_ms: u8,
    pub sleep: SleepProfile,
    pub options: OptionsProfile,
    pub led: LedProfile,
    pub side_led: Option<LedProfile>,
    pub triggers: Option<TriggersProfile>,
    pub keymap: Vec<KeymapEntry>,
    #[serde(default)]
    pub firmware_id: Option<u32>,
    #[serde(default)]
    pub firmware_raw: Option<u16>,
    #[serde(default)]
    pub hardware_profile: Option<u8>,
    #[serde(default)]
    pub address_count: Option<usize>,
    #[serde(default)]
    pub advanced: Option<AdvancedProfile>,
    #[serde(default)]
    pub capture_warnings: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SleepProfile {
    pub idle_bt_s: u16,
    pub idle_24g_s: u16,
    pub deep_bt_s: u16,
    pub deep_24g_s: u16,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OptionsProfile {
    pub os_mode: u8,
    pub fn_layer: u8,
    pub anti_mistouch: bool,
    pub rt_stability: u8,
    pub wasd_swap: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LedProfile {
    pub mode: u8,
    pub brightness: u8,
    pub speed: u8,
    pub r: u8,
    pub g: u8,
    pub b: u8,
    pub direction: u8,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TriggersProfile {
    /// Precision factor used when values were read (units per mm).
    pub precision_factor: f64,
    pub key_count: usize,
    /// Raw u16 actuation values (little-endian pairs, one per key).
    pub press_travel: Vec<u16>,
    /// Raw u16 release values.
    pub lift_travel: Vec<u16>,
    /// Raw u16 RT press sensitivity.
    pub rt_press: Vec<u16>,
    /// Raw u16 RT lift sensitivity.
    pub rt_lift: Vec<u16>,
    /// Exact firmware mode byte, including the Rapid Trigger flag.
    pub key_modes: Vec<u8>,
    /// Raw u16 bottom deadzone.
    pub bottom_deadzone: Vec<u16>,
    /// Raw u16 top deadzone.
    pub top_deadzone: Vec<u16>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KeymapEntry {
    pub index: u8,
    pub name: String,
    pub layer: String,
    /// Human-readable action string (round-trips via KeyAction::to_string/from_str).
    pub action: String,
    /// Exact 4-byte wire format for reliable restoration.
    pub raw: [u8; 4],
}

// ---------------------------------------------------------------------------
// Conversions from library types
// ---------------------------------------------------------------------------

impl From<&SleepTimeSettings> for SleepProfile {
    fn from(s: &SleepTimeSettings) -> Self {
        Self {
            idle_bt_s: s.idle_bt,
            idle_24g_s: s.idle_24g,
            deep_bt_s: s.deep_bt,
            deep_24g_s: s.deep_24g,
        }
    }
}

impl From<&SleepProfile> for SleepTimeSettings {
    fn from(s: &SleepProfile) -> Self {
        Self {
            idle_bt: s.idle_bt_s,
            idle_24g: s.idle_24g_s,
            deep_bt: s.deep_bt_s,
            deep_24g: s.deep_24g_s,
        }
    }
}

impl From<&KeyboardOptions> for OptionsProfile {
    fn from(o: &KeyboardOptions) -> Self {
        Self {
            os_mode: o.os_mode,
            fn_layer: o.fn_layer,
            anti_mistouch: o.anti_mistouch,
            rt_stability: o.rt_stability,
            wasd_swap: o.wasd_swap,
        }
    }
}

impl From<&OptionsProfile> for KeyboardOptions {
    fn from(o: &OptionsProfile) -> Self {
        Self {
            os_mode: o.os_mode,
            fn_layer: o.fn_layer,
            anti_mistouch: o.anti_mistouch,
            rt_stability: o.rt_stability,
            wasd_swap: o.wasd_swap,
        }
    }
}

impl From<&LedParams> for LedProfile {
    fn from(p: &LedParams) -> Self {
        Self {
            mode: p.mode as u8,
            brightness: p.brightness,
            speed: p.speed,
            r: p.color.r,
            g: p.color.g,
            b: p.color.b,
            direction: p.direction,
        }
    }
}

impl From<&LedProfile> for LedParams {
    fn from(p: &LedProfile) -> Self {
        use monsgeek_keyboard::led::{LedMode, RgbColor};
        Self {
            mode: LedMode::from_u8(p.mode).unwrap_or(LedMode::Off),
            brightness: p.brightness,
            speed: p.speed,
            color: RgbColor::new(p.r, p.g, p.b),
            direction: p.direction,
        }
    }
}

impl From<(&TriggerSettings, f64)> for TriggersProfile {
    fn from((s, precision_factor): (&TriggerSettings, f64)) -> Self {
        Self {
            precision_factor,
            key_count: s.key_count,
            press_travel: s.press_travel.clone(),
            lift_travel: s.lift_travel.clone(),
            rt_press: s.rt_press.clone(),
            rt_lift: s.rt_lift.clone(),
            key_modes: s.key_modes.clone(),
            bottom_deadzone: s.bottom_deadzone.clone(),
            top_deadzone: s.top_deadzone.clone(),
        }
    }
}

impl From<&TriggersProfile> for TriggerSettings {
    fn from(p: &TriggersProfile) -> Self {
        Self {
            key_count: p.key_count,
            press_travel: p.press_travel.clone(),
            lift_travel: p.lift_travel.clone(),
            rt_press: p.rt_press.clone(),
            rt_lift: p.rt_lift.clone(),
            key_modes: p.key_modes.clone(),
            bottom_deadzone: p.bottom_deadzone.clone(),
            top_deadzone: p.top_deadzone.clone(),
        }
    }
}

// ---------------------------------------------------------------------------
// Timestamp helper (no external deps)
// ---------------------------------------------------------------------------

fn timestamp_str() -> String {
    match SystemTime::now().duration_since(UNIX_EPOCH) {
        Ok(d) => {
            let secs = d.as_secs();
            let (y, mo, day, h, mi, s) = unix_to_datetime(secs);
            format!("{y:04}-{mo:02}-{day:02}T{h:02}:{mi:02}:{s:02}Z")
        }
        Err(_) => "unknown".into(),
    }
}

fn unix_to_datetime(secs: u64) -> (u64, u64, u64, u64, u64, u64) {
    let s = secs % 60;
    let mins = secs / 60;
    let mi = mins % 60;
    let hours = mins / 60;
    let h = hours % 24;
    let days = hours / 24;

    // Gregorian calendar calculation
    let mut y = 1970u64;
    let mut d = days;
    loop {
        let leap = (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
        let days_in_year = if leap { 366 } else { 365 };
        if d < days_in_year {
            break;
        }
        d -= days_in_year;
        y += 1;
    }
    let leap = (y.is_multiple_of(4) && !y.is_multiple_of(100)) || y.is_multiple_of(400);
    let month_days: [u64; 12] = [
        31,
        if leap { 29 } else { 28 },
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let mut mo = 0u64;
    for md in month_days.iter() {
        if d < *md {
            break;
        }
        d -= md;
        mo += 1;
    }
    (y, mo + 1, d + 1, h, mi, s)
}

// ---------------------------------------------------------------------------
// Save
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AdvancedProfile {
    pub dks_travel: Option<Vec<u16>>,
    pub dks_modes: Option<Vec<[u8; 4]>>,
    pub modtap_time: Option<Vec<u16>>,
    pub snaptap_binds: Option<Vec<u8>>,
    pub macros: Vec<MacroProfile>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MacroProfile {
    pub slot: u8,
    pub raw: Vec<u8>,
}

fn optional<T>(
    name: &str,
    value: Result<T, monsgeek_keyboard::KeyboardError>,
    required: bool,
    warnings: &mut Vec<String>,
) -> io::Result<Option<T>> {
    match value {
        Ok(value) => Ok(Some(value)),
        Err(error) if required => Err(io::Error::other(format!("{name}: {error}"))),
        Err(error) => {
            warnings.push(format!("{name} omitted: {error}"));
            Ok(None)
        }
    }
}

/// See `docs/bugs/get_macro_stride_bug.txt`.
pub const MACRO_READ_WARNING: &str = "Macro slots above 0 may read back as another slot's macro on some firmware; check them by hand.";

/// Firmware confirmed to answer GET_MACRO for slot N with slot 2N. What was captured
/// for a slot above 0 is another slot's body, so it must not be written back.
fn macro_reads_are_wrong(p: &KeyboardProfile) -> bool {
    p.firmware_id == Some(2949) && p.firmware_raw == Some(0x0407)
}

/// Whether readback can vouch for every macro in this profile.
pub fn macros_are_verifiable(p: &KeyboardProfile) -> bool {
    p.advanced
        .as_ref()
        .is_none_or(|a| a.macros.iter().all(|m| m.slot == 0))
}

/// Add the macro slots that restoring `saved` would overwrite to `current`.
///
/// [`capture_profile`] reads only the slots its own bindings use. Macro slots are
/// shared by all hardware profiles, so without this the pre-restore backup would
/// miss a body that another profile still plays.
pub fn capture_macros_overwritten_by(
    kb: &KeyboardInterface,
    saved: &KeyboardProfile,
    current: &mut KeyboardProfile,
) -> io::Result<()> {
    let (Some(from), Some(into)) = (&saved.advanced, &mut current.advanced) else {
        return Ok(());
    };
    for wanted in &from.macros {
        if into.macros.iter().any(|m| m.slot == wanted.slot) {
            continue;
        }
        let raw = kb
            .get_macro(MacroSlot::try_from(wanted.slot).map_err(io::Error::other)?)
            .map_err(io::Error::other)?;
        // A never-written slot reads as this placeholder: there is nothing to back up.
        if raw == [0, 0] && wanted.raw != raw {
            continue;
        }
        into.macros.push(MacroProfile {
            slot: wanted.slot,
            raw,
        });
    }
    Ok(())
}

/// Capture the current hardware profile; failed core reads never become defaults.
pub fn capture_profile(kb: &KeyboardInterface) -> io::Result<KeyboardProfile> {
    let count = kb.matrix_positions() as usize;
    if count == 0 || count > 126 {
        return Err(io::Error::other("unknown or invalid device layout"));
    }
    let hardware_profile = kb.get_profile().map_err(io::Error::other)?;
    if hardware_profile != kb.active_profile() {
        return Err(io::Error::other(
            "capture must target the active hardware profile",
        ));
    }
    let version = kb.get_version().map_err(io::Error::other)?;
    let firmware_id = kb.get_device_id().map_err(io::Error::other)?;
    let polling_rate_hz = kb.get_polling_rate().map_err(io::Error::other)?.to_hz();
    let debounce_ms = kb.get_debounce().map_err(io::Error::other)?;
    let sleep = SleepProfile::from(&kb.get_sleep_time().map_err(io::Error::other)?);
    let options = OptionsProfile::from(&kb.get_kb_options().map_err(io::Error::other)?);
    let led = LedProfile::from(&kb.get_led_params().map_err(io::Error::other)?);
    let mut capture_warnings = vec!["Unreferenced macro slots, user RGB pictures, GIFs and sensor calibration are outside this snapshot.".into()];
    let side_led = if crate::devices::get_device_info_with_id(
        Some(firmware_id as i32),
        kb.transport().device_info().vid,
        kb.transport().device_info().pid,
    )
    .is_some_and(|d| d.has_sidelight)
    {
        Some(LedProfile::from(
            &kb.get_side_led_params().map_err(io::Error::other)?,
        ))
    } else {
        None
    };
    let mut keymap = Vec::new();
    for layer in KeymatrixLayer::ALL {
        let data = kb
            .get_keymatrix(hardware_profile, layer, 8)
            .map_err(io::Error::other)?;
        capture_bindings(
            kb,
            &mut keymap,
            &data,
            ["base", "layer1", "dks2", "dks3"][layer.get() as usize],
        )?;
    }
    for sys in 0..=1 {
        let data = kb
            .get_fn_keymatrix(hardware_profile, sys, 8)
            .map_err(io::Error::other)?;
        capture_bindings(
            kb,
            &mut keymap,
            &data,
            if sys == 0 { "fn" } else { "fn-mac" },
        )?;
    }
    let triggers = if kb.has_magnetism() {
        let precision = kb.get_precision().map_err(io::Error::other)?;
        let mut values = kb.get_all_triggers().map_err(io::Error::other)?;
        values.key_modes.truncate(count);
        if values.bottom_deadzone.is_empty() {
            capture_warnings.push("Bottom deadzone unavailable; not captured.".into());
        }
        if values.top_deadzone.is_empty() {
            capture_warnings.push("Top deadzone unavailable; not captured.".into());
        }
        Some(TriggersProfile::from((&values, precision.factor())))
    } else {
        None
    };
    let mut advanced = AdvancedProfile::default();
    if let Some(t) = &triggers {
        use monsgeek_keyboard::{KeyMode, ModeByte};
        let uses = |mode| {
            t.key_modes
                .iter()
                .any(|&b| ModeByte::from_u8(b).base == mode)
        };
        let dks = uses(KeyMode::DynamicKeystroke);
        advanced.dks_travel = optional(
            "DKS travel",
            kb.get_dks_travels(),
            dks,
            &mut capture_warnings,
        )?;
        advanced.dks_modes = optional(
            "DKS modes",
            kb.get_dks_trigger_modes_blob(),
            dks,
            &mut capture_warnings,
        )?
        .map(|blob| {
            (0..count)
                .map(|i| DksConfig::trigger_modes_from_blob(&blob, i))
                .collect()
        });
        advanced.modtap_time = optional(
            "Mod-Tap timing",
            kb.get_modtap_times(),
            uses(KeyMode::ModTap),
            &mut capture_warnings,
        )?;
        advanced.snaptap_binds = optional(
            "Snap-Tap partners",
            kb.get_snaptap_binds(),
            uses(KeyMode::SnapTap),
            &mut capture_warnings,
        )?;
    }
    let mut slots = BTreeSet::new();
    for entry in &keymap {
        if let KeyAction::Macro { index, .. } = KeyAction::from_config_bytes(entry.raw) {
            slots.insert(index);
        }
    }
    for slot in slots {
        let raw = kb
            .get_macro(MacroSlot::try_from(slot).map_err(io::Error::other)?)
            .map_err(io::Error::other)?;
        advanced.macros.push(MacroProfile { slot, raw });
    }
    if advanced.macros.iter().any(|m| m.slot > 0) {
        capture_warnings.push(MACRO_READ_WARNING.into());
    }
    let snapshot = KeyboardProfile {
        version: PROFILE_VERSION,
        device: crate::devices::get_device_info_with_id(
            Some(firmware_id as i32),
            kb.transport().device_info().vid,
            kb.transport().device_info().pid,
        )
        .map(|d| d.display_name)
        .unwrap_or_else(|| format!("device {firmware_id}")),
        firmware: version.format(),
        saved_at: timestamp_str(),
        polling_rate_hz,
        debounce_ms,
        sleep,
        options,
        led,
        side_led,
        triggers,
        keymap,
        firmware_id: Some(firmware_id),
        firmware_raw: Some(version.raw),
        hardware_profile: Some(hardware_profile.get()),
        address_count: Some(count),
        advanced: Some(advanced),
        capture_warnings,
    };
    if kb.get_profile().map_err(io::Error::other)? != hardware_profile {
        return Err(io::Error::other("hardware profile changed during capture"));
    }
    validate(&snapshot, count)?;
    Ok(snapshot)
}

fn capture_bindings(
    kb: &KeyboardInterface,
    entries: &mut Vec<KeymapEntry>,
    data: &[u8],
    layer: &str,
) -> io::Result<()> {
    let count = kb.matrix_positions() as usize;
    if data.len() < count * 4 {
        return Err(io::Error::other(format!("short {layer} keymap")));
    }
    for (index, bytes) in data.as_chunks::<4>().0.iter().take(count).enumerate() {
        let raw = *bytes;
        entries.push(KeymapEntry {
            index: index as u8,
            name: kb.matrix_key_name(index).into(),
            layer: layer.into(),
            action: KeyAction::from_config_bytes(raw).to_string(),
            raw,
        });
    }
    Ok(())
}

fn validate(p: &KeyboardProfile, count: usize) -> io::Result<()> {
    let bad = |message| Err(io::Error::new(io::ErrorKind::InvalidData, message));
    if !matches!(p.version, 1 | 2) {
        return bad("unsupported profile schema");
    }
    if !(1..=126).contains(&count) {
        return bad("invalid address count");
    }
    if p.version == 2
        && (p.firmware_id.is_none()
            || p.firmware_raw.is_none()
            || p.hardware_profile.is_none_or(|v| v > 3)
            || p.address_count != Some(count)
            || p.advanced.is_none())
    {
        return bad("v2 profile is missing identity, hardware profile or layout");
    }
    if PollingRate::from_hz(p.polling_rate_hz).is_none()
        || p.debounce_ms > 50
        || p.options.os_mode > 3
        || p.options.fn_layer > 1
        || p.options.rt_stability > 5
    {
        return bad("invalid general settings");
    }
    for led in std::iter::once(&p.led).chain(p.side_led.iter()) {
        if monsgeek_keyboard::led::LedMode::from_u8(led.mode).is_none()
            || led.brightness > monsgeek_keyboard::led::BRIGHTNESS_MAX
            || led.speed > monsgeek_keyboard::led::SPEED_MAX
        {
            return bad("invalid LED settings");
        }
    }
    let mut positions = BTreeSet::new();
    for entry in &p.keymap {
        if entry.index as usize >= count
            || !["base", "layer1", "fn", "fn-mac", "dks2", "dks3"].contains(&entry.layer.as_str())
            || !positions.insert((entry.layer.as_str(), entry.index))
        {
            return bad("invalid, duplicate or out-of-range keymap entry");
        }
    }
    if p.version == 2 && positions.len() != count * 6 {
        return bad("v2 keymap must contain all six stores at every address");
    }
    if let Some(t) = &p.triggers {
        if p.version == 2 && t.key_count != count {
            return bad("trigger address count differs");
        }
        if !t.precision_factor.is_finite() || t.precision_factor <= 0.0 {
            return bad("invalid trigger precision");
        }
        let lengths = [
            t.press_travel.len(),
            t.lift_travel.len(),
            t.rt_press.len(),
            t.rt_lift.len(),
            t.key_modes.len(),
        ];
        if lengths
            .iter()
            .any(|&n| (p.version == 2 && n != count) || n > 128)
        {
            return bad("invalid trigger table length");
        }
        for values in [&t.bottom_deadzone, &t.top_deadzone] {
            if !values.is_empty()
                && ((p.version == 2 && values.len() != count) || values.len() > 128)
            {
                return bad("invalid deadzone length");
            }
        }
    }
    if let Some(a) = &p.advanced {
        for n in [
            a.dks_travel.as_ref().map(Vec::len),
            a.dks_modes.as_ref().map(Vec::len),
            a.modtap_time.as_ref().map(Vec::len),
            a.snaptap_binds.as_ref().map(Vec::len),
        ]
        .into_iter()
        .flatten()
        {
            if n != count {
                return bad("invalid advanced table length");
            }
        }
        if a.modtap_time
            .as_ref()
            .is_some_and(|v| v.iter().any(|ms| *ms > 2550 || ms % 10 != 0))
        {
            return bad("invalid Mod-Tap timing");
        }
        if a.snaptap_binds
            .as_ref()
            .is_some_and(|v| v.iter().any(|&i| i != 255 && i as usize >= count))
        {
            return bad("invalid Snap-Tap partner");
        }
        let mut slots = BTreeSet::new();
        for m in &a.macros {
            if MacroSlot::try_from(m.slot).is_err()
                || !(2..=256).contains(&m.raw.len())
                || !slots.insert(m.slot)
            {
                return bad("invalid or duplicate macro");
            }
        }
    }
    if p.version == 2 {
        let a = p.advanced.as_ref().expect("checked above");
        if p.keymap
            .iter()
            .any(|e| match KeyAction::from_config_bytes(e.raw) {
                KeyAction::Macro { index, .. } => !a.macros.iter().any(|m| m.slot == index),
                _ => false,
            })
        {
            return bad("referenced macro body missing");
        }
        if let Some(t) = &p.triggers {
            use monsgeek_keyboard::{KeyMode, ModeByte};
            let uses = |mode| {
                t.key_modes
                    .iter()
                    .any(|&b| ModeByte::from_u8(b).base == mode)
            };
            if (uses(KeyMode::DynamicKeystroke)
                && (a.dks_travel.is_none() || a.dks_modes.is_none()))
                || (uses(KeyMode::ModTap) && a.modtap_time.is_none())
                || (uses(KeyMode::SnapTap) && a.snaptap_binds.is_none())
            {
                return bad("active advanced mode table missing");
            }
        }
    }
    Ok(())
}

#[derive(Debug, Clone, PartialEq)]
pub enum RestoreOperation {
    Rate(u16),
    Debounce(u8),
    Sleep(SleepProfile),
    Options(OptionsProfile),
    Led(LedProfile),
    SideLed(LedProfile),
    Binding(KeymapEntry),
    Trigger(u8, Vec<u16>),
    Mode(u8, Vec<u8>),
    DksModes(u8, [u8; 4]),
    Macro(MacroProfile),
}

/// Preflight and compare all captured stores before generating any writes.
pub fn plan_restore(
    saved: &KeyboardProfile,
    current: &KeyboardProfile,
    allow_legacy: bool,
) -> io::Result<Vec<RestoreOperation>> {
    if current.version != PROFILE_VERSION {
        return Err(io::Error::other("preflight requires a fresh v2 snapshot"));
    }
    let count = current
        .address_count
        .ok_or_else(|| io::Error::other("current snapshot lacks a layout"))?;
    validate(saved, count)?;
    validate(current, count)?;
    if saved.version == 2 && saved.triggers.is_some() != current.triggers.is_some() {
        return Err(io::Error::other(
            "trigger support differs from the saved snapshot",
        ));
    }
    if saved.version == 1 {
        if !allow_legacy {
            return Err(io::Error::other(
                "v1 profiles lack device identity and are partial; use --allow-legacy to replay saved fields",
            ));
        }
    } else if saved.firmware_id != current.firmware_id
        || saved.firmware_raw != current.firmware_raw
        || saved.hardware_profile != current.hardware_profile
    {
        return Err(io::Error::other(
            "profile belongs to a different device, firmware or hardware profile",
        ));
    }
    let mut writes = Vec::new();
    macro_rules! changed {
        ($field:ident, $variant:ident) => {
            if saved.$field != current.$field {
                writes.push(RestoreOperation::$variant(saved.$field.clone()));
            }
        };
    }
    changed!(polling_rate_hz, Rate);
    changed!(debounce_ms, Debounce);
    changed!(sleep, Sleep);
    changed!(options, Options);
    changed!(led, Led);
    if let Some(side) = &saved.side_led {
        if current.side_led.is_none() && saved.version == 2 {
            return Err(io::Error::other("target has no captured side LED support"));
        }
        // The v1 writer queried side LEDs even on boards without that feature.
        if current.side_led.is_some() && saved.side_led != current.side_led {
            writes.push(RestoreOperation::SideLed(side.clone()));
        }
    }
    let existing: BTreeMap<_, _> = current
        .keymap
        .iter()
        .map(|e| ((e.layer.as_str(), e.index), e.raw))
        .collect();
    for entry in &saved.keymap {
        if existing.get(&(entry.layer.as_str(), entry.index)) != Some(&entry.raw) {
            writes.push(RestoreOperation::Binding(entry.clone()));
        }
    }
    if let Some(t) = &saved.triggers {
        let now = current
            .triggers
            .as_ref()
            .ok_or_else(|| io::Error::other("target lacks trigger support"))?;
        if t.precision_factor != now.precision_factor {
            return Err(io::Error::other("trigger precision differs"));
        }
        for (sub, values, present) in [
            (mag::PRESS_TRAVEL, &t.press_travel, &now.press_travel),
            (mag::LIFT_TRAVEL, &t.lift_travel, &now.lift_travel),
            (mag::RT_PRESS, &t.rt_press, &now.rt_press),
            (mag::RT_LIFT, &t.rt_lift, &now.rt_lift),
            (
                mag::BOTTOM_DEADZONE,
                &t.bottom_deadzone,
                &now.bottom_deadzone,
            ),
            (mag::TOP_DEADZONE, &t.top_deadzone, &now.top_deadzone),
        ] {
            if values.is_empty() {
                continue;
            }
            if present.is_empty() {
                return Err(io::Error::other(
                    "a saved trigger table is unavailable on this firmware",
                ));
            }
            let captured = values.len().min(count);
            if values[..captured] != present[..captured] {
                let mut merged = present[..count].to_vec();
                merged[..captured].copy_from_slice(&values[..captured]);
                writes.push(RestoreOperation::Trigger(sub, merged));
            }
        }
        let captured = t.key_modes.len().min(count);
        if t.key_modes[..captured] != now.key_modes[..captured] {
            let mut merged = now.key_modes[..count].to_vec();
            merged[..captured].copy_from_slice(&t.key_modes[..captured]);
            writes.push(RestoreOperation::Mode(mag::KEY_MODE, merged));
        }
    }
    if let Some(a) = &saved.advanced {
        let now = current
            .advanced
            .as_ref()
            .ok_or_else(|| io::Error::other("current snapshot lacks advanced tables"))?;
        if let Some(values) = &a.dks_travel {
            if now.dks_travel.is_none() {
                return Err(io::Error::other("DKS travel unavailable"));
            }
            if a.dks_travel != now.dks_travel {
                writes.push(RestoreOperation::Trigger(mag::DKS_TRAVEL, values.clone()));
            }
        }
        if let Some(values) = &a.dks_modes {
            let present = now
                .dks_modes
                .as_ref()
                .ok_or_else(|| io::Error::other("DKS modes unavailable"))?;
            for (i, modes) in values.iter().enumerate() {
                if modes != &present[i] {
                    writes.push(RestoreOperation::DksModes(i as u8, *modes));
                }
            }
        }
        if let Some(values) = &a.modtap_time {
            if now.modtap_time.is_none() {
                return Err(io::Error::other("Mod-Tap unavailable"));
            }
            if a.modtap_time != now.modtap_time {
                writes.push(RestoreOperation::Mode(
                    mag::MODTAP_TIME,
                    values.iter().map(|ms| (ms / 10) as u8).collect(),
                ));
            }
        }
        if let Some(values) = &a.snaptap_binds {
            if now.snaptap_binds.is_none() {
                return Err(io::Error::other("Snap-Tap unavailable"));
            }
            if a.snaptap_binds != now.snaptap_binds {
                writes.push(RestoreOperation::Mode(mag::SNAPTAP_ENABLE, values.clone()));
            }
        }
        for m in &a.macros {
            if m.slot > 0 && macro_reads_are_wrong(saved) {
                continue;
            }
            if !now.macros.contains(m) {
                writes.push(RestoreOperation::Macro(m.clone()));
            }
        }
    }
    // Prepare referenced macro data before bindings, and activate key modes last.
    writes.sort_by_key(|op| match op {
        RestoreOperation::Macro(_) => 0,
        RestoreOperation::Mode(sub, _) if *sub == mag::KEY_MODE => 2,
        _ => 1,
    });
    Ok(writes)
}

pub fn apply_restore(
    kb: &KeyboardInterface,
    operations: &[RestoreOperation],
) -> Result<(), monsgeek_keyboard::KeyboardError> {
    for op in operations {
        match op {
            RestoreOperation::Rate(v) => {
                kb.set_polling_rate(PollingRate::from_hz(*v).expect("validated rate"))?
            }
            RestoreOperation::Debounce(v) => kb.set_debounce(*v)?,
            RestoreOperation::Sleep(v) => kb.set_sleep_time(&v.into())?,
            RestoreOperation::Options(v) => kb.set_kb_options(&v.into())?,
            RestoreOperation::Led(v) => kb.restore_led_params(&v.into())?,
            RestoreOperation::SideLed(v) => kb.set_side_led_params(&v.into())?,
            RestoreOperation::Binding(e) => match e.layer.as_str() {
                "fn" | "fn-mac" => kb.set_fn_config_for_sys(
                    kb.active_profile(),
                    u8::from(e.layer == "fn-mac"),
                    e.index,
                    e.raw,
                )?,
                layer => kb.set_keymatrix_config(
                    kb.active_profile(),
                    e.index,
                    KeymatrixLayer::ALL[match layer {
                        "base" => 0,
                        "layer1" => 1,
                        "dks2" => 2,
                        "dks3" => 3,
                        _ => unreachable!("validated layer"),
                    }],
                    e.raw,
                    true,
                )?,
            },
            RestoreOperation::Trigger(sub, values) => kb.restore_trigger_table(*sub, values)?,
            RestoreOperation::Mode(sub, values) => kb.restore_mode_table(*sub, values)?,
            RestoreOperation::DksModes(i, modes) => kb.set_dks_trigger_modes(*i, *modes)?,
            RestoreOperation::Macro(m) => {
                kb.set_macro_data(MacroSlot::try_from(m.slot).expect("validated slot"), &m.raw)?
            }
        }
    }
    Ok(())
}

pub fn save_to_file(profile: &KeyboardProfile, path: &Path) -> io::Result<()> {
    let data = serde_json::to_vec_pretty(profile).map_err(io::Error::other)?;
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    if let Err(error) = file.write_all(&data).and_then(|_| file.sync_all()) {
        drop(file);
        let _ = std::fs::remove_file(path);
        return Err(error);
    }
    Ok(())
}

pub fn load_from_file(path: &Path) -> io::Result<KeyboardProfile> {
    let mut data = String::new();
    std::fs::File::open(path)?.read_to_string(&mut data)?;
    serde_json::from_str(&data).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
}
