use std::mem::size_of;
use windows::{
    Win32::System::RemoteDesktop::{
        ProcessIdToSessionId, WTS_SESSIONSTATE_UNLOCK, WTSActive, WTSFreeMemory,
        WTSGetActiveConsoleSessionId, WTSINFOEXW, WTSQuerySessionInformationW, WTSSessionInfoEx,
    },
    core::PWSTR,
};

fn allowed_session(own: u32, active: u32, reported: u32, connected: bool, flags: i32) -> bool {
    own != 0
        && active != u32::MAX
        && own == active
        && reported == own
        && connected
        && flags == WTS_SESSIONSTATE_UNLOCK as i32
}

struct SessionBuffer(PWSTR);
impl Drop for SessionBuffer {
    fn drop(&mut self) {
        // SAFETY: the buffer is owned by WTSQuerySessionInformationW.
        if !self.0.is_null() {
            unsafe { WTSFreeMemory(self.0.0.cast()) };
        }
    }
}

pub fn require_console() -> Result<(), String> {
    let mut own = 0u32;
    // SAFETY: own is a valid out pointer for the current PID.
    unsafe { ProcessIdToSessionId(std::process::id(), &mut own) }
        .map_err(|_| "Windows session unavailable")?;
    let active = unsafe { WTSGetActiveConsoleSessionId() };
    if own == 0 || active == u32::MAX || own != active {
        return Err("active local console session required".into());
    }
    let mut buffer = SessionBuffer(PWSTR::null());
    let mut bytes = 0u32;
    // SAFETY: WTS owns the returned allocation; RAII releases it, including on error.
    unsafe { WTSQuerySessionInformationW(None, own, WTSSessionInfoEx, &mut buffer.0, &mut bytes) }
        .map_err(|_| "Windows session state unavailable")?;
    if buffer.0.is_null() || (bytes as usize) < size_of::<WTSINFOEXW>() {
        return Err("Windows session state incomplete".into());
    }
    // SAFETY: the checked buffer holds a WTSINFOEXW from the documented WTS query.
    // Only session metadata is inspected; no user/domain name is exposed or stored.
    let info = unsafe { &*buffer.0.0.cast::<WTSINFOEXW>() };
    if info.Level != 1 {
        return Err("unsupported Windows session information level".into());
    }
    let state = unsafe { &info.Data.WTSInfoExLevel1 };
    if !allowed_session(
        own,
        active,
        state.SessionId,
        state.SessionState == WTSActive,
        state.SessionFlags,
    ) {
        return Err("unlocked active local console session required".into());
    }
    Ok(())
}

pub fn require_default_desktop() -> Result<(), String> {
    use windows::Win32::{Foundation::HANDLE, System::StationsAndDesktops::*};
    require_console()?;
    // SAFETY: only inspect the name of the input desktop; never switch to it or request write access.
    unsafe {
        let desktop = OpenInputDesktop(DESKTOP_CONTROL_FLAGS(0), false, DESKTOP_READOBJECTS)
            .map_err(|_| "default interactive desktop unavailable")?;
        let mut name = [0u16; 64];
        let read = GetUserObjectInformationW(
            HANDLE(desktop.0),
            UOI_NAME,
            Some(name.as_mut_ptr().cast()),
            std::mem::size_of_val(&name) as u32,
            None,
        );
        let _ = CloseDesktop(desktop);
        let end = name.iter().position(|c| *c == 0).unwrap_or(name.len());
        if read.is_err() || !String::from_utf16_lossy(&name[..end]).eq_ignore_ascii_case("default")
        {
            return Err("default interactive desktop unavailable".into());
        }
    }
    Ok(())
}

pub fn require_standard_token() -> Result<(), String> {
    use windows::Win32::{
        Foundation::{CloseHandle, HANDLE},
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };
    // SAFETY: query only the current process token for one fixed-size structure; close the opened handle on both query outcomes.
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)
            .map_err(|_| "cannot verify host privileges")?;
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0;
        let result = GetTokenInformation(
            token,
            TokenElevation,
            Some((&mut elevation as *mut TOKEN_ELEVATION).cast()),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        let _ = CloseHandle(token);
        if result.is_err() || size != size_of::<TOKEN_ELEVATION>() as u32 {
            return Err("cannot verify host privileges".into());
        }
        if elevation.TokenIsElevated != 0 {
            return Err("start RemoteDesk Host without administrator privileges".into());
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn unlocked_console_only() {
        assert!(allowed_session(1, 1, 1, true, 1));
        for (own, active, reported, connected, flags) in [
            (0, 0, 0, true, 1),
            (1, u32::MAX, 1, true, 1),
            (1, 2, 1, true, 1),
            (1, 1, 2, true, 1),
            (1, 1, 1, false, 1),
            (1, 1, 1, true, 0),
            (1, 1, 1, true, -1),
        ] {
            assert!(!allowed_session(own, active, reported, connected, flags));
        }
    }
}
