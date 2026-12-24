use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

use serde_json::json;
use tauri::{AppHandle, Emitter};

use crate::clash::{spawn_traffic_thread, ClashClient};
use crate::config;
use crate::models::{AppConfig, ConnectionInfo, PingInfo, Profile, StatusInfo};
use crate::ping;
use crate::singbox::SingBox;
use crate::store::Store;

#[derive(Default)]
pub struct TrafficState {
    pub up_speed: u64,
    pub down_speed: u64,
}

struct Workers {
    running: Arc<AtomicBool>,
    handles: Vec<JoinHandle<()>>,
}

pub struct Core {
    store: Store,
    singbox: SingBox,
    data_dir: std::path::PathBuf,
    log_path: std::path::PathBuf,
    status: Mutex<StatusInfo>,
    ping: Mutex<PingInfo>,
    traffic: Mutex<TrafficState>,
    connections: Mutex<Vec<ConnectionInfo>>,
    server: Mutex<Option<(String, u16)>>,
    connected_at: Mutex<Option<std::time::SystemTime>>,
    workers: Mutex<Option<Workers>>,
}

impl Core {
    pub fn new(data_dir: std::path::PathBuf, resource_dir: std::path::PathBuf) -> Self {
        let cfg = Store::new(data_dir.clone()).load();
        // Миграция прокси-переменных: дописываем GitHub в NO_PROXY,
        // чтобы проверка обновлений ходила напрямую при выключенном VPN.
        // Пишем только если значения отличаются: на каждый запуск не
        // нужно трогать реестр и рассылать WM_SETTINGCHANGE (это блокирующий
        // broadcast по всем окнам — причина AppHang с Wallpaper Engine).
        if !crate::winutil::opencode_proxy_env_matches(cfg.settings.mixed_port) {
            let _ = crate::winutil::set_opencode_proxy_env(cfg.settings.mixed_port);
        }
        let singbox = SingBox::new(
            data_dir.clone(),
            resource_dir,
            cfg.settings.mixed_port,
            cfg.settings.clash_port,
        );
        let server = profile_server(&cfg);
        let store = Store::new(data_dir.clone());
        let log_path = data_dir.join("app.log");
        let core = Self {
            store,
            singbox,
            data_dir,
            log_path,
            status: Mutex::new(StatusInfo::default()),
            ping: Mutex::new(PingInfo::default()),
            traffic: Mutex::new(TrafficState::default()),
            connections: Mutex::new(Vec::new()),
            server: Mutex::new(server),
            connected_at: Mutex::new(None),
            workers: Mutex::new(None),
        };
        // Метка запуска: какой exe и pid. Если чёрный экран из-за второго
        // экземпляра (блокировка профиля WebView), это будет видно в логе.
        core.log(&format!(
            "start pid={} exe={}",
            std::process::id(),
            std::env::current_exe()
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_else(|_| "?".into())
        ));
        core
    }

    pub fn is_binary_available(&self) -> bool {
        self.singbox.is_available()
    }

    pub fn is_admin() -> bool {
        crate::winutil::is_admin()
    }

    /// Строка в app.log с меткой времени (диагностика зависаний/чёрного окна).
    fn log(&self, msg: &str) {
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let line = format!("[{ts}] {msg}\n");
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log_path)
            .and_then(|mut f| {
                use std::io::Write as _;
                f.write_all(line.as_bytes())
            });
    }

    // ---------- профиль ----------

    pub fn app_config(&self) -> AppConfig {
        self.store.load()
    }

    pub fn set_profile_vless(&self, link: &str) -> Result<(), String> {
        let p = crate::vless::parse_vless(link)?;
        let mut cfg = self.store.load();
        cfg.profile = Some(Profile::Vless(p.clone()));
        self.store.save(&cfg)?;
        *self.server.lock().unwrap() = Some((p.host.clone(), p.port));
        Ok(())
    }

    pub fn set_profile_json(&self, raw: &str) -> Result<(), String> {
        config::validate_json_config(raw)?;
        let mut cfg = self.store.load();
        cfg.profile = Some(Profile::Json(raw.to_string()));
        self.store.save(&cfg)?;
        if let Some(addr) = json_profile_server(raw) {
            *self.server.lock().unwrap() = Some(addr);
        }
        Ok(())
    }

    pub fn clear_profile(&self) -> Result<(), String> {
        let mut cfg = self.store.load();
        cfg.profile = None;
        self.store.save(&cfg)?;
        *self.server.lock().unwrap() = None;
        Ok(())
    }

    pub fn profile_summary(&self) -> Option<serde_json::Value> {
        match &self.store.load().profile {
            Some(Profile::Vless(p)) => Some(json!({
                "kind": "vless",
                "name": p.name,
                "server": format!("{}:{}", p.host, p.port),
                "security": p.security,
                "network": p.network,
                "raw": crate::vless::to_link(p),
            })),
            Some(Profile::Json(raw)) => Some(json!({
                "kind": "json",
                "name": "JSON-конфиг",
                "raw": raw,
            })),
            None => None,
        }
    }

    // ---------- резервная копия ----------

    /// Сохраняет весь конфиг (подключение, правила, сайты) в JSON-файл
    /// в папке «Загрузки» и возвращает путь к нему.
    pub fn export_backup(&self) -> Result<String, String> {
        let cfg = self.store.load();
        let raw = serde_json::to_string_pretty(&cfg)
            .map_err(|e| format!("Ошибка сериализации: {e}"))?;
        let dir = std::env::var_os("USERPROFILE")
            .map(std::path::PathBuf::from)
            .map(|p| p.join("Downloads"))
            .filter(|p| p.is_dir())
            .unwrap_or_else(|| self.data_dir.clone());
        std::fs::create_dir_all(&dir)
            .map_err(|e| format!("Не удалось создать папку: {e}"))?;
        let path = dir.join(format!("CustomVPN-backup-{}.json", timestamp_slug()));
        std::fs::write(&path, raw)
            .map_err(|e| format!("Не удалось сохранить профиль: {e}"))?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Восстанавливает конфиг из JSON-файла резервной копии.
    pub fn import_backup(&self, raw: &str) -> Result<(), String> {
        let cfg: AppConfig = serde_json::from_str(raw)
            .map_err(|e| format!("Некорректный файл профиля: {e}"))?;
        self.store.save(&cfg)?;
        *self.server.lock().unwrap() = profile_server(&cfg);
        if self.status.lock().unwrap().connected {
            self.apply_rules_now()?;
        }
        Ok(())
    }

    // ---------- правила ----------

    pub fn add_domain_rule(&self, domain: &str, action: &str) -> Result<(), String> {
        let domain = domain.trim().to_lowercase();
        if domain.is_empty() {
            return Err("Домен не может быть пустым".into());
        }
        let mut cfg = self.store.load();
        let list = match action {
            "proxy" => &mut cfg.rules.domain_proxy,
            "direct" => &mut cfg.rules.domain_direct,
            _ => return Err("Неизвестное действие правила".into()),
        };
        if !list.contains(&domain) {
            list.push(domain);
        }
        self.store.save(&cfg)
    }

    pub fn remove_domain_rule(&self, domain: &str, action: &str) -> Result<(), String> {
        let mut cfg = self.store.load();
        let list = match action {
            "proxy" => &mut cfg.rules.domain_proxy,
            "direct" => &mut cfg.rules.domain_direct,
            _ => return Err("Неизвестное действие правила".into()),
        };
        list.retain(|d| d != domain);
        self.store.save(&cfg)
    }

    pub fn rules(&self) -> crate::models::Rules {
        self.store.load().rules
    }

    /// Добавляет правило по имени процесса (например «Telegram.exe»).
    /// Применяется сразу, если VPN подключён.
    pub fn add_process_rule(&self, name: &str, action: &str) -> Result<(), String> {
        let name = name.trim();
        if name.is_empty() {
            return Err("Имя процесса не может быть пустым".into());
        }
        let mut cfg = self.store.load();
        let list = match action {
            "proxy" => &mut cfg.rules.process_proxy,
            "direct" => &mut cfg.rules.process_direct,
            _ => return Err("Неизвестное действие правила".into()),
        };
        if !list.iter().any(|n| n == name) {
            list.push(name.to_string());
        }
        self.persist(cfg)
    }

    pub fn remove_process_rule(&self, name: &str, action: &str) -> Result<(), String> {
        let mut cfg = self.store.load();
        let list = match action {
            "proxy" => &mut cfg.rules.process_proxy,
            "direct" => &mut cfg.rules.process_direct,
            _ => return Err("Неизвестное действие правила".into()),
        };
        list.retain(|n| n != name);
        self.persist(cfg)
    }

    /// Переключатель пресета сайта. Если VPN подключён — применяет новые
    /// правила сразу (перезапуск sing-box с обновлённым конфигом).
    pub fn set_preset_site(&self, id: &str, enabled: bool) -> Result<(), String> {
        let mut cfg = self.store.load();
        cfg.preset_sites.set_enabled(id, enabled);
        self.persist(cfg)
    }

    /// Удаляет пресетный сайт из списка (можно вернуть restore_preset_sites).
    pub fn delete_preset_site(&self, id: &str) -> Result<(), String> {
        let mut cfg = self.store.load();
        cfg.preset_sites.set_deleted(id, true);
        self.persist(cfg)
    }

    /// Возвращает удалённые пресетные сайты.
    pub fn restore_preset_sites(&self) -> Result<(), String> {
        let mut cfg = self.store.load();
        cfg.preset_sites.restore_all();
        self.persist(cfg)
    }

    pub fn set_preset_site_include_subdomains(&self, id: &str, include: bool) -> Result<(), String> {
        let mut cfg = self.store.load();
        cfg.preset_sites.set_include_subdomains(id, include);
        self.persist(cfg)
    }

    /// Добавляет поддомен к пресетному сайту.
    pub fn add_preset_site_subdomain(&self, id: &str, subdomain: &str) -> Result<(), String> {
        let sub = parse_site_domain(subdomain)?;
        let def = config::PRESET_SITES
            .iter()
            .find(|p| p.id == id)
            .ok_or("Сайт не найден")?;
        if def.domains.contains(&sub.as_str()) {
            return Err("Это основной домен сайта".into());
        }
        let mut cfg = self.store.load();
        if cfg.preset_sites.state(id).subdomains.iter().any(|d| d == &sub) {
            return Err(format!("Поддомен {sub} уже добавлен"));
        }
        // поддомен не должен дублировать другие сайты
        if cfg.custom_sites.iter().any(|s| {
            s.domain == sub || s.subdomains.iter().any(|d| d == &sub)
        }) {
            return Err(format!("Сайт {sub} уже добавлен"));
        }
        for ps in config::PRESET_SITES {
            if ps.id == id {
                continue;
            }
            let st = cfg.preset_sites.state(ps.id);
            if st.deleted {
                continue;
            }
            if ps.domains.contains(&sub.as_str())
                || st.subdomains.iter().any(|d| d == &sub)
            {
                return Err(format!("Сайт {sub} уже есть в списке сайтов"));
            }
        }
        cfg.preset_sites.add_subdomain(id, sub.clone());
        self.persist(cfg)
    }

    pub fn remove_preset_site_subdomain(&self, id: &str, subdomain: &str) -> Result<(), String> {
        let mut cfg = self.store.load();
        cfg.preset_sites.remove_subdomain(id, subdomain);
        self.persist(cfg)
    }

    /// Скрывает/показывает название и адрес сайта (глазик). Сохраняется,
    /// но не влияет на маршрутизацию — перезапуск VPN не требуется.
    pub fn set_site_hidden(&self, kind: &str, id: &str, hidden: bool) -> Result<(), String> {
        let mut cfg = self.store.load();
        match kind {
            "preset" => cfg.preset_sites.set_hidden(id, hidden),
            "custom" => {
                let site = cfg
                    .custom_sites
                    .iter_mut()
                    .find(|s| s.id == id)
                    .ok_or("Сайт не найден")?;
                site.hidden = hidden;
            }
            _ => return Err("Неизвестный тип сайта".into()),
        }
        self.persist_quiet(cfg)
    }

    /// Добавляет пользовательский сайт-переключатель из ссылки или домена.
    /// Дубли (включая стандартные сайты и их поддомены) отклоняются
    /// с понятной ошибкой — она показывается баннером сверху.
    pub fn add_custom_site(&self, link: &str) -> Result<(), String> {
        let domain = parse_site_domain(link)?;
        let mut cfg = self.store.load();
        if cfg
            .custom_sites
            .iter()
            .any(|s| s.domain == domain || s.subdomains.iter().any(|d| d == &domain))
        {
            return Err(format!("Сайт {domain} уже добавлен"));
        }
        for ps in config::PRESET_SITES {
            let st = cfg.preset_sites.state(ps.id);
            if st.deleted {
                continue;
            }
            if ps.domains.contains(&domain.as_str())
                || st.subdomains.iter().any(|d| d == &domain)
            {
                return Err(format!("Сайт {domain} уже есть в списке сайтов"));
            }
        }
        let id = format!(
            "c{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0)
        );
        cfg.custom_sites.push(crate::models::CustomSite {
            id,
            label: domain.clone(),
            domain,
            enabled: true,
            include_subdomains: true,
            subdomains: Vec::new(),
            hidden: false,
        });
        self.persist(cfg)
    }

    pub fn remove_custom_site(&self, id: &str) -> Result<(), String> {
        let mut cfg = self.store.load();
        cfg.custom_sites.retain(|s| s.id != id);
        self.persist(cfg)
    }

    pub fn set_custom_site(&self, id: &str, enabled: bool) -> Result<(), String> {
        let mut cfg = self.store.load();
        let site = cfg
            .custom_sites
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or("Сайт не найден")?;
        site.enabled = enabled;
        self.persist(cfg)
    }

    /// Добавляет поддомен к пользовательскому сайту. Переключатель сайта
    /// распространяется и на добавленные поддомены.
    pub fn add_custom_site_subdomain(&self, id: &str, subdomain: &str) -> Result<(), String> {
        let sub = parse_site_domain(subdomain)?;
        let mut cfg = self.store.load();
        // поддомен не должен дублировать другие сайты (проверки до
        // изменяемого заимствования)
        if cfg.custom_sites.iter().any(|s| {
            s.id != id && (s.domain == sub || s.subdomains.iter().any(|d| d == &sub))
        }) {
            return Err(format!("Сайт {sub} уже добавлен"));
        }
        for ps in config::PRESET_SITES {
            let st = cfg.preset_sites.state(ps.id);
            if st.deleted {
                continue;
            }
            if ps.domains.contains(&sub.as_str())
                || st.subdomains.iter().any(|d| d == &sub)
            {
                return Err(format!("Сайт {sub} уже есть в списке сайтов"));
            }
        }
        let site = cfg
            .custom_sites
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or("Сайт не найден")?;
        if sub == site.domain {
            return Err("Это основной домен сайта".into());
        }
        if site.subdomains.iter().any(|d| d == &sub) {
            return Err(format!("Поддомен {sub} уже добавлен"));
        }
        site.subdomains.push(sub);
        self.persist(cfg)
    }

    /// Добавляет несколько доменов за один проход: одна запись в конфиг и
    /// один перезапуск sing-box вместо серии последовательных добавлений.
    /// Уже существующие и конфликтующие домены пропускаются.
    pub fn add_site_subdomains(
        &self,
        kind: &str,
        id: &str,
        domains: &[String],
    ) -> Result<usize, String> {
        let mut cfg = self.store.load();
        let mut added = 0usize;
        match kind {
            "preset" => {
                let def = config::PRESET_SITES
                    .iter()
                    .find(|p| p.id == id)
                    .ok_or("Сайт не найден")?;
                for raw in domains {
                    let Ok(sub) = parse_site_domain(raw) else {
                        continue;
                    };
                    if def.domains.contains(&sub.as_str()) {
                        continue;
                    }
                    if cfg
                        .preset_sites
                        .state(id)
                        .subdomains
                        .iter()
                        .any(|d| d == &sub)
                    {
                        continue;
                    }
                    if cfg
                        .custom_sites
                        .iter()
                        .any(|s| s.domain == sub || s.subdomains.iter().any(|d| d == &sub))
                    {
                        continue;
                    }
                    let mut duplicate = false;
                    for ps in config::PRESET_SITES {
                        if ps.id == id {
                            continue;
                        }
                        let st = cfg.preset_sites.state(ps.id);
                        if st.deleted {
                            continue;
                        }
                        if ps.domains.contains(&sub.as_str())
                            || st.subdomains.iter().any(|d| d == &sub)
                        {
                            duplicate = true;
                            break;
                        }
                    }
                    if duplicate {
                        continue;
                    }
                    cfg.preset_sites.add_subdomain(id, sub);
                    added += 1;
                }
            }
            "custom" => {
                if !cfg.custom_sites.iter().any(|s| s.id == id) {
                    return Err("Сайт не найден".into());
                }
                for raw in domains {
                    let Ok(sub) = parse_site_domain(raw) else {
                        continue;
                    };
                    if cfg.custom_sites.iter().any(|s| {
                        s.id != id && (s.domain == sub || s.subdomains.iter().any(|d| d == &sub))
                    }) {
                        continue;
                    }
                    let mut duplicate = false;
                    for ps in config::PRESET_SITES {
                        let st = cfg.preset_sites.state(ps.id);
                        if st.deleted {
                            continue;
                        }
                        if ps.domains.contains(&sub.as_str())
                            || st.subdomains.iter().any(|d| d == &sub)
                        {
                            duplicate = true;
                            break;
                        }
                    }
                    if duplicate {
                        continue;
                    }
                    let site = cfg
                        .custom_sites
                        .iter_mut()
                        .find(|s| s.id == id)
                        .ok_or("Сайт не найден")?;
                    if sub == site.domain || site.subdomains.iter().any(|d| d == &sub) {
                        continue;
                    }
                    site.subdomains.push(sub);
                    added += 1;
                }
            }
            _ => return Err("Неизвестный тип сайта".into()),
        }
        if added > 0 {
            self.persist(cfg)?;
        }
        Ok(added)
    }

    pub fn remove_custom_site_subdomain(&self, id: &str, subdomain: &str) -> Result<(), String> {
        let mut cfg = self.store.load();
        let site = cfg
            .custom_sites
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or("Сайт не найден")?;
        site.subdomains.retain(|d| d != subdomain);
        self.persist(cfg)
    }

    /// Переключает, покрывает ли правило сайта все его поддомены
    /// (domain_suffix) или только точный домен (domain).
    pub fn set_custom_site_include_subdomains(&self, id: &str, include: bool) -> Result<(), String> {
        let mut cfg = self.store.load();
        let site = cfg
            .custom_sites
            .iter_mut()
            .find(|s| s.id == id)
            .ok_or("Сайт не найден")?;
        site.include_subdomains = include;
        self.persist(cfg)
    }

    fn persist(&self, cfg: crate::models::AppConfig) -> Result<(), String> {
        self.store.save(&cfg)?;
        if self.status.lock().unwrap().connected {
            self.apply_rules_now()?;
        }
        Ok(())
    }

    /// Сохраняет конфиг без перезапуска sing-box (для изменений, не влияющих
    /// на маршрутизацию — например, скрытие названия сайта).
    fn persist_quiet(&self, cfg: crate::models::AppConfig) -> Result<(), String> {
        self.store.save(&cfg)
    }

    fn apply_rules_now(&self) -> Result<(), String> {
        let cfg = self.store.load();
        let built = config::build_singbox_config(&cfg)?;
        self.singbox.start(&built)
    }

    // ---------- подключение ----------

    pub fn connect(self: &Arc<Self>, app: &AppHandle) -> Result<(), String> {
        if self.status.lock().unwrap().connected {
            return Err("Уже подключено".into());
        }
        self.log("connect: start");
        let cfg = self.store.load();
        let built = config::build_singbox_config(&cfg)?;
        if let Err(e) = self.singbox.start(&built) {
            self.log(&format!("connect: singbox failed: {e}"));
            return Err(e);
        }

        self.start_workers(app.clone());

        let (name, server) = match &cfg.profile {
            Some(Profile::Vless(p)) => (p.name.clone(), format!("{}:{}", p.host, p.port)),
            Some(Profile::Json(_)) => ("JSON-конфиг".into(), "по конфигу".into()),
            None => ("-".into(), "-".into()),
        };
        *self.status.lock().unwrap() = StatusInfo {
            running: true,
            connected: true,
            profile_name: Some(name),
            server: Some(server),
            error: None,
        };
        *self.connected_at.lock().unwrap() = Some(std::time::SystemTime::now());
        self.emit_status(app);
        self.log("connect: ok");
        Ok(())
    }

    pub fn disconnect(self: &Arc<Self>, app: &AppHandle) {
        self.log("disconnect");
        self.stop_workers();
        self.singbox.stop();
        *self.connected_at.lock().unwrap() = None;
        *self.status.lock().unwrap() = StatusInfo::default();
        self.connections.lock().unwrap().clear();
        self.emit_status(app);
    }

    pub fn get_status(&self) -> StatusInfo {
        self.status.lock().unwrap().clone()
    }

    pub fn get_ping(&self) -> PingInfo {
        self.ping.lock().unwrap().clone()
    }

    pub fn get_traffic(&self) -> (u64, u64) {
        let t = self.traffic.lock().unwrap();
        (t.up_speed, t.down_speed)
    }

    /// Последний снимок активных соединений (обновляется фоновым потоком).
    pub fn get_connections(&self) -> Vec<ConnectionInfo> {
        self.connections.lock().unwrap().clone()
    }

    /// Завершает осиротевшие sing-box с нашим конфигом.
    pub fn cleanup_orphans(&self) {
        self.singbox.kill_stale();
    }

    /// Время начала подключения в unix-миллисекундах (None, если не подключено).
    pub fn connected_since_ms(&self) -> Option<u64> {
        self.connected_at
            .lock()
            .unwrap()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_millis() as u64)
    }

    // ---------- потоки ----------

    fn start_workers(self: &Arc<Self>, app: AppHandle) {
        self.stop_workers();
        let running = Arc::new(AtomicBool::new(true));

        let mut handles: Vec<JoinHandle<()>> = Vec::new();

        // трафик
        let core = self.clone();
        let app_t = app.clone();
        let clash_port = self.singbox.clash_port();
        handles.push(spawn_traffic_thread(
            clash_port,
            running.clone(),
            move |up, down| {
                {
                    let mut t = core.traffic.lock().unwrap();
                    t.up_speed = up;
                    t.down_speed = down;
                }
                let _ = app_t.emit("traffic", json!({ "up": up, "down": down }));
            },
        ));

        // соединения (для вкладки мониторинга)
        let core = self.clone();
        let app_c = app.clone();
        let r_conn = running.clone();
        handles.push(std::thread::spawn(move || {
            while r_conn.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(1));
                if !r_conn.load(Ordering::Relaxed) {
                    break;
                }
                let list = ClashClient::new(core.singbox.clash_port()).connections();
                *core.connections.lock().unwrap() = list.clone();
                let _ = app_c.emit("connections", &list);
            }
        }));

        // пинг
        let core = self.clone();
        let app_p = app.clone();
        let mixed_port = self.singbox.mixed_port();
        let r_ping = running.clone();
        handles.push(std::thread::spawn(move || {
            while r_ping.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(4));
                if !r_ping.load(Ordering::Relaxed) {
                    break;
                }
                let (host, port) = core
                    .server
                    .lock()
                    .unwrap()
                    .clone()
                    .unwrap_or_else(|| (String::new(), 0));
                let server_ms = if host.is_empty() {
                    None
                } else {
                    ping::server_connect_ms(&host, port)
                };
                let latency_ms = ping::proxy_latency_ms(mixed_port);
                let info = PingInfo {
                    server_ms,
                    latency_ms,
                    error: None,
                };
                *core.ping.lock().unwrap() = info.clone();
                let _ = app_p.emit("ping", &info);
            }
        }));

        // статус
        let core = self.clone();
        let app_s = app.clone();
        let r_status = running.clone();
        handles.push(std::thread::spawn(move || {
            while r_status.load(Ordering::Relaxed) {
                std::thread::sleep(Duration::from_secs(2));
                if !r_status.load(Ordering::Relaxed) {
                    break;
                }
                let alive =
                    core.singbox.is_running() && ClashClient::new(core.singbox.clash_port()).alive();
                let mut st = core.status.lock().unwrap();
                let changed = st.connected != alive;
                st.connected = alive;
                st.running = alive;
                drop(st);
                if changed {
                    core.emit_status(&app_s);
                }
            }
        }));

        *self.workers.lock().unwrap() = Some(Workers { running, handles });
    }

    fn stop_workers(&self) {
        if let Some(workers) = self.workers.lock().unwrap().take() {
            workers.running.store(false, Ordering::Relaxed);
            for h in workers.handles {
                let _ = h.join();
            }
        }
    }

    fn emit_status(&self, app: &AppHandle) {
        let st = self.status.lock().unwrap().clone();
        let _ = app.emit("status", &st);
    }
}

fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = (z - era * 146_097) as u64;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe as i64 + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn timestamp_slug() -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let days = secs / 86_400;
    let rem = secs.rem_euclid(86_400);
    let (y, m, d) = civil_from_days(days);
    format!(
        "{y:04}-{m:02}-{d:02}_{:02}{:02}{:02}",
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

fn profile_server(cfg: &AppConfig) -> Option<(String, u16)> {
    match &cfg.profile {
        Some(Profile::Vless(p)) => Some((p.host.clone(), p.port)),
        Some(Profile::Json(raw)) => json_profile_server(raw),
        None => None,
    }
}

fn json_profile_server(raw: &str) -> Option<(String, u16)> {
    let v: serde_json::Value = serde_json::from_str(raw).ok()?;
    let outbounds = v.get("outbounds")?.as_array()?;
    let first = outbounds.first()?;
    let host = first.get("server")?.as_str()?.to_string();
    let port = first.get("server_port")?.as_u64()? as u16;
    Some((host, port))
}

/// Извлекает базовый домен из ссылки или имени хоста (без схемы и «www.»).
fn parse_site_domain(link: &str) -> Result<String, String> {
    let mut input = link.trim().to_string();
    if !input.contains("://") {
        input = format!("https://{input}");
    }
    let url = url::Url::parse(&input)
        .map_err(|_| String::from("Не удалось распознать адрес сайта"))?;
    let host = url
        .host_str()
        .ok_or_else(|| String::from("В адресе нет домена"))?
        .to_lowercase();
    let domain = host.strip_prefix("www.").unwrap_or(&host).to_string();
    if domain.is_empty() {
        return Err(String::from("В адресе нет домена"));
    }
    Ok(domain)
}

#[cfg(test)]
mod tests {
    use super::parse_site_domain;

    #[test]
    fn parses_full_url() {
        assert_eq!(
            parse_site_domain("https://www.netflix.com/watch/123").unwrap(),
            "netflix.com"
        );
        assert_eq!(parse_site_domain("https://rutracker.org/forum/").unwrap(), "rutracker.org");
    }

    #[test]
    fn parses_bare_domain() {
        assert_eq!(parse_site_domain("netflix.com").unwrap(), "netflix.com");
        assert_eq!(parse_site_domain(" www.reddit.com ").unwrap(), "reddit.com");
    }

    #[test]
    fn rejects_garbage() {
        assert!(parse_site_domain("не адрес").is_err());
        assert!(parse_site_domain("").is_err());
    }

    fn test_core() -> (std::sync::Arc<super::Core>, std::path::PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "customvpn-dup-test-{}-{nanos}",
            std::process::id()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let core = std::sync::Arc::new(super::Core::new(dir.clone(), dir.clone()));
        (core, dir)
    }

    #[test]
    fn rejects_duplicate_sites() {
        let (core, dir) = test_core();
        // instagram уже есть в стандартных сайтах — дубль отклоняется
        assert!(core.add_custom_site("https://www.instagram.com/").is_err());
        // новый сайт добавляется один раз
        assert!(core.add_custom_site("https://example.com").is_ok());
        assert!(core.add_custom_site("example.com").is_err());
        assert!(core
            .add_custom_site("https://sub.example.com/page")
            .is_ok());
        // поддомен существующего сайта — тоже дубль
        let id = core
            .app_config()
            .custom_sites
            .iter()
            .find(|s| s.domain == "example.com")
            .unwrap()
            .id
            .clone();
        assert!(core.add_custom_site_subdomain(&id, "sub.example.com").is_err());
        assert!(core.add_custom_site_subdomain(&id, "instagram.com").is_err());
        // удалённый стандартный сайт можно добавить заново
        assert!(core.delete_preset_site("instagram").is_ok());
        assert!(core.add_custom_site("https://www.instagram.com/").is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }
}