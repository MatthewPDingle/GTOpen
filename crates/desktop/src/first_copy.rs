//! One GTOpen at a time on Windows.
//!
//! Two named objects last as long as the app is open. The installer looks for
//! the first (`AppMutex` in installer/windows.iss) so that it never replaces a
//! running GTOpen. A second copy rings the other, and the first shows its page.

use windows_sys::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{GetLastError, ERROR_ALREADY_EXISTS, HANDLE, WAIT_OBJECT_0},
        System::Threading::{CreateEventW, CreateMutexW, SetEvent, WaitForSingleObject, INFINITE},
    },
};

const RUNNING: PCWSTR = w!("GTOpen-running");
const OPENED_AGAIN: PCWSTR = w!("GTOpen-opened-again");

pub struct FirstCopy {
    bell: HANDLE,
}

impl FirstCopy {
    /// `None` when GTOpen runs already; that copy has been told to show its page.
    pub fn claim() -> Option<FirstCopy> {
        // SAFETY: both names are constant, NUL-terminated strings. The handles
        // are not closed: they are to last until the program ends.
        unsafe {
            let bell = CreateEventW(std::ptr::null(), 0, 0, OPENED_AGAIN);
            CreateMutexW(std::ptr::null(), 0, RUNNING);
            if GetLastError() == ERROR_ALREADY_EXISTS {
                SetEvent(bell);
                return None;
            }
            Some(FirstCopy { bell })
        }
    }

    /// Calls `show` whenever GTOpen is opened again, until it returns false.
    pub fn when_opened_again(self, show: impl Fn() -> bool + Send + 'static) {
        let bell = self.bell as usize;
        std::thread::spawn(move || {
            // SAFETY: the event's handle stays open for the program's life.
            while unsafe { WaitForSingleObject(bell as HANDLE, INFINITE) } == WAIT_OBJECT_0 {
                if !show() {
                    break;
                }
            }
        });
    }
}
