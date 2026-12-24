import { useEffect, useMemo, useState } from "react";
import { api, type RunningApp } from "../lib/api";
import { Icon } from "./icons";
import { Modal } from "./Modal";

export function AppPickerModal({
  open,
  onClose,
  busy,
  action,
  existingProxy,
  existingDirect,
  onSelect,
}: {
  open: boolean;
  onClose: () => void;
  busy: boolean;
  action: "proxy" | "direct";
  existingProxy: string[];
  existingDirect: string[];
  onSelect: (name: string) => Promise<boolean>;
}) {
  const [apps, setApps] = useState<RunningApp[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [busyName, setBusyName] = useState<string | null>(null);
  const [picking, setPicking] = useState(false);

  useEffect(() => {
    if (!open) return;
    setQuery("");
    setError(null);
    setLoading(true);
    api
      .listRunningApps()
      .then(setApps)
      .catch((e) => setError(String(e)))
      .finally(() => setLoading(false));
  }, [open]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    if (!q) return apps;
    return apps.filter(
      (a) =>
        a.name.toLowerCase().includes(q) || a.path.toLowerCase().includes(q),
    );
  }, [apps, query]);

  const existingOf = (name: string): "proxy" | "direct" | null => {
    const low = name.toLowerCase();
    if (existingProxy.some((n) => n.toLowerCase() === low)) return "proxy";
    if (existingDirect.some((n) => n.toLowerCase() === low)) return "direct";
    return null;
  };

  const choose = async (name: string) => {
    setBusyName(name);
    setError(null);
    try {
      const ok = await onSelect(name);
      if (ok) onClose();
    } finally {
      setBusyName(null);
    }
  };

  const pickFile = async () => {
    setPicking(true);
    setError(null);
    try {
      const name = await api.pickApplication();
      if (name) {
        const ok = await onSelect(name);
        if (ok) onClose();
      }
    } catch (e) {
      setError(String(e));
    } finally {
      setPicking(false);
    }
  };

  const disabled = busy || picking || busyName !== null;

  return (
    <Modal
      open={open}
      onClose={onClose}
      title="Выбрать приложение"
      className="app-picker-modal"
    >
      <p className="modal-hint">
        Выберите запущенное приложение — оно будет направлено{" "}
        {action === "proxy" ? "через VPN" : "напрямую"}. Если нужного
        приложения нет в списке, укажите его .exe вручную.
      </p>

      <div className="app-picker-search search-box">
        <Icon name="search" size={17} />
        <input
          placeholder="Найти приложение…"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
          autoFocus
        />
      </div>

      {error && <p className="app-picker-error">{error}</p>}

      <div className="app-picker-list">
        {loading ? (
          <p className="empty">Сканирование запущенных приложений…</p>
        ) : filtered.length === 0 ? (
          <p className="empty">
            {apps.length === 0
              ? "Запущенные приложения не найдены."
              : "Ничего не найдено."}
          </p>
        ) : (
          filtered.map((app) => {
            const existing = existingOf(app.name);
            return (
              <button
                key={app.path.toLowerCase()}
                type="button"
                className="app-pick-row"
                onClick={() => choose(app.name)}
                disabled={disabled}
              >
                <span className="app-pick-icon">
                  <Icon name="apps" size={16} />
                </span>
                <span className="app-pick-text">
                  <span className="app-pick-name">{app.name}</span>
                  <span className="app-pick-path">{app.path}</span>
                </span>
                {existing && (
                  <span className={`tag sm ${existing === "proxy" ? "on" : "off"}`}>
                    {existing === "proxy" ? "через VPN" : "напрямую"}
                  </span>
                )}
              </button>
            );
          })
        )}
      </div>

      <div className="button-row app-picker-footer">
        <button
          className="btn primary"
          onClick={pickFile}
          disabled={disabled}
        >
          <Icon name="folder" size={15} />
          {picking ? "Открытие…" : "Выбрать .exe вручную…"}
        </button>
        <button className="btn ghost" onClick={onClose} disabled={busyName !== null}>
          Закрыть
        </button>
      </div>
    </Modal>
  );
}
