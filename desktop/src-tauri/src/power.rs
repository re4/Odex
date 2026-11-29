//! Keep the machine awake while threads run (the display may still turn off).

use std::sync::Mutex;

#[cfg(windows)]
mod imp {
    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::System::Power::{
        PowerClearRequest, PowerCreateRequest, PowerRequestSystemRequired, PowerSetRequest,
    };
    use windows::Win32::System::Threading::{POWER_REQUEST_CONTEXT_SIMPLE_STRING, REASON_CONTEXT, REASON_CONTEXT_0};

    pub struct Guard(HANDLE);
    // SAFETY: a power request handle may be used and closed from any thread.
    unsafe impl Send for Guard {}

    pub fn acquire() -> Option<Guard> {
        let mut reason: Vec<u16> = "Odex threads are running".encode_utf16().chain(Some(0)).collect();
        let ctx = REASON_CONTEXT {
            Version: 0, // POWER_REQUEST_CONTEXT_VERSION
            Flags: POWER_REQUEST_CONTEXT_SIMPLE_STRING,
            Reason: REASON_CONTEXT_0 { SimpleReasonString: windows::core::PWSTR(reason.as_mut_ptr()) },
        };
        // SAFETY: `ctx` and the string it points at outlive the call.
        unsafe {
            let h = PowerCreateRequest(&ctx).ok()?;
            if PowerSetRequest(h, PowerRequestSystemRequired).is_err() {
                let _ = CloseHandle(h);
                return None;
            }
            Some(Guard(h))
        }
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            // SAFETY: the handle came from PowerCreateRequest and is closed exactly once.
            unsafe {
                let _ = PowerClearRequest(self.0, PowerRequestSystemRequired);
                let _ = CloseHandle(self.0);
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use std::process::{Child, Command, Stdio};

    /// A helper process that holds the inhibitor for as long as it lives.
    pub struct Guard(Child);

    pub fn acquire() -> Option<Guard> {
        let pid = std::process::id().to_string();
        #[cfg(target_os = "macos")]
        let mut cmd = {
            let mut c = Command::new("caffeinate");
            c.args(["-i", "-w", &pid]);
            c
        };
        #[cfg(not(target_os = "macos"))]
        let mut cmd = {
            let mut c = Command::new("systemd-inhibit");
            c.args([
                "--what=idle:sleep",
                "--who=Odex",
                "--why=Threads are running",
                "tail",
                "--pid",
                &pid,
                "-f",
                "/dev/null",
            ]);
            c
        };
        cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok().map(Guard)
    }

    impl Drop for Guard {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

static GUARD: Mutex<Option<imp::Guard>> = Mutex::new(None);

pub fn set_keep_awake(on: bool) {
    let mut g = GUARD.lock().unwrap();
    if on && g.is_none() {
        *g = imp::acquire();
    } else if !on {
        *g = None;
    }
}
