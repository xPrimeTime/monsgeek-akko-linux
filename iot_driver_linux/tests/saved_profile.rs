//! Profile save/restore against a recording transport; no hardware needed.

use iot_driver::profile::{DeviceProfile, ProfileRegistry, fun60::Fun60ProProfile};
use iot_driver::saved_profile::*;
use monsgeek_keyboard::{KeyboardInterface, ProtocolFamily};
use monsgeek_transport::protocol::{Profile, cmd, magnetism};
use monsgeek_transport::{
    ChecksumType, FlowControlTransport, Transport, TransportDeviceInfo, TransportError,
    TransportType, VendorEvent,
};
use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

struct RecordingTransport {
    info: TransportDeviceInfo,
    sent: Mutex<Vec<(u8, Vec<u8>)>>,
    /// Bodies answered to GET_MACRO, by slot.
    macros: Mutex<BTreeMap<u8, Vec<u8>>>,
    fail: bool,
}

impl Transport for RecordingTransport {
    fn send_report(&self, cmd: u8, data: &[u8], _: ChecksumType) -> Result<(), TransportError> {
        self.sent.lock().unwrap().push((cmd, data.to_vec()));
        if self.fail {
            Err(TransportError::Disconnected)
        } else {
            Ok(())
        }
    }
    fn read_report(&self) -> Result<Vec<u8>, TransportError> {
        match self.sent.lock().unwrap().last() {
            Some((cmd::GET_MACRO, query)) => {
                let macros = self.macros.lock().unwrap();
                let mut body = macros.get(&query[0]).cloned().unwrap_or(vec![0xFF; 256]);
                body.resize(256, 0);
                Ok(body[query[1] as usize * 64..][..64].to_vec())
            }
            _ => Err(TransportError::Disconnected),
        }
    }
    fn read_event(&self, _: u32) -> Result<Option<VendorEvent>, TransportError> {
        Ok(None)
    }
    fn device_info(&self) -> &TransportDeviceInfo {
        &self.info
    }
    fn is_connected(&self) -> bool {
        !self.fail
    }
    fn close(&self) -> Result<(), TransportError> {
        Ok(())
    }
    fn get_battery_status(&self) -> Result<(u8, bool, bool), TransportError> {
        Ok((100, true, false))
    }
}

fn keyboard(fail: bool) -> (KeyboardInterface, Arc<RecordingTransport>) {
    let transport = Arc::new(RecordingTransport {
        info: TransportDeviceInfo {
            vid: 0x3151,
            pid: 0x502f,
            transport_type: TransportType::HidWired,
            is_dongle: false,
            device_path: String::new(),
            serial: None,
            product_name: None,
        },
        sent: Mutex::new(Vec::new()),
        macros: Mutex::default(),
        fail,
    });
    let mut kb = KeyboardInterface::new(
        Arc::new(FlowControlTransport::new(transport.clone())),
        84,
        true,
        ProtocolFamily::Ry5088,
    );
    kb.set_matrix_key_names(
        (0..84)
            .map(|i| Fun60ProProfile.matrix_key_name(i).to_string())
            .collect(),
    );
    kb.set_matrix_defaults(Fun60ProProfile.matrix_defaults().to_vec());
    kb.set_active_profile(Profile::try_from(2).unwrap());
    (kb, transport)
}

/// A sparse v1 file as the first version of this feature wrote it: tables padded to
/// 128 entries, no board identity, only changed bindings.
fn legacy() -> KeyboardProfile {
    let led = |speed| LedProfile {
        mode: 1,
        brightness: 3,
        speed,
        r: 10,
        g: 20,
        b: 30,
        direction: 8,
    };
    let mut key_modes = vec![0; 128];
    key_modes[8] = 0x80;
    KeyboardProfile {
        version: 1,
        device: "test board".into(),
        firmware: "v305".into(),
        saved_at: "2026-01-01T00:00:00Z".into(),
        polling_rate_hz: 8000,
        debounce_ms: 1,
        sleep: SleepProfile {
            idle_bt_s: 120,
            idle_24g_s: 120,
            deep_bt_s: 1200,
            deep_24g_s: 1200,
        },
        options: OptionsProfile {
            os_mode: 0,
            fn_layer: 0,
            anti_mistouch: false,
            rt_stability: 0,
            wasd_swap: false,
        },
        led: led(2),
        side_led: Some(led(1)),
        triggers: Some(TriggersProfile {
            precision_factor: 100.0,
            key_count: 98,
            press_travel: vec![200; 128],
            lift_travel: vec![190; 128],
            rt_press: vec![30; 128],
            rt_lift: vec![30; 128],
            key_modes,
            bottom_deadzone: vec![10; 128],
            top_deadzone: vec![10; 128],
        }),
        keymap: vec![KeymapEntry {
            index: 3,
            name: "Caps".into(),
            layer: "base".into(),
            action: "Esc".into(),
            raw: [0, 0, 41, 0],
        }],
        firmware_id: None,
        firmware_raw: None,
        hardware_profile: None,
        address_count: None,
        advanced: None,
        capture_warnings: vec![],
    }
}

fn snapshot() -> KeyboardProfile {
    let mut p = legacy();
    p.version = 2;
    p.firmware_id = Some(2305);
    p.firmware_raw = Some(0x0305);
    p.hardware_profile = Some(2);
    p.address_count = Some(84);
    p.side_led = None;
    p.keymap.clear();
    for layer in ["base", "layer1", "dks2", "dks3", "fn", "fn-mac"] {
        for index in 0..84 {
            let raw = if layer == "base" {
                if index == 71 {
                    [10, 1, 0, 0]
                } else {
                    [0, 0, Fun60ProProfile.matrix_defaults()[index], 0]
                }
            } else {
                [0; 4]
            };
            p.keymap.push(KeymapEntry {
                index: index as u8,
                name: String::new(),
                layer: layer.into(),
                action: String::new(),
                raw,
            });
        }
    }
    let t = p.triggers.as_mut().unwrap();
    t.key_count = 84;
    for v in [
        &mut t.press_travel,
        &mut t.lift_travel,
        &mut t.rt_press,
        &mut t.rt_lift,
        &mut t.bottom_deadzone,
        &mut t.top_deadzone,
    ] {
        v.truncate(84);
    }
    t.key_modes = vec![0; 84];
    p.advanced = Some(AdvancedProfile {
        dks_travel: Some(vec![0; 84]),
        dks_modes: Some(vec![[0; 4]; 84]),
        modtap_time: Some(vec![200; 84]),
        snaptap_binds: Some(vec![255; 84]),
        macros: vec![],
    });
    p
}

#[test]
fn restore_includes_defaults_zero_slots_and_mac_fn_store() {
    let saved = snapshot();
    let mut current = saved.clone();
    current.keymap[8].raw = [0, 0, 5, 0];
    current.keymap[84 + 9].raw = [0, 0, 7, 0];
    current.keymap[5 * 84 + 77].raw = [0, 0, 8, 0];
    let ops = plan_restore(&saved, &current, false).unwrap();
    assert_eq!(ops.len(), 3);
    let (kb, transport) = keyboard(false);
    apply_restore(&kb, &ops).unwrap();
    let sent = transport.sent.lock().unwrap();
    assert_eq!(
        sent[0],
        (cmd::SET_KEYMATRIX, vec![2, 8, 0, 0, 1, 0, 0, 0, 0, 20, 0])
    );
    assert_eq!(
        sent[1],
        (cmd::SET_KEYMATRIX, vec![2, 9, 0, 0, 1, 1, 0, 0, 0, 0, 0])
    );
    assert_eq!(
        sent[2],
        (cmd::SET_FN, vec![1, 2, 77, 0, 0, 0, 0, 0, 0, 0, 0])
    );
}

#[test]
fn legacy_requires_explicit_replay_and_clips_padded_tables() {
    let saved = legacy();
    let current = snapshot();
    assert!(plan_restore(&saved, &current, false).is_err());
    let ops = plan_restore(&saved, &current, true).unwrap();
    assert!(
        !ops.iter()
            .any(|op| matches!(op, RestoreOperation::SideLed(_)))
    );
    assert!(
        ops.iter()
            .any(|op| matches!(op, RestoreOperation::Mode(_, _)))
    );
    for op in ops {
        match op {
            RestoreOperation::Trigger(_, v) => assert_eq!(v.len(), 84),
            RestoreOperation::Mode(_, v) => assert_eq!(v.len(), 84),
            _ => {}
        }
    }
}

#[test]
fn short_legacy_tables_preserve_unsaved_tail_addresses() {
    let mut saved = legacy();
    let t = saved.triggers.as_mut().unwrap();
    for values in [
        &mut t.press_travel,
        &mut t.lift_travel,
        &mut t.rt_press,
        &mut t.rt_lift,
        &mut t.bottom_deadzone,
    ] {
        values.truncate(64);
    }
    t.press_travel[9] = 123;
    t.key_modes.truncate(64);
    let mut current = snapshot();
    current.triggers.as_mut().unwrap().press_travel[80] = 321;
    let ops = plan_restore(&saved, &current, true).unwrap();
    let restored = ops
        .iter()
        .find_map(|op| match op {
            RestoreOperation::Trigger(0, values) => Some(values),
            _ => None,
        })
        .unwrap();
    assert_eq!(restored.len(), 84);
    assert_eq!(restored[9], 123);
    assert_eq!(restored[80], 321);
}

#[test]
fn preflight_rejects_identity_incomplete_tables_and_missing_active_modes() {
    let current = snapshot();
    assert!(plan_restore(&current, &current, false).unwrap().is_empty());
    for field in 0..6 {
        let mut saved = current.clone();
        match field {
            0 => saved.firmware_id = Some(2785),
            1 => saved.firmware_raw = Some(0x0306),
            2 => saved.hardware_profile = Some(0),
            3 => {
                saved.keymap.pop();
            }
            4 => {
                saved.triggers.as_mut().unwrap().rt_press.pop();
            }
            5 => {
                saved.triggers.as_mut().unwrap().key_modes[9] = 135;
                saved.advanced.as_mut().unwrap().snaptap_binds = None;
            }
            _ => unreachable!(),
        }
        assert!(
            plan_restore(&saved, &current, false).is_err(),
            "field {field}"
        );
    }
}

#[test]
fn mode_restoration_preserves_raw_flags_and_commits_last_key() {
    let (kb, transport) = keyboard(false);
    let mut modes = vec![0; 84];
    modes[9] = 135;
    apply_restore(&kb, &[RestoreOperation::Mode(magnetism::KEY_MODE, modes)]).unwrap();
    let sent = transport.sent.lock().unwrap();
    assert_eq!(sent.len(), 84);
    assert_eq!(sent[9].1[0..3], [7, 0, 9]);
    assert_eq!(sent[9].1[3], 0);
    assert_eq!(sent[9].1[7], 135);
    assert_eq!(sent[83].1[3], 1);
}

#[test]
fn raw_trigger_pages_preserve_precision_and_macro_data_precedes_bindings() {
    let (kb, transport) = keyboard(false);
    let values: Vec<u16> = (0..84).map(|i| 300 + i).collect();
    apply_restore(
        &kb,
        &[RestoreOperation::Trigger(
            magnetism::PRESS_TRAVEL,
            values.clone(),
        )],
    )
    .unwrap();
    {
        let sent = transport.sent.lock().unwrap();
        assert_eq!(sent.len(), 3);
        assert_eq!(sent[0].1[..4], [0, 1, 0, 0]);
        assert_eq!(sent[2].1[..4], [0, 1, 2, 1]);
        let payload: Vec<u8> = sent
            .iter()
            .flat_map(|(_, data)| data[7..].iter().copied())
            .collect();
        assert_eq!(
            payload,
            values
                .iter()
                .flat_map(|v| v.to_le_bytes())
                .collect::<Vec<_>>()
        );
    }
    transport.sent.lock().unwrap().clear();
    let current = snapshot();
    let mut saved = current.clone();
    saved.keymap[8].raw = [9, 0, 3, 0];
    let raw = vec![1, 0, 20, 130, 20, 2, 0, 0, 0, 0];
    saved.advanced.as_mut().unwrap().macros.push(MacroProfile {
        slot: 3,
        raw: raw.clone(),
    });
    saved.triggers.as_mut().unwrap().key_modes[8] = 0x80;
    let ops = plan_restore(&saved, &current, false).unwrap();
    assert!(matches!(ops[0], RestoreOperation::Macro(_)));
    assert!(matches!(ops.last().unwrap(), RestoreOperation::Mode(7, _)));
    apply_restore(&kb, &ops).unwrap();
    let sent = transport.sent.lock().unwrap();
    assert_eq!(sent[0].0, cmd::SET_MACRO);
    assert_eq!(sent[0].1[..4], [3, 0, 10, 1]);
    assert_eq!(sent[0].1[7..], raw);
    assert_eq!(sent[1].1[7..11], [9, 0, 3, 0]);
}

#[test]
fn failed_reads_do_not_produce_a_snapshot_and_failed_writes_stop() {
    let (kb, transport) = keyboard(true);
    assert!(capture_profile(&kb).is_err());
    transport.sent.lock().unwrap().clear();
    assert!(
        apply_restore(
            &kb,
            &[RestoreOperation::Debounce(1), RestoreOperation::Rate(8000)]
        )
        .is_err()
    );
    assert_eq!(transport.sent.lock().unwrap().len(), 1);
}

#[test]
fn backup_writer_refuses_to_overwrite_existing_file() {
    let path = std::env::temp_dir().join(format!("saved-profile-test-{}.json", std::process::id()));
    let p = snapshot();
    save_to_file(&p, &path).unwrap();
    let result = save_to_file(&legacy(), &path);
    let loaded = load_from_file(&path).unwrap();
    std::fs::remove_file(&path).unwrap();
    assert_eq!(
        result.unwrap_err().kind(),
        std::io::ErrorKind::AlreadyExists
    );
    assert_eq!(loaded, p);
}

fn with_macro(slot: u8, raw: Vec<u8>) -> KeyboardProfile {
    let mut p = snapshot();
    p.keymap[8].raw = [9, 0, slot, 0];
    p.advanced
        .as_mut()
        .unwrap()
        .macros
        .push(MacroProfile { slot, raw });
    p
}

fn page(start: &[u8]) -> Vec<u8> {
    let mut page = start.to_vec();
    page.resize(64, 0);
    page
}

#[test]
fn backup_includes_macro_bodies_the_restore_would_overwrite() {
    let (kb, transport) = keyboard(false);
    let theirs = page(&[1, 0, 4, 130, 4, 2]);
    transport.macros.lock().unwrap().insert(3, theirs.clone());
    let saved = with_macro(3, page(&[1, 0, 20, 130, 20, 2]));
    let mut current = snapshot();
    capture_macros_overwritten_by(&kb, &saved, &mut current).unwrap();
    assert_eq!(
        current.advanced.as_ref().unwrap().macros,
        [MacroProfile {
            slot: 3,
            raw: theirs
        }]
    );
    assert!(matches!(
        plan_restore(&saved, &current, false).unwrap()[0],
        RestoreOperation::Macro(_)
    ));

    // Restoring that backup later must see the slot too, or it could never verify.
    let backup = current;
    let mut now = snapshot();
    capture_macros_overwritten_by(&kb, &backup, &mut now).unwrap();
    assert!(plan_restore(&backup, &now, false).unwrap().is_empty());
}

#[test]
fn never_written_macro_slot_is_left_out_of_the_backup() {
    let (kb, _) = keyboard(false);
    let saved = with_macro(3, page(&[1, 0, 20, 130, 20, 2]));
    let mut current = snapshot();
    capture_macros_overwritten_by(&kb, &saved, &mut current).unwrap();
    assert!(current.advanced.unwrap().macros.is_empty());
}

#[test]
fn macros_misread_by_known_firmware_are_not_written_back() {
    let on = |raw_version, slot| {
        let mut saved = with_macro(slot, page(&[1, 0, 20, 130, 20, 2]));
        saved.firmware_id = Some(2949);
        saved.firmware_raw = Some(raw_version);
        let mut current = saved.clone();
        current.advanced.as_mut().unwrap().macros[0].raw = page(&[1, 0, 4, 130, 4, 2]);
        plan_restore(&saved, &current, false).unwrap().len()
    };
    assert_eq!(on(0x0407, 1), 0);
    assert_eq!(on(0x0407, 0), 1);
    assert_eq!(on(0x0408, 1), 1);
}

#[test]
fn music_mode_option_byte_survives_restore() {
    let mut saved = snapshot();
    let current = saved.clone();
    saved.led.mode = 22;
    saved.led.speed = 3;
    saved.led.direction = 0x24;
    let ops = plan_restore(&saved, &current, false).unwrap();
    let (kb, transport) = keyboard(false);
    apply_restore(&kb, &ops).unwrap();
    let led = &saved.led;
    assert_eq!(
        transport.sent.lock().unwrap()[0],
        (
            cmd::SET_LEDPARAM,
            vec![22, 1, led.brightness, 0x24, led.r, led.g, led.b]
        )
    );
}

#[test]
fn builtin_layout_covers_the_whole_matrix_without_the_database() {
    let registry = ProfileRegistry::with_builtins();
    let (size, defaults) = registry.builtin_layout(2305).unwrap();
    assert_eq!(size, 84);
    assert_eq!(defaults[83], 228);
    assert!(registry.builtin_layout(2785).is_none());
}
