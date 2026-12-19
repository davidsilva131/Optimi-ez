#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UiPrivilegeState {
    Unprivileged,
    Elevated,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum UiStartupRefusal {
    Elevated,
    Unknown,
}

const SECURITY_MANDATORY_HIGH_RID: u32 = 0x3000;

impl UiPrivilegeState {
    fn classify(is_elevated: bool, integrity_rid: u32) -> Self {
        if is_elevated || integrity_rid >= SECURITY_MANDATORY_HIGH_RID {
            Self::Elevated
        } else {
            Self::Unprivileged
        }
    }
}

fn classify_token_query(result: Result<(bool, u32), ()>) -> UiPrivilegeState {
    match result {
        Ok((is_elevated, integrity_rid)) => UiPrivilegeState::classify(is_elevated, integrity_rid),
        Err(()) => UiPrivilegeState::Unknown,
    }
}

pub(crate) fn startup_privilege_policy(state: UiPrivilegeState) -> Result<(), UiStartupRefusal> {
    match state {
        UiPrivilegeState::Unprivileged => Ok(()),
        UiPrivilegeState::Elevated => Err(UiStartupRefusal::Elevated),
        UiPrivilegeState::Unknown => Err(UiStartupRefusal::Unknown),
    }
}

pub(crate) fn current_ui_privilege_state() -> UiPrivilegeState {
    #[cfg(windows)]
    {
        windows_probe::current_process_state()
    }
    #[cfg(not(windows))]
    {
        UiPrivilegeState::Unprivileged
    }
}

pub(crate) fn refusal_message(refusal: UiStartupRefusal) -> &'static str {
    match refusal {
        UiStartupRefusal::Elevated => {
            "Optimi-ez was started with administrator privileges. Close this elevated window and start Optimi-ez normally. Elevation is requested only after you explicitly approve an operation that needs the elevated worker."
        }
        UiStartupRefusal::Unknown => {
            "Optimi-ez could not verify that it is running without administrator privileges, so it will not start. Close this window and start Optimi-ez normally. Elevation is requested only after you explicitly approve an operation that needs the elevated worker."
        }
    }
}

pub(crate) fn show_startup_diagnostic(refusal: UiStartupRefusal) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::WindowsAndMessaging::{
            MB_ICONERROR, MB_OK, MB_SETFOREGROUND, MessageBoxW,
        };
        use windows::core::PCWSTR;

        let message: Vec<u16> = refusal_message(refusal)
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let title: Vec<u16> = "Optimi-ez"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let _ = MessageBoxW(
                None,
                PCWSTR(message.as_ptr()),
                PCWSTR(title.as_ptr()),
                MB_OK | MB_ICONERROR | MB_SETFOREGROUND,
            );
        }
    }
    #[cfg(not(windows))]
    {
        eprintln!("{}", refusal_message(refusal));
    }
}

#[cfg(windows)]
mod windows_probe {
    use std::ffi::c_void;
    use std::mem::size_of;

    use windows::Win32::Foundation::{CloseHandle, HANDLE};
    use windows::Win32::Security::{
        GetSidSubAuthority, GetSidSubAuthorityCount, GetTokenInformation, PSID, TOKEN_ELEVATION,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenElevation, TokenIntegrityLevel,
    };
    use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

    use super::UiPrivilegeState;

    pub(super) fn current_process_state() -> UiPrivilegeState {
        let mut token = HANDLE::default();
        if unsafe { OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) }.is_err() {
            return UiPrivilegeState::Unknown;
        }
        let result = query_token(token);
        unsafe {
            let _ = CloseHandle(token);
        }
        super::classify_token_query(result)
    }

    fn query_token(token: HANDLE) -> Result<(bool, u32), ()> {
        let is_elevated = token_elevation(token)?;
        let integrity_rid = token_integrity_rid(token)?;
        Ok((is_elevated, integrity_rid))
    }

    fn token_elevation(token: HANDLE) -> Result<bool, ()> {
        let mut elevation = TOKEN_ELEVATION::default();
        let mut returned = 0u32;
        unsafe {
            GetTokenInformation(
                token,
                TokenElevation,
                Some((&mut elevation as *mut TOKEN_ELEVATION).cast::<c_void>()),
                size_of::<TOKEN_ELEVATION>() as u32,
                &mut returned,
            )
        }
        .map_err(|_| ())?;
        Ok(elevation.TokenIsElevated != 0)
    }

    fn token_integrity_rid(token: HANDLE) -> Result<u32, ()> {
        let mut needed = 0u32;
        let _ = unsafe { GetTokenInformation(token, TokenIntegrityLevel, None, 0, &mut needed) };
        if needed == 0 {
            return Err(());
        }
        let mut buffer = vec![0u8; needed as usize];
        unsafe {
            GetTokenInformation(
                token,
                TokenIntegrityLevel,
                Some(buffer.as_mut_ptr().cast::<c_void>()),
                needed,
                &mut needed,
            )
        }
        .map_err(|_| ())?;
        let integrity = unsafe { &*buffer.as_ptr().cast::<TOKEN_MANDATORY_LABEL>() };
        sid_rid(integrity.Label.Sid)
    }

    fn sid_rid(sid: PSID) -> Result<u32, ()> {
        if sid.0.is_null() {
            return Err(());
        }
        let count = unsafe { *GetSidSubAuthorityCount(sid) };
        if count == 0 {
            return Err(());
        }
        let authority = unsafe { GetSidSubAuthority(sid, u32::from(count) - 1) };
        if authority.is_null() {
            return Err(());
        }
        Ok(unsafe { *authority })
    }
}

#[cfg(test)]
mod tests {
    use super::{
        UiPrivilegeState, UiStartupRefusal, classify_token_query, current_ui_privilege_state,
        startup_privilege_policy,
    };

    #[test]
    fn unprivileged_state_is_allowed() {
        assert_eq!(
            startup_privilege_policy(UiPrivilegeState::Unprivileged),
            Ok(())
        );
    }

    #[test]
    fn elevated_state_is_refused() {
        assert_eq!(
            startup_privilege_policy(UiPrivilegeState::Elevated),
            Err(UiStartupRefusal::Elevated)
        );
    }

    #[test]
    fn unknown_state_is_refused() {
        assert_eq!(
            startup_privilege_policy(UiPrivilegeState::Unknown),
            Err(UiStartupRefusal::Unknown)
        );
    }

    #[test]
    fn filtered_administrator_token_is_unprivileged() {
        assert_eq!(
            UiPrivilegeState::classify(false, 0x2000),
            UiPrivilegeState::Unprivileged
        );
        assert_eq!(
            UiPrivilegeState::classify(false, 0x2100),
            UiPrivilegeState::Unprivileged
        );
    }

    #[test]
    fn elevated_high_or_system_tokens_are_elevated() {
        assert_eq!(
            UiPrivilegeState::classify(true, 0x2000),
            UiPrivilegeState::Elevated
        );
        assert_eq!(
            UiPrivilegeState::classify(true, 0x3000),
            UiPrivilegeState::Elevated
        );
        assert_eq!(
            UiPrivilegeState::classify(false, 0x3000),
            UiPrivilegeState::Elevated
        );
        assert_eq!(
            UiPrivilegeState::classify(false, 0x4000),
            UiPrivilegeState::Elevated
        );
    }

    #[test]
    fn token_query_failure_is_unknown() {
        assert_eq!(classify_token_query(Err(())), UiPrivilegeState::Unknown);
    }

    #[cfg(windows)]
    #[test]
    fn current_process_probe_returns_a_classified_state() {
        assert_ne!(current_ui_privilege_state(), UiPrivilegeState::Unknown);
    }
}
