import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import type { UnlistenFn } from "@tauri-apps/api/event";
import * as api from "./api";
import { TARGET_LANGUAGES, resolveUiSettings } from "./types";
import type { PopupPayload, ServiceInfo, Settings, TranslationResult } from "./types";

type MenuKind = "service" | "target" | null;

const INITIAL_PAYLOAD: PopupPayload = {
  seq: 0,
  phase: "icon",
  text: "",
  pinned: false,
  emptyNotice: null,
};

export default function TranslatePopup() {
  const [payload, setPayload] = useState<PopupPayload>(INITIAL_PAYLOAD);
  const [settings, setSettings] = useState<Settings | null>(null);
  const [services, setServices] = useState<ServiceInfo[]>([]);
  const [status, setStatus] = useState<"idle" | "loading" | "done" | "error">("idle");
  const [result, setResult] = useState<TranslationResult | null>(null);
  const [errorMessage, setErrorMessage] = useState<string | null>(null);
  const [copied, setCopied] = useState(false);
  const [openMenu, setOpenMenu] = useState<MenuKind>(null);
  const requestSeqRef = useRef(0);
  const lastTranslatedKeyRef = useRef<string | null>(null);

  const ui = useMemo(() => resolveUiSettings(settings), [settings]);

  useEffect(() => {
    document.documentElement.dataset.theme = ui.theme;
  }, [ui.theme]);

  useEffect(() => {
    let cancelled = false;
    Promise.allSettled([api.getSettings(), api.listServices(), api.getPopupPayload()]).then(
      ([cfg, svc, initial]) => {
        if (cancelled) return;
        if (cfg.status === "fulfilled") setSettings(cfg.value);
        if (svc.status === "fulfilled") setServices(svc.value);
        if (initial.status === "fulfilled" && initial.value) setPayload(initial.value);
      },
    );
    return () => {
      cancelled = true;
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    const unlisteners: UnlistenFn[] = [];
    const register = (promise: Promise<UnlistenFn>) => {
      promise
        .then((fn) => {
          if (disposed) fn();
          else unlisteners.push(fn);
        })
        .catch(() => {});
    };

    register(
      listen<PopupPayload>("popup-update", (event) => {
        if (event.payload) {
          setPayload(event.payload);
          setOpenMenu(null);
        }
      }),
    );

    register(
      listen<Settings>("settings-changed", (event) => {
        if (event.payload) setSettings(event.payload);
      }),
    );

    return () => {
      disposed = true;
      for (const fn of unlisteners) fn();
    };
  }, []);

  const runTranslate = useCallback(
    async (text: string, serviceId?: string, targetLang?: string) => {
      const trimmed = text.trim();
      if (!trimmed) {
        setStatus("idle");
        setResult(null);
        setErrorMessage(null);
        return;
      }
      const reqSeq = ++requestSeqRef.current;
      setStatus("loading");
      setErrorMessage(null);
      setCopied(false);
      try {
        const res = await api.translateText(trimmed, serviceId, targetLang);
        if (reqSeq !== requestSeqRef.current) return;
        if (res.error) {
          setResult(res);
          setStatus("error");
          setErrorMessage(res.error);
        } else {
          setResult(res);
          setStatus("done");
        }
      } catch (err) {
        if (reqSeq !== requestSeqRef.current) return;
        setStatus("error");
        setErrorMessage(String(err));
      }
    },
    [],
  );

  useEffect(() => {
    if (payload.phase !== "card") return;
    if (payload.emptyNotice || !payload.text.trim()) {
      setStatus("idle");
      setResult(null);
      setErrorMessage(null);
      lastTranslatedKeyRef.current = null;
      return;
    }
    const serviceId = settings?.service || undefined;
    const targetLang = settings?.targetLang || undefined;
    const key = `${payload.seq}:${serviceId ?? ""}:${targetLang ?? ""}:${payload.text}`;
    if (lastTranslatedKeyRef.current === key) return;
    lastTranslatedKeyRef.current = key;
    void runTranslate(payload.text, serviceId, targetLang);
  }, [payload, settings?.service, settings?.targetLang, runTranslate]);

  useEffect(() => {
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        if (openMenu) {
          setOpenMenu(null);
        } else {
          void api.hideTranslatePopup();
        }
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [openMenu]);

  const handleUpdateSetting = useCallback(
    async (changes: Partial<Settings>) => {
      if (!settings) return;
      const next = { ...settings, ...changes };
      setSettings(next);
      setOpenMenu(null);
      try {
        await api.setSettings(next);
      } catch (err) {
        setErrorMessage(`保存设置失败：${String(err)}`);
      }
    },
    [settings],
  );

  const handleCopy = useCallback(async () => {
    const text = result?.result?.trim();
    if (!text) return;
    try {
      await navigator.clipboard.writeText(text);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1800);
    } catch {
      setErrorMessage("复制失败，请手动选中译文复制");
    }
  }, [result]);

  const handleTogglePin = useCallback(async () => {
    const next = await api.setPopupPinned(!payload.pinned);
    setPayload((prev) => ({ ...prev, pinned: next }));
  }, [payload.pinned]);

  const handleDragStart = useCallback((event: React.MouseEvent<HTMLElement>) => {
    if (event.button !== 0) return;
    const target = event.target as Element | null;
    if (target?.closest("button, .popup-dropdown")) return;
    void api.popupStartDragging();
  }, []);

  if (payload.phase === "icon") {
    return (
      <div className="popup-icon-shell">
        <button
          type="button"
          className="popup-badge-btn"
          title="点击翻译选中文字"
          aria-label="翻译选中文字"
          onMouseEnter={() => void api.setPopupIconHovered(true)}
          onMouseLeave={() => void api.setPopupIconHovered(false)}
          onClick={() => void api.expandTranslatePopup()}
        >
          译
        </button>
      </div>
    );
  }

  const activeServiceName =
    services.find((s) => s.id === settings?.service)?.name ?? settings?.service ?? "默认服务";
  const activeTargetLabel =
    TARGET_LANGUAGES.find((l) => l.value === settings?.targetLang)?.label ??
    settings?.targetLang ??
    "简体中文";
  const missingOpenaiKey = settings?.service === "openai" && !settings.openaiKey.trim();

  return (
    <div className="popup-card" onClick={() => openMenu && setOpenMenu(null)}>
      <header className="popup-header" onMouseDown={handleDragStart}>
        <div
          className="popup-selectors"
          onMouseDown={(e) => e.stopPropagation()}
          onClick={(e) => e.stopPropagation()}
        >
          <div className="popup-dropdown-wrap">
            <button
              type="button"
              className="popup-chip-btn"
              onClick={() => setOpenMenu((m) => (m === "service" ? null : "service"))}
              title="切换翻译服务"
            >
              {activeServiceName} ▾
            </button>
            {openMenu === "service" && (
              <div className="popup-dropdown" role="menu">
                {services.map((service) => (
                  <button
                    key={service.id}
                    type="button"
                    className={service.id === settings?.service ? "active" : ""}
                    onClick={() => void handleUpdateSetting({ service: service.id })}
                  >
                    {service.name}
                  </button>
                ))}
              </div>
            )}
          </div>

          <div className="popup-dropdown-wrap">
            <button
              type="button"
              className="popup-chip-btn"
              onClick={() => setOpenMenu((m) => (m === "target" ? null : "target"))}
              title="切换目标语言"
            >
              {activeTargetLabel} ▾
            </button>
            {openMenu === "target" && (
              <div className="popup-dropdown" role="menu">
                {TARGET_LANGUAGES.map((lang) => (
                  <button
                    key={lang.value}
                    type="button"
                    className={lang.value === settings?.targetLang ? "active" : ""}
                    onClick={() => void handleUpdateSetting({ targetLang: lang.value })}
                  >
                    {lang.label}
                  </button>
                ))}
              </div>
            )}
          </div>
        </div>

        <div
          className="popup-actions"
          onMouseDown={(e) => e.stopPropagation()}
          onClick={(e) => e.stopPropagation()}
        >
          <button
            type="button"
            className={`popup-icon-btn${payload.pinned ? " active" : ""}`}
            onClick={() => void handleTogglePin()}
            title={payload.pinned ? "取消固定弹窗" : "固定弹窗（点击外部不自动关闭）"}
            aria-label={payload.pinned ? "取消固定" : "固定"}
            aria-pressed={payload.pinned}
          >
            {payload.pinned ? "📌" : "📍"}
          </button>
          <button
            type="button"
            className="popup-icon-btn"
            onClick={() => void api.openMainFromPopup(payload.text || undefined)}
            title="在主窗口中打开"
            aria-label="在主窗口中打开"
          >
            ↗
          </button>
          <button
            type="button"
            className="popup-icon-btn"
            onClick={() => void api.hideTranslatePopup()}
            title="关闭 (Esc)"
            aria-label="关闭"
          >
            ×
          </button>
        </div>
      </header>

      <div className="popup-body">
        {payload.emptyNotice ? (
          <div className="popup-empty">{payload.emptyNotice}</div>
        ) : (
          <>
            <div className="popup-source" title="原文">
              {payload.text}
            </div>
            <div className="popup-divider" />
            <div className="popup-result">
              {missingOpenaiKey && (
                <div className="popup-warning">
                  <span>当前选择了 OpenAI 兼容服务，但尚未填写 API Key。</span>
                  <button
                    type="button"
                    className="btn-link"
                    onClick={() => void api.openMainFromPopup(undefined, "settings")}
                  >
                    前往设置
                  </button>
                </div>
              )}
              {status === "loading" && (
                <div className="popup-loading">
                  <span className="spinner" /> 正在翻译…
                </div>
              )}
              {status === "done" && result && (
                <div className="popup-translated">{result.result}</div>
              )}
              {status === "error" && (
                <div className="popup-error">
                  <div>翻译失败：{errorMessage ?? "未知错误"}</div>
                </div>
              )}
            </div>
          </>
        )}
      </div>

      {!payload.emptyNotice && (
        <footer className="popup-footer">
          <span className="popup-footer-meta">{activeServiceName}</span>
          <div className="popup-footer-actions">
            <button
              type="button"
              className="btn btn-small"
              disabled={!payload.text.trim() || status === "loading"}
              onClick={() =>
                void runTranslate(
                  payload.text,
                  settings?.service || undefined,
                  settings?.targetLang || undefined,
                )
              }
            >
              重新翻译
            </button>
            <button
              type="button"
              className="btn btn-small btn-primary"
              disabled={!result?.result}
              onClick={() => void handleCopy()}
            >
              {copied ? "已复制" : "复制译文"}
            </button>
          </div>
        </footer>
      )}
    </div>
  );
}
