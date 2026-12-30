//! Optional per-user sign-in trigger. The Run entry remains the user's preference.
use super::*;
use windows::{
    Win32::{
        Security::{Authorization::ConvertSidToStringSidW, *},
        System::{Com::*, TaskScheduler::*, Threading::*, Variant::VARIANT},
    },
    core::{BSTR, Interface, PWSTR, Result},
};

pub(super) const ARGS: &str = "--background --login";

fn sid() -> Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token)?;
        let mut buf = [0usize; 64];
        let result = GetTokenInformation(
            token,
            TokenUser,
            Some(buf.as_mut_ptr().cast()),
            size_of_val(&buf) as u32,
            &mut 0,
        );
        let _ = CloseHandle(token);
        result?;
        let mut str_sid = PWSTR::null();
        ConvertSidToStringSidW((*buf.as_ptr().cast::<TOKEN_USER>()).User.Sid, &mut str_sid)?;
        let value = str_sid.to_string();
        let _ = LocalFree(Some(HLOCAL(str_sid.0.cast())));
        Ok(value?)
    }
}

fn xml(user: &str, path: &str) -> String {
    let path = path
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    format!(
        r#"<Task version="1.2" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
    <RegistrationInfo><Description>Start WinIsland at sign-in when Launch at login is on.</Description></RegistrationInfo>
    <Triggers><LogonTrigger><UserId>{user}</UserId></LogonTrigger></Triggers>
    <Principals><Principal id="User"><UserId>{user}</UserId><LogonType>InteractiveToken</LogonType>
    <RunLevel>LeastPrivilege</RunLevel></Principal></Principals>
    <Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit></Settings>
    <Actions Context="User"><Exec><Command>{path}</Command><Arguments>{ARGS}</Arguments></Exec></Actions></Task>"#
    )
}

fn configure(path: &str, remove: bool, suffix: &str) -> Result<()> {
    let user = sid()?;
    let name = BSTR::from(format!("WinIsland - Launch at login ({user}){suffix}"));
    unsafe {
        let service: ITaskService = CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER)?;
        let empty = VARIANT::default();
        service.Connect(&empty, &empty, &empty, &empty)?;
        let folder = service.GetFolder(&BSTR::from("\\"))?;
        let flags = match folder.GetTask(&name) {
            Ok(task) => {
                let actions = task.Definition()?.Actions()?;
                let exec: IExecAction = actions.get_Item(1)?.cast()?;
                let mut program = BSTR::default();
                let mut args = BSTR::default();
                exec.Path(&mut program)?;
                exec.Arguments(&mut args)?;
                let mut count = 0;
                actions.Count(&mut count)?;
                if count != 1
                    || String::from_utf16_lossy(&args) != ARGS
                    || !String::from_utf16_lossy(&program).eq_ignore_ascii_case(path)
                {
                    return Ok(());
                }
                if remove {
                    return folder.DeleteTask(&name, 0);
                }
                TASK_UPDATE
            }
            Err(_) if remove => return Ok(()),
            Err(_) => TASK_CREATE,
        };
        folder.RegisterTask(
            &name,
            &BSTR::from(xml(&user, path)),
            flags.0,
            &empty,
            &empty,
            TASK_LOGON_INTERACTIVE_TOKEN,
            &empty,
        )?;
    }
    Ok(())
}

// A stale task must not start a previous installation or undo a Startup Apps opt-out.
pub fn allowed() -> bool {
    let Ok(exe) = std::env::current_exe() else {
        return false;
    };
    let expected = format!("\"{}\" {ARGS}", exe.display());
    let mut command = vec![0u16; expected.encode_utf16().count() + 1];
    let mut approved = [0u8; 32];
    unsafe {
        if RegGetValueW(
            HKEY_CURRENT_USER,
            RUN,
            w!("WinIslandCompanion"),
            RRF_RT_REG_SZ,
            None,
            Some(command.as_mut_ptr().cast()),
            Some(&mut ((command.len() * 2) as u32)),
        ) != ERROR_SUCCESS
            || !String::from_utf16_lossy(&command[..command.len() - 1])
                .eq_ignore_ascii_case(&expected)
        {
            return false;
        }
        let key =
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Explorer\\StartupApproved\\Run");
        [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE]
            .into_iter()
            .all(|root| {
                let status = RegGetValueW(
                    root,
                    key,
                    w!("WinIslandCompanion"),
                    RRF_RT_REG_BINARY,
                    None,
                    Some(approved.as_mut_ptr().cast()),
                    Some(&mut (approved.len() as u32)),
                );
                status == ERROR_FILE_NOT_FOUND
                    || (status == ERROR_SUCCESS && matches!(approved[0], 2 | 6))
            })
    }
}

// Both the sign-in task and the slower Run fallback may fire. Remember a
// successful start for this logon even after the user quits the process.
pub fn first_launch() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return true;
        }
        let mut stats = TOKEN_STATISTICS::default();
        let result = GetTokenInformation(
            token,
            TokenStatistics,
            Some((&raw mut stats).cast()),
            size_of::<TOKEN_STATISTICS>() as u32,
            &mut 0,
        );
        let _ = CloseHandle(token);
        if result.is_err() {
            return true;
        }
        let id = stats.AuthenticationId;
        let path = HSTRING::from(format!(
            r"Volatile Environment\WinIsland-{:08x}{:08x}",
            id.HighPart, id.LowPart
        ));
        let mut key = HKEY::default();
        let mut how = REG_CREATE_KEY_DISPOSITION::default();
        if RegCreateKeyExW(
            HKEY_CURRENT_USER,
            &path,
            None,
            None,
            REG_OPTION_VOLATILE,
            KEY_QUERY_VALUE,
            None,
            &mut key,
            Some(&mut how),
        ) != ERROR_SUCCESS
        {
            return true;
        }
        let _ = RegCloseKey(key);
        how == REG_CREATED_NEW_KEY
    }
}

pub fn sync(remove: bool) {
    if let Ok(exe) = std::env::current_exe()
        && let Some(path) = exe.to_str()
        && (remove || allowed())
    {
        unsafe {
            if CoInitializeEx(None, COINIT_APARTMENTTHREADED).is_ok() {
                let _ = configure(path, remove, "");
                CoUninitialize();
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn task_is_interactive_and_battery_friendly() {
        let task = xml("S-1-2-3", r"C:\Me & You\WinIsland.exe");
        assert!(task.contains(r"C:\Me &amp; You\WinIsland.exe"));
        assert_eq!(task.matches("<UserId>S-1-2-3</UserId>").count(), 2);
        assert!(task.contains("LeastPrivilege") && task.contains("InteractiveToken"));
        assert!(task.contains("<DisallowStartIfOnBatteries>false"));
        assert!(!task.contains("<Delay>"));
    }

    #[test]
    #[ignore = "Registers and removes a temporary per-user test task"]
    fn task_roundtrip() -> Result<()> {
        let path = std::env::current_exe().unwrap();
        let suffix = format!(" QA {}", std::process::id());
        unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()? };
        let run = || configure(path.to_str().unwrap(), false, &suffix);
        run()?;
        let result = run();
        configure(path.to_str().unwrap(), true, &suffix)?;
        unsafe { CoUninitialize() };
        result
    }
}
