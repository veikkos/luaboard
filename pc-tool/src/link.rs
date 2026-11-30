//! Links to the device: a serial port, the simulator's pseudo-terminal or
//! named pipe, or the Wi-Fi link (wifi::TcpLink), behind `Link`.

use anyhow::{Context, Result};
use std::io::{self, ErrorKind, Read, Write};
#[cfg(not(windows))]
use std::path::Path;
use std::time::{Duration, Instant};

use crate::wifi;

pub const DEFAULT_BAUD: u32 = 115_200;

/// The first simulator's serial port: a symlink to its pty, or on Windows
/// its named pipe. More simulators are esp32-sim-2 .. esp32-sim-16 beside it
/// (sim_ports).
#[cfg(not(windows))]
pub const SIM_LINK: &str = "/tmp/esp32-sim";
#[cfg(windows)]
pub const SIM_LINK: &str = r"\\.\pipe\esp32-sim";

/// What a device's serial port is called here, for hints.
pub const PORT_EXAMPLE: &str = if cfg!(windows) {
    "COM3"
} else if cfg!(target_os = "macos") {
    "/dev/cu.usbmodem..."
} else {
    "/dev/ttyACM0"
};

/// True if `port` is the simulator's pseudo-terminal (or named pipe) rather than a device.
pub fn is_simulator_port(port: &str) -> bool {
    if pipe::is_pipe(port) {
        return true;
    }
    let target = std::fs::canonicalize(port).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    port == SIM_LINK || target.starts_with("/dev/ttys") || target.starts_with("/dev/pts/")
}

/// How many simulators can run at once, each with its own name.
pub const SIM_FAMILY_MAX: u32 = 16;

/// The name of the n-th simulator's link: esp32-sim, then esp32-sim-2 ...
pub fn sim_name(n: u32) -> String {
    if n == 1 {
        "esp32-sim".into()
    } else {
        format!("esp32-sim-{n}")
    }
}

/// Which simulator `name` (the file or pipe name, no directory) is, if any.
/// Windows lists its pipes by name; POSIX looks the links up one by one.
#[cfg_attr(not(windows), allow(dead_code))]
fn sim_index(name: &str) -> Option<u32> {
    let name = name.to_ascii_lowercase();
    let rest = name.strip_prefix("esp32-sim")?;
    if rest.is_empty() {
        return Some(1);
    }
    let digits = rest.strip_prefix('-')?;
    if digits.starts_with('0') || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let n: u32 = digits.parse().ok()?;
    (2..=SIM_FAMILY_MAX).contains(&n).then_some(n)
}

/// The simulators' links in `dir`, lowest first: a link counts while its
/// target is there and a simulator holds its `<link>.lock` (a crashed one's
/// lock is let go by the system, so its leftover link doesn't count).
/// Anyone can make files in /tmp, so both must be this user's, and the lock
/// a plain file: opened without following a link or waiting (a FIFO would
/// block the open for ever).
#[cfg(not(windows))]
fn sim_links_in(dir: &Path) -> Vec<String> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
    let me = unsafe { libc::getuid() };
    let live = |link: &Path| {
        let mut lock = link.to_path_buf().into_os_string();
        lock.push(".lock");
        let lock = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(lock);
        std::fs::symlink_metadata(link).is_ok_and(|m| m.file_type().is_symlink() && m.uid() == me)
            && link.exists()
            && lock.is_ok_and(|f| {
                f.metadata().is_ok_and(|m| m.is_file() && m.uid() == me)
                    && matches!(f.try_lock_shared(), Err(std::fs::TryLockError::WouldBlock))
            })
    };
    (1..=SIM_FAMILY_MAX)
        .map(|n| dir.join(sim_name(n)))
        .filter(|link| live(link))
        .map(|link| link.to_string_lossy().into_owned())
        .collect()
}

/// The simulators running here, lowest first.
pub fn sim_ports() -> Vec<String> {
    #[cfg(windows)]
    {
        // Looked up in the pipe folder: opening a pipe to see would take the
        // simulator's only connection.
        let mut found: Vec<(u32, String)> = std::fs::read_dir(r"\\.\pipe\")
            .map(|d| {
                d.filter_map(|e| {
                    let name = e.ok()?.file_name().to_string_lossy().into_owned();
                    sim_index(&name).map(|n| (n, format!(r"\\.\pipe\{}", sim_name(n))))
                })
                .collect()
            })
            .unwrap_or_default();
        found.sort();
        found.into_iter().map(|(_, p)| p).collect()
    }
    #[cfg(not(windows))]
    {
        sim_links_in(Path::new("/tmp"))
    }
}

/// Whether the serial port is there to open: a path that exists (a tty,
/// the simulator's link), or on Windows a COM port the system lists (COM10
/// is no path: `exists` is false for it).
pub fn port_present(path: &str) -> bool {
    std::path::Path::new(path).exists() || listed_com_port(path)
}

#[cfg(windows)]
fn listed_com_port(path: &str) -> bool {
    serialport::available_ports().is_ok_and(|ports| ports.iter().any(|p| p.port_name.eq_ignore_ascii_case(path)))
}

#[cfg(not(windows))]
fn listed_com_port(_: &str) -> bool {
    false
}

/// Serial ports worth offering to the user: the simulators, then real ports.
pub fn list_ports() -> Vec<String> {
    let mut out = sim_ports();
    if let Ok(ports) = serialport::available_ports() {
        for p in ports {
            // On macOS every device appears as /dev/tty.* and /dev/cu.*; cu.* is the right one.
            if p.port_name.starts_with("/dev/tty.") {
                continue;
            }
            out.push(p.port_name);
        }
    }
    out
}

/// Byte transport to the device: a real serial port, or a raw PTY (simulator).
pub trait Link: Read + Write + Send {
    /// How long a read waits for data before it gives up (TimedOut). It
    /// returns as soon as some comes. A serial port's write waits as long
    /// for room.
    fn set_wait(&mut self, wait: Duration);
    /// The most bytes one write is to be given (`write_all_reading`).
    fn write_at_most(&self) -> usize {
        usize::MAX
    }
}

impl Link for Box<dyn serialport::SerialPort> {
    fn set_wait(&mut self, wait: Duration) {
        let _ = self.set_timeout(wait);
    }

    /// Windows: a write the wait ends is an error (ERROR_SEM_TIMEOUT), with
    /// no word of what of it went, and some had: written again, the device
    /// got those bytes twice (an update's image, the tether's frames). One
    /// USB packet (64 bytes) at a time goes whole or not at all.
    #[cfg(windows)]
    fn write_at_most(&self) -> usize {
        64
    }
}

/// Write all of `data`, handing what arrives meanwhile to `on_read`. A
/// link's write gives up after its wait when the device isn't taking data,
/// and the device may be waiting for us to read before it reads again: its
/// output would be cut short if we only wrote. So the link's wait is to be
/// well within the 50 ms the device waits for us (LINK_WAIT). Fails after
/// `stall` without progress.
pub fn write_all_reading(
    link: &mut dyn Link,
    mut data: &[u8],
    stall: Duration,
    on_read: &mut dyn FnMut(&[u8]),
) -> io::Result<()> {
    let waiting =
        |e: &io::Error| matches!(e.kind(), ErrorKind::TimedOut | ErrorKind::WouldBlock | ErrorKind::Interrupted);
    let mut moved = Instant::now();
    let most = link.write_at_most();
    while !data.is_empty() {
        match link.write(&data[..data.len().min(most)]) {
            Ok(0) => return Err(io::Error::new(ErrorKind::BrokenPipe, "device disconnected")),
            Ok(n) => {
                data = &data[n..];
                moved = Instant::now();
            }
            Err(e) if waiting(&e) => {
                if moved.elapsed() > stall {
                    return Err(io::Error::new(ErrorKind::TimedOut, "the device stopped taking data"));
                }
                let mut buf = [0u8; 4096];
                match link.read(&mut buf) {
                    Ok(n) => on_read(&buf[..n]),
                    Err(e) if waiting(&e) => {}
                    Err(e) => return Err(e),
                }
            }
            Err(e) => return Err(e),
        }
    }
    link.flush()
}

/// Open a serial link. Real ports (ESP32-S3 USB CDC, CP2102/CH340/FTDI) go through `serialport`;
/// if that fails on Unix - typically because the path is a pseudo-terminal from
/// the simulator, where macOS rejects the baud-rate ioctl - fall back to a raw
/// termios file handle.
pub fn open_link(path: &str, baud: u32) -> Result<Box<dyn Link>> {
    open_link_poll(path, baud, LINK_WAIT)
}

/// How long a read on a link waits for data before it gives up (TimedOut),
/// unless told otherwise (`Link::set_wait`).
pub const LINK_WAIT: Duration = Duration::from_millis(20);

/// open_link, with how long a read waits for data before it gives up
/// (TimedOut). Short, for a program that also has something to send
/// meanwhile and only this thread to do it (`luaboard raw`).
pub fn open_link_poll(path: &str, baud: u32, wait: Duration) -> Result<Box<dyn Link>> {
    if let Some((host, port)) = wifi::parse_tcp_port(path) {
        return Ok(Box::new(wifi::TcpLink::open(&host, port, wait)?));
    }
    #[cfg(windows)]
    if pipe::is_pipe(path) {
        return Ok(Box::new(pipe::PipeLink::open(path, wait)?));
    }
    // The simulator's serial port is a pseudo-terminal: no baud rate to
    // set, and nothing for the serial port library to do.
    #[cfg(unix)]
    if pty::is_pty(path) {
        return Ok(Box::new(pty::RawTty::open(path, wait)?));
    }
    match serialport::new(path, baud).timeout(wait).open() {
        Ok(mut p) => {
            // Both lines up is "run" for the ESP32-S3's USB serial and for the
            // reset circuit of USB-UART boards; RTS alone resets the chip. So
            // DTR first, and an open never resets the device (an update that
            // is just booting would be rolled back by the bootloader).
            let _ = p.write_data_terminal_ready(true);
            // Not on Windows: there closing a port with RTS up resets the
            // ESP32-S3 (its USB serial reads DTR going down first, RTS still
            // up, as a reset), into the ROM's download mode, where it stays
            // until its reset button: the next open had no answer. DTR alone
            // is "run" for it too.
            #[cfg(not(windows))]
            let _ = p.write_request_to_send(true);
            Ok(Box::new(p))
        }
        Err(e) => {
            #[cfg(unix)]
            match pty::RawTty::open(path, wait) {
                Ok(p) => return Ok(Box::new(p)),
                Err(busy) if busy.kind() == std::io::ErrorKind::ResourceBusy => return Err(busy.into()),
                Err(_) => {}
            }
            Err(e).with_context(|| format!("cannot open serial port {path}"))
        }
    }
}

/// The simulator's serial port on Windows: a named pipe, `\\.\pipe\<name>`.
mod pipe {
    /// Does `port` name a pipe (`\\.\pipe\...`, or with forward slashes)?
    pub fn is_pipe(port: &str) -> bool {
        let p = port.to_ascii_lowercase().replace('/', "\\");
        p.starts_with(r"\\.\pipe\")
    }

    #[cfg(windows)]
    pub use link::PipeLink;

    #[cfg(windows)]
    mod link {
        use std::fs::{File, OpenOptions};
        use std::io::{self, Read, Write};
        use std::os::windows::io::AsRawHandle;
        use std::time::{Duration, Instant};
        use windows_sys::Win32::Foundation::{ERROR_BROKEN_PIPE, ERROR_PIPE_BUSY, HANDLE};
        use windows_sys::Win32::System::Pipes::{PeekNamedPipe, WaitNamedPipeW};

        /// A connection to the simulator's pipe, with a short read timeout
        /// (`wait`) like the other links. Reads wait by peeking, as a pipe
        /// opened for plain reads would block until data comes.
        pub struct PipeLink {
            file: File,
            wait: Duration,
        }

        impl PipeLink {
            pub fn open(path: &str, wait: Duration) -> io::Result<Self> {
                let name = path.replace('/', "\\");
                // Busy also for a moment after the last client left, until
                // the simulator listens again: waited for, a second at most.
                let until = Instant::now() + Duration::from_secs(1);
                loop {
                    match OpenOptions::new().read(true).write(true).open(&name) {
                        Ok(file) => return Ok(PipeLink { file, wait }),
                        Err(e) if e.raw_os_error() == Some(ERROR_PIPE_BUSY as i32) => {
                            if Instant::now() >= until {
                                return Err(io::Error::new(
                                    io::ErrorKind::ResourceBusy,
                                    format!(
                                        "{path} is in use (the simulator takes one connection at a time, like a serial port)"
                                    ),
                                ));
                            }
                            let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
                            unsafe { WaitNamedPipeW(wide.as_ptr(), 100) };
                        }
                        Err(e) => return Err(e),
                    }
                }
            }

            /// Bytes waiting, or an error when the simulator closed its end.
            fn available(&self) -> io::Result<u32> {
                let mut n = 0u32;
                let ok = unsafe {
                    PeekNamedPipe(
                        self.file.as_raw_handle() as HANDLE,
                        std::ptr::null_mut(),
                        0,
                        std::ptr::null_mut(),
                        &mut n,
                        std::ptr::null_mut(),
                    )
                };
                if ok == 0 {
                    let e = io::Error::last_os_error();
                    return Err(if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) {
                        io::Error::new(io::ErrorKind::BrokenPipe, "device disconnected")
                    } else {
                        e
                    });
                }
                Ok(n)
            }
        }

        impl crate::Link for PipeLink {
            fn set_wait(&mut self, wait: Duration) {
                self.wait = wait;
            }
        }

        impl Read for PipeLink {
            fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
                let until = Instant::now() + self.wait;
                loop {
                    let n = self.available()?;
                    if n > 0 {
                        let want = buf.len().min(n as usize);
                        return match self.file.read(&mut buf[..want])? {
                            0 => Err(io::Error::new(io::ErrorKind::BrokenPipe, "device disconnected")),
                            got => Ok(got),
                        };
                    }
                    if Instant::now() >= until {
                        return Err(io::ErrorKind::TimedOut.into());
                    }
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }

        impl Write for PipeLink {
            fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
                self.file.write(buf).map_err(|e| {
                    if e.raw_os_error() == Some(ERROR_BROKEN_PIPE as i32) || e.raw_os_error() == Some(232) {
                        io::Error::new(io::ErrorKind::BrokenPipe, "device disconnected")
                    } else {
                        e
                    }
                })
            }
            fn flush(&mut self) -> io::Result<()> {
                self.file.flush()
            }
        }
    }

    #[cfg(test)]
    mod tests {
        #[test]
        fn pipe_names() {
            assert!(super::is_pipe(r"\\.\pipe\esp32-sim"));
            assert!(super::is_pipe("//./pipe/esp32-sim"));
            assert!(!super::is_pipe("COM3"));
            assert!(!super::is_pipe("/tmp/esp32-sim"));
        }
    }
}

#[cfg(unix)]
mod pty {
    use std::fs::{File, OpenOptions};
    use std::io::{self, Read, Write};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::AsRawFd;

    /// A tty opened in raw mode with a short read timeout (`wait`), mirroring
    /// how the serialport-based link behaves.
    pub struct RawTty {
        file: File,
        wait_ms: i32,
    }

    /// Is `path` (or what it links to) a pseudo-terminal: /dev/pts/N on
    /// Linux, /dev/ttysNNN on macOS?
    pub fn is_pty(path: &str) -> bool {
        let Ok(real) = std::fs::canonicalize(path) else { return false };
        let real = real.to_string_lossy();
        let number = |rest: &str| !rest.is_empty() && rest.bytes().all(|b| b.is_ascii_digit());
        real.strip_prefix("/dev/pts/").is_some_and(number) || real.strip_prefix("/dev/ttys").is_some_and(number)
    }

    impl RawTty {
        pub fn open(path: &str, wait: std::time::Duration) -> io::Result<Self> {
            let file = OpenOptions::new().read(true).write(true).custom_flags(libc::O_NOCTTY).open(path)?;
            let fd = file.as_raw_fd();
            unsafe {
                if libc::isatty(fd) == 0 {
                    return Err(io::Error::other("not a tty"));
                }
                // One program at a time, as on a serial port (serialport
                // opens those exclusively) and the simulator's pipe on
                // Windows: two readers would each get part of the replies.
                // The lock goes with the file, also when a program dies.
                if libc::flock(fd, libc::LOCK_EX | libc::LOCK_NB) != 0 {
                    let e = io::Error::last_os_error();
                    if e.raw_os_error() == Some(libc::EWOULDBLOCK) {
                        return Err(io::Error::new(
                            io::ErrorKind::ResourceBusy,
                            format!(
                                "{path} is in use by another program, such as the studio \
                                 (the simulator takes one connection at a time, like a serial port)"
                            ),
                        ));
                    }
                }
                let mut t: libc::termios = std::mem::zeroed();
                if libc::tcgetattr(fd, &mut t) != 0 {
                    return Err(io::Error::last_os_error());
                }
                libc::cfmakeraw(&mut t);
                if libc::tcsetattr(fd, libc::TCSANOW, &t) != 0 {
                    return Err(io::Error::last_os_error());
                }
                // (a write takes what fits: see write)
                if libc::fcntl(fd, libc::F_SETFL, libc::fcntl(fd, libc::F_GETFL) | libc::O_NONBLOCK) != 0 {
                    return Err(io::Error::last_os_error());
                }
            }
            Ok(RawTty { file, wait_ms: wait.as_millis().clamp(1, 60_000) as i32 })
        }
    }

    impl crate::Link for RawTty {
        fn set_wait(&mut self, wait: std::time::Duration) {
            self.wait_ms = wait.as_millis().clamp(1, 60_000) as i32;
        }
    }

    impl Drop for RawTty {
        /// Let go of the link by name, not only by closing the file: a
        /// process this program is starting just then (between its fork
        /// and its exec) still has the file open, and with it the lock.
        fn drop(&mut self) {
            unsafe {
                libc::flock(self.file.as_raw_fd(), libc::LOCK_UN);
            }
        }
    }

    impl Read for RawTty {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut pfd = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLIN, revents: 0 };
            let r = unsafe { libc::poll(&mut pfd, 1, self.wait_ms) };
            if r < 0 {
                return Err(io::Error::last_os_error());
            }
            if r == 0 || pfd.revents & libc::POLLIN == 0 {
                if pfd.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                    return Err(io::Error::new(io::ErrorKind::BrokenPipe, "device disconnected"));
                }
                return Err(io::ErrorKind::TimedOut.into());
            }
            // After a hang-up (simulator exited), macOS reports POLLIN|POLLHUP and
            // read() returns 0 = end of file. Callers treat Ok(0) as "no data yet",
            // so report it as a disconnect instead. Pending data is still returned first.
            match self.file.read(buf)? {
                0 => Err(io::Error::new(io::ErrorKind::BrokenPipe, "device disconnected")),
                n => Ok(n),
            }
        }
    }

    impl Write for RawTty {
        /// Like a serial port's write: what fits, else TimedOut after the
        /// read timeout (never blocked for good: the caller may need to
        /// read first, so that the other side can go on and read in turn).
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            let mut pfd = libc::pollfd { fd: self.file.as_raw_fd(), events: libc::POLLOUT, revents: 0 };
            let r = unsafe { libc::poll(&mut pfd, 1, self.wait_ms) };
            if r < 0 {
                return Err(io::Error::last_os_error());
            }
            if pfd.revents & (libc::POLLHUP | libc::POLLERR) != 0 {
                return Err(io::Error::new(io::ErrorKind::BrokenPipe, "device disconnected"));
            }
            if r == 0 {
                return Err(io::ErrorKind::TimedOut.into());
            }
            match self.file.write(buf) {
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => Err(io::ErrorKind::TimedOut.into()),
                r => r,
            }
        }
        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::RawTty;
        use std::io::{ErrorKind, Read};

        /// A PTY pair like the simulator's: returns (master fd, slave path).
        fn openpty() -> (i32, String) {
            unsafe {
                let m = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
                assert!(m >= 0 && libc::grantpt(m) == 0 && libc::unlockpt(m) == 0);
                let name = std::ffi::CStr::from_ptr(libc::ptsname(m)).to_string_lossy().into_owned();
                (m, name)
            }
        }

        #[test]
        fn idle_read_times_out() {
            let (m, path) = openpty();
            let mut t = RawTty::open(&path, std::time::Duration::from_millis(20)).unwrap();
            let mut buf = [0u8; 16];
            assert_eq!(t.read(&mut buf).unwrap_err().kind(), ErrorKind::TimedOut);
            unsafe { libc::close(m) };
        }

        #[test]
        fn hangup_is_reported_as_disconnect() {
            // The simulator exiting (e.g. window closed) closes the PTY master.
            let (m, path) = openpty();
            let mut t = RawTty::open(&path, std::time::Duration::from_millis(20)).unwrap();
            unsafe { libc::close(m) };
            let mut buf = [0u8; 16];
            let err = t.read(&mut buf).expect_err("a closed PTY must not look like an idle link");
            assert_eq!(err.kind(), ErrorKind::BrokenPipe);
        }

        #[test]
        fn one_program_at_a_time() {
            // Two programs on one link would each read part of the replies.
            let (m, path) = openpty();
            let first = RawTty::open(&path, std::time::Duration::from_millis(20)).unwrap();
            let err = RawTty::open(&path, std::time::Duration::from_millis(20))
                .err()
                .expect("a second open while the first holds the link");
            assert_eq!(err.kind(), ErrorKind::ResourceBusy);
            drop(first);
            RawTty::open(&path, std::time::Duration::from_millis(20)).expect("free again once the first let go");
            unsafe { libc::close(m) };
        }
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn sim_names_round_trip() {
        assert_eq!(super::sim_name(1), "esp32-sim");
        assert_eq!(super::sim_name(2), "esp32-sim-2");
        assert_eq!(super::sim_index("esp32-sim"), Some(1));
        assert_eq!(super::sim_index("esp32-sim-2"), Some(2));
        assert_eq!(super::sim_index("esp32-sim-16"), Some(16));
        assert_eq!(super::sim_index("ESP32-SIM-3"), Some(3));
        for bad in [
            "esp32-sim-1",
            "esp32-sim-17",
            "esp32-sim-02",
            "esp32-sim-x",
            "esp32-simulator",
            "esp32-sim.lock",
            "esp32-sim-2.lock",
        ] {
            assert_eq!(super::sim_index(bad), None, "{bad}");
        }
    }

    /// A fresh directory for one test, removed when dropped.
    #[cfg(unix)]
    struct Dir(std::path::PathBuf);
    #[cfg(unix)]
    impl Dir {
        fn new(test: &str) -> Dir {
            let d = std::env::temp_dir().join(format!("luaboard-link-{}-{test}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join("t"), b"").unwrap();
            Dir(d)
        }
        fn p(&self, name: &str) -> String {
            self.0.join(name).to_string_lossy().into_owned()
        }
        /// `name` -> `to` (in this directory).
        fn link(&self, name: &str, to: &str) {
            std::os::unix::fs::symlink(self.0.join(to), self.0.join(name)).unwrap();
        }
        /// `name`.lock, held while the returned file lives (None: there but not held).
        fn lock(&self, name: &str, held: bool) -> Option<std::fs::File> {
            let f = std::fs::File::create(self.0.join(format!("{name}.lock"))).unwrap();
            held.then(|| {
                f.lock().unwrap();
                f
            })
        }
    }
    #[cfg(unix)]
    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[cfg(unix)]
    #[test]
    fn sim_links_skip_stale_and_dangling() {
        let d = Dir::new("stale");
        d.link("esp32-sim", "t");
        let _ = d.lock("esp32-sim", false);
        d.link("esp32-sim-2", "t");
        let _l2 = d.lock("esp32-sim-2", true);
        d.link("esp32-sim-3", "missing");
        let _l3 = d.lock("esp32-sim-3", true);
        d.link("esp32-sim-10", "t");
        let _l10 = d.lock("esp32-sim-10", true);
        std::fs::write(d.0.join("esp32-sim-5"), b"").unwrap();
        let _l5 = d.lock("esp32-sim-5", true);
        d.link("other", "t");
        assert_eq!(super::sim_links_in(&d.0), vec![d.p("esp32-sim-2"), d.p("esp32-sim-10")]);
    }

    /// sim_links_in, given up on after 2 s (a lock it blocks on).
    #[cfg(unix)]
    fn links_within_2s(d: &Dir) -> Option<Vec<String>> {
        let dir = d.0.clone();
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || tx.send(super::sim_links_in(&dir)));
        rx.recv_timeout(std::time::Duration::from_secs(2)).ok()
    }

    #[cfg(unix)]
    #[test]
    fn sim_links_skip_a_lock_that_is_no_file() {
        // Anyone can make things in /tmp: a FIFO as the lock must not hang the
        // tools (the studio looks every 2 s), and doesn't count.
        let d = Dir::new("fifo");
        d.link("esp32-sim", "t");
        let fifo = std::ffi::CString::new(d.p("esp32-sim.lock")).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo.as_ptr(), 0o644) }, 0);
        assert_eq!(links_within_2s(&d), Some(vec![]));
    }

    #[cfg(unix)]
    #[test]
    fn sim_links_skip_a_lock_that_is_a_symlink() {
        // A lock that is a link to someone else's held lock doesn't count.
        let d = Dir::new("locklink");
        d.link("esp32-sim", "t");
        let _held = d.lock("other", true);
        d.link("esp32-sim.lock", "other.lock");
        assert_eq!(links_within_2s(&d), Some(vec![]));
    }

    #[cfg(unix)]
    #[test]
    fn sim_links_need_a_held_lock() {
        let d = Dir::new("nolock");
        d.link("esp32-sim", "t");
        assert!(super::sim_links_in(&d.0).is_empty());
    }
}
