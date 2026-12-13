//! Win32 read-only process queries through WinSafe's RAII handle wrapper.
//! No inherited handles, debugger privilege, process termination or WMI.
//! All queries target a single held process object, not repeated PID opens.
use super::{Error, ProcessRef, ProcessState, Sample};
use std::{
    fs,
    path::{Path, PathBuf},
};
use winsafe::{self as w, co, prelude::*};

fn query_error(e: co::ERROR) -> Error {
    if e == co::ERROR::ACCESS_DENIED {
        Error::Denied
    } else if e == co::ERROR::INVALID_PARAMETER {
        Error::Missing
    } else {
        Error::Io
    }
}
fn canonical(path: &Path) -> Result<PathBuf, Error> {
    if !path.is_absolute() || path.as_os_str().len() > 32768 {
        return Err(Error::Invalid);
    }
    fs::canonicalize(path).map_err(|e| match e.kind() {
        std::io::ErrorKind::PermissionDenied => Error::Denied,
        std::io::ErrorKind::NotFound => Error::Missing,
        _ => Error::Io,
    })
}
/// Retain a single query/synchronize-only process object. The closure owns
/// the WinSafe RAII guard, so neither the raw HANDLE nor PID re-open is
/// exposed to callers. It never grants access to terminate or duplicate.
pub struct Retained {
    expected: ProcessRef,
    query: Box<dyn Fn(Option<&Path>) -> Result<Sample, Error>>,
}
impl Retained {
    pub fn open(expected: &ProcessRef, executable: Option<&Path>) -> Result<Self, Error> {
        if expected.pid == 0 || expected.start_identity == 0 {
            return Err(Error::Invalid);
        }
        let query = open_query(expected.pid)?;
        let result = Self {
            expected: expected.clone(),
            query,
        };
        result.require_alive(executable)?;
        Ok(result)
    }
    pub fn process(&self) -> &ProcessRef {
        &self.expected
    }
    pub fn sample(&self, executable: Option<&Path>) -> Result<Sample, Error> {
        let sample = (self.query)(executable)?;
        if sample.process != self.expected {
            return Err(Error::Changed);
        }
        Ok(sample)
    }
    pub fn require_alive(&self, executable: Option<&Path>) -> Result<(), Error> {
        if self.sample(executable)?.state != ProcessState::RunningOrSleeping {
            return Err(Error::Changed);
        }
        Ok(())
    }
}

pub(super) fn sample(pid: u32, executable: Option<&Path>) -> Result<Sample, Error> {
    open_query(pid)?(executable)
}
fn open_query(pid: u32) -> Result<Box<dyn Fn(Option<&Path>) -> Result<Sample, Error>>, Error> {
    if pid == 0 {
        return Err(Error::Invalid);
    }
    // INVALID_PARAMETER also covers some system processes: Missing means
    // not observed, never an assertion of death or authority to release.
    let handle = w::HPROCESS::OpenProcess(
        co::PROCESS::QUERY_LIMITED_INFORMATION | co::PROCESS::SYNCHRONIZE,
        false,
        pid,
    )
    .map_err(query_error)?;
    Ok(Box::new(move |executable: Option<&Path>| {
        if handle.GetProcessId().map_err(query_error)? != pid {
            return Err(Error::Changed);
        }
        let (creation, _, _, _) = handle.GetProcessTimes().map_err(query_error)?;
        let start_identity = u64::from(creation);
        if start_identity == 0 {
            return Err(Error::Invalid);
        }
        if let Some(expected) = executable {
            let expected = canonical(expected)?;
            let image = handle
                .QueryFullProcessImageName(co::PROCESS_NAME::WIN32)
                .map_err(query_error)?;
            let image = canonical(Path::new(&image))?;
            // Strict canonical path equality can reject valid case aliases. It
            // does not establish identity of loaded image bytes, signer or ACL.
            if image != expected || !fs::metadata(&expected).map_err(|_| Error::Io)?.is_file() {
                return Err(Error::Changed);
            }
        }
        // Do not infer liveness from STILL_ACTIVE: 259 can also be an exit code.
        let state = match handle.WaitForSingleObject(Some(0)).map_err(query_error)? {
            co::WAIT::OBJECT_0 => ProcessState::ZombieOrDead,
            co::WAIT::TIMEOUT => ProcessState::RunningOrSleeping,
            _ => return Err(Error::Io),
        };
        let (again, _, _, _) = handle.GetProcessTimes().map_err(query_error)?;
        if u64::from(again) != start_identity {
            return Err(Error::Changed);
        }
        Ok(Sample {
            process: ProcessRef {
                pid,
                start_identity,
            },
            state,
        })
    }))
}
