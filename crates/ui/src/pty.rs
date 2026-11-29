use crate::usb::{BulkIn, UsbChip, UsbIo, configure, payload, release};
use std::ffi::CStr;
use std::io;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

const BULK_WAIT: Duration = Duration::from_millis(15);

pub struct Bridge {
    path: String,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Bridge {
    pub fn open(io: Box<dyn UsbIo>, chip: UsbChip) -> io::Result<Self> {
        let (master, slave, path) = open_pty()?;
        let stop = Arc::new(AtomicBool::new(false));
        let flag = stop.clone();
        let thread = std::thread::Builder::new()
            .name("usb serial".into())
            .spawn(move || pump(io, chip, master, slave, flag))?;
        Ok(Self { path, stop, thread: Some(thread) })
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn alive(&self) -> bool {
        self.thread.as_ref().is_some_and(|t| !t.is_finished())
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

fn check(r: libc::c_int) -> io::Result<libc::c_int> {
    if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
}

fn open_pty() -> io::Result<(OwnedFd, OwnedFd, String)> {
    let fd = check(unsafe { libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY) })?;
    let master = unsafe { OwnedFd::from_raw_fd(fd) };
    check(unsafe { libc::grantpt(fd) })?;
    check(unsafe { libc::unlockpt(fd) })?;
    let mut name = [0 as libc::c_char; 128];
    check(unsafe { libc::ptsname_r(fd, name.as_mut_ptr(), name.len()) })?;
    let path = unsafe { CStr::from_ptr(name.as_ptr()) }.to_string_lossy().into_owned();
    let c = std::ffi::CString::new(path.clone()).map_err(io::Error::other)?;
    let s = check(unsafe { libc::open(c.as_ptr(), libc::O_RDWR | libc::O_NOCTTY) })?;
    let slave = unsafe { OwnedFd::from_raw_fd(s) };
    raw(slave.as_raw_fd())?;
    let flags = check(unsafe { libc::fcntl(fd, libc::F_GETFL) })?;
    check(unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) })?;
    Ok((master, slave, path))
}

fn raw(fd: libc::c_int) -> io::Result<()> {
    let mut t = std::mem::MaybeUninit::<libc::termios>::uninit();
    check(unsafe { libc::tcgetattr(fd, t.as_mut_ptr()) })?;
    let mut t = unsafe { t.assume_init() };
    unsafe { libc::cfmakeraw(&mut t) };
    check(unsafe { libc::tcsetattr(fd, libc::TCSANOW, &t) })?;
    Ok(())
}

fn speed(fd: libc::c_int) -> Option<u32> {
    let mut t = std::mem::MaybeUninit::<libc::termios2>::uninit();
    check(unsafe { libc::ioctl(fd, libc::TCGETS2 as _, t.as_mut_ptr()) }).ok()?;
    let t = unsafe { t.assume_init() };
    (t.c_ospeed > 0).then_some(t.c_ospeed)
}

fn read_master(fd: libc::c_int, buf: &mut [u8]) -> io::Result<usize> {
    let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
    if n >= 0 {
        return Ok(n as usize);
    }
    let e = io::Error::last_os_error();
    match e.raw_os_error() {
        Some(libc::EAGAIN) | Some(libc::EIO) => Ok(0),
        _ => Err(e),
    }
}

fn write_master(fd: libc::c_int, mut bytes: &[u8]) -> io::Result<()> {
    while !bytes.is_empty() {
        let n = unsafe { libc::write(fd, bytes.as_ptr().cast(), bytes.len()) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.raw_os_error() == Some(libc::EAGAIN) {
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            return Err(e);
        }
        bytes = &bytes[n as usize..];
    }
    Ok(())
}

fn pump(
    mut io: Box<dyn UsbIo>,
    chip: UsbChip,
    master: OwnedFd,
    slave: OwnedFd,
    stop: Arc<AtomicBool>,
) {
    let m = master.as_raw_fd();
    let mut baud = 0u32;
    let mut out = vec![0u8; 4096];
    let mut raw_in = vec![0u8; io.max_packet().max(64) * 8];
    let mut got = Vec::new();
    while !stop.load(Ordering::Acquire) {
        if let Some(now) = speed(slave.as_raw_fd())
            && now != baud
        {
            if let Err(e) = configure(io.as_mut(), chip, now) {
                log::warn!("usb serial: could not set {now} baud: {e}");
                break;
            }
            baud = now;
        }
        match read_master(m, &mut out) {
            Ok(0) => {}
            Ok(n) => {
                if let Err(e) = io.bulk_out(&out[..n], Duration::from_secs(1)) {
                    log::warn!("usb serial: write failed: {e}");
                    break;
                }
            }
            Err(e) => {
                log::warn!("usb serial: pty read failed: {e}");
                break;
            }
        }
        match io.bulk_in(&mut raw_in, BULK_WAIT) {
            Ok(BulkIn::Bytes(0)) => {}
            Ok(BulkIn::Bytes(n)) => {
                got.clear();
                payload(chip, io.max_packet(), &raw_in[..n], &mut got);
                if !got.is_empty() && write_master(m, &got).is_err() {
                    break;
                }
            }
            Ok(BulkIn::Gone) => break,
            Err(e) => {
                log::warn!("usb serial: read failed: {e}");
                break;
            }
        }
    }
    release(io.as_mut(), chip);
    drop(slave);
    drop(master);
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::Mutex;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio_serial::SerialPortBuilderExt;

    #[derive(Default)]
    struct Seen {
        line_codings: Vec<u32>,
        written: Vec<u8>,
        closed: bool,
    }

    struct Echo {
        seen: Arc<Mutex<Seen>>,
        reply: VecDeque<u8>,
    }

    impl UsbIo for Echo {
        fn control_out(&mut self, _: u8, request: u8, _: u16, _: u16, data: &[u8], _: Duration) -> io::Result<()> {
            if request == 0x20 {
                let baud = u32::from_le_bytes(data[..4].try_into().unwrap());
                self.seen.lock().unwrap().line_codings.push(baud);
            }
            Ok(())
        }
        fn control_in(&mut self, _: u8, _: u8, _: u16, _: u16, len: usize, _: Duration) -> io::Result<Vec<u8>> {
            Ok(vec![0; len])
        }
        fn bulk_out(&mut self, data: &[u8], _: Duration) -> io::Result<()> {
            self.seen.lock().unwrap().written.extend_from_slice(data);
            self.reply.extend(data.iter().map(|b| b.wrapping_add(1)));
            Ok(())
        }
        fn bulk_in(&mut self, buf: &mut [u8], wait: Duration) -> io::Result<BulkIn> {
            if self.reply.is_empty() {
                std::thread::sleep(wait);
                return Ok(BulkIn::Bytes(0));
            }
            let n = buf.len().min(self.reply.len());
            for b in buf.iter_mut().take(n) {
                *b = self.reply.pop_front().unwrap();
            }
            Ok(BulkIn::Bytes(n))
        }
        fn interface(&self) -> u16 {
            0
        }
        fn max_packet(&self) -> usize {
            64
        }
        fn close(&mut self) {
            self.seen.lock().unwrap().closed = true;
        }
    }

    async fn exchange(path: &str, baud: u32, ask: &[u8]) -> Vec<u8> {
        let mut port = tokio_serial::new(path, baud).open_native_async().unwrap();
        port.write_all(ask).await.unwrap();
        let mut back = vec![0u8; ask.len()];
        tokio::time::timeout(Duration::from_secs(3), port.read_exact(&mut back))
            .await
            .expect("no answer through the bridge")
            .unwrap();
        back
    }

    #[tokio::test]
    async fn a_serial_backend_talks_to_the_usb_adapter_through_the_pty() {
        let seen = Arc::new(Mutex::new(Seen::default()));
        let io = Echo { seen: seen.clone(), reply: VecDeque::new() };
        let bridge = Bridge::open(Box::new(io), UsbChip::CdcAcm).unwrap();
        assert_eq!(exchange(bridge.path(), 9600, b"abc").await, b"bcd");
        assert_eq!(exchange(bridge.path(), 115200, b"\x01\x02").await, b"\x02\x03");
        drop(bridge);
        let seen = seen.lock().unwrap();
        assert_eq!(seen.written, b"abc\x01\x02");
        assert!(seen.line_codings.contains(&9600));
        assert_eq!(seen.line_codings.last(), Some(&115200));
        assert!(seen.closed);
    }
}
