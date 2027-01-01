use std::{env, fs, path::PathBuf, process::{Command, ExitCode}};
const EFI: &str = "/usr/bin/efibootmgr";
const DIALOG: &str = "/usr/bin/kdialog";
type Result<T> = std::result::Result<T, String>;

fn command(program: &str, args: &[&str]) -> Result<String> {
    let out = Command::new(program).args(args).output().map_err(|e| e.to_string())?;
    if !out.status.success() { return Err(format!("{}: {}", program, String::from_utf8_lossy(&out.stderr).trim())); }
    String::from_utf8(out.stdout).map_err(|e| e.to_string())
}

#[derive(Debug, PartialEq, Eq)]
struct BootState { target: String, order: String, next: Option<String>, entry: String }

fn parse_boot_for(text: &str, selected: Option<&str>) -> Result<BootState> {
    let mut targets = Vec::new();
    let mut order = None;
    let mut next = None;
    for line in text.lines() {
        if let Some(s) = line.strip_prefix("BootOrder:") { order = Some(s.trim().to_owned()); }
        if let Some(s) = line.strip_prefix("BootNext:") { next = Some(s.trim().to_ascii_uppercase()); }
        let row = line.to_ascii_lowercase();
        if row.starts_with("boot") && row.contains("windows boot manager") &&
            row.contains(r"\efi\microsoft\boot\bootmgfw.efi") {
            let id = line.get(4..8).ok_or("Invalid UEFI entry")?;
            if !id.bytes().all(|c| c.is_ascii_hexdigit()) || line.as_bytes().get(8) != Some(&b'*') {
                return Err("Inactive or invalid Windows boot entry".into());
            }
            if selected.is_none_or(|want| id.eq_ignore_ascii_case(want)) {
                targets.push((id.to_ascii_uppercase(), line.to_owned()));
            }
        }
    }
    let valid_id = |id: &str| id.len() == 4 && id.bytes().all(|b| b.is_ascii_hexdigit());
    if next.as_deref().is_some_and(|id| !valid_id(id)) {
        return Err("Invalid BootNext".into());
    }
    let order = order.ok_or("Missing BootOrder")?;
    if order.is_empty() || !order.split(',').all(valid_id) {
        return Err("Invalid BootOrder".into());
    }
    if targets.len() != 1 { return Err("Expected exactly one active Windows Boot Manager entry. Inspect efibootmgr -v and use --entry ID if ambiguous; no changes made".into()); }
    let (target, entry) = targets.remove(0);
    Ok(BootState{target,order,next,entry})
}
fn state(selected: Option<&str>) -> Result<BootState> { parse_boot_for(&command(EFI,&["-v"])?, selected) }
#[cfg(test)]
fn parse_boot(text: &str) -> Result<BootState> { parse_boot_for(text, None) }

struct Lock(PathBuf);
impl Lock {
    fn acquire() -> Result<Self> {
        let p = PathBuf::from(env::var_os("XDG_RUNTIME_DIR").ok_or("KDE session unavailable")?).join("alina-boot-switch.lock");
        fs::OpenOptions::new().write(true).create_new(true).open(&p).map_err(|_| "Another switch is in progress".to_owned())?;
        Ok(Self(p))
    }
}
impl Drop for Lock { fn drop(&mut self) { let _=fs::remove_file(&self.0); } }

fn notify(message: &str) { let _ = Command::new(DIALOG).args(["--title","ALINA Boot Switch","--error",message]).status(); }
// KDE's own logout flow: session-managed clients, fallback restore list, then Wayland windows.
const FALLBACK: &str = "/usr/lib/x86_64-linux-gnu/libexec/plasma-fallback-session-save";
fn dbus_bool(raw: &str) -> Result<bool> {
    match raw.trim() { "b true" => Ok(true), "b false" => Ok(false), _ => Err("Invalid KDE session response".into()) }
}
fn reset_logout() {
    let _ = command("/usr/bin/qdbus6",&["org.kde.ksmserver","/KSMServer","org.kde.KSMServerInterface.resetLogout"]);
}
fn save_and_close_session() -> Result<bool> {
    let closed = dbus_bool(&command("/usr/bin/busctl",&["--user","--timeout=10min","call","org.kde.ksmserver","/KSMServer","org.kde.KSMServerInterface","closeSession"])?)?;
    if !closed { return Ok(false); }
    command(FALLBACK,&[])?;
    let closed = dbus_bool(&command("/usr/bin/busctl",&["--user","--timeout=10min","call","org.kde.KWin","/Session","org.kde.KWin.Session","closeWaylandWindows"])?)?;
    if !closed { return Ok(false); }
    command("/usr/bin/sync",&[])?;
    Ok(true)
}
fn switch(selected: Option<&str>) -> Result<()> {
    let _lock = Lock::acquire()?;
    let before = state(selected)?;
    if before.next.is_some() { return Err("An existing one-time UEFI boot is scheduled. Refusing to overwrite it.".into()); }
    let yes = Command::new(DIALOG).args(["--title","ALINA Boot Switch","--warningyesno",
        "Restart into Windows? Save work before continuing. KDE will request documents to be saved and close applications normally. Confirm any save dialogs. Background jobs and terminals may not be restorable. Keep your BitLocker recovery key available.",
        "--yes-label","Restart into Windows","--no-label","Cancel"]).status().map_err(|e| e.to_string())?;
    if !yes.success() { return Ok(()); }
    if state(selected)? != before { return Err("UEFI state changed. No changes made.".into()); }
    match save_and_close_session() {
        Ok(true) => {},
        Ok(false) => { reset_logout(); return Ok(()); },
        Err(e) => { reset_logout(); return Err(format!("Session save was interrupted. Not restarting. {e}")); }
    }
    let result = finish_boot_switch(&before, selected);
    if result.is_err() { reset_logout(); }
    result
}
fn finish_boot_switch(before: &BootState, selected: Option<&str>) -> Result<()> {
    if state(selected)? != *before { return Err("UEFI state changed during session save. Not restarting.".into()); }
    command("/usr/bin/pkexec", &[EFI,"--bootnext",&before.target])?;
    let after = state(selected)?;
    if after.next.as_deref() != Some(&before.target) || after.order != before.order || after.entry != before.entry {
        return Err("BootNext could not be verified; not restarting. Check UEFI before the next restart.".into());
    }
    if let Err(e) = command("/usr/bin/systemctl", &["--check-inhibitors=yes","reboot"]) {
        if let Ok(s) = state(selected) {
            if s.next.as_deref() == Some(&before.target) && s.order == before.order && s.entry == before.entry {
                let cleared = command("/usr/bin/pkexec",&[EFI,"--delete-bootnext"]).is_ok()
                    && state(selected).is_ok_and(|s| s.next.is_none());
                if cleared { return Err(format!("Restart refused; BootNext cleared. {e}")); }
            }
        }
        return Err(format!("Restart refused. BootNext may remain set; check before restarting. {e}"));
    }
    Ok(())
}
fn main() -> ExitCode {
    let mut args = env::args().skip(1);
    let arg = args.next();
    let usage = "Usage: alina-boot-switch --check | --switch [--entry ID] | --help";
    let selected = match args.next().as_deref() {
        None => None,
        Some("--entry") => match args.next() {
            Some(id) if id.len() == 4 && id.bytes().all(|b| b.is_ascii_hexdigit()) && args.next().is_none() => Some(id.to_ascii_uppercase()),
            _ => { eprintln!("{usage}"); return ExitCode::FAILURE; }
        },
        _ => { eprintln!("{usage}"); return ExitCode::FAILURE; }
    };
    let result=match arg.as_deref() {
        Some("--help") | Some("-h") => { println!("{usage}"); Ok(()) },
        Some("--check")=>state(selected.as_deref()).map(|s| println!("Windows entry={}, BootOrder={}, BootNext={:?}",s.target,s.order,s.next)),
        Some("--switch")=>switch(selected.as_deref()),
        _=>Err(usage.into()),
    };
    if let Err(e)=result { eprintln!("{e}"); if arg.as_deref()==Some("--switch"){notify(&e);} return ExitCode::FAILURE; }
    ExitCode::SUCCESS
}
#[cfg(test)]
mod tests {
    use super::*;
    fn entry(id:&str,part:&str)->String { format!("Boot{id}* Windows Boot Manager HD(1,GPT,{part},0,0)/\\EFI\\MICROSOFT\\BOOT\\BOOTMGFW.EFI") }
    #[test] fn finds_unique_windows_entry() {
        let s=format!("BootOrder: 0000,0002,0003\nBoot0003* Linux\n{}",entry("0002", "00000000-0000-4000-8000-000000000001"));
        assert_eq!(parse_boot(&s).unwrap().target,"0002");
    }
    #[test] fn rejects_missing_or_duplicate() {
        assert!(parse_boot("BootOrder: 0000").is_err());
        assert!(parse_boot(&format!("BootOrder: 0000\n{}\n{}",entry("0002","00000000-0000-4000-8000-000000000001"),entry("0003","00000000-0000-4000-8000-000000000001"))).is_err());
    }
    #[test] fn rejects_wrong_loader_inactive_and_invalid_order() {
        assert!(parse_boot("BootOrder: 0001\nBoot0001* Windows Boot Manager File(\\EFI\\other.efi)").is_err());
        let inactive = entry("0002", "00000000-0000-4000-8000-000000000001").replace("Boot0002*", "Boot0002 ");
        assert!(parse_boot(&format!("BootOrder: 0002\n{inactive}")).is_err());
        assert!(parse_boot(&format!("BootOrder: invalid\n{}", entry("0002", "00000000-0000-4000-8000-000000000001"))).is_err());
        assert!(parse_boot(&format!("BootNext: bad\nBootOrder: 0002\n{}", entry("0002", "00000000-0000-4000-8000-000000000001"))).is_err());
    }
    #[test] fn explicit_entry_disambiguates_but_rejects_non_windows() {
        let fixture = format!("BootOrder: 0001,0002,0003\nBoot0001* Linux\n{}\n{}", entry("0002", "test-a"), entry("0003", "test-b"));
        assert!(parse_boot(&fixture).is_err());
        assert_eq!(parse_boot_for(&fixture, Some("0003")).unwrap().target, "0003");
        assert!(parse_boot_for(&fixture, Some("0001")).is_err());
    }
    #[test] fn understands_kde_cancellation() {
        assert_eq!(dbus_bool("b true\n").unwrap(),true);
        assert_eq!(dbus_bool("b false\n").unwrap(),false);
        assert!(dbus_bool("unknown").is_err());
    }
    #[test] fn tracks_preexisting_bootnext() {
        let s=format!("BootNext: 0004\nBootOrder: 0000,0002\n{}",entry("0002","00000000-0000-4000-8000-000000000001"));
        assert_eq!(parse_boot(&s).unwrap().next.as_deref(),Some("0004"));
    }
}
