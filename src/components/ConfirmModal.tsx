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
    <div className="fixed inset-0 z-50 flex items-center justify-center bg-black/70 backdrop-blur-sm p-4">
      <form
        onSubmit={handleSubmit}
        className="w-full max-w-[420px] rounded-2xl bg-[#1D1214] border border-[#FF4D4D]/45 shadow-[0_18px_50px_rgba(0,0,0,0.7)] overflow-hidden"
      >
        <div data-tauri-drag-region className="h-1.5 hazard-stripe w-full" />

        <div className="p-4 space-y-3.5">
          <div
            data-tauri-drag-region
            className="flex items-start justify-between gap-2 select-none"
          >
            <div
              data-tauri-drag-region
              className="flex items-center gap-2.5 pointer-events-none"
            >
              <div className="w-8 h-8 rounded-xl bg-[#FF4D4D]/15 border border-[#FF4D4D]/35 flex items-center justify-center text-[#FF5252]">
                <AlertTriangle className="w-4 h-4" />
              </div>
              <div>
                <h2 className="text-[15px] font-bold text-[#FF6B6B]">
                  {data.title}
                </h2>
                <p className="text-[11px] text-white/55">{data.subtitle}</p>
              </div>
            </div>
            <button
              type="button"
              onClick={onCancel}
              disabled={submitting}
              className="p-1 rounded-lg text-white/45 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
            >
              <X className="w-4 h-4" />
            </button>
          </div>

          {/* Visual Diff Box */}
          <div className="rounded-xl bg-black/35 border border-white/[0.07] p-3 space-y-1.5">
            <div className="text-[10px] uppercase tracking-wider text-white/40">
              DB_DATABASE 变更预览
            </div>
            <div className="flex items-center gap-2 text-[13px] font-mono-code">
              <span className="truncate text-white/75 bg-white/[0.05] px-2 py-1 rounded-md max-w-[165px]">
                {data.currentDb}
              </span>
              <ArrowRight className="w-3.5 h-3.5 text-[#FF5252] shrink-0" />
              <span className="truncate text-[#FF8A80] font-semibold bg-[#FF4D4D]/15 border border-[#FF4D4D]/35 px-2 py-1 rounded-md max-w-[175px]">
                {data.targetDb}
              </span>
            </div>
          </div>

          {/* Password Input */}
          <div className="space-y-1.5">
            <label className="text-[12px] text-white/75 flex items-center gap-1.5">
              <Lock className="w-3.5 h-3.5 text-[#FF6B6B]" />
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
                className="w-full h-9 pl-3 pr-9 rounded-xl bg-black/45 border border-white/15 focus:border-[#FF5252] focus:outline-none text-[13px] text-white placeholder:text-white/30"
              />
              <button
                type="button"
                tabIndex={-1}
                onClick={() => setShowPwd((v) => !v)}
                className="absolute right-2.5 top-1/2 -translate-y-1/2 text-white/45 hover:text-white/80 cursor-pointer"
              >
                {showPwd ? (
                  <EyeOff className="w-4 h-4" />
                ) : (
                  <Eye className="w-4 h-4" />
                )}
              </button>
            </div>
            {errorText && (
              <p className="text-[11px] text-[#FF8A80] leading-snug">
                {errorText}
              </p>
            )}
          </div>

          <div className="flex items-center justify-end gap-2 pt-1">
            <button
              type="button"
              onClick={onCancel}
              disabled={submitting}
              className="h-8 px-3.5 rounded-lg bg-white/[0.08] hover:bg-white/[0.14] text-[12px] text-white/80 transition-colors cursor-pointer"
            >
              取消
            </button>
            <button
              type="submit"
              disabled={!password || submitting}
              className="h-8 px-4 rounded-lg bg-[#E53935] hover:bg-[#D32F2F] disabled:opacity-40 text-[12px] font-semibold text-white transition-colors cursor-pointer"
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
