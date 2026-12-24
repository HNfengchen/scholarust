import { createContext, useCallback, useContext, useEffect, useId, useRef, useState } from "react";
import type { FormEvent, ReactNode } from "react";

export interface ConfirmOptions {
  message: string;
  title?: string;
  confirmLabel?: string;
}

export interface PromptOptions {
  title: string;
  message?: string;
  defaultValue?: string;
  placeholder?: string;
  confirmLabel?: string;
  allowEmpty?: boolean;
}

type ConfirmFn = (options: ConfirmOptions | string) => Promise<boolean>;
type PromptFn = (options: PromptOptions) => Promise<string | null>;

// WebView2 的 window.confirm / window.prompt 在样式与取消行为上不可靠，统一使用应用内模态对话框。
const ConfirmContext = createContext<ConfirmFn>(async () => false);
const PromptContext = createContext<PromptFn>(async () => null);

export function useConfirm(): ConfirmFn {
  return useContext(ConfirmContext);
}

export function usePrompt(): PromptFn {
  return useContext(PromptContext);
}

export function ConfirmProvider({ children }: { children: ReactNode }) {
  const [request, setRequest] = useState<ConfirmOptions | null>(null);
  const resolver = useRef<((ok: boolean) => void) | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);

  const [promptReq, setPromptReq] = useState<PromptOptions | null>(null);
  const [promptValue, setPromptValue] = useState("");
  const promptResolver = useRef<((value: string | null) => void) | null>(null);
  const promptInputRef = useRef<HTMLInputElement | null>(null);
  const confirmTitleId = useId();
  const promptTitleId = useId();

  const confirm = useCallback<ConfirmFn>((options) => {
    resolver.current?.(false);
    return new Promise<boolean>((resolve) => {
      resolver.current = resolve;
      setRequest(typeof options === "string" ? { message: options } : options);
    });
  }, []);

  const prompt = useCallback<PromptFn>((options) => {
    promptResolver.current?.(null);
    return new Promise<string | null>((resolve) => {
      promptResolver.current = resolve;
      setPromptValue(options.defaultValue ?? "");
      setPromptReq(options);
    });
  }, []);

  const settle = useCallback((ok: boolean) => {
    const resolve = resolver.current;
    resolver.current = null;
    setRequest(null);
    resolve?.(ok);
  }, []);

  const settlePrompt = useCallback((value: string | null) => {
    const resolve = promptResolver.current;
    promptResolver.current = null;
    setPromptReq(null);
    resolve?.(value);
  }, []);

  useEffect(() => {
    if (!request) return;
    const prevFocus = document.activeElement as HTMLElement | null;
    cancelRef.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        settle(false);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      prevFocus?.focus?.();
    };
  }, [request, settle]);

  useEffect(() => {
    if (!promptReq) return;
    const prevFocus = document.activeElement as HTMLElement | null;
    const input = promptInputRef.current;
    if (input) {
      input.focus();
      input.select();
    }
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        settlePrompt(null);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => {
      window.removeEventListener("keydown", onKey, true);
      prevFocus?.focus?.();
    };
  }, [promptReq, settlePrompt]);

  const handlePromptSubmit = (event: FormEvent) => {
    event.preventDefault();
    if (!promptReq) return;
    const trimmed = promptValue.trim();
    if (!promptReq.allowEmpty && !trimmed) return;
    settlePrompt(promptReq.allowEmpty ? promptValue : trimmed);
  };

  return (
    <ConfirmContext.Provider value={confirm}>
      <PromptContext.Provider value={prompt}>
        {children}
        {request && (
          <div
            className="modal-overlay"
            onMouseDown={(event) => {
              if (event.target === event.currentTarget) settle(false);
            }}
          >
            <div
              className="modal-card confirm-card"
              role="alertdialog"
              aria-modal="true"
              aria-labelledby={confirmTitleId}
            >
              <div className="modal-head">
                <h3 id={confirmTitleId}>{request.title ?? "请确认"}</h3>
              </div>
              <p className="confirm-message">{request.message}</p>
              <div className="confirm-actions">
                <button type="button" className="btn" ref={cancelRef} onClick={() => settle(false)}>
                  取消
                </button>
                <button type="button" className="btn btn-danger" onClick={() => settle(true)}>
                  {request.confirmLabel ?? "确定"}
                </button>
              </div>
            </div>
          </div>
        )}
        {promptReq && (
          <div
            className="modal-overlay"
            onMouseDown={(event) => {
              if (event.target === event.currentTarget) settlePrompt(null);
            }}
          >
            <form
              className="modal-card confirm-card prompt-card"
              role="dialog"
              aria-modal="true"
              aria-labelledby={promptTitleId}
              onSubmit={handlePromptSubmit}
            >
              <div className="modal-head">
                <h3 id={promptTitleId}>{promptReq.title}</h3>
              </div>
              {promptReq.message && <p className="confirm-message">{promptReq.message}</p>}
              <input
                ref={promptInputRef}
                type="text"
                className="prompt-input"
                value={promptValue}
                placeholder={promptReq.placeholder}
                onChange={(event) => setPromptValue(event.target.value)}
              />
              <div className="confirm-actions">
                <button type="button" className="btn" onClick={() => settlePrompt(null)}>
                  取消
                </button>
                <button
                  type="submit"
                  className="btn btn-primary"
                  disabled={!promptReq.allowEmpty && !promptValue.trim()}
                >
                  {promptReq.confirmLabel ?? "确定"}
                </button>
              </div>
            </form>
          </div>
        )}
      </PromptContext.Provider>
    </ConfirmContext.Provider>
  );
}