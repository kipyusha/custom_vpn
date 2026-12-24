mod clash;
mod commands;
mod config;
mod core;
mod models;
mod ping;
mod singbox;
mod store;
mod vless;
mod winutil;

use std::sync::Arc;

use core::Core;
use tauri::{
    menu::{Menu, MenuItemBuilder, PredefinedMenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, RunEvent, WindowEvent,
};

/// Перестраивает меню трея и подсказку под текущее состояние
/// (подключено/отключено, окно видно/скрыто).
pub fn sync_tray(app: &AppHandle) {
    let connected = app
        .try_state::<Arc<Core>>()
        .map(|c| c.get_status().connected)
        .unwrap_or(false);
    let visible = app
        .get_webview_window("main")
        .and_then(|w| w.is_visible().ok())
        .unwrap_or(false);
    if let Some(tray) = app.tray_by_id("main") {
        let _ = tray.set_tooltip(Some(format!(
            "CustomVPN — {}",
            if connected { "подключено" } else { "отключено" }
        )));
        if let Ok(menu) = build_tray_menu(app, connected, visible) {
            let _ = tray.set_menu(Some(menu));
        }
    }
}

fn build_tray_menu(
    app: &AppHandle,
    connected: bool,
    visible: bool,
) -> tauri::Result<Menu<tauri::Wry>> {
    let show = MenuItemBuilder::with_id(
        "show",
        if visible { "Скрыть" } else { "Показать" },
    )
    .build(app)?;
    let connect = MenuItemBuilder::with_id(
        "connect",
        if connected { "Отключить" } else { "Подключить" },
    )
    .build(app)?;
    let update = MenuItemBuilder::with_id("update", "Проверить обновления").build(app)?;
    let reload =
        MenuItemBuilder::with_id("reload", "Перезагрузить окно").build(app)?;
    let quit = MenuItemBuilder::with_id("quit", "Выход").build(app)?;
    let sep = PredefinedMenuItem::separator(app)?;
    Menu::with_items(app, &[&show, &connect, &update, &reload, &sep, &quit])
}

fn force_show_window<R: tauri::Runtime>(w: &tauri::WebviewWindow<R>) {
    let _ = w.unminimize();
    let _ = w.show();
    let _ = w.set_focus();
}

fn reveal_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        force_show_window(&w);
    }
    sync_tray(app);
}

fn toggle_main_window(app: &AppHandle) {
    if let Some(w) = app.get_webview_window("main") {
        let minimized = w.is_minimized().unwrap_or(false);
        if w.is_visible().unwrap_or(false) && !minimized {
            let _ = w.hide();
        } else {
            force_show_window(&w);
        }
    }
    sync_tray(app);
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Лекарство от случайного чёрного окна: отключаем GPU-ускорение
    // WebView2 до его инициализации. Наш интерфейс лёгкий (текст/SVG),
    // программный рендеринг тянет без потерь, зато драйверы видеокарт
    // больше не роняют рендер. Второй флаг чинит чёрный контент на
    // отдельных Intel/AMD-драйверах и под RDP.
    if std::env::var_os("WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS").is_none() {
        std::env::set_var(
            "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS",
            "--disable-gpu --disable-gpu-compositing",
        );
    }
    // Старые сборки CustomVPN используют стандартный профиль WebView2.
    // Отдельный профиль позволяет окну открыться, даже если старая версия
    // всё ещё висит в трее.
    #[cfg(windows)]
    if std::env::var_os("WEBVIEW2_USER_DATA_FOLDER").is_none() {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let dir = std::path::PathBuf::from(local)
                .join("com.customvpn.app")
                .join("EBWebView2");
            if std::fs::create_dir_all(&dir).is_ok() {
                std::env::set_var("WEBVIEW2_USER_DATA_FOLDER", dir);
            }
        }
    }
    let builder = tauri::Builder::default()
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_process::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_single_instance::init(|app, _args, _cwd| {
            // Второй запуск (например, портабл + установленная версия):
            // вместо нового окна показываем уже открытое.
            reveal_main_window(app);
        }))
        .setup(|app| {
            let data_dir = app.path().app_data_dir()?;
            let resource_dir = app.path().resource_dir()?;
            std::fs::create_dir_all(&data_dir)?;
            let core = Arc::new(Core::new(data_dir, resource_dir));
            app.manage(core);
            // Иконка в трее с меню. Окно при старте показывается как обычно.
            if let Some(icon) = app.default_window_icon().cloned() {
                let menu = build_tray_menu(app.handle(), false, true)?;
                let _tray = TrayIconBuilder::with_id("main")
                    .icon(icon)
                    .tooltip("CustomVPN — отключено")
                    .menu(&menu)
                    .show_menu_on_left_click(false)
                    .on_menu_event(|app, event| {
                        match event.id().as_ref() {
                            "show" => toggle_main_window(app),
                            "connect" => {
                                if let Some(core) = app.try_state::<Arc<Core>>() {
                                    if core.get_status().connected {
                                        core.disconnect(app);
                                    } else if let Err(e) = core.connect(app) {
                                        reveal_main_window(app);
                                        let _ = app.emit("tray-error", e);
                                    }
                                }
                                sync_tray(app);
                            }
                            "update" => {
                                let _ = app.emit("check-updates", ());
                            }
                            "reload" => {
                                // Лекарство от чёрного/зависшего окна без перезапуска:
                                // перезагружаем webview и показываем окно.
                                if let Some(w) = app.get_webview_window("main") {
                                    let _ = w.reload();
                                    let _ = w.show();
                                    let _ = w.set_focus();
                                }
                                sync_tray(app);
                            }
                            "quit" => {
                                app.exit(0);
                            }
                            _ => {}
                        }
                    })
                    .on_tray_icon_event(|tray, event| {
                        if let TrayIconEvent::Click {
                            button: MouseButton::Left,
                            button_state: MouseButtonState::Up,
                            ..
                        } = event
                        {
                            toggle_main_window(tray.app_handle());
                        }
                    })
                    .build(app)?;
            }
            // Если процесс запущен скрыто (bat/лаунчер), первый show может
            // быть проигнорирован — повторяем после инициализации окна.
            let handle = app.handle().clone();
            std::thread::spawn(move || {
                std::thread::sleep(std::time::Duration::from_millis(1200));
                reveal_main_window(&handle);
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // Крестик сворачивает в трей, а не закрывает приложение.
            // Выход — через пункт «Выход» в меню иконки трея.
            if let WindowEvent::CloseRequested { api, .. } = event {
                let _ = window.hide();
                api.prevent_close();
                let app = window.app_handle();
                let _ = app.emit("tray-minimized", ());
                sync_tray(app);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::app_state,
            commands::set_profile_vless,
            commands::set_profile_json,
            commands::clear_profile,
            commands::connect,
            commands::disconnect,
            commands::get_rules,
            commands::add_domain_rule,
            commands::remove_domain_rule,
            commands::add_process_rule,
            commands::remove_process_rule,
            commands::set_preset_site,
            commands::delete_preset_site,
            commands::restore_preset_sites,
            commands::set_preset_site_include_subdomains,
            commands::add_preset_site_subdomain,
            commands::remove_preset_site_subdomain,
            commands::set_site_hidden,
            commands::add_custom_site,
            commands::add_site_subdomains,
            commands::remove_custom_site,
            commands::set_custom_site,
            commands::add_custom_site_subdomain,
            commands::remove_custom_site_subdomain,
            commands::set_custom_site_include_subdomains,
            commands::get_status,
            commands::get_ping,
            commands::get_connections,
            commands::cleanup_orphans,
            commands::refresh_tray,
            commands::get_opencode_proxy_env,
            commands::set_opencode_proxy_env,
            commands::clear_opencode_proxy_env,
            commands::set_autostart,
            commands::list_running_apps,
            commands::pick_application,
            commands::export_config_backup,
            commands::import_config_backup,
        ]);

    builder
        .build(tauri::generate_context!())
        .expect("error while running tauri application")
        .run(|app_handle, event| match event {
            RunEvent::Ready => reveal_main_window(app_handle),
            RunEvent::Exit => {
                if let Some(core) = app_handle.try_state::<Arc<Core>>() {
                    core.disconnect(app_handle);
                }
            }
            _ => {}
        });
}