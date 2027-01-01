# ALINA BootSwitch

A small Rust utility for restarting from KDE Plasma 6 Linux into an existing Windows UEFI installation, using a one-time UEFI boot entry instead of changing the permanent boot order.

**Status:** experimental v0.1.0 preview. The original machine-specific prototype was tested on Kubuntu. The public, portable variant has automated parser tests; a real reboot on other systems has not yet been validated.

## Requirements

- x86_64 Linux, KDE Plasma 6, UEFI firmware, an active Windows Boot Manager entry
- Rust (edition 2024), efibootmgr, kdialog, pkexec, systemd, busctl, qdbus6 and the KDE fallback session saver
- A user session permitted to read UEFI variables and authorize the one-time boot change with polkit. No passwordless sudo is required or configured.

The current version supports Linux to Windows only. It rejects ambiguous Windows entries rather than guessing. If you have multiple Windows entries, inspect `efibootmgr -v` and explicitly select the correct four-digit hexadecimal ID using `--entry ID` on both commands. Do not guess based on the label alone. Legacy BIOS and other desktop environments are unsupported.

## Build and inspect

```sh
cargo build --release --offline
cargo test --offline
./target/release/alina-boot-switch --check
```

The check command reads firmware state only. Example: `alina-boot-switch --check --entry 0002` (replace 0002 with the ID verified on your own system). When it fails, do not attempt a boot switch until the cause is understood.

## Switch (reboots the computer)

Save your files and close critical processes first. Keep the BitLocker recovery key accessible, and ensure you know how to choose your normal boot entry from your firmware menu.

```sh
./target/release/alina-boot-switch --switch
```

For multiple entries, specify the same verified ID with `--switch --entry ID`. The tool asks for confirmation, rejects an existing BootNext, requests normal KDE session closure and synchronizes storage. It sets and verifies BootNext using efibootmgr with explicit authorization, preserves BootOrder, and requests a reboot without bypassing shutdown inhibitors. It attempts to clear its own BootNext if the reboot request fails. It cannot guarantee recovery of unsaved work, background tasks or terminal sessions. If UEFI state cannot be verified, it stops and asks you to check firmware rather than rebooting.

## Security and privacy

No network requests, dependencies, tracking, embedded credentials or device-specific identifiers. There is no automatic installation, privilege policy modification or reboot during build/tests. Never run the entire GUI utility with sudo. Review source before use. Report unexpected behaviour with redacted logs.

## License

MIT. See [LICENSE](LICENSE).
