//! File backup and restoration of the active hardware profile.
use super::{CmdCtx, CommandResult, open_keyboard};
use iot_driver::saved_profile;
use std::path::{Path, PathBuf};

pub fn save(ctx: &CmdCtx, output: Option<&Path>) -> CommandResult {
    let kb = open_keyboard(ctx)?;
    let snapshot = saved_profile::capture_profile(&kb)?;
    let path = output.map(Path::to_path_buf).unwrap_or_else(|| {
        PathBuf::from(format!(
            "monsgeek_profile_{}.json",
            snapshot.saved_at.replace(':', "-")
        ))
    });
    saved_profile::save_to_file(&snapshot, &path)?;
    println!(
        "Profile saved to {} (device {}, hardware profile {}, {} addresses, {} bindings)",
        path.display(),
        snapshot.firmware_id.unwrap(),
        snapshot.hardware_profile.unwrap(),
        snapshot.address_count.unwrap(),
        snapshot.keymap.len()
    );
    for warning in &snapshot.capture_warnings {
        println!("  ! {warning}");
    }
    Ok(())
}

pub fn load(ctx: &CmdCtx, file: &Path, dry_run: bool, allow_legacy: bool) -> CommandResult {
    let saved = saved_profile::load_from_file(file)?;
    let kb = open_keyboard(ctx)?;
    let mut before = saved_profile::capture_profile(&kb)?;
    saved_profile::capture_macros_overwritten_by(&kb, &saved, &mut before)?;
    let operations = saved_profile::plan_restore(&saved, &before, allow_legacy || dry_run)?;
    println!(
        "Profile schema v{}, {} binding entries; {} changed settings/stores",
        saved.version,
        saved.keymap.len(),
        operations.len()
    );
    for op in &operations {
        use saved_profile::RestoreOperation::*;
        let description = match op {
            Binding(e) => format!(
                "{} #{} ({}) => {} {:?}",
                e.layer, e.index, e.name, e.action, e.raw
            ),
            Trigger(sub, values) => {
                format!("trigger table 0x{sub:02x}: {} raw u16 values", values.len())
            }
            Mode(sub, values) => format!("mode table 0x{sub:02x}: {} raw bytes", values.len()),
            Macro(m) => format!("macro slot {}: {} bytes", m.slot, m.raw.len()),
            other => format!("{other:?}"),
        };
        println!("  {description}");
    }
    if saved.version == 1 {
        println!(
            "  ! Legacy partial backup: omitted bindings, advanced tables and device identity cannot be recovered."
        );
        if let Some(t) = &saved.triggers {
            let coverage = [
                t.press_travel.len(),
                t.lift_travel.len(),
                t.rt_press.len(),
                t.rt_lift.len(),
                t.key_modes.len(),
            ]
            .into_iter()
            .min()
            .unwrap();
            if coverage < before.address_count.unwrap() {
                println!(
                    "  ! Legacy trigger coverage: {coverage} addresses; unsaved addresses retain their current values."
                );
            }
        }
    }
    if saved.version == 1 && saved.side_led.is_some() && before.side_led.is_none() {
        println!("  ! Legacy side LED fields skipped: not supported by this device.");
    }
    for warning in &saved.capture_warnings {
        println!("  ! {warning}");
    }
    if dry_run {
        println!("(dry-run) Nothing written to device.");
        return Ok(());
    }
    if !operations.is_empty() {
        let stamp = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)?
            .as_nanos();
        let backup = file.with_file_name(format!("monsgeek_before_restore_{stamp}.json"));
        saved_profile::save_to_file(&before, &backup)?;
        println!("Current settings backed up to {}", backup.display());
    }
    if kb.get_profile()? != kb.active_profile() {
        return Err("hardware profile changed after preflight".into());
    }
    saved_profile::apply_restore(&kb, &operations)?;
    std::thread::sleep(std::time::Duration::from_millis(400));
    let mut after = saved_profile::capture_profile(&kb)?;
    saved_profile::capture_macros_overwritten_by(&kb, &saved, &mut after)?;
    let remaining = saved_profile::plan_restore(&saved, &after, allow_legacy)?;
    if !remaining.is_empty() {
        return Err(format!(
            "restore readback differs in {} settings/stores",
            remaining.len()
        )
        .into());
    }
    println!("Restore complete; captured settings verified by readback.");
    if !saved_profile::macros_are_verifiable(&saved) {
        println!("  ! {}", saved_profile::MACRO_READ_WARNING);
    }
    Ok(())
}
