//! Claude Code and everything it started, ended together: the commands it
//! left running and the agents' own, which outlive it otherwise.

use std::process::{Child, Command};

/// Has `command` start what it runs apart from this program's own, where
/// the system needs that for the whole of it to be ended later.
pub(crate) fn apart(command: &mut Command) {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // A group of its own, which is what `Tree::end` ends.
        command.process_group(0);
    }
    #[cfg(not(unix))]
    let _ = command;
}

/// A program just started, with all it goes on to start. Dropped, they are
/// ended; on Windows they are ended too when this program ends, however it
/// does.
pub(crate) struct Tree {
    #[cfg(windows)]
    job: windows_sys::Win32::Foundation::HANDLE,
    #[cfg(unix)]
    group: libc::pid_t,
}
// The handle is the system's, and is used from any thread.
unsafe impl Send for Tree {}
unsafe impl Sync for Tree {}

impl Tree {
    /// `child` as it has just started, before it has started anything.
    #[cfg(windows)]
    pub(crate) fn of(child: &Child) -> std::io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        use windows_sys::Win32::{Foundation::CloseHandle, System::JobObjects::*};
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(std::io::Error::last_os_error());
            }
            let tree = Self { job };
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&raw const limits).cast(),
                size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            if set == 0 || AssignProcessToJobObject(job, child.as_raw_handle().cast()) == 0 {
                let error = std::io::Error::last_os_error();
                // Nothing is in it: closing it ends nothing.
                CloseHandle(job);
                std::mem::forget(tree);
                return Err(error);
            }
            Ok(tree)
        }
    }
    #[cfg(unix)]
    pub(crate) fn of(child: &Child) -> std::io::Result<Self> {
        Ok(Self {
            group: child.id() as libc::pid_t,
        })
    }

    /// Ends them all now.
    pub(crate) fn end(&self) {
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::System::JobObjects::TerminateJobObject(self.job, 1);
        }
        #[cfg(unix)]
        unsafe {
            libc::kill(-self.group, libc::SIGKILL);
        }
    }
}
impl Drop for Tree {
    fn drop(&mut self) {
        self.end();
        #[cfg(windows)]
        unsafe {
            windows_sys::Win32::Foundation::CloseHandle(self.job);
        }
    }
}
