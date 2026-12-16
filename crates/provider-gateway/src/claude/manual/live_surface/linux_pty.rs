//! Physical Linux PTY allocation and nonblocking master I/O.
//! The caller is the trusted native launcher; neither allocating a PTY nor
//! observing EOF authorizes Claude, proves containment, or proves tree release.
//! No shell, pre_exec, raw FFI, background input queue or automatic retry.
use super::{Clock, MAX_CHUNK, MAX_INPUT, ReadProgress, Transport, TransportError, WriteProgress};
use rustix::{
    fs::{OFlags, fcntl_getfl, fcntl_setfl},
    pty::{self, OpenptFlags},
    termios::{self, Winsize},
};
use std::{
    fs::File,
    io::{self, Read, Write},
    os::fd::OwnedFd,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Size,
    Allocate,
    Configure,
    Clock,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    rows: u16,
    cols: u16,
}
impl Size {
    pub fn new(rows: u16, cols: u16) -> Result<Self, Error> {
        if rows == 0 || rows > 80 || cols == 0 || cols > 240 {
            return Err(Error::Size);
        }
        Ok(Self { rows, cols })
    }
    pub fn dimensions(self) -> (usize, usize) {
        (usize::from(self.rows), usize::from(self.cols))
    }
    fn native(self) -> Winsize {
        Winsize {
            ws_row: self.rows,
            ws_col: self.cols,
            ws_xpixel: 0,
            ws_ypixel: 0,
        }
    }
}
/// Only the trusted native process launcher may consume the user side.
/// Keeping it open in the controller prevents observing normal EOF; transfer
/// ownership once and close all launcher copies after native attachment.
pub struct Slave {
    fd: OwnedFd,
}
impl Slave {
    pub fn into_owned_fd(self) -> OwnedFd {
        self.fd
    }
    /// Consume the slave into three independent owned stdio descriptors.
    /// The caller must attach them only inside the trusted contained launcher.
    /// This does not acquire a controlling tty, spawn or authorize a process.
    pub fn into_stdio(
        self,
    ) -> Result<
        (
            std::process::Stdio,
            std::process::Stdio,
            std::process::Stdio,
        ),
        Error,
    > {
        let input = File::from(self.fd);
        let output = input.try_clone().map_err(|_| Error::Configure)?;
        let error = input.try_clone().map_err(|_| Error::Configure)?;
        Ok((input.into(), output.into(), error.into()))
    }
}
pub struct Master<C: Clock> {
    file: Option<File>,
    clock: C,
    last_now: u64,
    eof: bool,
}
pub struct Pair<C: Clock> {
    master: Master<C>,
    slave: Slave,
}
impl<C: Clock> Pair<C> {
    /// TIOCGPTPEER obtains the matching slave by master handle rather than
    /// reopening a pathname under /dev/pts. Both handles close on exec.
    /// No controlling terminal is acquired by this process.
    pub fn allocate(clock: C, size: Size) -> Result<Self, Error> {
        let now = clock.now_ms().map_err(|_| Error::Clock)?;
        let flags = OpenptFlags::RDWR | OpenptFlags::NOCTTY | OpenptFlags::CLOEXEC;
        let master = pty::openpt(flags).map_err(|_| Error::Allocate)?;
        pty::grantpt(&master).map_err(|_| Error::Configure)?;
        pty::unlockpt(&master).map_err(|_| Error::Configure)?;
        let slave = pty::ioctl_tiocgptpeer(&master, flags).map_err(|_| Error::Allocate)?;
        let status = fcntl_getfl(&master).map_err(|_| Error::Configure)?;
        fcntl_setfl(&master, status | OFlags::NONBLOCK).map_err(|_| Error::Configure)?;
        termios::tcsetwinsize(&master, size.native()).map_err(|_| Error::Configure)?;
        let sampled = clock.now_ms().map_err(|_| Error::Clock)?;
        if sampled < now {
            return Err(Error::Clock);
        }
        Ok(Self {
            master: Master {
                file: Some(File::from(master)),
                clock,
                last_now: sampled,
                eof: false,
            },
            slave: Slave { fd: slave },
        })
    }
    /// Does not spawn or grant input. The trusted host attaches the slave to
    /// the exact suspended process and places the master in a sealed Surface.
    pub fn split(self) -> (Master<C>, Slave) {
        (self.master, self.slave)
    }
}
impl<C: Clock> Master<C> {
    fn close_local(&mut self) {
        self.file.take();
        self.eof = true;
    }
    fn sample(&mut self) -> Result<u64, TransportError> {
        match self.clock.now_ms() {
            Ok(now) if now >= self.last_now => {
                self.last_now = now;
                Ok(now)
            }
            _ => {
                self.close_local();
                Err(TransportError::UnknownEffect)
            }
        }
    }
    /// Resize is a separate trusted local UI operation; never inferred from
    /// a VT query. A failed operation does not authorize retries or input.
    pub fn resize(&mut self, size: Size) -> Result<(), TransportError> {
        self.sample()?;
        let file = self.file.as_ref().ok_or(TransportError::Failed)?;
        if termios::tcsetwinsize(file, size.native()).is_err() {
            self.close_local();
            return Err(TransportError::UnknownEffect);
        }
        Ok(())
    }
}
impl<C: Clock> Transport for Master<C> {
    fn read_live(&mut self, buffer: &mut [u8]) -> Result<ReadProgress, TransportError> {
        if buffer.is_empty() || buffer.len() > MAX_CHUNK {
            return Err(TransportError::Failed);
        }
        if self.eof {
            return Ok(ReadProgress::Eof);
        }
        self.sample()?;
        let Some(file) = self.file.as_mut() else {
            return Ok(ReadProgress::Eof);
        };
        match file.read(buffer) {
            Ok(0) => {
                self.close_local();
                Ok(ReadProgress::Eof)
            }
            Ok(n) => Ok(ReadProgress::Data(n)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(ReadProgress::Pending)
            }
            // Linux master EIO when no slave remains open. This terminates
            // this surface; it is NOT evidence that the process tree exited.
            Err(e) if e.raw_os_error() == Some(rustix::io::Errno::IO.raw_os_error()) => {
                self.close_local();
                Ok(ReadProgress::Eof)
            }
            Err(_) => {
                self.close_local();
                Err(TransportError::UnknownEffect)
            }
        }
    }
    fn write_human(
        &mut self,
        bytes: &[u8],
        deadline_ms: u64,
    ) -> Result<WriteProgress, TransportError> {
        if bytes.is_empty() || bytes.len() > MAX_INPUT {
            return Err(TransportError::Failed);
        }
        if self.sample()? >= deadline_ms {
            self.close_local();
            return Err(TransportError::Failed);
        }
        let file = self.file.as_mut().ok_or(TransportError::Failed)?;
        let result = match file.write(bytes) {
            Ok(n) if n > 0 && n <= bytes.len() => Ok(WriteProgress::Accepted(n)),
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(WriteProgress::Pending)
            }
            _ => Err(TransportError::UnknownEffect),
        };
        // One nonblocking write only. No pending queue survives the caller,
        // and a partial or ambiguous write must never be replayed.
        if self.sample()? >= deadline_ms || result.is_err() {
            self.close_local();
            return Err(TransportError::UnknownEffect);
        }
        result
    }
    fn request_close(&mut self) -> Result<(), TransportError> {
        self.close_local();
        Ok(())
    }
    fn closed(&mut self) -> Result<bool, TransportError> {
        // Only this master and its input route; independent supervisor
        // evidence is mandatory for all slave handles and tree absence.
        Ok(self.file.is_none())
    }
}
