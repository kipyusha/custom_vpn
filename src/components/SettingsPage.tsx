import { useRef, useState } from "react";
import type { ChangeEvent } from "react";
import { revealItemInDir } from "@tauri-apps/plugin-opener";
import type { AppState } from "../lib/api";
import ghostLogo from "../assets/ghost.png";
import { BlurIp } from "./BlurIp";
import { Icon, type IconName } from "./icons";
import { Toggle } from "./Toggle";

type SettingsSection =
  | "autostart"
  | "profile"
  | "backup"
  | "opencode"
  | "updates";

const SECTIONS: { id: SettingsSection; label: string; icon: IconName }[] = [
  { id: "autostart", label: "Автозапуск", icon: "zap" },
  { id: "profile", label: "Профиль и подключение", icon: "link" },
  { id: "backup", label: "Резервная копия", icon: "cloud" },
  { id: "opencode", label: "OpenCode Desktop", icon: "terminal" },
  { id: "updates", label: "Обновления", icon: "refresh" },
];

async function copyText(text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    return true;
  } catch {
    try {
      const ta = document.createElement("textarea");
      ta.value = text;
      ta.style.position = "fixed";
      ta.style.opacity = "0";
      document.body.appendChild(ta);
      ta.select();
      const ok = document.execCommand("copy");
      document.body.removeChild(ta);
      return ok;
    } catch {
      return false;
    }
  }
}

export function SettingsPage({
  state,
  appVersion,
  proxyEnvOn,
  busy,
  onRefreshProxyEnv,
  onEnableProxyEnv,
  onDisableProxyEnv,
  onCheckUpdates,
  checkingUpdate,
  onEditProfile,
  onToggleAutostart,
  onExportBackup,
  onImportBackup,
}: {
  state: AppState;
  appVersion: string | null;
  proxyEnvOn: boolean | null;
  busy: boolean;
  onRefreshProxyEnv: () => void;
  onEnableProxyEnv: () => void;
  onDisableProxyEnv: () => void;
  onCheckUpdates: () => void;
  checkingUpdate: boolean;
  onEditProfile: () => void;
  onToggleAutostart: () => void;
  onExportBackup: () => Promise<string | null>;
  onImportBackup: (raw: string) => Promise<boolean>;
}) {
  const [section, setSection] = useState<SettingsSection>("autostart");
  const [copied, setCopied] = useState(false);
  const [linkShown, setLinkShown] = useState(false);
  const [backupPath, setBackupPath] = useState<string | null>(null);
  const [exporting, setExporting] = useState(false);
  const [importing, setImporting] = useState(false);
  const fileRef = useRef<HTMLInputElement>(null);

  const profile = state.profile;
  const rawLink = profile?.raw ?? null;
  const activeSites =
    state.customSites.filter((s) => s.enabled).length +
    state.presetStates.filter((s) => s.enabled && !s.deleted).length;
  const totalRules =
    state.rules.processProxy.length + state.rules.processDirect.length;

  const copyLink = async () => {
    if (!rawLink) return;
    if (await copyText(rawLink)) {
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    }
  };

  const handleExport = async () => {
    setExporting(true);
    try {
      const path = await onExportBackup();
      if (path) setBackupPath(path);
    } finally {
      setExporting(false);
    }
  };

  const handleImport = async (e: ChangeEvent<HTMLInputElement>) => {
    const file = e.target.files?.[0];
    e.target.value = "";
    if (!file) return;
    if (
      !window.confirm(
        "Заменить текущее подключение, сайты и правила данными из файла?",
      )
    ) {
      return;
    }
    setImporting(true);
    try {
      const text = await file.text();
      const ok = await onImportBackup(text);
      if (ok) setBackupPath(null);
    } finally {
      setImporting(false);
    }
  };

  return (
    <div className="page">
      <header className="page-head">
        <div>
          <h1>Настройки</h1>
          <p>Автозапуск, профиль подключения, резервная копия и диагностика.</p>
        </div>
      </header>

      <div className="settings-tabs" role="tablist" aria-label="Разделы настроек">
        {SECTIONS.map((s) => (
          <button
            key={s.id}
            type="button"
            role="tab"
            aria-selected={section === s.id}
            className={`settings-tab ${section === s.id ? "active" : ""}`}
            onClick={() => setSection(s.id)}
          >
            <Icon name={s.icon} size={16} />
            <span>{s.label}</span>
          </button>
        ))}
      </div>

      <section className="card settings-panel" role="tabpanel">
        {section === "autostart" && (
          <>
            <div className="card-head">
              <div className="card-title-row">
                <span className="section-icon">
                  <Icon name="zap" size={18} />
                </span>
                <h2>Автозапуск</h2>
              </div>
              <span className={`tag ${state.autostart ? "on" : "off"}`}>
                {state.autostart ? "включён" : "выключен"}
              </span>
            </div>
            <div className="autostart-row">
              <div>
                <span className="setting-label">
                  Запускать CustomVPN при входе в Windows
                </span>
                <span className="setting-hint">
                  Приложение стартует автоматически после входа в систему и
                  остаётся в трее.
                </span>
              </div>
              <Toggle
                checked={state.autostart}
                onChange={onToggleAutostart}
                disabled={busy}
                label="Автозапуск при входе в Windows"
              />
            </div>
          </>
        )}

        {section === "profile" && (
          <>
            <div className="card-head">
              <div className="card-title-row">
                <span className="section-icon">
                  <Icon name="link" size={18} />
                </span>
                <h2>Профиль и подключение</h2>
              </div>
              {profile && (
                <span className="tag on">
                  {profile.kind === "vless" ? "VLESS" : "JSON"}
                </span>
              )}
            </div>

            {rawLink ? (
              <>
                <div className="profile-meta">
                  <div>
                    <span className="setting-hint">Профиль</span>
                    <span className="profile-meta-value">{profile?.name}</span>
                  </div>
                  {profile?.server && (
                    <div>
                      <span className="setting-hint">Сервер</span>
                      <BlurIp
                        value={profile.server}
                        className="profile-meta-value"
                      />
                    </div>
                  )}
                  {profile?.security && (
                    <div>
                      <span className="setting-hint">Шифрование</span>
                      <span className="profile-meta-value">
                        {profile.security}
                      </span>
                    </div>
                  )}
                </div>
                <pre
                  className={`code-block link-code ${linkShown ? "shown" : "ip-blur"}`}
                  onClick={() => setLinkShown((v) => !v)}
                  title={
                    linkShown
                      ? "Нажмите, чтобы скрыть адрес сервера"
                      : "Нажмите, чтобы показать ссылку"
                  }
                >
                  {rawLink}
                </pre>
                <div className="button-row">
                  <button
                    className="btn primary"
                    onClick={copyLink}
                    disabled={busy}
                  >
                    <Icon name={copied ? "check" : "copy"} size={15} />
                    {copied ? "Скопировано" : "Скопировать ссылку"}
                  </button>
                  <button
                    className="btn ghost"
                    onClick={onEditProfile}
                    disabled={busy}
                  >
                    <Icon name="route" size={15} />
                    Изменить профиль
                  </button>
                </div>
                <p className="fine-print">
                  Ссылку можно скопировать и вставить в другой клиент или
                  сохранить как резервную копию.
                </p>
              </>
            ) : (
              <div className="profile-empty">
                <p className="card-text">
                  Профиль не добавлен. Вставьте ссылку vless:// или JSON-конфиг
                  sing-box, чтобы подключиться.
                </p>
                <div className="button-row">
                  <button
                    className="btn primary"
                    onClick={onEditProfile}
                    disabled={busy}
                  >
                    <Icon name="plus" size={15} />
                    Добавить профиль
                  </button>
                </div>
              </div>
            )}
          </>
        )}

        {section === "backup" && (
          <>
            <div className="card-head">
              <div className="card-title-row">
                <span className="section-icon">
                  <Icon name="cloud" size={18} />
                </span>
                <h2>Резервная копия</h2>
              </div>
            </div>
            <p className="card-text">
              Сохраняет профиль подключения, добавленные сайты, доменные и
              процессные правила в один JSON-файл. Его можно загрузить обратно
              после переустановки.
            </p>
            <div className="settings-rows">
              <SettingRow
                label="Подключение"
                value={profile ? profile.name || "задано" : "не задано"}
                tone={profile ? "ok" : "warn"}
              />
              <SettingRow
                label="Активные сайты"
                value={String(activeSites)}
                hint="включённые сайты и поддомены"
              />
              <SettingRow
                label="Правила"
                value={String(totalRules)}
                hint="приложения"
              />
            </div>
            <div className="button-row">
              <button
                className="btn primary"
                onClick={handleExport}
                disabled={busy || exporting}
              >
                <Icon name="download" size={15} />
                {exporting ? "Сохранение…" : "Скачать профиль"}
              </button>
              <button
                className="btn ghost"
                onClick={() => fileRef.current?.click()}
                disabled={busy || importing}
              >
                <Icon name="upload" size={15} />
                {importing ? "Загрузка…" : "Загрузить из файла"}
              </button>
              <input
                ref={fileRef}
                type="file"
                accept=".json,application/json"
                className="file-input-hidden"
                onChange={handleImport}
              />
            </div>
            {backupPath && (
              <div className="backup-saved">
                <span className="setting-hint">Сохранено: {backupPath}</span>
                <button
                  className="link-btn"
                  onClick={() => revealItemInDir(backupPath).catch(() => {})}
                >
                  <Icon name="folder" size={14} />
                  Показать в папке
                </button>
              </div>
            )}
          </>
        )}

        {section === "opencode" && (
          <>
            <div className="card-head">
              <div className="card-title-row">
                <span className="section-icon">
                  <Icon name="terminal" size={18} />
                </span>
                <h2>OpenCode Desktop</h2>
              </div>
              <span className={`tag ${proxyEnvOn ? "on" : "off"}`}>
                {proxyEnvOn == null
                  ? "…"
                  : proxyEnvOn
                    ? "включено"
                    : "выключено"}
              </span>
            </div>
            <p className="card-text">
              Прописывает системные переменные <code>HTTPS_PROXY</code> и{" "}
              <code>NO_PROXY</code>, чтобы OpenCode Desktop и Muse Spark ходили
              через VPN. После включения перезапустите OpenCode.
            </p>
            <pre className="code-block">{`$env:HTTPS_PROXY="http://127.0.0.1:${state.settings.mixedPort}"
$env:HTTP_PROXY="http://127.0.0.1:${state.settings.mixedPort}"
$env:NO_PROXY="localhost,127.0.0.1,::1"`}</pre>
            <div className="button-row">
              {!proxyEnvOn ? (
                <button
                  className="btn primary"
                  onClick={onEnableProxyEnv}
                  disabled={busy}
                >
                  Включить прокси
                </button>
              ) : (
                <button
                  className="btn ghost"
                  onClick={onDisableProxyEnv}
                  disabled={busy}
                >
                  Выключить
                </button>
              )}
              <button
                className="btn ghost"
                onClick={onRefreshProxyEnv}
                disabled={busy}
              >
                <Icon name="refresh" size={15} />
                Обновить статус
              </button>
            </div>
            <p className="fine-print">
              Пишет в HKCU\Environment и отправляет WM_SETTINGCHANGE.
            </p>
          </>
        )}

        {section === "updates" && (
          <>
            <div className="card-head">
              <div className="card-title-row">
                <span className="section-icon">
                  <Icon name="refresh" size={18} />
                </span>
                <h2>Обновления</h2>
              </div>
            </div>
            <div className="settings-rows">
              <SettingRow
                label="Текущая версия"
                value={appVersion ? `v${appVersion}` : "—"}
                hint="установленная сборка"
              />
              <SettingRow
                label="Автопроверка"
                value="каждые 6 часов"
                hint="и при запуске приложения"
              />
            </div>
            <div className="button-row">
              <button
                className="btn primary"
                onClick={onCheckUpdates}
                disabled={checkingUpdate}
              >
                <Icon name="refresh" size={15} />
                {checkingUpdate ? "Проверка…" : "Проверить обновления"}
              </button>
            </div>
          </>
        )}
      </section>

      <section className="card settings-panel about-card">
        <div className="about-brand">
          <span className="logo-badge lg">
            <img src={ghostLogo} alt="" />
          </span>
          <div>
            <h2>CustomVPN</h2>
            <p>
              Десктопный VPN-клиент для Windows на базе sing-box. VLESS, правила
              по сайтам и приложениям, живой мониторинг.
            </p>
          </div>
        </div>
        <div className="about-meta">
          <span>Версия {appVersion ? `v${appVersion}` : "—"}</span>
          <span>Движок sing-box 1.13</span>
          <span>Windows · WebView2</span>
        </div>
      </section>
    </div>
  );
}

function SettingRow({
  label,
  value,
  hint,
  tone,
}: {
  label: string;
  value: string;
  hint?: string;
  tone?: "ok" | "warn" | "error";
}) {
  return (
    <div className="setting-row">
      <div>
        <span className="setting-label">{label}</span>
        {hint && <span className="setting-hint">{hint}</span>}
      </div>
      <span className={`setting-value ${tone ?? ""}`}>{value}</span>
    </div>
  );
}
