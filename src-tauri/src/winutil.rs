use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, KEY_WRITE};
use winreg::RegKey;
use windows_sys::Win32::Networking::WinInet::{
    InternetSetOptionW, INTERNET_OPTION_REFRESH, INTERNET_OPTION_SETTINGS_CHANGED,
};

const INTERNET_SETTINGS: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Internet Settings";

fn refresh_system_proxy() {
    unsafe {
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_SETTINGS_CHANGED,
            std::ptr::null_mut(),
            0,
        );
        InternetSetOptionW(
            std::ptr::null_mut(),
            INTERNET_OPTION_REFRESH,
            std::ptr::null_mut(),
            0,
        );
    }
}

fn open_settings() -> std::io::Result<RegKey> {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(INTERNET_SETTINGS, KEY_WRITE)
}

pub fn set_system_proxy(host: &str, port: u16) -> Result<(), String> {
    let key = open_settings().map_err(|e| format!("Не удалось открыть реестр прокси: {e}"))?;
    key.set_value("ProxyEnable", &1u32)
        .map_err(|e| format!("Ошибка записи ProxyEnable: {e}"))?;
    key.set_value("ProxyServer", &format!("{host}:{port}"))
        .map_err(|e| format!("Ошибка записи ProxyServer: {e}"))?;
    key.set_value("ProxyOverride", &"<local>")
        .map_err(|e| format!("Ошибка записи ProxyOverride: {e}"))?;
    refresh_system_proxy();
    Ok(())
}

pub fn clear_system_proxy() -> Result<(), String> {
    if let Ok(key) = open_settings() {
        let _ = key.set_value("ProxyEnable", &0u32);
        refresh_system_proxy();
    }
    Ok(())
}

pub fn is_admin() -> bool {
    use windows_sys::Win32::UI::Shell::IsUserAnAdmin;
    unsafe { IsUserAnAdmin() != 0 }
}

const ENV_KEY: &str = "Environment";
// GitHub-хосты в исключениях: проверка обновлений обязана ходить напрямую,
// иначе при выключенном VPN мёртвый локальный прокси роняет запрос.
const NO_PROXY_VAL: &str = "localhost,127.0.0.1,::1,github.com,api.github.com,objects.githubusercontent.com,release-assets.githubusercontent.com";

fn broadcast_env_change() {
    // Broadcast рассылается ВО ВСЕМ окнам системы, которые могут отвечать
    // сколь угодно долго (например, Wallpaper Engine вешает запуск: WER
    // фиксировал AppHang с P6=wallpaper32.exe). Поэтому уходим в фоновой
    // поток: UI-поток больше никогда не ждёт чужие окна.
    std::thread::spawn(|| {
        use windows_sys::Win32::Foundation::{HWND, LPARAM, WPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE,
        };
        unsafe {
            let env_w: Vec<u16> = "Environment\0".encode_utf16().collect();
            SendMessageTimeoutW(
                HWND_BROADCAST as HWND,
                WM_SETTINGCHANGE,
                0 as WPARAM,
                env_w.as_ptr() as LPARAM,
                SMTO_ABORTIFHUNG,
                10_000,
                std::ptr::null_mut(),
            );
        }
    });
}

fn open_env_key(write: bool) -> Result<RegKey, String> {
    let access = if write { KEY_WRITE } else { KEY_READ };
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(ENV_KEY, access)
        .map_err(|e| format!("Не удалось открыть HKCU\\Environment: {e}"))
}

pub fn set_opencode_proxy_env(port: u16) -> Result<(), String> {
    let key = open_env_key(true)?;
    let proxy = format!("http://127.0.0.1:{port}");
    for name in [
        "HTTPS_PROXY",
        "HTTP_PROXY",
        "https_proxy",
        "http_proxy",
    ] {
        key.set_value(name, &proxy)
            .map_err(|e| format!("Ошибка записи {name}: {e}"))?;
    }
    for name in ["NO_PROXY", "no_proxy"] {
        key.set_value(name, &NO_PROXY_VAL)
            .map_err(|e| format!("Ошибка записи {name}: {e}"))?;
    }
    broadcast_env_change();
    Ok(())
}

pub fn clear_opencode_proxy_env() -> Result<(), String> {
    if let Ok(key) = open_env_key(true) {
        for name in [
            "HTTPS_PROXY",
            "HTTP_PROXY",
            "https_proxy",
            "http_proxy",
            "NO_PROXY",
            "no_proxy",
        ] {
            let _ = key.delete_value(name);
        }
        broadcast_env_change();
    }
    Ok(())
}

pub fn get_opencode_proxy_env_status(port: u16) -> bool {
    let expected = format!("http://127.0.0.1:{port}");
    let Ok(key) = open_env_key(false) else {
        return false;
    };
    let check = |name: &str| -> bool {
        key.get_value::<String, _>(name)
            .map(|v| v == expected)
            .unwrap_or(false)
    };
    // считаем включенным если хотя бы HTTPS_PROXY совпадает
    check("HTTPS_PROXY") && check("HTTP_PROXY")
}

const RUN_KEY: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const AUTOSTART_NAME: &str = "CustomVPN";

fn current_exe_quoted() -> Result<String, String> {
    let exe = std::env::current_exe()
        .map_err(|e| format!("Не удалось определить путь приложения: {e}"))?;
    Ok(format!("\"{}\"", exe.to_string_lossy()))
}

/// Включён ли автозапуск при входе в Windows (запись в HKCU\...\Run
/// существует). Не сверяем путь с текущим exe: если приложение перенесли,
/// запись всё равно должна считаться включённой, чтобы её можно было
/// отключить переключателем.
pub fn autostart_enabled() -> bool {
    let Ok(key) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(RUN_KEY, KEY_READ)
    else {
        return false;
    };
    key.get_value::<String, _>(AUTOSTART_NAME).is_ok()
}

pub fn set_autostart(enabled: bool) -> Result<(), String> {
    let key = RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey_with_flags(RUN_KEY, KEY_SET_VALUE)
        .map_err(|e| format!("Не удалось открыть раздел автозапуска: {e}"))?;
    if enabled {
        let exe = current_exe_quoted()?;
        key.set_value(AUTOSTART_NAME, &exe)
            .map_err(|e| format!("Не удалось включить автозапуск: {e}"))?;
    } else {
        match key.delete_value(AUTOSTART_NAME) {
            Ok(()) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(format!("Не удалось отключить автозапуск: {e}")),
        }
    }
    Ok(())
}

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunningApp {
    pub name: String,
    pub path: String,
}

/// Список запущенных пользовательских приложений (кроме системных из
/// каталога Windows и самого CustomVPN) для выбора правила.
pub fn list_running_apps() -> Vec<RunningApp> {
    use std::collections::HashSet;
    use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    let mut apps: Vec<RunningApp> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let current = std::env::current_exe().ok();
    let win_dir = std::env::var_os("SystemRoot")
        .or_else(|| std::env::var_os("WINDIR"))
        .map(|p| std::path::PathBuf::from(p).to_string_lossy().to_lowercase())
        .unwrap_or_else(|| "c:\\windows".into());

    unsafe {
        let snap = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
        if snap == INVALID_HANDLE_VALUE || snap.is_null() {
            return apps;
        }
        let mut entry: PROCESSENTRY32W = std::mem::zeroed();
        entry.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
        let mut ok = Process32FirstW(snap, &mut entry);
        while ok != 0 {
            let handle = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION,
                0,
                entry.th32ProcessID,
            );
            if !handle.is_null() {
                let mut buf = [0u16; 1024];
                let mut len = buf.len() as u32;
                if QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) != 0 {
                    let path = String::from_utf16_lossy(&buf[..len as usize]);
                    let lower = path.to_lowercase();
                    let is_self = current
                        .as_ref()
                        .map(|c| c.to_string_lossy().eq_ignore_ascii_case(&path))
                        .unwrap_or(false);
                    let name = std::path::Path::new(&path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default();
                    if !name.is_empty()
                        && !is_self
                        && !lower.starts_with(&win_dir)
                        && seen.insert(name.to_lowercase())
                    {
                        apps.push(RunningApp { name, path });
                    }
                }
                CloseHandle(handle);
            }
            ok = Process32NextW(snap, &mut entry);
        }
        CloseHandle(snap);
    }
    apps.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    apps
}

/// Открывает системный диалог выбора .exe и возвращает имя файла процесса.
pub fn pick_application() -> Result<Option<String>, String> {
    use windows_sys::Win32::UI::Controls::Dialogs::{
        GetOpenFileNameW, OFN_FILEMUSTEXIST, OFN_NOCHANGEDIR, OFN_PATHMUSTEXIST,
        OPENFILENAMEW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetForegroundWindow;

    let filter: Vec<u16> = "Приложения (*.exe)\0*.exe\0Все файлы (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = "Выберите приложение\0".encode_utf16().collect();
    let mut file_buf = vec![0u16; 32768];
    unsafe {
        let mut ofn: OPENFILENAMEW = std::mem::zeroed();
        ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
        ofn.hwndOwner = GetForegroundWindow();
        ofn.lpstrFilter = filter.as_ptr();
        ofn.lpstrFile = file_buf.as_mut_ptr();
        ofn.nMaxFile = file_buf.len() as u32;
        ofn.lpstrTitle = title.as_ptr();
        ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR;
        if GetOpenFileNameW(&mut ofn) == 0 {
            return Ok(None);
        }
    }
    let len = file_buf.iter().position(|&c| c == 0).unwrap_or(0);
    let path = String::from_utf16_lossy(&file_buf[..len]);
    let name = std::path::Path::new(&path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or_else(|| "Не удалось определить имя приложения".to_string())?;
    Ok(Some(name))
}

/// Точное совпадение всех значений, которые пишет set_opencode_proxy_env.
/// Нужна, чтобы не переписывать реестр и не рассылать broadcast при
/// каждом старте приложения, когда миграция уже выполнена.
pub fn opencode_proxy_env_matches(port: u16) -> bool {
    let expected = format!("http://127.0.0.1:{port}");
    let Ok(key) = open_env_key(false) else {
        return false;
    };
    let check = |name: &str, expected: &str| -> bool {
        key.get_value::<String, _>(name)
            .map(|v| v == expected)
            .unwrap_or(false)
    };
    check("HTTPS_PROXY", &expected)
        && check("HTTP_PROXY", &expected)
        && check("https_proxy", &expected)
        && check("http_proxy", &expected)
        && check("NO_PROXY", NO_PROXY_VAL)
        && check("no_proxy", NO_PROXY_VAL)
}
