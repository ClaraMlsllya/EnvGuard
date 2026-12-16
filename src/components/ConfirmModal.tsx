import { useEffect, useRef, useState } from "react";
import { AlertTriangle, ArrowRight, Eye, EyeOff, Lock, X } from "lucide-react";

export interface ConfirmModalData {
  mode: "switch" | "rollback";
  title: string;
  subtitle: string;
  currentDb: string;
  targetDb: string;
  snapshotHash: string;
  targetKind?: "prod";
  rollbackFilename?: string;
}

interface ConfirmModalProps {
  data: ConfirmModalData | null;
  submitting: boolean;
  errorText: string;
  shakeKey: number;
  onConfirm: (password: string) => void;
  onCancel: () => void;
}

export function ConfirmModal({
  data,
  submitting,
  errorText,
  shakeKey,
  onConfirm,
  onCancel,
}: ConfirmModalProps) {
  const [password, setPassword] = useState("");
  const [showPwd, setShowPwd] = useState(false);
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (data) {
      setPassword("");
      setShowPwd(false);
      setTimeout(() => inputRef.current?.focus(), 40);
    }
  }, [data]);

  useEffect(() => {
    if (shakeKey > 0 && inputRef.current) {
      inputRef.current.focus();
      inputRef.current.select();
    }
  }, [shakeKey]);

  useEffect(() => {
    if (!data) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === "Escape" && !submitting) {
        onCancel();
      }
    };
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, [data, submitting, onCancel]);

  if (!data) return null;

  const handleSubmit = (e: React.FormEvent) => {
    e.preventDefault();
    if (!password || submitting) return;
    onConfirm(password);
  };

  return (
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-[#0d0f15]/45 dark:bg-black/70 backdrop-blur-sm p-4">
      <form
        onSubmit={handleSubmit}
        className="w-full max-w-[420px] rounded-[14px] bg-elevated dark:bg-surface-prod border border-rose-300 dark:border-rose-500/45 shadow-modal overflow-hidden"
      >
        <div data-tauri-drag-region className="h-[3px] hazard-stripe w-full" />

        <div className="p-4 space-y-3.5">
          <div
            data-tauri-drag-region
            className="flex items-start justify-between gap-2 select-none"
          >
            <div
              data-tauri-drag-region
              className="flex items-center gap-2.5 pointer-events-none"
            >
              <div className="w-8 h-8 rounded-lg bg-rose-50 border border-rose-200 dark:bg-rose-500/15 dark:border-rose-400/35 flex items-center justify-center text-rose-600 dark:text-rose-400">
                <AlertTriangle className="w-4 h-4" />
              </div>
              <div>
                <h2 className="text-[15px] font-bold text-rose-700 dark:text-rose-300">
                  {data.title}
                </h2>
                <p className="text-[12px] text-ink-muted">{data.subtitle}</p>
              </div>
            </div>
            <button
              type="button"
              onClick={onCancel}
              disabled={submitting}
              className="pressable h-7 w-7 rounded-md text-ink-muted hover:text-ink hover:bg-hover flex items-center justify-center cursor-pointer"
            >
              <X className="w-4 h-4" />
            </button>
          </div>

          {/* Visual Diff Box */}
          <div className="rounded-xl bg-recessed border border-hairline p-3 space-y-2">
            <div className="text-[11px] uppercase tracking-wider text-ink-subtle">
              DB_DATABASE 变更预览
            </div>
            <div className="flex items-center gap-2 text-[13px] font-mono-code">
              <span className="truncate text-ink-secondary bg-surface border border-hairline px-2 py-1 rounded-md max-w-[165px]">
                {data.currentDb}
              </span>
              <ArrowRight className="w-3.5 h-3.5 text-rose-500 dark:text-rose-400 shrink-0" />
              <span className="truncate text-rose-700 font-semibold bg-rose-50 border border-rose-300 dark:text-rose-200 dark:bg-rose-500/15 dark:border-rose-400/35 px-2 py-1 rounded-md max-w-[175px]">
                {data.targetDb}
              </span>
            </div>
            {data.mode === "switch" && (
              <p className="text-[11px] text-ink-muted leading-snug">
                仅修改 <code className="font-mono-code text-ink-secondary">DB_DATABASE</code>，将保留当前 <code className="font-mono-code text-ink-secondary">APP_ENV</code> 与 <code className="font-mono-code text-ink-secondary">APP_DEBUG</code>。
              </p>
            )}
          </div>

          {/* Password Input */}
          <div className="space-y-1.5">
            <label className="text-[13px] text-ink-secondary flex items-center gap-1.5">
              <Lock className="w-3.5 h-3.5 text-rose-500 dark:text-rose-400" />
              <span>输入生产切换密码</span>
            </label>
            <div
              key={shakeKey}
              className={`relative ${shakeKey > 0 ? "animate-shake" : ""}`}
            >
              <input
                ref={inputRef}
                type={showPwd ? "text" : "password"}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                disabled={submitting}
                placeholder="请输入切换密码并按回车确认"
                className="w-full h-10 pl-3 pr-9 rounded-lg bg-surface dark:bg-recessed border border-hairline-strong focus:border-rose-500 dark:focus:border-rose-400 focus:outline-none text-[13px] text-ink placeholder:text-ink-subtle"
              />
              <button
                type="button"
                tabIndex={-1}
                onClick={() => setShowPwd((v) => !v)}
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-ink-muted hover:text-ink cursor-pointer"
              >
                {showPwd ? (
                  <EyeOff className="w-4 h-4" />
                ) : (
                  <Eye className="w-4 h-4" />
                )}
              </button>
            </div>
            {errorText && (
              <p className="text-[12px] text-rose-600 dark:text-rose-300 leading-snug">
                {errorText}
              </p>
            )}
          </div>

          <div className="flex items-center justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={onCancel}
              disabled={submitting}
              className="pressable h-9 px-4 rounded-lg bg-recessed hover:bg-hover border border-hairline text-[13px] text-ink-secondary hover:text-ink cursor-pointer"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={!password || submitting}
              className="pressable h-9 px-4 rounded-lg bg-rose-600 hover:bg-rose-500 dark:bg-rose-500 dark:hover:bg-rose-400 disabled:opacity-40 text-[13px] font-semibold text-white cursor-pointer"
            >
              {submitting
                ? "执行中…"
                : data.mode === "rollback"
                  ? "确认回滚至生产"
                  : "确认切换至生产"}
            </button>
          </div>
        </div>
      </form>
    </div>
  );
}
