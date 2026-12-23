//! Sign-in tokens, in the system keychain. Passwords are never stored.
//!
//! Development builds on other systems, and Macs whose keychain refuses, keep
//! them for the session only.

use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

const SERVICE: &str = "com.rmhstudios.arak";

static SESSION: LazyLock<Mutex<HashMap<String, String>>> = LazyLock::new(Mutex::default);

fn entry(name: &str) -> Option<keyring::Entry> {
    // Tests and scripted runs must never touch a real keychain.
    if cfg!(test) || std::env::var_os("ARAK_NO_KEYCHAIN").is_some() {
        return None;
    }
    keyring::Entry::new(SERVICE, name)
        .inspect_err(|e| tracing::warn!(error = %e, "no keychain"))
        .ok()
}

/// Stores a secret; false when it will be forgotten at quit.
pub fn save(name: &str, value: &str) -> bool {
    SESSION
        .lock()
        .expect("secrets lock")
        .insert(name.to_owned(), value.to_owned());
    entry(name).is_some_and(|e| {
        e.set_password(value)
            .inspect_err(|e| tracing::warn!(error = %e, "could not save to the keychain"))
            .is_ok()
    })
}

pub fn load(name: &str) -> Option<String> {
    if let Some(value) = SESSION.lock().expect("secrets lock").get(name) {
        return Some(value.clone());
    }
    let value = entry(name)?.get_password().ok().filter(|v| !v.is_empty())?;
    SESSION
        .lock()
        .expect("secrets lock")
        .insert(name.to_owned(), value.clone());
    Some(value)
}

pub fn delete(name: &str) {
    SESSION.lock().expect("secrets lock").remove(name);
    if let Some(e) = entry(name) {
        let _ = e.delete_credential();
    }
}
