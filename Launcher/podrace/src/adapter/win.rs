// SPDX-License-Identifier: GPL-2.0-or-later
//! Setting up hidusbf on Windows, which gives the adapter its rate.

use super::{Applied, Change, Service, Windows, WindowsAdapter};
use sha2::{Digest, Sha256};
use std::os::windows::ffi::OsStrExt;
use std::ptr::{null, null_mut};
use windows_sys::Win32::Devices::DeviceAndDriverInstallation::*;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::Services::*;
use windows_sys::Win32::System::Threading::{
    GetExitCodeProcess, WaitForSingleObject, INFINITE,
};
use windows_sys::Win32::UI::Shell::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    MessageBoxW, MB_ICONERROR, MB_ICONINFORMATION,
};

const BUNDLED: &[u8] = include_bytes!("../../assets/hidusbf/hidusbf.sys");
/// hidusbf's service, which is also the filter's name in LowerFilters.
const SERVICE: &str = "hidusbf";

// The unmodified installer Slippi ships, built from project-slippi/libwdi (slippi-v3).
const WINUSB_INSTALLER_URL: &str =
    "https://raw.githubusercontent.com/project-slippi/slippi-launcher/06ed66f61080ec212c0a3a4a964f6c9197d6471c/assets/gc-driver-install.exe";
const WINUSB_INSTALLER_SHA256: &str =
    "5c316711449829a386793b17ecf680b359993fbed55e5eb8252ce4858d6f49ad";

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(Some(0)).collect()
}

fn last_error() -> String {
    std::io::Error::last_os_error().to_string()
}

fn driver_path() -> std::path::PathBuf {
    let root = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    std::path::Path::new(&root).join("System32\\drivers\\hidusbf.sys")
}

pub fn status() -> Windows {
    let driver = std::fs::read(driver_path())
        .ok()
        .and_then(|b| super::version_info(&b));
    let adapters = Devices::adapters()
        .map(|d| d.each().map(|(info, _)| d.describe(&info)).collect())
        .unwrap_or_default();
    Windows {
        driver,
        service: service_state(),
        adapters,
    }
}

fn service_state() -> Service {
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_CONNECT);
        if scm.is_null() {
            return Service::Missing;
        }
        let name = wide(SERVICE);
        let svc = OpenServiceW(scm, name.as_ptr(), SERVICE_QUERY_STATUS);
        let state = if svc.is_null() {
            Service::Missing
        } else {
            let mut status: SERVICE_STATUS = std::mem::zeroed();
            let running = QueryServiceStatus(svc, &mut status) != 0
                && status.dwCurrentState == SERVICE_RUNNING;
            CloseServiceHandle(svc);
            if running {
                Service::Running
            } else {
                Service::Stopped
            }
        };
        CloseServiceHandle(scm);
        state
    }
}

/// The adapters present, from SetupAPI.
struct Devices(HDEVINFO);

impl Drop for Devices {
    fn drop(&mut self) {
        unsafe {
            SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

impl Devices {
    fn adapters() -> Result<Self, String> {
        let usb = wide("USB");
        let set = unsafe {
            SetupDiGetClassDevsW(
                null(),
                usb.as_ptr(),
                null_mut(),
                DIGCF_ALLCLASSES | DIGCF_PRESENT,
            )
        };
        if set == INVALID_HANDLE_VALUE as HDEVINFO {
            return Err(format!("Couldn't list USB devices: {}", last_error()));
        }
        Ok(Devices(set))
    }

    /// Each adapter, with its device instance ID.
    fn each(&self) -> impl Iterator<Item = (SP_DEVINFO_DATA, String)> + '_ {
        (0u32..)
            .map_while(move |i| {
                let mut info = SP_DEVINFO_DATA {
                    cbSize: std::mem::size_of::<SP_DEVINFO_DATA>() as u32,
                    ..Default::default()
                };
                (unsafe { SetupDiEnumDeviceInfo(self.0, i, &mut info) } != 0).then_some(info)
            })
            .filter_map(move |info| {
                let mut buf = [0u16; 512];
                let ok = unsafe {
                    SetupDiGetDeviceInstanceIdW(
                        self.0,
                        &info,
                        buf.as_mut_ptr(),
                        buf.len() as u32,
                        null_mut(),
                    )
                };
                if ok == 0 {
                    return None;
                }
                let len = buf.iter().position(|&u| u == 0).unwrap_or(buf.len());
                let id = String::from_utf16_lossy(&buf[..len]);
                // The device itself (USB\VID_057E&PID_0337\...), not an interface of it.
                id.to_ascii_uppercase()
                    .starts_with("USB\\VID_057E&PID_0337\\")
                    .then_some((info, id))
            })
    }

    fn property(&self, info: &SP_DEVINFO_DATA, property: u32) -> Option<Vec<u16>> {
        let mut buf = vec![0u8; 1024];
        let mut kind = 0u32;
        let ok = unsafe {
            SetupDiGetDeviceRegistryPropertyW(
                self.0,
                info,
                property,
                &mut kind,
                buf.as_mut_ptr(),
                buf.len() as u32,
                null_mut(),
            )
        };
        if ok == 0 {
            return None;
        }
        Some(
            buf.chunks_exact(2)
                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                .collect(),
        )
    }

    fn lower_filters(&self, info: &SP_DEVINFO_DATA) -> Vec<String> {
        self.property(info, SPDRP_LOWERFILTERS)
            .map(|units| {
                units
                    .split(|&u| u == 0)
                    .take_while(|s| !s.is_empty())
                    .map(String::from_utf16_lossy)
                    .collect()
            })
            .unwrap_or_default()
    }

    fn set_lower_filters(
        &self,
        info: &SP_DEVINFO_DATA,
        filters: &[String],
    ) -> Result<(), String> {
        let mut info = *info;
        let ok = if filters.is_empty() {
            unsafe {
                SetupDiSetDeviceRegistryPropertyW(
                    self.0,
                    &mut info,
                    SPDRP_LOWERFILTERS,
                    null(),
                    0,
                )
            }
        } else {
            let mut units: Vec<u16> = Vec::new();
            for f in filters {
                units.extend(f.encode_utf16());
                units.push(0);
            }
            units.push(0);
            let bytes: Vec<u8> = units.iter().flat_map(|u| u.to_le_bytes()).collect();
            unsafe {
                SetupDiSetDeviceRegistryPropertyW(
                    self.0,
                    &mut info,
                    SPDRP_LOWERFILTERS,
                    bytes.as_ptr(),
                    bytes.len() as u32,
                )
            }
        };
        if ok == 0 {
            return Err(format!(
                "Couldn't set the adapter's filters: {}",
                last_error()
            ));
        }
        Ok(())
    }

    /// The adapter's driver key (Control\Class\{GUID}\NNNN), where hidusbf reads bInterval.
    fn driver_key(&self, info: &SP_DEVINFO_DATA, access: u32) -> Option<Key> {
        let key = unsafe {
            SetupDiOpenDevRegKey(self.0, info, DICS_FLAG_GLOBAL, 0, DIREG_DRV, access)
        };
        (key != INVALID_HANDLE_VALUE as HKEY && !key.is_null()).then_some(Key(key))
    }

    fn describe(&self, info: &SP_DEVINFO_DATA) -> WindowsAdapter {
        let filtered = self
            .lower_filters(info)
            .iter()
            .any(|f| f.eq_ignore_ascii_case(SERVICE));
        let interval = self
            .driver_key(info, KEY_QUERY_VALUE)
            .and_then(|k| k.dword("bInterval"));
        let driver = self.property(info, SPDRP_SERVICE).map(|units| {
            let len = units.iter().position(|&u| u == 0).unwrap_or(units.len());
            String::from_utf16_lossy(&units[..len])
        });
        let mut status = 0u32;
        let mut problem = 0u32;
        let started =
            unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, info.DevInst, 0) }
                == CR_SUCCESS
                && status & DN_STARTED != 0
                && status & DN_HAS_PROBLEM == 0;
        WindowsAdapter {
            filtered,
            interval,
            driver: driver.filter(|d| !d.is_empty()),
            started,
        }
    }

    /// Restarts the adapter so its drivers load again and hidusbf reads the new rate.
    fn restart(&self, info: &SP_DEVINFO_DATA) -> Result<bool, String> {
        let params = SP_PROPCHANGE_PARAMS {
            ClassInstallHeader: SP_CLASSINSTALL_HEADER {
                cbSize: std::mem::size_of::<SP_CLASSINSTALL_HEADER>() as u32,
                InstallFunction: DIF_PROPERTYCHANGE,
            },
            StateChange: DICS_PROPCHANGE,
            Scope: DICS_FLAG_GLOBAL,
            HwProfile: 0,
        };
        unsafe {
            if SetupDiSetClassInstallParamsW(
                self.0,
                info,
                &params.ClassInstallHeader,
                std::mem::size_of::<SP_PROPCHANGE_PARAMS>() as u32,
            ) == 0
                || SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, self.0, info) == 0
            {
                return Err(format!("Couldn't restart the adapter: {}", last_error()));
            }
            let mut install: SP_DEVINSTALL_PARAMS_W = std::mem::zeroed();
            install.cbSize = std::mem::size_of::<SP_DEVINSTALL_PARAMS_W>() as u32;
            let reboot = SetupDiGetDeviceInstallParamsW(self.0, info, &mut install) != 0
                && install.Flags & (DI_NEEDREBOOT | DI_NEEDRESTART) != 0;
            Ok(reboot)
        }
    }
}

struct Key(HKEY);

impl Drop for Key {
    fn drop(&mut self) {
        unsafe {
            RegCloseKey(self.0);
        }
    }
}

impl Key {
    fn dword(&self, name: &str) -> Option<u32> {
        let name = wide(name);
        let mut kind = 0u32;
        let mut value = 0u32;
        let mut size = 4u32;
        let err = unsafe {
            RegQueryValueExW(
                self.0,
                name.as_ptr(),
                null(),
                &mut kind,
                (&mut value as *mut u32).cast(),
                &mut size,
            )
        };
        (err == ERROR_SUCCESS && kind == REG_DWORD).then_some(value)
    }

    fn set_dword(&self, name: &str, value: u32) -> Result<(), String> {
        let name = wide(name);
        let err = unsafe {
            RegSetValueExW(
                self.0,
                name.as_ptr(),
                0,
                REG_DWORD,
                (&value as *const u32).cast(),
                4,
            )
        };
        if err != ERROR_SUCCESS {
            return Err(format!(
                "Couldn't set the adapter's rate: {}",
                std::io::Error::from_raw_os_error(err as i32)
            ));
        }
        Ok(())
    }

    fn delete(&self, name: &str) {
        let name = wide(name);
        unsafe {
            RegDeleteValueW(self.0, name.as_ptr());
        }
    }
}

/// Writes Podrace's hidusbf.sys to System32\drivers.
fn write_driver() -> Result<(), String> {
    std::fs::write(driver_path(), BUNDLED)
        .map_err(|e| format!("Couldn't copy hidusbf.sys into Windows: {e}"))
}

/// Installs hidusbf's service, as its INF does: a demand-start kernel driver.
fn ensure_service() -> Result<(), String> {
    if !driver_path().exists() {
        write_driver()?;
    }
    unsafe {
        let scm = OpenSCManagerW(null(), null(), SC_MANAGER_ALL_ACCESS);
        if scm.is_null() {
            return Err(format!("Couldn't open Windows' services: {}", last_error()));
        }
        let name = wide(SERVICE);
        let existing = OpenServiceW(scm, name.as_ptr(), SERVICE_QUERY_STATUS);
        let result = if !existing.is_null() {
            CloseServiceHandle(existing);
            Ok(())
        } else {
            let display = wide("USB Mouse Rate Adjuster Lower Filter by SweetLow");
            let binary = wide("System32\\drivers\\hidusbf.sys");
            let svc = CreateServiceW(
                scm,
                name.as_ptr(),
                display.as_ptr(),
                SERVICE_ALL_ACCESS,
                SERVICE_KERNEL_DRIVER,
                SERVICE_DEMAND_START,
                SERVICE_ERROR_NORMAL,
                binary.as_ptr(),
                null(),
                null_mut(),
                null(),
                null(),
                null(),
            );
            if svc.is_null() {
                Err(format!(
                    "Couldn't install hidusbf's service: {}",
                    last_error()
                ))
            } else {
                CloseServiceHandle(svc);
                Ok(())
            }
        };
        CloseServiceHandle(scm);
        result
    }
}

/// Makes the change in this (elevated) process.
pub fn apply_here(change: Change) -> Result<Applied, String> {
    let devices = Devices::adapters()?;
    let adapters: Vec<_> = devices.each().map(|(info, _)| info).collect();
    match change {
        Change::InstallWinUsb => unreachable!("WinUSB uses its own installer"),
        Change::UpdateDriver => {
            write_driver()?;
            ensure_service()?;
            // The new file loads when every device it filters has restarted.
            let mut restart = false;
            for info in adapters.iter().filter(|i| devices.describe(i).filtered) {
                restart |= devices.restart(info)?;
            }
            Ok(if restart {
                Applied::NeedsRestart
            } else {
                Applied::Done
            })
        }
        Change::Rate(hz) => {
            if adapters.is_empty() {
                return Err("Plug the adapter in first.".into());
            }
            let on = hz != super::STOCK_HZ;
            if on {
                ensure_service()?;
            }
            let mut restart = false;
            for info in &adapters {
                let key = devices
                    .driver_key(info, KEY_QUERY_VALUE | KEY_SET_VALUE)
                    .ok_or("The adapter has no driver yet. Install WinUSB from Controls, then try again.")?;
                let mut filters = devices.lower_filters(info);
                filters.retain(|f| !f.eq_ignore_ascii_case(SERVICE));
                if on {
                    key.set_dword("bInterval", super::interval(hz))?;
                    filters.push(SERVICE.to_string());
                } else {
                    key.delete("bInterval");
                }
                devices.set_lower_filters(info, &filters)?;
                restart |= devices.restart(info)?;
            }
            Ok(if restart {
                Applied::NeedsRestart
            } else {
                Applied::Done
            })
        }
    }
}

/// Runs `podrace --hidusbf ...` as administrator (Windows asks) and waits for it.
pub fn apply_elevated(change: Change) -> Result<Applied, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let result =
        std::env::temp_dir().join(format!("podrace-hidusbf-{}.txt", std::process::id()));
    let _ = std::fs::remove_file(&result);
    let mut args = vec!["--hidusbf".to_string()];
    args.extend(change.args());
    args.push(result.display().to_string());
    let params = args
        .iter()
        .map(|a| format!("\"{a}\""))
        .collect::<Vec<_>>()
        .join(" ");
    let code = run_installer(&exe, None, "runas", &params, 0);
    let text = std::fs::read_to_string(&result).unwrap_or_default();
    let _ = std::fs::remove_file(&result);
    match code? {
        0 => Ok(Applied::Done),
        1 => Ok(Applied::NeedsRestart),
        _ if !text.trim().is_empty() => Err(text.trim().to_string()),
        code => Err(format!("The change didn't go through (code {code}).")),
    }
}

pub fn install_winusb() -> Result<Applied, String> {
    let bytes = ureq::get(WINUSB_INSTALLER_URL)
        .config()
        .timeout_global(Some(std::time::Duration::from_secs(60)))
        .build()
        .call()
        .and_then(|mut response| {
            response
                .body_mut()
                .with_config()
                .limit(8 * 1024 * 1024)
                .read_to_vec()
        })
        .map_err(|e| format!("Couldn't download Slippi's WinUSB installer: {e}"))?;
    if format!("{:x}", Sha256::digest(&bytes)) != WINUSB_INSTALLER_SHA256 {
        return Err("Slippi's WinUSB installer failed its SHA-256 check.".into());
    }
    let dir = tempfile::tempdir().map_err(|e| format!("Couldn't prepare WinUSB setup: {e}"))?;
    let exe = dir.path().join("gc-driver-install.exe");
    std::fs::write(&exe, bytes).map_err(|e| format!("Couldn't save WinUSB setup: {e}"))?;
    match run_installer(&exe, Some(dir.path()), "open", "", 1)? {
        0 => Ok(Applied::Done),
        3010 => Ok(Applied::NeedsRestart),
        code => Err(format!(
            "WinUSB setup failed (code {}). Check that the adapter is in Wii U mode and approve Windows' permission prompt.",
            code as i32
        )),
    }
}

pub fn installer_message(message: &str, error: bool) {
    unsafe {
        MessageBoxW(
            null_mut(),
            wide(message).as_ptr(),
            wide("GameCube adapter driver").as_ptr(),
            if error {
                MB_ICONERROR
            } else {
                MB_ICONINFORMATION
            },
        );
    }
}

fn run_installer(
    exe: &std::path::Path,
    dir: Option<&std::path::Path>,
    verb: &str,
    params: &str,
    show: i32,
) -> Result<u32, String> {
    let path = |p: &std::path::Path| {
        p.as_os_str()
            .encode_wide()
            .chain(Some(0))
            .collect::<Vec<_>>()
    };
    let file = path(exe);
    let directory = dir.map(path);
    let verb = wide(verb);
    let params = wide(params);
    unsafe {
        let mut info: SHELLEXECUTEINFOW = std::mem::zeroed();
        info.cbSize = std::mem::size_of::<SHELLEXECUTEINFOW>() as u32;
        info.fMask = SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC;
        info.lpVerb = verb.as_ptr();
        info.lpFile = file.as_ptr();
        info.lpDirectory = directory.as_ref().map_or(null(), |d| d.as_ptr());
        info.lpParameters = params.as_ptr();
        info.nShow = show;
        if ShellExecuteExW(&mut info) == 0 {
            return Err(if GetLastError() == ERROR_CANCELLED {
                "Windows' permission prompt was declined.".into()
            } else {
                format!("Couldn't start the setup process: {}", last_error())
            });
        }
        if info.hProcess.is_null() {
            return Err("Couldn't get the setup process handle.".into());
        }
        let mut code = 0;
        let finished = WaitForSingleObject(info.hProcess, INFINITE) == WAIT_OBJECT_0
            && GetExitCodeProcess(info.hProcess, &mut code) != 0;
        CloseHandle(info.hProcess);
        if finished {
            Ok(code)
        } else {
            Err("Couldn't read the result of the setup process.".into())
        }
    }
}
