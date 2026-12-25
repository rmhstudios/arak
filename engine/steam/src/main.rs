//! `steam.exe` for games that use the Mac's own Steam. Their calls go to it
//! through lsteamclient; this is the rest of what they look for: a running
//! program of this name, its window, registry entries and events. What those are
//! is known from Proton's program for the same purpose.
//!
//!     steam GAME [ARGUMENT...]    runs a game, and ends with it
//!     steam steam://...           passes the address on to the Mac's Steam

#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
mod windows;

fn main() {
    #[cfg(windows)]
    std::process::exit(windows::main());
}

/// A game that starts itself again through Steam names its own address.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_restart(address: &str, app: Option<&str>) -> bool {
    app.is_some_and(|app| {
        ["launch", "run", "rungameid"].iter().any(|verb| {
            let own = format!("steam://{verb}/{app}");
            address
                .strip_prefix(own.as_str())
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
        })
    })
}

#[cfg(test)]
mod tests {
    use super::is_restart;

    #[test]
    fn knows_its_own_address() {
        assert!(is_restart("steam://run/620", Some("620")));
        assert!(is_restart("steam://rungameid/620/", Some("620")));
        assert!(!is_restart("steam://run/6201", Some("620")));
        assert!(!is_restart("steam://store/620", Some("620")));
        assert!(!is_restart("steam://run/620", None));
    }
}
