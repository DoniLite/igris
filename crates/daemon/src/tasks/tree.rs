//! The process tree of one task: a Job Object on Windows, a process group
//! on Unix.

#[cfg(windows)]
mod platform {
    use std::os::windows::io::AsRawHandle;
    use std::process::{Child, Command};
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE};
    use windows_sys::Win32::System::JobObjects::{
        AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
        JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
        SetInformationJobObject, TerminateJobObject,
    };

    /// A Job Object holding the task and every process it starts. Closing
    /// it, even when the daemon dies, ends them all.
    pub struct Group(HANDLE);

    // The handle is only used through thread-safe Win32 calls.
    unsafe impl Send for Group {}
    unsafe impl Sync for Group {}

    pub fn prepare(_command: &mut Command) {}

    pub fn contain(child: &Child) -> Result<Group, String> {
        // SAFETY: plain Win32 calls on handles this function owns or that
        // `child` keeps open.
        unsafe {
            let job = CreateJobObjectW(std::ptr::null(), std::ptr::null());
            if job.is_null() {
                return Err(format!(
                    "cannot create a job object: {}",
                    std::io::Error::last_os_error()
                ));
            }
            let group = Group(job);
            let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
            limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            let set = SetInformationJobObject(
                job,
                JobObjectExtendedLimitInformation,
                (&limits as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
            );
            // A process the harness starts in the instant before this call
            // escapes the job; harness CLIs start nothing that early.
            if set == 0 || AssignProcessToJobObject(job, child.as_raw_handle() as HANDLE) == 0 {
                return Err(format!(
                    "cannot contain the task's processes: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(group)
        }
    }

    impl Group {
        /// The daemon has no console to send Ctrl-Break through: the caller
        /// ends the tree at once.
        pub fn interrupt(&self) -> bool {
            false
        }

        pub fn terminate(&self) {
            // SAFETY: the handle is open until drop.
            unsafe {
                TerminateJobObject(self.0, 1);
            }
        }
    }

    impl Drop for Group {
        fn drop(&mut self) {
            // SAFETY: closed once, here.
            unsafe {
                CloseHandle(self.0);
            }
        }
    }
}

#[cfg(unix)]
mod platform {
    use std::os::unix::process::CommandExt;
    use std::process::{Child, Command};

    /// The task's process group: the harness leads it, its children join.
    pub struct Group(i32);

    pub fn prepare(command: &mut Command) {
        command.process_group(0);
    }

    pub fn contain(child: &Child) -> Result<Group, String> {
        i32::try_from(child.id())
            .map(Group)
            .map_err(|error| error.to_string())
    }

    impl Group {
        pub fn interrupt(&self) -> bool {
            // SAFETY: signals the group this task leads.
            unsafe { libc::kill(-self.0, libc::SIGTERM) == 0 }
        }

        pub fn terminate(&self) {
            // SAFETY: as above.
            unsafe {
                libc::kill(-self.0, libc::SIGKILL);
            }
        }
    }
}

pub(super) use platform::*;
