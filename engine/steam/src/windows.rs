use std::ffi::{CString, OsStr, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::process::{Child, Command};
use std::ptr::{null, null_mut};
use std::sync::mpsc::Sender;
use std::time::{Duration, Instant};

use crate::is_restart;

type Handle = *mut c_void;

const CURRENT_USER: Handle = 0x8000_0001_u32 as i32 as isize as Handle;
const LOCAL_MACHINE: Handle = 0x8000_0002_u32 as i32 as isize as Handle;
const FOREVER: u32 = u32::MAX;
/// Another game's start: it asks the one that runs it to start it again.
const RESTART: &str = "ARAK_STEAM_RESTART";
/// Arak knows this one.
const NOT_SIGNED_IN: i32 = 75;

#[repr(C)]
struct WindowClass {
    size: u32,
    style: u32,
    procedure: unsafe extern "system" fn(Handle, u32, usize, isize) -> isize,
    extra: [i32; 2],
    instance: Handle,
    icon: Handle,
    cursor: Handle,
    background: Handle,
    menu: *const u16,
    name: *const u16,
    small_icon: Handle,
}

#[repr(C)]
struct Message {
    window: Handle,
    id: u32,
    parameters: [usize; 2],
    time: u32,
    point: [i32; 2],
}

#[repr(C)]
struct NtString {
    length: u16,
    capacity: u16,
    buffer: *const u16,
}

#[repr(C)]
struct Attributes {
    length: u32,
    root: Handle,
    name: *const NtString,
    flags: u32,
    security: [*const c_void; 2],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateEventW(security: *const c_void, manual: i32, set: i32, name: *const u16) -> Handle;
    fn OpenEventW(access: u32, inherit: i32, name: *const u16) -> Handle;
    fn SetEvent(event: Handle) -> i32;
    fn CreateSemaphoreW(security: *const c_void, n: i32, max: i32, name: *const u16) -> Handle;
    fn ReleaseSemaphore(semaphore: Handle, n: i32, before: *mut i32) -> i32;
    fn WaitForSingleObject(handle: Handle, ms: u32) -> u32;
    fn CloseHandle(handle: Handle) -> i32;
    fn LoadLibraryW(name: *const u16) -> Handle;
    fn GetModuleHandleW(name: *const u16) -> Handle;
    fn GetProcAddress(module: Handle, name: *const c_char) -> *const c_void;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassExW(class: *const WindowClass) -> u16;
    fn CreateWindowExW(
        extended: u32,
        class: *const u16,
        title: *const u16,
        style: u32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        parent: Handle,
        menu: Handle,
        instance: Handle,
        data: *const c_void,
    ) -> Handle;
    fn DefWindowProcW(window: Handle, message: u32, w: usize, l: isize) -> isize;
    fn GetMessageW(message: *mut Message, window: Handle, first: u32, last: u32) -> i32;
    fn DispatchMessageW(message: *const Message) -> isize;
}

#[link(name = "advapi32")]
unsafe extern "system" {
    fn RegSetKeyValueW(
        key: Handle,
        path: *const u16,
        name: *const u16,
        kind: u32,
        data: *const c_void,
        size: u32,
    ) -> i32;
}

#[link(name = "ntdll")]
unsafe extern "system" {
    fn NtOpenDirectoryObject(handle: *mut Handle, access: u32, a: *const Attributes) -> i32;
    fn NtQueryDirectoryObject(
        directory: Handle,
        buffer: *mut c_void,
        size: u32,
        single: u8,
        restart: u8,
        context: *mut u32,
        written: *mut u32,
    ) -> i32;
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

fn set_number(root: Handle, path: &str, name: &str, value: u32) {
    // SAFETY: both strings end in 0, and the size is that of the number.
    unsafe {
        RegSetKeyValueW(
            root,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            4,
            (&raw const value).cast(),
            4,
        );
    }
}

fn set_text(path: &str, name: &str, value: &str) {
    let value = wide(value);
    // SAFETY: as above.
    unsafe {
        RegSetKeyValueW(
            CURRENT_USER,
            wide(path).as_ptr(),
            wide(name).as_ptr(),
            1,
            value.as_ptr().cast(),
            size_of_val(value.as_slice()) as u32,
        );
    }
}

pub fn main() -> i32 {
    let mut arguments = std::env::args_os().skip(1);
    let app = std::env::var("SteamAppId").ok();
    let Some(program) = arguments.next() else {
        return 0;
    };
    let address = [program.clone()]
        .into_iter()
        .chain(std::env::args_os().skip(2))
        .filter_map(|a| a.into_string().ok())
        .find(|a| a.starts_with("steam://"));
    if let Some(address) = address {
        return if is_restart(&address, app.as_deref()) {
            ask_for_restart()
        } else {
            open_on_the_mac(&address)
        };
    }
    // Commands to the client itself, such as -shutdown.
    if program.to_string_lossy().starts_with('-') {
        return 0;
    }

    // They stay for as long as this program does.
    // SAFETY: the names end in 0.
    let restart = unsafe {
        for name in ["Steam3Master_SharedMemLock", "Global\\Valve_SteamIPC_Class"] {
            CreateEventW(null(), 0, 0, wide(name).as_ptr());
        }
        CreateEventW(null(), 0, 0, wide(RESTART).as_ptr())
    };
    // The game may look for them at once.
    let (ready, all_there) = std::sync::mpsc::channel();
    let window_ready = ready.clone();
    std::thread::spawn(move || window(&window_ready));
    std::thread::spawn(move || answer_copy_protection(&ready));
    for _ in 0..2 {
        let _ = all_there.recv_timeout(Duration::from_secs(10));
    }
    register(app.as_deref());
    if !signed_in(Duration::from_secs(120)) {
        eprintln!("the Mac's Steam has nobody signed in");
        return NOT_SIGNED_IN;
    }

    let arguments: Vec<_> = arguments.collect();
    let start = || {
        let mut command = Command::new(&program);
        command.args(&arguments);
        command.spawn()
    };
    let mut game = match start() {
        Ok(game) => game,
        Err(e) => {
            eprintln!("could not start {}: {e}", program.display());
            return 1;
        }
    };
    loop {
        let code = wait(&mut game);
        // SAFETY: the event is ours.
        if unsafe { WaitForSingleObject(restart, 0) } != 0 {
            return code;
        }
        match start() {
            Ok(again) => game = again,
            Err(_) => return code,
        }
    }
}

/// Whether the Mac's Steam runs with someone signed in, waiting for both. It
/// also takes a moment to connect, and without a network it never does.
fn signed_in(patience: Duration) -> bool {
    type Create = unsafe extern "C" fn(*const c_char, *mut i32) -> Object;
    type Object = *mut *const *const c_void;
    /// Calls the function at a place in an object's table.
    macro_rules! call {
        ($object:expr, $place:literal, fn($($kind:ty),*) -> $result:ty, $($value:expr),*) => {{
            type Call = unsafe extern "C" fn(Object $(, $kind)*) -> $result;
            let object: Object = $object;
            std::mem::transmute::<*const c_void, Call>(*(*object).add($place))(object $(, $value)*)
        }};
    }
    let begun = Instant::now();
    // SAFETY: the places and types are those of the versions asked for, which
    // Steam keeps forever, and a null is never called.
    unsafe {
        let bridge = LoadLibraryW(wide("lsteamclient.dll").as_ptr());
        let create = GetProcAddress(bridge, c"CreateInterface".as_ptr());
        if create.is_null() {
            return false;
        }
        let create = std::mem::transmute::<*const c_void, Create>(create);
        loop {
            let client = create(c"SteamClient020".as_ptr(), null_mut());
            if !client.is_null() {
                let pipe = call!(client, 0, fn() -> i32,);
                if pipe != 0 {
                    let user = call!(client, 2, fn(i32) -> i32, pipe);
                    let mut online = false;
                    if user != 0 {
                        let version = c"SteamUser021".as_ptr();
                        let account = call!(
                            client,
                            5,
                            fn(i32, i32, *const c_char) -> Object,
                            user,
                            pipe,
                            version
                        );
                        let wait = Instant::now();
                        while !account.is_null()
                            && !online
                            && wait.elapsed() < Duration::from_secs(15)
                        {
                            online = call!(account, 1, fn() -> u8,) != 0;
                            if !online {
                                std::thread::sleep(Duration::from_millis(200));
                            }
                        }
                        call!(client, 4, fn(i32, i32) -> (), pipe, user);
                    }
                    call!(client, 1, fn(i32) -> u8, pipe);
                    if user != 0 {
                        return true;
                    }
                }
            }
            if begun.elapsed() > patience {
                return false;
            }
            std::thread::sleep(Duration::from_millis(500));
        }
    }
}

fn wait(game: &mut Child) -> i32 {
    game.wait().ok().and_then(|s| s.code()).unwrap_or(1)
}

fn ask_for_restart() -> i32 {
    // SAFETY: the name ends in 0, and the event is closed once.
    unsafe {
        let event = OpenEventW(2, 0, wide(RESTART).as_ptr());
        if event.is_null() {
            return 1;
        }
        SetEvent(event);
        CloseHandle(event);
    }
    0
}

/// Wine can start Unix programs. Only addresses of Steam's get here, and they
/// are one argument, so there is nothing in them for a shell to read.
fn open_on_the_mac(address: &str) -> i32 {
    type Spawn = unsafe extern "system" fn(*const *const c_char, i32) -> i32;
    let Ok(address) = CString::new(address) else {
        return 1;
    };
    // SAFETY: the function has had this form since Wine 5, and the list of
    // arguments ends in a null.
    unsafe {
        let ntdll = GetModuleHandleW(wide("ntdll.dll").as_ptr());
        let spawn = GetProcAddress(ntdll, c"__wine_unix_spawnvp".as_ptr());
        if spawn.is_null() {
            return 1;
        }
        let spawn = std::mem::transmute::<*const c_void, Spawn>(spawn);
        let list = [c"/usr/bin/open".as_ptr(), address.as_ptr(), null()];
        i32::from(spawn(list.as_ptr(), 1) != 0)
    }
}

/// Where a game's own Steam library looks for the client.
fn register(app: Option<&str>) {
    const STEAM: &str = "Software\\Valve\\Steam";
    let folder = "C:\\Program Files (x86)\\Steam";
    let active = format!("{STEAM}\\ActiveProcess");
    set_text(
        STEAM,
        "SteamPath",
        &folder.replace('\\', "/").to_lowercase(),
    );
    set_text(
        STEAM,
        "SteamExe",
        &format!("{folder}\\steam.exe")
            .replace('\\', "/")
            .to_lowercase(),
    );
    set_text(
        &active,
        "SteamClientDll",
        &format!("{folder}\\steamclient.dll"),
    );
    set_text(
        &active,
        "SteamClientDll64",
        &format!("{folder}\\steamclient64.dll"),
    );
    set_number(CURRENT_USER, &active, "pid", std::process::id());
    if let Some(app) = app {
        let path = format!("{STEAM}\\Apps\\{app}");
        set_number(CURRENT_USER, &path, "Installed", 1);
        set_number(CURRENT_USER, &path, "Running", 1);
        // Microsoft's games otherwise try to repair services Wine does not have.
        let path = format!("Software\\Wow6432Node\\Valve\\Steam\\Apps\\{app}");
        set_number(LOCAL_MACHINE, &path, "GamingRepair", 1);
    }
}

/// Some games look for Steam's window.
fn window(ready: &Sender<()>) {
    const POPUP: u32 = 0x8000_0000;
    let class = wide("vguiPopupWindow");
    let title = wide("Steam");
    // SAFETY: the strings outlive the calls, and the class the window, since
    // this thread never ends.
    unsafe {
        RegisterClassExW(&WindowClass {
            size: size_of::<WindowClass>() as u32,
            style: 0,
            procedure: DefWindowProcW,
            extra: [0; 2],
            instance: null_mut(),
            icon: null_mut(),
            cursor: null_mut(),
            background: null_mut(),
            menu: null(),
            name: class.as_ptr(),
            small_icon: null_mut(),
        });
        let none = null_mut();
        CreateWindowExW(
            0,
            class.as_ptr(),
            title.as_ptr(),
            POPUP,
            40,
            40,
            400,
            300,
            none,
            none,
            none,
            null(),
        );
        let _ = ready.send(());
        let mut message = std::mem::zeroed();
        while GetMessageW(&mut message, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&message);
        }
    }
}

/// Steam's copy protection tells the client that the game starts, and goes on
/// once it has an answer. Whether the player owns the game it asks separately,
/// and that question goes to the Mac's Steam.
fn answer_copy_protection(ready: &Sender<()>) {
    // SAFETY: the names end in 0; the second one is spelled like this.
    unsafe {
        let consume = CreateSemaphoreW(null(), 0, 512, wide("STEAM_DIPC_CONSUME").as_ptr());
        let produce = CreateSemaphoreW(null(), 1, 512, wide("SREAM_DIPC_PRODUCE").as_ptr());
        if consume.is_null() || produce.is_null() {
            return;
        }
        let _ = ready.send(());
        let mut started = None;
        while WaitForSingleObject(consume, FOREVER) == 0 {
            started = started.or_else(start_event);
            if let Some(event) = started {
                SetEvent(event);
            }
            ReleaseSemaphore(produce, 1, null_mut());
        }
    }
}

/// The event's name ends in a number that only the game knows.
fn start_event() -> Option<Handle> {
    let folder: Vec<u16> = "\\BaseNamedObjects\\Session\\1".encode_utf16().collect();
    let name = NtString {
        length: size_of_val(folder.as_slice()) as u16,
        capacity: size_of_val(folder.as_slice()) as u16,
        buffer: folder.as_ptr(),
    };
    let attributes = Attributes {
        length: size_of::<Attributes>() as u32,
        root: null_mut(),
        name: &name,
        flags: 0,
        security: [null(); 2],
    };
    let mut directory = null_mut();
    // Two names and their text, which is what one entry takes.
    let mut entry = [0u64; 256];
    let (mut context, mut written) = (0, 0);
    // SAFETY: everything lives until the end of the function, the entry's names
    // point into `entry`, and the size given is its own.
    unsafe {
        if NtOpenDirectoryObject(&mut directory, 1, &attributes) != 0 {
            return None;
        }
        let mut found = None;
        let mut first = 1;
        while found.is_none()
            && NtQueryDirectoryObject(
                directory,
                entry.as_mut_ptr().cast(),
                size_of_val(&entry) as u32,
                1,
                first,
                &mut context,
                &mut written,
            ) == 0
        {
            first = 0;
            let name = &*entry.as_ptr().cast::<NtString>();
            let text = std::slice::from_raw_parts(name.buffer, usize::from(name.length / 2));
            let text = String::from_utf16_lossy(text);
            if text.starts_with("STEAM_START_ACK_EVENT") {
                let event = OpenEventW(0x0010_0002, 0, wide(&text).as_ptr());
                found = (!event.is_null()).then_some(event);
            }
        }
        CloseHandle(directory);
        found
    }
}
