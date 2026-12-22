# MonsGeek FUN60 Pro Tri-mode

| | |
|---|---|
| Firmware device ID | 2305 |
| Wired | `3151:502F` |
| 2.4 GHz receiver | `3151:5026` |
| Firmware tested | v305 (raw `0x0305`) |
| Layout | 61 keys, 84 matrix positions |

`Fn+Y` switches to 2.4 GHz and `Fn+U` back to the cable. With both the cable and the
receiver connected, name the one you mean: `--device usb` or `--device dongle`.

## Tested

- USB: reading all settings, remaps, and a profile restore with trigger and Snap Tap
  changes, verified by readback.
- 2.4 GHz: typing, a full profile read (identical to the wired one), and an LED
  brightness change that was written and restored.

Not tested: Bluetooth, large restores over 2.4 GHz, writing macros or DKS / Mod-Tap
settings, patched firmware and LED streaming.

## Receiver notes

- Queries can time out just after switching to 2.4 GHz or while the keyboard sleeps.
  Press a key and retry.
- The battery reads 0% until the keyboard sends its first battery packet.
- Only the first 7 bytes of GET_DONGLE_STATUS and the first 2 of GET_DONGLE_INFO are
  filled in. The rest is left over from the previous reply, so the pairing fields and
  the `Max Packet` and `Dongle FW` lines of `dongle info` mean nothing here.
