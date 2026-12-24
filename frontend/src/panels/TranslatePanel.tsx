import { useState } from "react";
import type { PanelContext } from "./registry";
import { useModelStatus, modelDotClass, modelStateText } from "./useModelStatus";
import { resolveUiSettings, serviceHint } from "../types";
import PluginPanelView from "./PluginPanelView";

function isLocalModel(serviceId: string | undefined): boolean {
  if (!serviceId) return false;
  return serviceId === "local-llm";
}

export default function TranslatePanel({
  selection,
  selectionText,
  services,
  settings,
  plugins,
  onUpdateSettings,
  onTranslateSelection,
  onOpenPanel,
  onNotify,
}: PanelContext) {
  const ui = resolveUiSettings(settings);
  const local = isLocalModel(settings?.service);
  const model = useModelStatus(onNotify, local);
  const [copied, setCopied] = useState(false);
  const attached = plugins
    .filter((plugin) => plugin.enabled)
    .flatMap((plugin) =>
      plugin.contributes.panels
        .filter((panel) => panel.attachTo === "translate")
        .map((panel) => ({ pluginName: plugin.name, panel })),
    );
  const [tab, setTab] = useState("selection");
  const active = attached.some((entry) => entry.panel.id === tab) ? tab : "selection";
  const current = attached.find((entry) => entry.panel.id === active);

  const translatedText =
    selection?.status === "done" && selection.result && !selection.result.error
      ? selection.result.result
      : null;

  const copyTranslated = async () => {
    if (!translatedText) return;
    try {
      await navigator.clipboard.writeText(translatedText);
      setCopied(true);
      window.setTimeout(() => setCopied(false), 1500);
    } catch {
      setCopied(false);
    }
  };

  const pendingManualSelection =
    selectionText && selectionText !== selection?.source ? selectionText : null;

  return (
    <div className="panel-body">
      {local && (
        <section className="panel-section">
          <h3>本地模型</h3>
          <div className="model-card">
            <span className={modelDotClass(model.status, model.busy)} />
            <span className="model-detail">{modelStateText(model.status, model.busy)}</span>
            <div className="model-actions">
              <button
                type="button"
                className="btn"
                onClick={() => void model.start()}
                disabled={model.busy !== null || model.status?.running === true}
              >
                {model.busy === "start" ? (
                  <>
                    <span className="spinner" /> 启动中
                  </>
                ) : (
                  "启动"
                )}
              </button>
              <button
                type="button"
                className="btn"
                onClick={() => void model.stop()}
                disabled={model.busy !== null || model.status?.running !== true}
              >
                {model.busy === "stop" ? (
                  <>
                    <span className="spinner" /> 停止中
                  </>
                ) : (
                  "停止"
                )}
              </button>
            </div>
          </div>
        </section>
      )}

      {attached.length > 0 && (
        <div className="panel-tabs mode-switch">
          <button
            type="button"
            className={active === "selection" ? "active" : ""}
            onClick={() => setTab("selection")}
          >
            划词翻译
          </button>
          {attached.map((entry) => (
            <button
              type="button"
              key={`${entry.pluginName}:${entry.panel.id}`}
              className={active === entry.panel.id ? "active" : ""}
              onClick={() => setTab(entry.panel.id)}
            >
              {entry.panel.title}
            </button>
          ))}
        </div>
      )}

      {active === "selection" && (
        <section className="panel-section">
          {attached.length === 0 && <h3>划词翻译</h3>}
          {pendingManualSelection && (
            <div className="manual-selection-card">
              <div className="selection-source">{pendingManualSelection}</div>
              <div className="selection-actions">
                <button
                  type="button"
                  className="btn btn-primary btn-small"
                  onClick={() => onTranslateSelection(pendingManualSelection)}
                >
                  翻译当前选中文字
                </button>
              </div>
            </div>
          )}
          {!selection && !pendingManualSelection && (
            <div className="empty-hint">
              {ui.autoTranslateSelection
                ? "在阅读器中选中文字即可自动翻译"
                : "已关闭自动划词翻译；在阅读器中选中文字后，可在此点击手动翻译"}
            </div>
          )}
          {selection && (
            <div className="selection-result">
              <div className="selection-source">{selection.source}</div>
              {selection.status === "loading" && (
                <div className="selection-loading">
                  <span className="spinner" /> 翻译中…
                </div>
              )}
              {selection.status === "error" && (
                <div className="selection-error">
                  {selection.message ?? "翻译失败"}
                </div>
              )}
              {selection.status === "done" && selection.result && (
                <>
                  <div className="selection-translated">
                    {selection.result.error
                      ? `翻译失败：${selection.result.error}`
                      : selection.result.result}
                  </div>
                  <div className="selection-meta">服务：{selection.serviceName ?? "默认"}</div>
                </>
              )}
              {selection.status !== "loading" && (
                <div className="selection-actions">
                  {translatedText && (
                    <button
                      type="button"
                      className="btn btn-small"
                      onClick={() => void copyTranslated()}
                    >
                      {copied ? "已复制" : "复制译文"}
                    </button>
                  )}
                  <button
                    type="button"
                    className="btn btn-small"
                    onClick={() => onTranslateSelection(selection.source)}
                  >
                    重新翻译
                  </button>
                </div>
              )}
            </div>
          )}
        </section>
      )}
      {current && (
        <PluginPanelView
          key={`${current.pluginName}:${current.panel.id}`}
          panel={current.panel}
          pluginName={current.pluginName}
        />
      )}

      <section className="panel-section">
        <h3>翻译服务</h3>
        <label>
          当前服务
          <select
            value={settings?.service ?? ""}
            onChange={(event) => onUpdateSettings({ service: event.target.value })}
            disabled={!settings}
          >
            <option value="" disabled>
              请选择服务
            </option>
            {services.map((service) => (
              <option key={service.id} value={service.id}>
                {service.name}
              </option>
            ))}
            {settings?.service && !services.some((service) => service.id === settings.service) && (
              <option value={settings.service}>{settings.service}</option>
            )}
          </select>
        </label>
        <div className="service-hint">{serviceHint(settings?.service)}</div>
        {settings?.service === "openai" && !settings.openaiKey && (
          <div className="service-warning">
            <span>尚未填写 API Key，请在「设置」面板完成配置</span>
            {onOpenPanel && (
              <button
                type="button"
                className="btn-link"
                onClick={() => onOpenPanel("settings")}
              >
                前往设置
              </button>
            )}
          </div>
        )}
      </section>
    </div>
  );
}
