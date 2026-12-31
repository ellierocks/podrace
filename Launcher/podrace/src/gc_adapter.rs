// SPDX-License-Identifier: GPL-2.0-or-later
//! The GameCube adapter for the PC game on Linux, where Wine can't open it (Launcher/pc/devices.c reads it
//! itself on Windows). `podrace --gc-adapter` is started beside the runner and has a UDP socket on this computer
//! as its stdin. It's a process of its own because the game goes on when Podrace is closed.
//!
//! The runner says `HELLO` twice a second while it wants controllers. It gets the adapter's own reports back, or
//! one of `Trouble`'s letters. The adapter is only open meanwhile, so that other programs can have it.

/// The variable that gives the runner the socket's port.
pub const PORT: &str = "PODRACE_PC_ADAPTER";

/// Starts a reader for this command's runner.
pub fn attach(command: &mut std::process::Command) {
    command.env_remove(PORT);
    // A test's own program isn't Podrace.
    if cfg!(test) {
        return;
    }
    #[cfg(target_os = "linux")]
    match linux::start() {
        Ok(port) => _ = command.env(PORT, port.to_string()),
        Err(why) => eprintln!("Couldn't start the GameCube adapter's reader: {why}"),
    }
}

/// Whether gc2sdl has the adapter and presents its controllers as Xbox ones.
pub fn gc2sdl_runs() -> bool {
    std::fs::read_to_string("/proc/bus/input/devices").is_ok_and(|devices| devices.contains("N: Name=\"gc2sdl "))
}

/// Runs the reader if this process is one.
pub fn main() -> Option<i32> {
    if std::env::args_os().nth(1)? != "--gc-adapter" {
        return None;
    }
    #[cfg(target_os = "linux")]
    return Some(linux::main());
    #[cfg(not(target_os = "linux"))]
    Some(1)
}

#[cfg(target_os = "linux")]
mod linux {
    use std::collections::HashMap;
    use std::fs::File;
    use std::io;
    use std::net::{SocketAddr, UdpSocket};
    use std::os::fd::{AsFd, AsRawFd, OwnedFd};
    use std::path::Path;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    const HELLO: &[u8] = b"podrace-gc";
    const REPORT: usize = 37;
    /// A runner that has been quiet this long is gone.
    const QUIET: Duration = Duration::from_millis(1800);
    /// How often a report without a change is sent again, so that the runner knows the adapter is still there.
    const AGAIN: Duration = Duration::from_millis(100);

    /// Why there are no reports, by the letter the runner gets.
    #[derive(Clone, Copy, Debug, PartialEq)]
    pub enum Trouble {
        Missing = b'n' as isize,
        /// Another program has it.
        Busy = b'b' as isize,
        /// This user may not open it.
        Denied = b'p' as isize,
    }

    pub trait Source {
        /// The next report, or None if none came in time.
        fn read(&mut self) -> io::Result<Option<[u8; REPORT]>>;
    }

    pub fn start() -> io::Result<u16> {
        let socket = UdpSocket::bind("127.0.0.1:0")?;
        let port = socket.local_addr()?.port();
        let mut child = Command::new(std::env::current_exe()?)
            .arg("--gc-adapter")
            .stdin(Stdio::from(OwnedFd::from(socket)))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?;
        std::thread::spawn(move || child.wait());
        Ok(port)
    }

    pub fn main() -> i32 {
        let Ok(socket) = io::stdin().as_fd().try_clone_to_owned().map(UdpSocket::from) else { return 1 };
        // A player on another controller may never ask.
        let limits = [Duration::from_secs(600), Duration::from_secs(10)];
        i32::from(serve(&socket, Adapter::open, limits).is_err())
    }

    /// Serves runners until none has asked for the first of `limits`, or after one has, for the second.
    pub fn serve<S: Source>(
        socket: &UdpSocket,
        mut open: impl FnMut() -> Result<S, Trouble>,
        limits: [Duration; 2],
    ) -> io::Result<()> {
        socket.set_read_timeout(Some(Duration::from_millis(200)))?;
        let mut runners: HashMap<SocketAddr, Instant> = HashMap::new();
        let mut source: Option<S> = None;
        let mut tried: Option<Instant> = None;
        let mut sent: Option<([u8; REPORT], Instant)> = None;
        let (mut heard, mut limit) = (Instant::now(), limits[0]);
        loop {
            socket.set_nonblocking(source.is_some())?;
            let mut words = [0; 64];
            // An error is a timeout, or a runner that closed.
            while let Ok((size, from)) = socket.recv_from(&mut words) {
                if from.ip().is_loopback() && &words[..size] == HELLO {
                    (heard, limit) = (Instant::now(), limits[1]);
                    if runners.insert(from, heard).is_none() {
                        (tried, sent) = (None, None);
                    }
                }
                if source.is_none() {
                    break;
                }
            }
            runners.retain(|_, heard| heard.elapsed() < QUIET);
            if runners.is_empty() {
                source = None;
                if heard.elapsed() > limit {
                    return Ok(());
                }
                continue;
            }
            let tell = |words: &[u8]| {
                for runner in runners.keys() {
                    let _ = socket.send_to(words, runner);
                }
            };
            if let Some(adapter) = &mut source {
                match adapter.read() {
                    Ok(Some(report)) => {
                        if !sent.is_some_and(|(last, at)| last == report && at.elapsed() < AGAIN) {
                            tell(&report);
                            sent = Some((report, Instant::now()));
                        }
                    }
                    Ok(None) => {}
                    Err(_) => {
                        source = None;
                        tell(&[Trouble::Missing as u8]);
                    }
                }
            } else if tried.is_none_or(|at| at.elapsed() >= Duration::from_secs(1)) {
                tried = Some(Instant::now());
                match open() {
                    Ok(adapter) => (source, sent) = (Some(adapter), None),
                    Err(why) => tell(&[why as u8]),
                }
            }
        }
    }

    // The kernel's usbdevice_fs.h.
    #[repr(C)]
    struct Transfer {
        endpoint: u32,
        length: u32,
        timeout: u32,
        data: *mut u8,
    }

    #[repr(C)]
    struct DisconnectClaim {
        interface: u32,
        flags: u32,
        driver: [u8; 256],
    }

    #[repr(C)]
    struct InterfaceIoctl {
        interface: i32,
        code: i32,
        data: *mut u8,
    }

    const fn code(direction: u64, number: u64, size: usize) -> u64 {
        direction << 30 | (size as u64) << 16 | (b'U' as u64) << 8 | number
    }
    const TRANSFER: u64 = code(3, 2, size_of::<Transfer>());
    const RELEASE: u64 = code(2, 16, size_of::<u32>());
    const INTERFACE: u64 = code(3, 18, size_of::<InterfaceIoctl>());
    const CONNECT: i32 = code(0, 23, 0) as i32;
    const CLAIM: u64 = code(2, 27, size_of::<DisconnectClaim>());
    const EXCEPT_DRIVER: u32 = 2;

    /// # Safety
    /// `argument` must be what `request` takes.
    unsafe fn ioctl<T>(file: &File, request: u64, argument: &mut T) -> io::Result<usize> {
        let done = unsafe { libc::ioctl(file.as_raw_fd(), request as _, argument as *mut T) };
        usize::try_from(done).map_err(|_| io::Error::last_os_error())
    }

    struct Adapter(File);

    impl Adapter {
        fn open() -> Result<Self, Trouble> {
            let path = crate::adapter::linux_device(Path::new("/sys/bus/usb/devices")).ok_or(Trouble::Missing)?;
            let trouble = |error: io::Error| match error.raw_os_error() {
                Some(libc::EBUSY) => Trouble::Busy,
                Some(libc::EACCES | libc::EPERM) => Trouble::Denied,
                _ => Trouble::Missing,
            };
            let file = File::options().read(true).write(true).open(path).map_err(trouble)?;
            // Takes it from the kernel's own driver, but not from another program, whose driver is usbfs.
            let mut claim = DisconnectClaim { interface: 0, flags: EXCEPT_DRIVER, driver: [0; 256] };
            claim.driver[..5].copy_from_slice(b"usbfs");
            unsafe { ioctl(&file, CLAIM, &mut claim) }.map_err(trouble)?;
            let mut adapter = Self(file);
            // Starts the reports.
            adapter.transfer(0x02, &mut [0x13]).map_err(trouble)?;
            Ok(adapter)
        }

        fn transfer(&mut self, endpoint: u32, data: &mut [u8]) -> io::Result<usize> {
            let mut transfer =
                Transfer { endpoint, length: data.len() as u32, timeout: 200, data: data.as_mut_ptr() };
            unsafe { ioctl(&self.0, TRANSFER, &mut transfer) }
        }
    }

    impl Source for Adapter {
        fn read(&mut self) -> io::Result<Option<[u8; REPORT]>> {
            let mut report = [0; REPORT];
            match self.transfer(0x81, &mut report) {
                Ok(size) => Ok((size == REPORT).then_some(report)),
                Err(e) if matches!(e.raw_os_error(), Some(libc::ETIMEDOUT | libc::EINTR)) => Ok(None),
                Err(e) => Err(e),
            }
        }
    }

    impl Drop for Adapter {
        fn drop(&mut self) {
            // Back to the kernel's driver, as it was.
            let mut connect = InterfaceIoctl { interface: 0, code: CONNECT, data: std::ptr::null_mut() };
            unsafe {
                let _ = ioctl(&self.0, RELEASE, &mut 0u32);
                let _ = ioctl(&self.0, INTERFACE, &mut connect);
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::sync::Arc;

        /// Counts how many are open. It's unplugged after the reports it has.
        struct Fake(Vec<u8>, Arc<AtomicUsize>);

        impl Source for Fake {
            fn read(&mut self) -> io::Result<Option<[u8; REPORT]>> {
                std::thread::sleep(Duration::from_millis(1));
                let next = if self.0.len() > 1 { self.0.remove(0) } else { self.0[0] };
                if next == 0 { Err(io::ErrorKind::NotConnected.into()) } else { Ok(Some([next; REPORT])) }
            }
        }

        impl Drop for Fake {
            fn drop(&mut self) {
                self.1.fetch_sub(1, Ordering::SeqCst);
            }
        }

        #[test]
        fn a_runner_gets_reports_and_the_adapter_is_let_go() {
            let socket = UdpSocket::bind("127.0.0.1:0").unwrap();
            let runner = UdpSocket::bind("127.0.0.1:0").unwrap();
            runner.connect(socket.local_addr().unwrap()).unwrap();
            runner.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let open = Arc::new(AtomicUsize::new(0));
            let count = open.clone();
            let mut tries = vec![Err(Trouble::Busy), Ok(vec![1, 1, 1, 2, 0]), Ok(vec![3])].into_iter();
            let server = std::thread::spawn(move || {
                let adapter = move || {
                    tries.next().unwrap().map(|reports| {
                        count.fetch_add(1, Ordering::SeqCst);
                        Fake(reports, count.clone())
                    })
                };
                serve(&socket, adapter, [Duration::from_secs(20), Duration::ZERO])
            });
            let mut words = [0; 64];
            let mut next = || {
                runner.send(HELLO).unwrap();
                // Another test's program that ends can interrupt it.
                let size = loop {
                    match runner.recv(&mut words) {
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        got => break got.unwrap(),
                    }
                };
                words[..size].to_vec()
            };
            runner.send(b"something else").unwrap();
            assert_eq!(next(), b"b");
            // One that doesn't change isn't sent each time.
            for report in [1, 2] {
                assert_eq!(next(), [report; REPORT]);
            }
            assert_eq!(next(), b"n");
            assert_eq!(next(), [3; REPORT]);
            assert_eq!(open.load(Ordering::SeqCst), 1);
            // Without a hello it closes the adapter, and then itself.
            server.join().unwrap().unwrap();
            assert_eq!(open.load(Ordering::SeqCst), 0);
        }

        #[test]
        fn the_kernels_numbers() {
            #[cfg(target_pointer_width = "64")]
            assert_eq!([TRANSFER, RELEASE, INTERFACE, CLAIM], [0xc018_5502, 0x8004_5510, 0xc010_5512, 0x8108_551b]);
            assert_eq!(CONNECT, 0x5517);
        }
    }
}
