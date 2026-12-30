import { useEffect, useId, useState } from "react";
import type { PanelContext } from "./registry";
import { useOcrModel, useModelStatus, modelDotClass, modelStateText } from "./useModelStatus";
import { useConfirm } from "../components/ConfirmProvider";
import {
  DEFAULT_UI_SETTINGS,
  TARGET_LANGUAGES,
  resolveUiSettings,
  serviceHint,
} from "../types";
import type {
  CloseBehavior,
  CrossAppShortcut,
  CrossAppTranslateMode,
  DefaultViewMode,
  ReadingFontFamily,
  ReadingWidthPreset,
  Settings,
  ThemeMode,
} from "../types";

const CLOSE_BEHAVIOR_OPTIONS: { value: CloseBehavior; label: string }[] = [
  { value: "exit", label: "直接退出" },
  { value: "tray", label: "最小化到托盘" },
];

const CROSS_APP_MODE_OPTIONS: { value: CrossAppTranslateMode; label: string }[] = [
  { value: "icon", label: "悬浮译标" },
  { value: "auto", label: "自动显示" },
  { value: "shortcut", label: "仅快捷键" },
];

const CROSS_APP_SHORTCUT_OPTIONS: { value: CrossAppShortcut; label: string }[] = [
  { value: "Alt+Q", label: "Alt + Q（默认）" },
  { value: "Alt+T", label: "Alt + T" },
  { value: "Ctrl+Alt+T", label: "Ctrl + Alt + T" },
  { value: "Ctrl+Shift+Y", label: "Ctrl + Shift + Y" },
  { value: "none", label: "关闭快捷键" },
];

const THEME_OPTIONS: { value: ThemeMode; label: string }[] = [
  { value: "system", label: "跟随系统" },
  { value: "light", label: "浅色" },
  { value: "sepia", label: "护眼" },
  { value: "dark", label: "深色" },
];

const VIEW_MODE_OPTIONS: { value: DefaultViewMode; label: string }[] = [
  { value: "original", label: "原文模式" },
  { value: "reading", label: "阅读模式" },
];

const FONT_FAMILY_OPTIONS: { value: ReadingFontFamily; label: string }[] = [
  { value: "sans", label: "无衬线" },
  { value: "serif", label: "衬线体" },
];

const WIDTH_OPTIONS: { value: ReadingWidthPreset; label: string }[] = [
  { value: "narrow", label: "窄栏" },
  { value: "standard", label: "标准" },
  { value: "wide", label: "宽栏" },
  { value: "full", label: "铺满" },
];

const LINE_HEIGHT_OPTIONS: { value: number; label: string }[] = [
  { value: 1.6, label: "紧凑" },
  { value: 1.85, label: "标准" },
  { value: 2.1, label: "宽松" },
];

function SettingSwitch({
  label,
  hint,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  hint?: string;
  checked: boolean;
  disabled?: boolean;
  onChange: (checked: boolean) => void;
}) {
  const id = useId();
  return (
    <div className={`setting-row${disabled ? " disabled" : ""}`}>
      <label className="setting-row-info" htmlFor={id}>
        <span className="setting-row-label">{label}</span>
        {hint && <span className="setting-row-hint">{hint}</span>}
      </label>
      <span className="toggle-switch">
        <input
          id={id}
          type="checkbox"
          role="switch"
          checked={checked}
          disabled={disabled}
          onChange={(event) => onChange(event.target.checked)}
        />
        <span className="toggle-track" aria-hidden="true" />
      </span>
    </div>
  );
}

export default function SettingsPanel({
  settings,
  services,
  plugins,
  onUpdateSettings,
  onSaveSettings,
  onNotify,
}: PanelContext) {
  const confirm = useConfirm();
  const ui = resolveUiSettings(settings);
  const [openaiEndpoint, setOpenaiEndpoint] = useState(settings?.openaiEndpoint ?? "");
  const [openaiModel, setOpenaiModel] = useState(settings?.openaiModel ?? "");
  const [openaiKey, setOpenaiKey] = useState(settings?.openaiKey ?? "");
  const [showKey, setShowKey] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const model = useModelStatus(onNotify);
  const ocr = useOcrModel(onNotify);
  const middlewareNames = plugins
    .filter((plugin) => plugin.enabled && plugin.kind === "middleware")
    .map((plugin) => plugin.name);

  useEffect(() => {
    setOpenaiEndpoint(settings?.openaiEndpoint ?? "");
    setOpenaiModel(settings?.openaiModel ?? "");
    setOpenaiKey(settings?.openaiKey ?? "");
  }, [settings?.openaiEndpoint, settings?.openaiModel, settings?.openaiKey]);

  const openaiDirty =
    !!settings &&
    (openaiEndpoint !== settings.openaiEndpoint ||
      openaiModel !== settings.openaiModel ||
      openaiKey !== settings.openaiKey);

  const handleSaveOpenai = async () => {
    if (!settings) return;
    setSaving(true);
    const next: Settings = {
      ...settings,
      openaiEndpoint: openaiEndpoint.trim() || "https://api.openai.com/v1",
      openaiModel: openaiModel.trim() || "gpt-4o-mini",
      openaiKey: openaiKey.trim(),
    };
    const ok = await onSaveSettings(next);
    setSaving(false);
    if (ok) {
      setSaved(true);
      window.setTimeout(() => setSaved(false), 2000);
    }
  };

  const handleResetUiDefaults = async () => {
    if (!settings) return;
    const ok = await confirm({
      title: "恢复默认设置",
      message: "确定将界面外观、侧边栏、阅读排版与划词偏好恢复为默认值吗？翻译服务与 API 密钥将保留。",
      confirmLabel: "恢复默认",
    });
    if (!ok) return;
    onUpdateSettings({ ...DEFAULT_UI_SETTINGS });
  };

  const disabled = !settings;

  return (
    <div className="panel-body settings-panel">
      <section className="panel-section">
        <h3>界面与侧边栏</h3>

        <div className="setting-block">
          <div className="setting-label">外观主题</div>
          <div className="segmented-control" role="radiogroup" aria-label="外观主题">
            {THEME_OPTIONS.map((option) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={ui.theme === option.value}
                className={ui.theme === option.value ? "active" : ""}
                disabled={disabled}
                onClick={() => onUpdateSettings({ theme: option.value })}
              >
                {option.label}
              </button>
            ))}
          </div>
        </div>

        <SettingSwitch
          label="侧边栏悬浮模式"
          hint="开启后侧边栏不占据阅读区空间，鼠标移至左边缘或按 Ctrl+B 悬浮展开"
          checked={ui.sidebarFloating}
          disabled={disabled}
          onChange={(sidebarFloating) => onUpdateSettings({ sidebarFloating })}
        />

        {ui.sidebarFloating && (
          <SettingSwitch
            label="选文档后自动收起"
            hint="悬浮模式下点击文档后立即收起侧边栏，进入沉浸阅读"
            checked={ui.sidebarAutoClose}
            disabled={disabled}
            onChange={(sidebarAutoClose) => onUpdateSettings({ sidebarAutoClose })}
          />
        )}

        <div className="setting-block">
          <div className="setting-slider-head">
            <span className="setting-label">侧边栏宽度</span>
            <span className="setting-value">{ui.sidebarWidth} px</span>
          </div>
          <input
            type="range"
            className="setting-range"
            min={180}
            max={420}
            step={10}
            value={ui.sidebarWidth}
            disabled={disabled}
            aria-label="侧边栏宽度"
            onChange={(event) => onUpdateSettings({ sidebarWidth: Number(event.target.value) })}
          />
        </div>

        <div className="setting-block">
          <div className="setting-label">点击关闭按钮时</div>
          <div className="segmented-control" role="radiogroup" aria-label="点击关闭按钮时">
            {CLOSE_BEHAVIOR_OPTIONS.map((option) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={ui.closeBehavior === option.value}
                className={ui.closeBehavior === option.value ? "active" : ""}
                disabled={disabled}
                onClick={() => onUpdateSettings({ closeBehavior: option.value })}
              >
                {option.label}
              </button>
            ))}
          </div>
          <div className="setting-row-hint">
            {ui.closeBehavior === "tray"
              ? "主窗口会隐藏到系统托盘，点击托盘图标恢复，右键托盘可翻译剪贴板或退出"
              : "关闭主窗口时直接退出程序并停止后台模型服务"}
          </div>
        </div>
      </section>

      <section className="panel-section">
        <h3>阅读设置</h3>

        <div className="setting-block">
          <div className="setting-label">打开文档默认视图</div>
          <div className="segmented-control" role="radiogroup" aria-label="打开文档默认视图">
            {VIEW_MODE_OPTIONS.map((option) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={ui.defaultViewMode === option.value}
                className={ui.defaultViewMode === option.value ? "active" : ""}
                disabled={disabled}
                onClick={() => onUpdateSettings({ defaultViewMode: option.value })}
              >
                {option.label}
              </button>
            ))}
          </div>
        </div>

        <div className="setting-block">
          <div className="setting-slider-head">
            <span className="setting-label">阅读字号</span>
            <span className="setting-value">{ui.readingFontSize} px</span>
          </div>
          <input
            type="range"
            className="setting-range"
            min={14}
            max={24}
            step={1}
            value={ui.readingFontSize}
            disabled={disabled}
            aria-label="阅读字号"
            onChange={(event) => onUpdateSettings({ readingFontSize: Number(event.target.value) })}
          />
        </div>

        <div className="setting-block">
          <div className="setting-label">阅读行距</div>
          <div className="segmented-control" role="radiogroup" aria-label="阅读行距">
            {LINE_HEIGHT_OPTIONS.map((option) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={Math.abs(ui.readingLineHeight - option.value) < 0.05}
                className={Math.abs(ui.readingLineHeight - option.value) < 0.05 ? "active" : ""}
                disabled={disabled}
                onClick={() => onUpdateSettings({ readingLineHeight: option.value })}
              >
                {option.label}
              </button>
            ))}
          </div>
        </div>

        <div className="setting-block">
          <div className="setting-label">正文栏宽</div>
          <div className="segmented-control" role="radiogroup" aria-label="正文栏宽">
            {WIDTH_OPTIONS.map((option) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={ui.readingMaxWidth === option.value}
                className={ui.readingMaxWidth === option.value ? "active" : ""}
                disabled={disabled}
                onClick={() => onUpdateSettings({ readingMaxWidth: option.value })}
              >
                {option.label}
              </button>
            ))}
          </div>
        </div>

        <div className="setting-block">
          <div className="setting-label">字体风格</div>
          <div className="segmented-control" role="radiogroup" aria-label="字体风格">
            {FONT_FAMILY_OPTIONS.map((option) => (
              <button
                key={option.value}
                type="button"
                role="radio"
                aria-checked={ui.readingFontFamily === option.value}
                className={ui.readingFontFamily === option.value ? "active" : ""}
                disabled={disabled}
                onClick={() => onUpdateSettings({ readingFontFamily: option.value })}
              >
                {option.label}
              </button>
            ))}
          </div>
        </div>

        <SettingSwitch
          label="默认显示内联译文"
          hint="阅读模式下默认展开段落下方译文，可在顶部栏随时开关"
          checked={ui.showTranslationByDefault}
          disabled={disabled}
          onChange={(showTranslationByDefault) =>
            onUpdateSettings({ showTranslationByDefault })
          }
        />
      </section>

      <section className="panel-section">
        <h3>翻译与划词</h3>
        <label>
          翻译服务
          <select
            value={settings?.service ?? ""}
            onChange={(event) => onUpdateSettings({ service: event.target.value })}
            disabled={disabled}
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

        <label>
          目标语言
          <select
            value={settings?.targetLang ?? "zh-CN"}
            onChange={(event) => onUpdateSettings({ targetLang: event.target.value })}
            disabled={disabled}
          >
            {TARGET_LANGUAGES.map((language) => (
              <option key={language.value} value={language.value}>
                {language.label}
              </option>
            ))}
            {settings && !TARGET_LANGUAGES.some((l) => l.value === settings.targetLang) && (
              <option value={settings.targetLang}>{settings.targetLang}</option>
            )}
          </select>
        </label>

        {middlewareNames.length > 0 && (
          <div className="service-hint">
            术语中间层：{middlewareNames.join("、")}（每次翻译后自动校正译文）
          </div>
        )}

        <SettingSwitch
          label="划词自动翻译"
          hint="关闭后选中文字仅保留选区供笔记摘录或手动点击翻译"
          checked={ui.autoTranslateSelection}
          disabled={disabled}
          onChange={(autoTranslateSelection) => onUpdateSettings({ autoTranslateSelection })}
        />

        <SettingSwitch
          label="划词自动展开翻译面板"
          hint="在「笔记」面板时不会打断摘录流程"
          checked={ui.autoOpenTranslatePanel}
          disabled={disabled || !ui.autoTranslateSelection}
          onChange={(autoOpenTranslatePanel) => onUpdateSettings({ autoOpenTranslatePanel })}
        />

        <div className="setting-block">
          <div className="setting-slider-head">
            <span className="setting-label">批量翻译并发数</span>
            <span className="setting-value">{ui.batchConcurrency} 路</span>
          </div>
          <input
            type="range"
            className="setting-range"
            min={1}
            max={6}
            step={1}
            value={ui.batchConcurrency}
            disabled={disabled}
            aria-label="批量翻译并发数"
            onChange={(event) => onUpdateSettings({ batchConcurrency: Number(event.target.value) })}
          />
          <div className="setting-row-hint">
            公共免费接口建议 1–2 路防止限流，本地 GPU 模型或付费接口可设 4–6 路
          </div>
        </div>

        {settings?.service === "openai" && (
          <div className="settings-subcard">
            <div className="settings-group-title">OpenAI 兼容接口</div>
            <label>
              Endpoint
              <input
                type="text"
                value={openaiEndpoint}
                placeholder="https://api.openai.com/v1"
                onChange={(event) => {
                  setOpenaiEndpoint(event.target.value);
                  setSaved(false);
                }}
                disabled={disabled}
              />
            </label>
            <label>
              Model
              <input
                type="text"
                value={openaiModel}
                placeholder="gpt-4o-mini"
                onChange={(event) => {
                  setOpenaiModel(event.target.value);
                  setSaved(false);
                }}
                disabled={disabled}
              />
            </label>
            <label>
              API Key
              <div className="password-input-wrap">
                <input
                  type={showKey ? "text" : "password"}
                  value={openaiKey}
                  placeholder="sk-…"
                  onChange={(event) => {
                    setOpenaiKey(event.target.value);
                    setSaved(false);
                  }}
                  disabled={disabled}
                />
                <button
                  type="button"
                  className="btn btn-small password-toggle"
                  onClick={() => setShowKey((prev) => !prev)}
                  title={showKey ? "隐藏密钥" : "显示密钥"}
                  aria-label={showKey ? "隐藏 API Key" : "显示 API Key"}
                >
                  {showKey ? "隐藏" : "显示"}
                </button>
              </div>
            </label>
            <div className="settings-save-row">
              <button
                type="button"
                className="btn btn-primary"
                onClick={() => void handleSaveOpenai()}
                disabled={disabled || saving || (!openaiDirty && !saved)}
              >
                {saving ? "保存中…" : saved ? "已保存" : "保存接口配置"}
              </button>
              {openaiDirty && <span className="settings-dirty-hint">有未保存更改</span>}
            </div>
          </div>
        )}
      </section>

      <section className="panel-section">
        <h3>跨软件划词翻译</h3>

        <SettingSwitch
          label="启用跨软件划词翻译"
          hint="在浏览器、Word、编辑器等其他软件中选中文字后快速弹窗翻译（也可在托盘菜单随时开关）"
          checked={ui.crossAppTranslateEnabled}
          disabled={disabled}
          onChange={(crossAppTranslateEnabled) =>
            onUpdateSettings({ crossAppTranslateEnabled })
          }
        />

        {ui.crossAppTranslateEnabled && (
          <>
            <div className="setting-block">
              <div className="setting-label">触发方式</div>
              <div className="segmented-control" role="radiogroup" aria-label="触发方式">
                {CROSS_APP_MODE_OPTIONS.map((option) => (
                  <button
                    key={option.value}
                    type="button"
                    role="radio"
                    aria-checked={ui.crossAppTranslateMode === option.value}
                    className={ui.crossAppTranslateMode === option.value ? "active" : ""}
                    disabled={disabled}
                    onClick={() => onUpdateSettings({ crossAppTranslateMode: option.value })}
                  >
                    {option.label}
                  </button>
                ))}
              </div>
              <div className="setting-row-hint">
                {ui.crossAppTranslateMode === "icon"
                  ? "选中文字后在光标旁浮现「译」按钮，点击后展开翻译卡片"
                  : ui.crossAppTranslateMode === "auto"
                    ? "拖选或双击文字后自动弹出翻译卡片，不抢占当前软件焦点"
                    : "不监听鼠标划词，仅在按下全局快捷键或使用托盘菜单时翻译"}
              </div>
            </div>

            <label>
              全局翻译快捷键
              <select
                value={ui.crossAppShortcut}
                onChange={(event) =>
                  onUpdateSettings({
                    crossAppShortcut: event.target.value as CrossAppShortcut,
                  })
                }
                disabled={disabled}
              >
                {CROSS_APP_SHORTCUT_OPTIONS.map((option) => (
                  <option key={option.value} value={option.value}>
                    {option.label}
                  </option>
                ))}
              </select>
            </label>

            <SettingSwitch
              label="仅最小化到托盘时生效"
              hint="开启后仅当主窗口隐藏到系统托盘时响应其他软件的划词与快捷键"
              checked={ui.crossAppTranslateOnlyInTray}
              disabled={disabled}
              onChange={(crossAppTranslateOnlyInTray) =>
                onUpdateSettings({ crossAppTranslateOnlyInTray })
              }
            />

            <div className="service-hint">
              说明：受 Windows 安全机制限制，无法直接向 Chrome/Word 等第三方软件的原生右键菜单注入菜单项；请使用悬浮「译」按钮、自动显示或全局快捷键完成等效操作。
            </div>
          </>
        )}
      </section>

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
        <div className="model-hint">
          本地 GGUF 模型（放入 models/llm 文件夹），首次启动需加载约 10–30 秒
        </div>
      </section>

      <section className="panel-section">
        <h3>OCR 模型（扫描件 PDF）</h3>
        <div className="model-card">
          <span className={modelDotClass(ocr.status, ocr.busy)} />
          <span className="model-detail">
            {ocr.info?.available
              ? `${ocr.info.model} + ${ocr.info.mmproj}`
              : "未检测到 OCR 模型"}
          </span>
          <div className="model-actions">
            {ocr.info?.available && (
              <>
                <button
                  type="button"
                  className="btn"
                  onClick={() => void ocr.start()}
                  disabled={ocr.busy !== null || ocr.status?.running === true}
                >
                  {ocr.busy === "start" ? (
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
                  onClick={() => void ocr.stop()}
                  disabled={ocr.busy !== null || ocr.status?.running !== true}
                >
                  {ocr.busy === "stop" ? (
                    <>
                      <span className="spinner" /> 停止中
                    </>
                  ) : (
                    "停止"
                  )}
                </button>
              </>
            )}
            <button
              type="button"
              className="btn"
              onClick={() => void ocr.refresh()}
              disabled={ocr.busy !== null}
            >
              重新扫描
            </button>
          </div>
        </div>
        <div className="model-hint">
          {ocr.info?.available
            ? `自动扫描 ${ocr.info.dir}；在右栏打开「OCR」面板后，于 PDF 页面或图片上框选识别。${ocr.status?.running ? "推理服务运行中。" : "首次识别时自动启动，也可在此手动启停以释放显存。"}`
            : `将主模型 GGUF 与对应的 mmproj GGUF 放入 ${ocr.info?.dir ?? "models/ocr"} 的同一个模型文件夹（如 models/ocr/MiniCPM-OCR-1.0/），会自动扫描配对。`}
        </div>
      </section>

      <section className="panel-section settings-footer">
        <h3>快捷键参考</h3>
        <div className="shortcut-list">
          <div className="shortcut-item">
            <span>切换侧边栏</span>
            <kbd>Ctrl + B</kbd>
          </div>
          <div className="shortcut-item">
            <span>打开文件</span>
            <kbd>Ctrl + O</kbd>
          </div>
          <div className="shortcut-item">
            <span>文内搜索</span>
            <kbd>Ctrl + F</kbd>
          </div>
          <div className="shortcut-item">
            <span>缩放 / 调整字号</span>
            <kbd>Ctrl + 滚轮 / ± / 0</kbd>
          </div>
          {ui.crossAppTranslateEnabled && ui.crossAppShortcut !== "none" && (
            <div className="shortcut-item">
              <span>跨软件划词翻译</span>
              <kbd>{ui.crossAppShortcut}</kbd>
            </div>
          )}
        </div>
        <button
          type="button"
          className="btn settings-reset-btn"
          disabled={disabled}
          onClick={() => void handleResetUiDefaults()}
        >
          恢复默认界面与阅读设置
        </button>
      </section>
    </div>
  );
}
