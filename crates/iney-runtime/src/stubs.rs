//! Cross-platform architectural stubs for Windows (IOCP), macOS (kqueue), and Android (`ALooper`).

use std::io;
use std::sync::Arc;
use std::time::Duration;

use crate::{Event, Interest, RawSource, ReactorKind, Token, WakeBackend, WakerHandle};

struct StubWaker;
impl WakeBackend for StubWaker {
    fn wake(&self) {}
}

/// Placeholder reactor for non-Linux targets until their native backends are implemented.
#[derive(Debug, Default)]
pub struct StubReactor;

impl StubReactor {
    pub fn new() -> io::Result<Self> {
        Ok(Self)
    }

    pub fn kind(&self) -> ReactorKind {
        ReactorKind::Stub
    }

    pub fn waker(&self) -> WakerHandle {
        WakerHandle {
            inner: Arc::new(StubWaker),
        }
    }

    pub fn register(
        &mut self,
        _fd: RawSource,
        _token: Token,
        _interest: Interest,
    ) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "platform reactor backend not yet implemented for this OS",
        ))
    }

    pub fn modify(&mut self, _fd: RawSource, _token: Token, _interest: Interest) -> io::Result<()> {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "platform reactor backend not yet implemented for this OS",
        ))
    }

    pub fn deregister(&mut self, _fd: RawSource, _token: Token) -> io::Result<()> {
        Ok(())
    }

    pub fn poll(
        &mut self,
        _events: &mut Vec<Event>,
        timeout: Option<Duration>,
    ) -> io::Result<bool> {
        if let Some(t) = timeout {
            std::thread::sleep(t);
        }
        Ok(false)
    }
}
