//! The GameCube controller adapter's polling rate (Wii U / Mayflash, USB 057E:0337), for the
//! Controls page. The adapter asks to be polled every 8 ms (125 Hz); overclocking it to 1 ms
//! (1000 Hz) gets each controller's state to the game sooner.
//!
//! - Linux: the gcadapter-oc kernel module does this well, so Podrace only reports the rate the
//!   kernel polls the adapter at, and whether the module is loaded.
//! - Windows: SweetLow's signed hidusbf filter driver (assets/hidusbf, compiled in). Podrace sets
//!   it up the way hidusbf's own Setup.exe does: the `hidusbf` kernel service, `hidusbf` in the
//!   adapter's LowerFilters, and a `bInterval` DWORD (milliseconds) in the adapter's driver key,
//!   which hidusbf reads when the adapter starts. Changing it needs administrator rights, so
//!   Podrace runs itself elevated (`podrace --hidusbf ...`, see `helper_main`) to make the change.

/// The rates offered, in Hz. 125 Hz is the adapter's own rate: choosing it takes hidusbf off.
pub const RATES: [u32; 4] = [125, 250, 500, 1000];

pub const STOCK_HZ: u32 = 125;

pub const HIDUSBF_URL: &str = "https://github.com/LordOfMice/hidusbf";
pub const KMOD_URL: &str = "https://github.com/HannesMann/gcadapter-oc-kmod";

/// The hidusbf build Podrace bundles.
pub const BUNDLED_VERSION: &str = "1.2.0.12";

/// What the launcher knows about the adapter and how it's overclocked.
#[derive(Clone, Debug, PartialEq)]
#[allow(dead_code)] // Each system makes only its own.
pub enum Status {
    Linux(Linux),
    Windows(Windows),
    /// macOS: nothing to show.
    Unsupported,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Linux {
    /// Each adapter plugged in, with the rate the kernel polls its input endpoint at.
    pub adapters: Vec<LinuxAdapter>,
    /// The gcadapter_oc module is loaded.
    pub module: bool,
    /// Whether it's installed, when it isn't loaded.
    pub installed: Installed,
    /// Its `rate` parameter (an interval in milliseconds).
    pub module_interval: Option<u32>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Installed {
    #[default]
    No,
    /// For the running kernel.
    Yes,
    /// Only for other kernels: after a kernel update, until the restart.
    OtherKernel,
}

#[derive(Clone, Debug, PartialEq)]
pub struct LinuxAdapter {
    /// Where it's plugged in ("3-2").
    pub port: String,
    pub hz: Option<u32>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Windows {
    /// hidusbf.sys in System32\drivers.
    pub driver: Option<DriverFile>,
    pub service: Service,
    pub adapters: Vec<WindowsAdapter>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct DriverFile {
    pub version: String,
    pub description: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Service {
    #[default]
    Missing,
    Stopped,
    Running,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct WindowsAdapter {
    /// hidusbf is in its LowerFilters.
    pub filtered: bool,
    /// The bInterval hidusbf is set to give it, in milliseconds.
    pub interval: Option<u32>,
    /// Its driver's service ("WinUSB"); None before a driver is installed for it.
    pub driver: Option<String>,
    pub started: bool,
}

impl DriverFile {
    /// One of hidusbf's patching builds (which edit Windows' USB drivers to overclock Low Speed
    /// mice). Podrace leaves those alone. The old 1.2.0.0 files all have the same description,
    /// patching or not, so they count as not patching.
    pub fn patching(&self) -> bool {
        let d = self.description.to_ascii_lowercase();
        d.contains("khz version")
    }

    /// Older than the build Podrace bundles.
    pub fn older(&self) -> bool {
        version_key(&self.version) < version_key(BUNDLED_VERSION)
    }
}

fn version_key(v: &str) -> Vec<u32> {
    v.split('.')
        .map(|p| p.trim().parse().unwrap_or(0))
        .collect()
}

/// A polling interval in milliseconds as a rate in Hz.
pub fn hz(interval_ms: u32) -> u32 {
    1000 / interval_ms.max(1)
}

/// A rate in Hz as the interval hidusbf takes, in milliseconds.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn interval(hz: u32) -> u32 {
    (1000 / hz.max(1)).clamp(1, 255)
}

impl Windows {
    /// The rate hidusbf is set to give the adapters (the first one's), or the stock rate.
    pub fn configured_hz(&self) -> u32 {
        self.adapters
            .iter()
            .find(|a| a.filtered)
            .and_then(|a| a.interval)
            .map(hz)
            .unwrap_or(STOCK_HZ)
    }

    /// hidusbf is on an adapter but isn't installed, so that adapter can't start.
    pub fn broken(&self) -> bool {
        self.service == Service::Missing && self.adapters.iter().any(|a| a.filtered)
    }
}

/// Reads the adapter's state. Cheap enough to call every few seconds, off the UI thread.
pub fn status() -> Status {
    #[cfg(target_os = "linux")]
    {
        Status::Linux(linux::status())
    }
    #[cfg(windows)]
    {
        Status::Windows(win::status())
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    {
        Status::Unsupported
    }
}

/// What a change did.
#[derive(Clone, Debug, PartialEq, Eq)]
#[cfg_attr(not(windows), allow(dead_code))]
pub enum Applied {
    Done,
    /// Windows wants a restart before the adapter picks it up.
    NeedsRestart,
}

/// What to change, for the elevated helper.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Poll the adapter at this many Hz (STOCK_HZ takes hidusbf off it).
    Rate(u32),
    /// Replace an older hidusbf.sys with Podrace's.
    UpdateDriver,
    /// Install the adapter’s WinUSB function driver.
    InstallWinUsb,
}

impl Change {
    fn args(self) -> Vec<String> {
        match self {
            Change::Rate(hz) => vec!["rate".into(), hz.to_string()],
            Change::UpdateDriver => vec!["update".into()],
            Change::InstallWinUsb => vec![],
        }
    }

    fn parse(args: &[String]) -> Option<Self> {
        match args.first().map(String::as_str)? {
            "rate" => args.get(1)?.parse().ok().map(Change::Rate),
            "update" => Some(Change::UpdateDriver),
            _ => None,
        }
    }
}

/// Makes the change, asking Windows for administrator rights. Blocks until it's done.
pub fn apply(change: Change) -> Result<Applied, String> {
    #[cfg(windows)]
    {
        match change {
            Change::InstallWinUsb => win::install_winusb(),
            _ => win::apply_elevated(change),
        }
    }
    #[cfg(not(windows))]
    {
        let _ = change.args();
        Err("Only Podrace for Windows sets the adapter's rate.".into())
    }
}

/// Entry point for the optional driver setup at the end of an MSI install.
#[cfg(windows)]
pub fn installer_main() -> Option<i32> {
    let requested = std::env::args_os()
        .nth(1)
        .is_some_and(|arg| arg == "--install-adapter-driver");
    requested.then(|| match win::install_winusb() {
        Ok(Applied::Done) => 0,
        Ok(Applied::NeedsRestart) => {
            win::installer_message("Restart Windows to finish installing WinUSB.", false);
            0
        }
        Err(error) => {
            win::installer_message(
                &format!("{error} You can try again from Controls → GameCube adapter."),
                true,
            );
            1
        }
    })
}

/// `podrace --hidusbf <change...> <result file>`: the elevated half of `apply`. Returns the exit
/// code when the program was started for this, and None for a normal start.
pub fn helper_main() -> Option<i32> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("--hidusbf") {
        return None;
    }
    let (result_file, change) = match (args.last(), Change::parse(&args[1..])) {
        (Some(file), Some(change)) if args.len() >= 3 => (std::path::PathBuf::from(file), change),
        _ => return Some(2),
    };
    #[cfg(windows)]
    let result = win::apply_here(change);
    #[cfg(not(windows))]
    let result: Result<Applied, String> = {
        let _ = change;
        Err("hidusbf is Windows only.".into())
    };
    let (code, text) = match result {
        Ok(Applied::Done) => (0, "done".to_string()),
        Ok(Applied::NeedsRestart) => (1, "restart".to_string()),
        Err(e) => (3, e),
    };
    let _ = std::fs::write(&result_file, text);
    Some(code)
}

/// Reads a Windows file's FileVersion and FileDescription from its version resource, as UTF-16
/// `String` blocks: wLength, wValueLength, wType, the key, padding to 4 bytes, then the value.
#[cfg_attr(not(windows), allow(dead_code))]
pub fn version_info(image: &[u8]) -> Option<DriverFile> {
    let find = |key: &str| -> Option<String> {
        let mut needle: Vec<u8> = Vec::new();
        for unit in key.encode_utf16().chain(Some(0)) {
            needle.extend_from_slice(&unit.to_le_bytes());
        }
        let at = image
            .windows(needle.len())
            .enumerate()
            .find(|(i, w)| *w == needle.as_slice() && i % 2 == 0 && *i >= 6)
            .map(|(i, _)| i)?;
        let start = at - 6;
        let value_units = u16::from_le_bytes([image[start + 2], image[start + 3]]) as usize;
        let mut value = at + needle.len();
        value += (4 - (value - start) % 4) % 4;
        let bytes = image.get(value..value + value_units * 2)?;
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&c| u16::from_le_bytes(c))
            .take_while(|&u| u != 0)
            .collect();
        Some(String::from_utf16_lossy(&units).trim().to_string())
    };
    Some(DriverFile {
        version: find("FileVersion")?,
        description: find("FileDescription").unwrap_or_default(),
    })
}

/// The file to open the first adapter with.
#[cfg(target_os = "linux")]
pub fn linux_device(devices: &std::path::Path) -> Option<std::path::PathBuf> {
    let adapter = linux::adapters(devices).into_iter().next()?;
    let number = |name| std::fs::read_to_string(devices.join(&adapter.port).join(name)).ok()?.trim().parse::<u32>().ok();
    Some(format!("/dev/bus/usb/{:03}/{:03}", number("busnum")?, number("devnum")?).into())
}

#[cfg(target_os = "linux")]
mod linux {
    use super::{Installed, Linux, LinuxAdapter};
    use std::path::Path;

    pub fn status() -> Linux {
        let module = Path::new("/sys/module/gcadapter_oc");
        Linux {
            adapters: adapters(Path::new("/sys/bus/usb/devices")),
            module: module.exists(),
            installed: installed(
                Path::new("/lib/modules"),
                std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default().trim(),
            ),
            module_interval: std::fs::read_to_string(module.join("parameters/rate"))
                .ok()
                .and_then(|r| r.trim().parse().ok()),
        }
    }

    /// Looks where DKMS and packages put modules built outside the kernel.
    pub fn installed(modules: &Path, running: &str) -> Installed {
        let has = |kernel: &Path| {
            ["updates/dkms", "updates", "extra"].iter().any(|dir| {
                std::fs::read_dir(kernel.join(dir)).is_ok_and(|files| {
                    files.flatten().any(|f| {
                        f.file_name().to_string_lossy().starts_with("gcadapter_oc.ko")
                    })
                })
            })
        };
        if !running.is_empty() && has(&modules.join(running)) {
            return Installed::Yes;
        }
        let other = std::fs::read_dir(modules)
            .is_ok_and(|kernels| kernels.flatten().any(|k| has(&k.path())));
        if other { Installed::OtherKernel } else { Installed::No }
    }

    pub fn adapters(devices: &Path) -> Vec<LinuxAdapter> {
        let read = |p: &Path| std::fs::read_to_string(p).map(|s| s.trim().to_string());
        let mut found = Vec::new();
        let Ok(entries) = std::fs::read_dir(devices) else {
            return found;
        };
        for entry in entries.flatten() {
            let dev = entry.path();
            if read(&dev.join("idVendor")).ok().as_deref() != Some("057e")
                || read(&dev.join("idProduct")).ok().as_deref() != Some("0337")
            {
                continue;
            }
            let port = entry.file_name().to_string_lossy().into_owned();
            // The controllers' input: interface 0's interrupt IN endpoint, 0x81. sysfs shows its
            // interval as "1ms" (or "8ms" stock).
            let hz = read(&dev.join(format!("{port}:1.0/ep_81/interval")))
                .ok()
                .and_then(|i| parse_interval(&i))
                .map(super::hz);
            found.push(LinuxAdapter { port, hz });
        }
        found.sort_by(|a, b| a.port.cmp(&b.port));
        found
    }

    /// "8ms" or "125us" as whole milliseconds (at least 1).
    pub fn parse_interval(text: &str) -> Option<u32> {
        if let Some(ms) = text.strip_suffix("ms") {
            ms.trim().parse().ok()
        } else if let Some(us) = text.strip_suffix("us") {
            us.trim().parse::<u32>().ok().map(|us| (us / 1000).max(1))
        } else {
            None
        }
    }
}

#[cfg(windows)]
mod win;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_driver_version() {
        let image = include_bytes!("../assets/hidusbf/hidusbf.sys");
        let info = version_info(image).expect("version resource");
        assert_eq!(info.version, BUNDLED_VERSION);
        assert!(
            info.description.contains("No Patching"),
            "{}",
            info.description
        );
        assert!(!info.patching());
        assert!(!info.older());
    }

    #[test]
    fn driver_builds() {
        let old = DriverFile {
            version: "1.2.0.0".into(),
            description: "USB Mouse Rate Adjuster Lower Filter".into(),
        };
        assert!(old.older() && !old.patching());
        let khz = DriverFile {
            version: "1.2.0.14".into(),
            description: "hidusbf Lower Filter (1KHz Version)".into(),
        };
        assert!(!khz.older() && khz.patching());
    }

    #[test]
    fn rates() {
        assert_eq!(RATES.map(interval), [8, 4, 2, 1]);
        assert_eq!(RATES.map(|r| hz(interval(r))), RATES);
        let mut w = Windows::default();
        assert_eq!(w.configured_hz(), STOCK_HZ);
        w.adapters.push(WindowsAdapter {
            filtered: true,
            interval: Some(1),
            ..Default::default()
        });
        assert_eq!(w.configured_hz(), 1000);
        assert!(w.broken());
        w.service = Service::Running;
        assert!(!w.broken());
    }

    #[test]
    fn helper_args() {
        for change in [Change::Rate(1000), Change::Rate(125), Change::UpdateDriver] {
            assert_eq!(Change::parse(&change.args()), Some(change));
        }
        assert_eq!(Change::parse(&["rate".into(), "x".into()]), None);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn a_module_built_only_for_another_kernel_needs_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let find = || linux::installed(dir.path(), "7.3.9-1");
        std::fs::create_dir_all(dir.path().join("7.3.9-1/updates/dkms")).unwrap();
        assert_eq!(find(), Installed::No);
        for (kernel, now) in [("7.4.0-2", Installed::OtherKernel), ("7.3.9-1", Installed::Yes)] {
            let at = dir.path().join(kernel).join("updates/dkms");
            std::fs::create_dir_all(&at).unwrap();
            std::fs::write(at.join("gcadapter_oc.ko.zst"), "").unwrap();
            assert_eq!(find(), now);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn linux_sysfs() {
        assert_eq!(linux::parse_interval("8ms"), Some(8));
        assert_eq!(linux::parse_interval("1ms"), Some(1));
        assert_eq!(linux::parse_interval("125us"), Some(1));
        let dir = tempfile::tempdir().unwrap();
        let dev = dir.path().join("3-2");
        std::fs::create_dir_all(dev.join("3-2:1.0/ep_81")).unwrap();
        std::fs::write(dev.join("idVendor"), "057e\n").unwrap();
        std::fs::write(dev.join("idProduct"), "0337\n").unwrap();
        std::fs::write(dev.join("3-2:1.0/ep_81/interval"), "8ms\n").unwrap();
        let other = dir.path().join("1-1");
        std::fs::create_dir_all(&other).unwrap();
        std::fs::write(other.join("idVendor"), "046d\n").unwrap();
        std::fs::write(dev.join("busnum"), "3\n").unwrap();
        std::fs::write(dev.join("devnum"), "16\n").unwrap();
        assert_eq!(super::linux_device(dir.path()), Some("/dev/bus/usb/003/016".into()));
        let found = linux::adapters(dir.path());
        assert_eq!(
            found,
            vec![LinuxAdapter {
                port: "3-2".into(),
                hz: Some(125)
            }]
        );
    }
}
