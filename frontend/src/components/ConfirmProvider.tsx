import { createContext, useCallback, useContext, useEffect, useRef, useState } from "react";
import type { ReactNode } from "react";

export interface ConfirmOptions {
  message: string;
  title?: string;
  confirmLabel?: string;
}

type ConfirmFn = (options: ConfirmOptions | string) => Promise<boolean>;

// WebView2 的 window.confirm 在取消时仍可能返回 true，破坏性操作不能依赖它。
const ConfirmContext = createContext<ConfirmFn>(async () => false);

export function useConfirm(): ConfirmFn {
  return useContext(ConfirmContext);
}

export function ConfirmProvider({ children }: { children: ReactNode }) {
  const [request, setRequest] = useState<ConfirmOptions | null>(null);
  const resolver = useRef<((ok: boolean) => void) | null>(null);
  const cancelRef = useRef<HTMLButtonElement | null>(null);

  const confirm = useCallback<ConfirmFn>((options) => {
    resolver.current?.(false);
    return new Promise<boolean>((resolve) => {
      resolver.current = resolve;
      setRequest(typeof options === "string" ? { message: options } : options);
    });
  }, []);

  const settle = useCallback((ok: boolean) => {
    const resolve = resolver.current;
    resolver.current = null;
    setRequest(null);
    resolve?.(ok);
  }, []);

  useEffect(() => {
    if (!request) return;
    cancelRef.current?.focus();
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") {
        event.preventDefault();
        settle(false);
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [request, settle]);

  return (
    <ConfirmContext.Provider value={confirm}>
      {children}
      {request && (
        <div
          className="modal-overlay"
          onMouseDown={(event) => {
            if (event.target === event.currentTarget) settle(false);
          }}
        >
          <div className="modal-card confirm-card" role="alertdialog" aria-modal="true" aria-label={request.title ?? "请确认"}>
            <div className="modal-head">
              <h3>{request.title ?? "请确认"}</h3>
            </div>
            <p className="confirm-message">{request.message}</p>
            <div className="confirm-actions">
              <button className="btn" ref={cancelRef} onClick={() => settle(false)}>
                取消
              </button>
              <button className="btn btn-danger" onClick={() => settle(true)}>
                {request.confirmLabel ?? "确定"}
              </button>
            </div>
          </div>
        </div>
      )}
    </ConfirmContext.Provider>
  );
}