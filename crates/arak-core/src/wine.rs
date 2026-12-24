//! Running Windows programs: processes, logs, the registry and stopping.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context as _, bail, ensure};

use crate::bottle::{Bottle, Env, NO_STEAM_OVERLAY, Sync};
use crate::engine::Engine;
use crate::paths::Paths;
use crate::renderer::Renderer;
use crate::system;
use crate::task::Task;

/// A bottle with the engine that runs it.
#[derive(Clone, Debug)]
pub struct Runner {
    pub paths: Paths,
    pub engine: Engine,
    pub bottle: Bottle,
}

/// One program start.
#[derive(Clone, Debug, Default)]
pub struct Launch {
    /// What to hand Wine: a program's path and its arguments.
    pub command: Vec<String>,
    pub renderer: Option<Renderer>,
    pub environment: Env,
    pub working_dir: Option<PathBuf>,
    /// Names the log file.
    pub label: String,
}

/// A started program.
pub struct Running {
    child: tokio::process::Child,
    pub log: PathBuf,
    pub started: Instant,
}

impl Running {
    /// Ends the program if a thread of it crashed and others wait for that one,
    /// which they would do forever.
    pub fn end_if_stuck(&mut self) {
        let log = std::fs::read(&self.log).unwrap_or_default();
        if waits_for_the_dead(&String::from_utf8_lossy(&log)) {
            let _ = self.child.start_kill();
        }
    }
}

/// What Wine writes when it ends a thread for a fault it could not pass on.
pub const DEAD_THREAD: &str = ":err:virtual:virtual_setup_exception nested exception";

fn waits_for_the_dead(log: &str) -> bool {
    log.match_indices(DEAD_THREAD).any(|(at, _)| {
        // The thread's number, which may follow other output on the same line.
        log.get(at.saturating_sub(4)..at)
            .is_some_and(|thread| log.contains(&format!("blocked by {thread},")))
    })
}

/// How a program ended.
#[derive(Clone, Debug)]
pub struct Outcome {
    pub status: i32,
    pub duration: Duration,
    pub log: PathBuf,
}

impl Outcome {
    /// Out within ten seconds with an error: it never really started.
    pub fn crashed_early(&self) -> bool {
        self.status != 0 && self.duration < Duration::from_secs(10)
    }

    /// Installers have exit codes that mean "fine": Windows 1638, 3010 and
    /// 1641, of which Unix keeps the low eight bits.
    pub fn installer_succeeded(&self) -> bool {
        matches!(self.status, 0 | 102 | 194 | 105)
    }

    pub fn log_contains(&self, text: &str) -> bool {
        std::fs::read(&self.log).is_ok_and(|b| b.windows(text.len()).any(|w| w == text.as_bytes()))
    }

    /// The last lines a person might recognise the problem in.
    pub fn log_tail(&self, lines: usize) -> String {
        let text = std::fs::read(&self.log).unwrap_or_default();
        let text = String::from_utf8_lossy(&text);
        let all: Vec<_> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        all[all.len().saturating_sub(lines)..].join("\n")
    }
}

const MAX_LOG: u64 = 64 << 20;
const KEEP_LOGS: usize = 60;

impl Runner {
    pub fn new(paths: &Paths, engine: Engine, bottle: Bottle) -> Self {
        Self {
            paths: paths.clone(),
            engine,
            bottle,
        }
    }

    /// Starts a program and returns while it runs.
    pub async fn spawn(&self, launch: &Launch) -> anyhow::Result<Running> {
        ensure!(!launch.command.is_empty(), "nothing to run");
        let missing = self.engine.missing_files();
        ensure!(
            missing.is_empty(),
            "the engine is damaged ({} of its files are missing, such as {}). Remove and install it again in Settings",
            missing.len(),
            missing[0]
        );
        ensure!(
            !self.engine.manifest.needs_rosetta() || system::rosetta_ready(),
            "Rosetta 2 is not installed. Arak can install it from the setup screen"
        );
        let renderer = launch.renderer.unwrap_or(Renderer::Wined3d);
        let mut env = self
            .bottle
            .environment(&self.engine, renderer, &launch.environment)?;
        if let Some(live) = Processes::scan(&self.bottle.prefix()).server_environment() {
            let mode = Sync::of(&live);
            if mode != Sync::of(&env) {
                // A process with another mode than its server dies at once.
                tracing::info!(mode = mode.id(), "joining the running bottle's sync mode");
                mode.apply(&mut env);
            }
        }
        self.bottle.write_dxvk_config().ok();

        let log = self.new_log(&launch.label)?;
        std::fs::write(&log, self.log_header(renderer, &env, &launch.command))?;
        let file = std::fs::OpenOptions::new().append(true).open(&log)?;

        let mut command = tokio::process::Command::new(self.engine.wine());
        command
            .args(&launch.command)
            .envs(&env)
            // Its own group, so Ctrl-C on `arak run` does not reach half of it.
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(file.try_clone()?)
            .stderr(file);
        if let Some(dir) = &launch.working_dir {
            command.current_dir(dir);
        }
        let child = command
            .spawn()
            .with_context(|| format!("starting {}", self.engine.wine().display()))?;
        Ok(Running {
            child,
            log,
            started: Instant::now(),
        })
    }

    /// Runs a program to its end. Cancelling the task stops the bottle.
    pub async fn run(&self, launch: &Launch, task: &Task) -> anyhow::Result<Outcome> {
        task.check()?;
        let mut running = self.spawn(launch).await?;
        tokio::select! {
            outcome = running.wait() => outcome,
            () = task.token().cancelled() => {
                self.stop().await?;
                bail!(crate::task::Cancelled)
            }
        }
    }

    /// Runs one of Wine's own tools quietly and checks it worked.
    pub async fn tool(&self, args: &[&str], task: &Task) -> anyhow::Result<Outcome> {
        let launch = Launch {
            command: args.iter().map(|a| (*a).to_owned()).collect(),
            label: args[0].to_owned(),
            ..Launch::default()
        };
        let outcome = self.run(&launch, task).await?;
        ensure!(
            outcome.status == 0,
            "{} failed ({}). {}",
            args[0],
            outcome.status,
            outcome.log_tail(3)
        );
        Ok(outcome)
    }

    fn new_log(&self, label: &str) -> anyhow::Result<PathBuf> {
        let dir = self.paths.logs();
        std::fs::create_dir_all(&dir)?;
        prune_logs(&dir);
        let label: String = label
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || " .-_".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .take(60)
            .collect();
        let base = format!("{}-{}-{label}", system::now(), self.bottle.name);
        (1..1000)
            .map(|n| match n {
                1 => dir.join(format!("{base}.log")),
                n => dir.join(format!("{base}-{n}.log")),
            })
            .find(|p| !p.exists())
            .context("too many logs")
    }

    /// The first lines of a log: what decides how the program runs, and
    /// nothing personal, because logs get pasted into bug reports.
    fn log_header(&self, renderer: Renderer, env: &Env, command: &[String]) -> String {
        let (major, minor) = system::macos_version();
        let mut out = format!(
            "# arak {} engine={} macos={major}.{minor} renderer={} sync={}\n# wine {}\n",
            crate::update::VERSION,
            self.engine.id(),
            renderer.id(),
            Sync::of(env).id(),
            redact(command).join(" ")
        );
        for (key, value) in env {
            if ["DXMT_", "D3DM_", "DXVK_", "MVK_", "HB_", "VKD3D_"]
                .iter()
                .any(|p| key.starts_with(p))
                || key == "WINEDLLOVERRIDES"
            {
                out.push_str(&format!("# {key}={value}\n"));
            }
        }
        out
    }

    /// Ends everything in the bottle: politely, then not.
    pub async fn stop(&self) -> anyhow::Result<()> {
        let prefix = self.bottle.prefix();
        let env = self
            .bottle
            .environment(&self.engine, Renderer::Wined3d, &Env::new())?;
        let server = |arg: &str| {
            let mut c = tokio::process::Command::new(self.engine.wineserver());
            c.arg(arg)
                .envs(&env)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .kill_on_drop(true);
            c
        };
        if self.engine.wineserver().exists() {
            let _ = server("-k").status().await;
            let _ = tokio::time::timeout(Duration::from_secs(10), server("-w").status()).await;
        }
        let left = Processes::scan(&prefix);
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            let alive = Processes::scan(&prefix);
            let pids: Vec<_> = alive
                .list
                .iter()
                .map(|p| p.pid)
                .filter(|p| left.list.iter().any(|l| l.pid == *p))
                .collect();
            if pids.is_empty() {
                break;
            }
            for pid in pids {
                send_signal(pid, signal);
            }
            tokio::time::sleep(Duration::from_millis(700)).await;
        }
        Ok(())
    }

    /// Stops an idle bottle whose background services were started with other
    /// graphics or sync settings than the coming launch wants: programs those
    /// services start would get the old ones. Returns what is in the way when
    /// something is still running.
    pub async fn prepare_for(&self, wanted: &Env) -> anyhow::Result<Option<String>> {
        let processes = Processes::scan(&self.bottle.prefix());
        let Some(live) = processes.server_environment() else {
            return Ok(None);
        };
        if !differs(&live, wanted) {
            return Ok(None);
        }
        if let Some(program) = processes.programs().first() {
            return Ok(Some(format!(
                "{} is still running in {}, so this starts with its graphics settings",
                program.name(),
                self.bottle.name
            )));
        }
        self.stop().await?;
        Ok(None)
    }
}

impl Running {
    /// Waits for the program to end, keeping its log from filling the disk.
    pub async fn wait(&mut self) -> anyhow::Result<Outcome> {
        let status = loop {
            tokio::select! {
                status = self.child.wait() => break status?,
                () = tokio::time::sleep(Duration::from_secs(10)) => {
                    // The program appends, so it carries on at the new end.
                    if std::fs::metadata(&self.log).is_ok_and(|m| m.len() > MAX_LOG) {
                        let _ = std::fs::write(&self.log, "# earlier output dropped: the log had grown too large\n");
                    }
                }
            }
        };
        use std::os::unix::process::ExitStatusExt as _;
        Ok(Outcome {
            status: status
                .code()
                .unwrap_or_else(|| 128 + status.signal().unwrap_or(0)),
            duration: self.started.elapsed(),
            log: self.log.clone(),
        })
    }

    pub fn pid(&self) -> Option<u32> {
        self.child.id()
    }
}

fn prune_logs(dir: &Path) {
    let mut logs: Vec<_> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.path().extension().is_some_and(|x| x == "log"))
        .filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path())))
        .collect();
    logs.sort();
    for (_, old) in logs.iter().rev().skip(KEEP_LOGS) {
        let _ = std::fs::remove_file(old);
    }
}

/// Hides sign-in codes and account names that stores put on command lines.
pub fn redact(command: &[String]) -> Vec<String> {
    const SECRET: [&str; 7] = [
        "-auth_password=",
        "-epicusername=",
        "-epicuserid=",
        "-epicovt=",
        "-ticket=",
        "-token=",
        "-password=",
    ];
    // Steam takes an account name and a password after `-login`.
    let login = command
        .iter()
        .position(|a| a.eq_ignore_ascii_case("-login"))
        .map_or(command.len(), |i| i + 1);
    command
        .iter()
        .enumerate()
        .map(|(i, a)| {
            let lower = a.to_lowercase();
            match SECRET.iter().find(|p| lower.starts_with(**p)) {
                Some(p) => format!("{}[hidden]", &a[..p.len()]),
                None if i >= login && (i < login + 2 || !a.starts_with('-')) => "[hidden]".into(),
                None => a.clone(),
            }
        })
        .collect()
}

#[allow(unsafe_code)]
fn send_signal(pid: i32, signal: i32) {
    if pid > 1 {
        // SAFETY: kill has no memory effects; a stale pid only returns an error.
        unsafe { libc::kill(pid, signal) };
    }
}

/// A process belonging to a bottle.
#[derive(Clone, Debug)]
pub struct Process {
    pub pid: i32,
    /// The command line, then every variable with a zero in front.
    text: String,
}

/// The processes of one bottle at one moment.
#[derive(Clone, Debug, Default)]
pub struct Processes {
    pub list: Vec<Process>,
}

/// Wine's own background programs.
const PLUMBING: [&str; 14] = [
    "wineserver",
    "wineboot.exe",
    "services.exe",
    "winedevice.exe",
    "plugplay.exe",
    "svchost.exe",
    "rpcss.exe",
    "explorer.exe",
    "conhost.exe",
    "start.exe",
    "tabtip.exe",
    "winemenubuilder.exe",
    "wineloader",
    "mscorsvw.exe",
];

impl Process {
    fn command(&self) -> &str {
        self.text.split('\0').next().unwrap_or_default().trim_end()
    }

    fn variable(&self, name: &str) -> Option<&str> {
        self.text
            .split('\0')
            .skip(1)
            .find_map(|v| v.strip_prefix(name)?.strip_prefix('='))
    }

    /// The program's file name, lowercase.
    pub fn name(&self) -> String {
        let line = self.command().to_lowercase();
        // `C:\Games\My Game\play.exe -x` or `/…/bin/wine /…/play.exe`: the
        // first word ending in .exe, else the first word's file name.
        let end = line.find(".exe").map(|i| i + 4);
        let command = match end {
            Some(end) => &line[..end],
            None => line.split(' ').next().unwrap_or_default(),
        };
        command
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or_default()
            .to_owned()
    }

    /// Whether its command line starts in `folder` (lowercase).
    pub fn is_from(&self, folder: &str) -> bool {
        let line = self.command().to_lowercase();
        // Mac paths may follow Wine's own: `/…/bin/wine /…/play.exe`.
        let end = line.find(".exe").unwrap_or(line.len().min(1024));
        line.get(..end).is_some_and(|l| l.contains(folder))
    }

    fn is_plumbing(&self) -> bool {
        let name = self.name();
        PLUMBING.contains(&name.as_str()) || self.command().contains("/bin/wineserver")
    }
}

impl Processes {
    /// Finds a bottle's processes by the `WINEPREFIX` they were started with.
    pub fn scan(prefix: &Path) -> Self {
        let prefix = prefix.to_string_lossy();
        let me = std::process::id() as i32;
        let list = snapshot()
            .into_iter()
            .filter(|p| p.pid != me && p.variable("WINEPREFIX") == Some(&*prefix))
            .collect();
        Self { list }
    }

    pub fn is_running(&self) -> bool {
        !self.list.is_empty()
    }

    /// What a person started, without Wine's background programs.
    pub fn programs(&self) -> Vec<&Process> {
        self.list.iter().filter(|p| !p.is_plumbing()).collect()
    }

    pub fn has_program(&self, name: &str) -> bool {
        let name = name.to_lowercase();
        self.list.iter().any(|p| p.name() == name)
    }

    /// Whether the running bottle was started with other settings.
    pub fn differs_from(&self, wanted: &Env) -> bool {
        self.server_environment()
            .is_some_and(|live| differs(&live, wanted))
    }

    /// The settings the bottle's server runs with, when there is one.
    fn server_environment(&self) -> Option<Env> {
        let server = self
            .list
            .iter()
            .find(|p| p.command().contains("wineserver"))?;
        let mut env = Env::new();
        for key in [
            "WINEMSYNC",
            "WINEESYNC",
            "WINEDLLPATH_PREPEND",
            "CX_D3DMETALPATH",
            "WINEDLLOVERRIDES",
        ] {
            if let Some(value) = server.variable(key) {
                env.insert(key.to_owned(), value.to_owned());
            }
        }
        // Arak always sets these: without them the text was not readable.
        env.contains_key("WINEMSYNC").then_some(env)
    }
}

/// Whether two environments give programs other graphics or sync settings.
fn differs(live: &Env, wanted: &Env) -> bool {
    // Games get their environment from Steam, so a running one has to match.
    let no_overlay = |env: &Env| {
        env.get("WINEDLLOVERRIDES")
            .is_some_and(|v| v.contains(NO_STEAM_OVERLAY))
    };
    Sync::of(live) != Sync::of(wanted)
        || no_overlay(live) != no_overlay(wanted)
        || ["WINEDLLPATH_PREPEND", "CX_D3DMETALPATH"]
            .iter()
            .any(|k| live.get(*k) != wanted.get(*k))
}

/// The arguments and environment in what macOS keeps for a process: a count,
/// the program's path, then strings with a zero after each.
///
/// Wine drops its own name from the arguments and moves the rest up, which
/// leaves a gap in front of the environment. `ps` takes that for the end, so
/// it shows no environment for anything Wine starts.
#[cfg(any(target_os = "macos", test))]
fn process_strings(raw: &[u8]) -> Option<String> {
    let mut strings = raw
        .get(4..)?
        .split(|b| *b == 0)
        .filter(|s| !s.is_empty())
        .map(String::from_utf8_lossy)
        .skip(1)
        .peekable();
    let is_variable = |s: &str| {
        s.split_once('=').is_some_and(|(name, _)| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
        })
    };
    let mut text = strings.next()?.into_owned();
    while let Some(argument) = strings.next_if(|s| !is_variable(s)) {
        text.push(' ');
        text.push_str(&argument);
    }
    text.push(' ');
    for variable in strings {
        text.push('\0');
        text.push_str(&variable);
    }
    Some(text)
}

/// Every process of this user with its command line and environment as one
/// string.
#[cfg(target_os = "macos")]
#[allow(unsafe_code)]
fn snapshot() -> Vec<Process> {
    let mut pids = vec![0_i32; 16 << 10];
    let size = i32::try_from(std::mem::size_of_val(pids.as_slice())).unwrap_or(i32::MAX);
    // SAFETY: the size is that of the buffer, in bytes.
    let count = unsafe { libc::proc_listallpids(pids.as_mut_ptr().cast(), size) };
    pids.truncate(usize::try_from(count).unwrap_or(0));
    // The most a command line and environment may take together.
    let mut raw = vec![0_u8; 1 << 20];
    pids.into_iter()
        .filter(|pid| *pid > 0)
        .filter_map(|pid| {
            let mut name = [libc::CTL_KERN, libc::KERN_PROCARGS2, pid];
            let mut len = raw.len();
            // SAFETY: `name` has three entries and `len` is the size of `raw`,
            // which the system updates to what it wrote. It refuses processes
            // of other users.
            let result = unsafe {
                libc::sysctl(
                    name.as_mut_ptr(),
                    3,
                    raw.as_mut_ptr().cast(),
                    &raw mut len,
                    std::ptr::null_mut(),
                    0,
                )
            };
            let text = process_strings(raw.get(..len).filter(|_| result == 0)?)?;
            Some(Process { pid, text })
        })
        .collect()
}

#[cfg(not(target_os = "macos"))]
fn snapshot() -> Vec<Process> {
    let read = |pid: i32, file: &str| {
        let bytes = std::fs::read(format!("/proc/{pid}/{file}")).ok()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    };
    std::fs::read_dir("/proc")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let pid: i32 = e.file_name().to_str()?.parse().ok()?;
            let command = read(pid, "cmdline")?
                .trim_end_matches('\0')
                .replace('\0', " ");
            let env = read(pid, "environ")?;
            Some(Process {
                pid,
                text: format!("{command} \0{env}"),
            })
        })
        .collect()
}

/// A registry value to write.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegValue {
    pub key: String,
    pub name: String,
    pub data: RegData,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RegData {
    String(String),
    Dword(u32),
    Delete,
}

impl RegValue {
    pub fn string(key: &str, name: &str, data: &str) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
            data: RegData::String(data.into()),
        }
    }
    pub fn dword(key: &str, name: &str, data: u32) -> Self {
        Self {
            key: key.into(),
            name: name.into(),
            data: RegData::Dword(data),
        }
    }

    /// From a recipe's step, where everything is text.
    pub fn parse(key: &str, name: &str, kind: &str, data: &str) -> anyhow::Result<Self> {
        let data = match kind {
            "REG_SZ" => RegData::String(data.into()),
            "REG_DWORD" => RegData::Dword(match data.strip_prefix("0x") {
                Some(hex) => u32::from_str_radix(hex, 16)?,
                None => data.parse()?,
            }),
            other => bail!("registry type {other} is not supported"),
        };
        Ok(Self {
            key: key.into(),
            name: name.into(),
            data,
        })
    }
}

/// The values as a `.reg` file. One `regedit` run writes them all, where
/// `reg add` would start Wine once per value.
pub fn reg_file(values: &[RegValue]) -> anyhow::Result<Vec<u8>> {
    let quote = |s: &str| -> anyhow::Result<String> {
        ensure!(
            !s.chars().any(char::is_control),
            "control characters in {s:?}"
        );
        Ok(format!(
            "\"{}\"",
            s.replace('\\', "\\\\").replace('"', "\\\"")
        ))
    };
    let mut text = String::from("Windows Registry Editor Version 5.00\r\n");
    let mut last = None;
    for v in values {
        if last != Some(&v.key) {
            let (hive, rest) = v.key.split_once('\\').context("bad registry key")?;
            let hive = match hive {
                "HKCU" | "HKEY_CURRENT_USER" => "HKEY_CURRENT_USER",
                "HKLM" | "HKEY_LOCAL_MACHINE" => "HKEY_LOCAL_MACHINE",
                "HKCR" | "HKEY_CLASSES_ROOT" => "HKEY_CLASSES_ROOT",
                other => bail!("unknown registry hive {other}"),
            };
            ensure!(!rest.contains([']', '\r', '\n']), "bad registry key");
            text.push_str(&format!("\r\n[{hive}\\{rest}]\r\n"));
            last = Some(&v.key);
        }
        let data = match &v.data {
            RegData::String(s) => quote(s)?,
            RegData::Dword(d) => format!("dword:{d:08x}"),
            RegData::Delete => "-".into(),
        };
        let name = if v.name.is_empty() {
            "@".to_owned()
        } else {
            quote(&v.name)?
        };
        text.push_str(&format!("{name}={data}\r\n"));
    }
    let mut out = vec![0xff, 0xfe];
    out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    Ok(out)
}

impl Runner {
    pub async fn write_registry(&self, values: &[RegValue], task: &Task) -> anyhow::Result<()> {
        if values.is_empty() {
            return Ok(());
        }
        let file = self.bottle.drive_c().join("arak/values.reg");
        crate::paths::write_atomic(&file, &reg_file(values)?, false)?;
        self.tool(&["regedit", "/S", r"C:\arak\values.reg"], task)
            .await?;
        let _ = std::fs::remove_file(file);
        Ok(())
    }

    /// The registry side of the bottle's settings and the engine's needs.
    fn wanted_registry(&self, renderer: Renderer) -> Vec<RegValue> {
        const DIRECT3D: &str = r"HKCU\Software\Wine\Direct3D";
        const MAC: &str = r"HKCU\Software\Wine\Mac Driver";
        let c = &self.bottle.config;
        let yes = |on: bool| if on { "y" } else { "n" };
        let mut values = vec![
            // An AMD card, as every graphics layer here reports: games that
            // ask Wine and Direct3D separately must hear one answer.
            RegValue::dword(DIRECT3D, "VideoPciVendorID", 0x1002),
            RegValue::dword(DIRECT3D, "VideoPciDeviceID", 0x73bf),
            // The first start under Rosetta translates every service.
            RegValue::string(
                r"HKLM\System\CurrentControlSet\Control",
                "ServicesPipeTimeout",
                "60000",
            ),
            RegValue::string(MAC, "RetinaMode", yes(c.retina)),
            RegValue::string(MAC, "LeftCommandIsCtrl", yes(c.command_is_control)),
            RegValue::string(MAC, "RightCommandIsCtrl", yes(c.command_is_control)),
            RegValue::string(MAC, "LeftOptionIsAlt", "y"),
            RegValue::string(MAC, "RightOptionIsAlt", "y"),
            RegValue::dword(
                r"HKCU\Control Panel\Desktop",
                "LogPixels",
                if c.retina { 192 } else { 96 },
            ),
        ];
        let wanted = self.engine.manifest.defaults_for(renderer.id());
        let key = |program: &str| format!(r"HKCU\Software\Wine\AppDefaults\{program}");
        // Values another renderer set for the same program go first.
        for group in self.engine.manifest.renderer_app_defaults.values() {
            for (program, names) in group {
                for name in names.keys() {
                    if wanted.get(program).is_none_or(|w| !w.contains_key(name)) {
                        values.push(RegValue {
                            key: key(program),
                            name: name.clone(),
                            data: RegData::Delete,
                        });
                    }
                }
            }
        }
        for (program, names) in &wanted {
            for (name, data) in names {
                values.push(RegValue::string(&key(program), name, data));
            }
        }
        for entry in &c.dll_overrides {
            // Also in the registry, so programs started by Windows services,
            // which do not see our environment, get them too.
            if let Some((names, order)) = entry.split_once('=') {
                for name in names.split(',').map(str::trim).filter(|n| !n.is_empty()) {
                    values.push(RegValue::string(
                        r"HKCU\Software\Wine\DllOverrides",
                        name.trim_end_matches(".dll"),
                        order.trim(),
                    ));
                }
            }
        }
        values
    }

    /// Brings the registry in line with the settings; quick when it already is.
    pub async fn sync_registry(&mut self, renderer: Renderer, task: &Task) -> anyhow::Result<()> {
        let values = self.wanted_registry(renderer);
        let marker = format!(
            "{}:{:08x}",
            self.engine.id(),
            crc32fast::hash(&reg_file(&values)?)
        );
        if self.bottle.config.registry_synced == marker {
            return Ok(());
        }
        self.write_registry(&values, task).await?;
        self.bottle.config.registry_synced = marker;
        self.bottle.save()
    }

    /// Creates the prefix, or brings it to this engine's version.
    pub async fn initialise(&mut self, task: &Task) -> anyhow::Result<()> {
        std::fs::create_dir_all(self.bottle.prefix())?;
        self.bottle.config.ready = false;
        self.bottle.config.engine = self.engine.id().to_owned();
        self.bottle.config.registry_synced.clear();
        self.bottle.save()?;
        task.set_phase(format!("Setting up {}", self.bottle.name));
        task.set_total(0);

        let aside = self.set_mscoree_aside()?;
        let mut result = self.boot("-u", task).await;
        let probe = self.bottle.drive_c().join("windows/syswow64/kernel32.dll");
        if result.is_ok() && !probe.exists() {
            result = self.boot("-fu", task).await;
        }
        for (file, kept) in aside {
            let _ = std::fs::remove_file(&file);
            std::fs::rename(kept, file)?;
        }
        result?;
        if !probe.exists() {
            self.seed_32bit()?;
        }
        ensure!(
            self.bottle
                .drive_c()
                .join("windows/system32/kernel32.dll")
                .exists(),
            "Wine did not create its Windows folder"
        );
        self.sync_registry(
            Renderer::fallback(&self.engine, system::macos_version().0),
            task,
        )
        .await?;
        // Boots used plain settings; games want the renderer's.
        self.stop().await?;
        self.bottle.config.ready = true;
        self.bottle.save()
    }

    async fn boot(&self, flag: &str, task: &Task) -> anyhow::Result<()> {
        self.tool(&["wineboot", flag], task).await.map(drop)
    }

    /// Microsoft's .NET replaces Wine's `mscoree.dll`, and it cannot run while
    /// a prefix is being updated. Moves it away: `(original, kept)`.
    fn set_mscoree_aside(&self) -> anyhow::Result<Vec<(PathBuf, PathBuf)>> {
        let windows = self.bottle.drive_c().join("windows");
        let wine = self.engine.root.join("engine/lib/wine");
        let size = |p: &Path| std::fs::metadata(p).ok().map(|m| m.len());
        let mut moved = Vec::new();
        for (theirs, ours) in [
            ("system32", self.engine.windows_dir()),
            ("syswow64", "i386-windows"),
        ] {
            let file = windows.join(theirs).join("mscoree.dll");
            let (Some(a), Some(b)) = (size(&file), size(&wine.join(ours).join("mscoree.dll")))
            else {
                continue;
            };
            if a != b {
                let kept = file.with_extension("dll.arak");
                std::fs::rename(&file, &kept)?;
                moved.push((file, kept));
            }
        }
        Ok(moved)
    }

    /// Copies the 32-bit system DLLs in by hand when Wine's own setup did not.
    fn seed_32bit(&self) -> anyhow::Result<()> {
        let from = self.engine.root.join("engine/lib/wine/i386-windows");
        let to = self.bottle.drive_c().join("windows/syswow64");
        std::fs::create_dir_all(&to)?;
        for entry in std::fs::read_dir(from)?.flatten() {
            let name = entry.file_name();
            if !to.join(&name).exists() {
                std::fs::copy(entry.path(), to.join(name))?;
            }
        }
        Ok(())
    }

    /// Changes the Windows version programs see, such as `win10`.
    pub async fn set_windows_version(&self, version: &str, task: &Task) -> anyhow::Result<()> {
        self.tool(&["winecfg", "-v", version], task).await.map(drop)
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt as _;

    /// A bottle on an engine whose `wine` is the given shell script.
    pub fn scripted(dir: &Path, script: &str) -> Runner {
        let paths = Paths::new(dir);
        let root = paths.engines().join("fake");
        let engine = crate::engine::tests::fake(&root, &["dxmt"]);
        for file in engine.missing_files() {
            let file = root.join(file);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, "").unwrap();
        }
        for (file, text) in [(engine.wine(), script), (engine.wineserver(), "exit 0")] {
            std::fs::write(&file, format!("#!/bin/sh\n{text}\n")).unwrap();
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let bottle = Bottle::new(&paths, "Main", "fake").unwrap();
        std::fs::create_dir_all(bottle.drive_c()).unwrap();
        Runner::new(&paths, engine, bottle)
    }

    #[tokio::test]
    async fn runs_and_logs() {
        let dir = tempfile::tempdir().unwrap();
        let runner = scripted(dir.path(), "echo \"$1 $WINEMSYNC\"; exit 3");
        let launch = Launch {
            command: vec!["x.exe".into(), "-AUTH_PASSWORD=secret".into()],
            renderer: Some(Renderer::Dxmt),
            label: "My/Game".into(),
            ..Launch::default()
        };
        let outcome = runner.run(&launch, &Task::detached()).await.unwrap();
        assert!(outcome.status == 3 && outcome.crashed_early());
        assert_eq!(outcome.log_tail(1), "x.exe 1");
        let log = std::fs::read_to_string(&outcome.log).unwrap();
        assert!(log.contains("renderer=dxmt") && log.contains("-AUTH_PASSWORD=[hidden]"));
        assert!(!log.contains("secret"));
    }

    #[test]
    fn process_strings_with_and_without_a_gap() {
        // As Wine leaves it: its own name gone, zeros where the end was.
        let moved = b"\x02\0\0\0/e/bin/wine\0\0\0C:\\Program Files (x86)\\Steam\\steam.exe\0-x\0\0\0\0\0\0HOME=/x\0WINEPREFIX=/h/my prefix\0";
        let process = Process {
            pid: 5,
            text: process_strings(moved).unwrap(),
        };
        assert_eq!(process.name(), "steam.exe");
        assert_eq!(process.variable("WINEPREFIX"), Some("/h/my prefix"));
        let plain = process_strings(b"\x01\0\0\0/e/wineserver\0/e/wineserver\0A=1\0").unwrap();
        assert_eq!(plain, "/e/wineserver \0A=1");
        assert!(process_strings(b"\0\0").is_none());
    }

    /// Starts itself: macOS hides the environment of its own programs.
    #[test]
    fn sees_running_processes() {
        const NAME: &str = "wine::tests::sees_running_processes";
        let prefix = Path::new("/arak test/prefix");
        if std::env::var_os("WINEPREFIX").is_some_and(|p| p == prefix) {
            std::thread::sleep(Duration::from_secs(20));
            return;
        }
        let mut child = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", NAME])
            .env("WINEPREFIX", prefix)
            .stdout(Stdio::null())
            .spawn()
            .unwrap();
        let found = (0..100).find_map(|_| {
            std::thread::sleep(Duration::from_millis(20));
            Processes::scan(prefix).list.into_iter().next()
        });
        child.kill().unwrap();
        child.wait().unwrap();
        let found = found.expect("the child is not in the list");
        assert_eq!(found.pid, i32::try_from(child.id()).unwrap());
        assert!(found.command().ends_with(&format!(" --exact {NAME}")));
    }

    #[test]
    fn redacts_steam_logins() {
        let line = |a: &[&str]| redact(&a.iter().map(|a| (*a).to_owned()).collect::<Vec<_>>());
        assert_eq!(
            line(&["steam.exe", "-silent", "-login", "me", "pass", "-tcp"]),
            [
                "steam.exe",
                "-silent",
                "-login",
                "[hidden]",
                "[hidden]",
                "-tcp"
            ]
        );
        // A password may start with anything.
        assert_eq!(line(&["a.exe", "-login", "me", "-p"])[3], "[hidden]");
        assert_eq!(line(&["game.exe", "map", "-x"]), ["game.exe", "map", "-x"]);
    }

    #[tokio::test]
    async fn ends_a_program_that_waits_for_a_dead_thread() {
        // From a real hang, with other output in front of the first line.
        let crash = "[2026-12-24 02:47:30] Ad0024:err:virtual:virtual_setup_exception nested exception on signal stack addr 0x208693db9 stack 0x7ffcdd00";
        let waits = |thread| {
            format!(
                "0120:err:sync:RtlpWaitForCriticalSection section 7BFA42E0 loader_section wait timed out in thread 0120, blocked by {thread}, retrying (60 sec)"
            )
        };
        let slow = waits("0098");
        assert!(!waits_for_the_dead(crash));
        assert!(!waits_for_the_dead(&waits("0024")));
        assert!(!waits_for_the_dead(&format!("{crash}\n{slow}")));

        let dir = tempfile::tempdir().unwrap();
        let script = format!("echo '{crash}'; echo '{}'; exec sleep 60", waits("0024"));
        let launch = Launch {
            command: vec!["x.exe".into()],
            label: "x".into(),
            ..Launch::default()
        };
        let mut running = scripted(dir.path(), &script).spawn(&launch).await.unwrap();
        let outcome = loop {
            running.end_if_stuck();
            tokio::select! {
                outcome = running.wait() => break outcome.unwrap(),
                () = tokio::time::sleep(Duration::from_millis(50)) => {}
            }
            assert!(running.started.elapsed() < Duration::from_secs(20));
        };
        assert!(outcome.log_contains(DEAD_THREAD));
    }

    #[tokio::test]
    async fn cancelling_stops_the_bottle() {
        let dir = tempfile::tempdir().unwrap();
        let runner = scripted(dir.path(), "exec sleep 60");
        let task = Task::detached();
        let launch = Launch {
            command: vec!["x.exe".into()],
            label: "x".into(),
            ..Launch::default()
        };
        let (result, ()) = tokio::join!(runner.run(&launch, &task), async {
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(Processes::scan(&runner.bottle.prefix()).is_running());
            task.cancel();
        });
        assert!(result.is_err());
        assert!(!Processes::scan(&runner.bottle.prefix()).is_running());
    }

    #[tokio::test]
    async fn initialises_with_one_registry_write() {
        let dir = tempfile::tempdir().unwrap();
        let log = dir.path().join("calls");
        let mut runner = scripted(
            dir.path(),
            &format!(
                r#"echo "$@" >> '{}'
if [ "$1" = wineboot ]; then
  mkdir -p "$WINEPREFIX/drive_c/windows/system32" "$WINEPREFIX/drive_c/windows/syswow64"
  touch "$WINEPREFIX/drive_c/windows/system32/kernel32.dll" "$WINEPREFIX/drive_c/windows/syswow64/kernel32.dll"
fi"#,
                log.display()
            ),
        );
        runner.initialise(&Task::detached()).await.unwrap();
        assert!(runner.bottle.config.ready);
        runner
            .sync_registry(Renderer::Dxmt, &Task::detached())
            .await
            .unwrap();
        let calls = std::fs::read_to_string(log).unwrap();
        assert_eq!(calls.lines().count(), 2, "{calls}");
        assert!(calls.contains("wineboot -u") && calls.contains("regedit /S"));
    }

    #[test]
    fn process_text() {
        let ps = |command: &str, env: &str| Process {
            pid: 5,
            text: format!("{command} \0{}", env.replace(';', "\0")),
        };
        let all = Processes {
            list: vec![
                ps(
                    "/e/bin/wineserver",
                    "A=x.exe;WINEMSYNC=0;WINEESYNC=1;WINEDLLPATH_PREPEND=/a b/c:/d;WINEPREFIX=/h/prefix",
                ),
                ps(r"C:\windows\system32\services.exe", "WINEPREFIX=/h/prefix"),
                ps(r"C:\Games\My Game\Play.exe -x", "WINEPREFIX=/h/prefix;Z=1"),
            ],
        };
        let env = all.server_environment().unwrap();
        assert_eq!(env["WINEDLLPATH_PREPEND"], "/a b/c:/d");
        assert_eq!(Sync::of(&env), Sync::Esync);
        assert_eq!(all.programs().len(), 1);
        assert!(all.has_program("play.exe") && all.has_program("wineserver"));
        assert!(all.list[2].is_from(r"c:\games\my game"));
    }

    #[test]
    fn reg_files() {
        let bytes = reg_file(&[
            RegValue::string(r"HKCU\Software\A", "p\"q", r"C:\x"),
            RegValue::dword(r"HKCU\Software\A", "n", 0x73bf),
            RegValue {
                key: r"HKLM\B".into(),
                name: String::new(),
                data: RegData::Delete,
            },
        ])
        .unwrap();
        assert_eq!(&bytes[..2], [0xff, 0xfe]);
        let units: Vec<u16> = bytes[2..]
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], c[1]]))
            .collect();
        assert_eq!(
            String::from_utf16(&units).unwrap(),
            "Windows Registry Editor Version 5.00\r\n\r\n[HKEY_CURRENT_USER\\Software\\A]\r\n\"p\\\"q\"=\"C:\\\\x\"\r\n\"n\"=dword:000073bf\r\n\r\n[HKEY_LOCAL_MACHINE\\B]\r\n@=-\r\n"
        );
        assert!(reg_file(&[RegValue::string("BAD\\x", "a", "b")]).is_err());
        assert!(RegValue::parse("HKCU\\a", "b", "REG_DWORD", "0x10").is_ok());
        assert!(RegValue::parse("HKCU\\a", "b", "REG_BINARY", "00").is_err());
    }
}
