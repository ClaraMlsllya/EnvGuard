import { useEffect, useState } from "react";
import {
  ChevronDown,
  ChevronRight,
  FolderOpen,
  History,
  Lock,
  RefreshCw,
  RotateCcw,
  X,
} from "lucide-react";
import { api } from "../api";
import type { BackupDiffPreview, BackupItem, EnvLevel } from "../types";

interface BackupDrawerProps {
  open: boolean;
  busy: boolean;
  onClose: () => void;
  onRequestRollback: (item: BackupItem) => void;
}

const LEVEL_BADGE: Record<EnvLevel, string> = {
  dev: "bg-[#B6FF3B]/15 text-[#B6FF3B] border-[#B6FF3B]/35",
  prod: "bg-[#FF4D4D]/15 text-[#FF8A80] border-[#FF4D4D]/40",
  unknown: "bg-[#FFB74D]/15 text-[#FFB74D] border-[#FFB74D]/35",
  error: "bg-white/10 text-white/55 border-white/15",
};

function formatBytes(bytes: number): string {
  if (bytes < 1024) return `${bytes} B`;
  return `${(bytes / 1024).toFixed(1)} KB`;
}

export function BackupDrawer({
  open,
  busy,
  onClose,
  onRequestRollback,
}: BackupDrawerProps) {
  const [items, setItems] = useState<BackupItem[]>([]);
  const [loading, setLoading] = useState(false);
  const [expandedFile, setExpandedFile] = useState<string | null>(null);
  const [diffMap, setDiffMap] = useState<Record<string, BackupDiffPreview>>({});
  const [diffLoading, setDiffLoading] = useState<string | null>(null);

  const loadList = async () => {
    setLoading(true);
    try {
      const list = await api.listBackups();
      setItems(list);
    } catch {
      setItems([]);
    } finally {
      setLoading(false);
    }
  };

  useEffect(() => {
    if (open) {
      setExpandedFile(null);
      setDiffMap({});
      void loadList();
    }
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") onClose();
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [open, onClose]);

  const togglePreview = async (filename: string) => {
    if (expandedFile === filename) {
      setExpandedFile(null);
      return;
    }
    setExpandedFile(filename);
    if (!diffMap[filename]) {
      setDiffLoading(filename);
      try {
        const diff = await api.previewBackup(filename);
        setDiffMap((prev) => ({ ...prev, [filename]: diff }));
      } catch {
        // Ignore preview error; user can still inspect folder
      } finally {
        setDiffLoading(null);
      }
    }
  };

  if (!open) return null;

  return (
    <div className="fixed inset-0 z-40 bg-[#121417]/95 backdrop-blur-md flex flex-col">
      {/* Header (draggable) */}
      <div
        data-tauri-drag-region
        className="h-11 shrink-0 px-4 border-b border-white/[0.08] flex items-center justify-between select-none"
      >
        <div
          data-tauri-drag-region
          className="flex items-center gap-2 pointer-events-none"
        >
          <History className="w-4 h-4 text-[#B6FF3B]" />
          <span className="text-[13px] font-semibold text-white">
            自动备份与一键回滚
          </span>
          <span className="text-[10px] px-1.5 py-0.5 rounded bg-white/[0.06] text-white/55">
            保留最近 20 份
          </span>
        </div>

        <div className="flex items-center gap-1">
          <button
            type="button"
            onClick={() => void api.openFolder("backups")}
            title="在资源管理器中打开备份目录"
            className="h-7 px-2 rounded-lg text-[11px] text-white/65 hover:text-white hover:bg-white/[0.08] flex items-center gap-1 transition-colors cursor-pointer"
          >
            <FolderOpen className="w-3.5 h-3.5" />
            <span>目录</span>
          </button>
          <button
            type="button"
            onClick={() => void loadList()}
            title="刷新列表"
            className="h-7 w-7 rounded-lg text-white/60 hover:text-white hover:bg-white/[0.08] flex items-center justify-center transition-colors cursor-pointer"
          >
            <RefreshCw className={`w-3.5 h-3.5 ${loading ? "animate-spin" : ""}`} />
          </button>
          <button
            type="button"
            onClick={onClose}
            className="h-7 w-7 rounded-lg text-white/60 hover:text-white hover:bg-white/[0.08] flex items-center justify-center transition-colors cursor-pointer"
          >
            <X className="w-4 h-4" />
          </button>
        </div>
      </div>

      {/* Info strip */}
      <div className="px-4 py-2 text-[11px] text-white/50 bg-white/[0.02] border-b border-white/[0.05]">
        每次切换或回滚前均自动备份当前 <code className="font-mono-code text-white/75">.env</code>；回滚到生产备份同样需要切换密码验证。
      </div>

      {/* List */}
      <div className="flex-1 overflow-y-auto p-3 space-y-2">
        {loading && items.length === 0 ? (
          <div className="h-full flex items-center justify-center text-[12px] text-white/45">
            正在读取备份列表…
          </div>
        ) : items.length === 0 ? (
          <div className="h-full flex flex-col items-center justify-center gap-2 text-white/40">
            <History className="w-7 h-7 opacity-40" />
            <p className="text-[12px]">暂无备份记录</p>
            <p className="text-[11px] text-white/30">
              执行环境切换时会自动生成历史快照
            </p>
          </div>
        ) : (
          items.map((item) => {
            const expanded = expandedFile === item.filename;
            const diff = diffMap[item.filename];
            const isProd = item.level === "prod";

            return (
              <div
                key={item.filename}
                className="rounded-xl bg-white/[0.03] border border-white/[0.07] hover:border-white/[0.14] transition-colors overflow-hidden"
              >
                <div className="p-2.5 flex items-center justify-between gap-2">
                  <button
                    type="button"
                    onClick={() => void togglePreview(item.filename)}
                    className="flex-1 min-w-0 text-left flex items-center gap-2 cursor-pointer"
                  >
                    {expanded ? (
                      <ChevronDown className="w-3.5 h-3.5 text-white/45 shrink-0" />
                    ) : (
                      <ChevronRight className="w-3.5 h-3.5 text-white/45 shrink-0" />
                    )}
                    <div className="min-w-0 flex-1">
                      <div className="flex items-center gap-1.5">
                        <span
                          className={`text-[10px] px-1.5 py-0.5 rounded border font-medium shrink-0 ${LEVEL_BADGE[item.level]}`}
                        >
                          {item.badge}
                        </span>
                        <span className="font-mono-code text-[12px] text-white/90 truncate">
                          {item.db_value}
                        </span>
                        {item.is_current_same && (
                          <span className="text-[10px] px-1.5 py-0.5 rounded bg-white/10 text-white/65 shrink-0">
                            与当前一致
                          </span>
                        )}
                      </div>
                      <div className="mt-1 flex items-center gap-2 text-[10px] text-white/45">
                        <span>{item.created_at}</span>
                        <span>·</span>
                        <span>{formatBytes(item.size_bytes)}</span>
                      </div>
                    </div>
                  </button>

                  <button
                    type="button"
                    disabled={busy || item.is_current_same}
                    onClick={() => onRequestRollback(item)}
                    className={`h-7 px-2.5 rounded-lg text-[11px] font-medium flex items-center gap-1 shrink-0 transition-colors cursor-pointer disabled:opacity-35 disabled:cursor-not-allowed ${
                      isProd
                        ? "bg-[#FF4D4D]/15 hover:bg-[#FF4D4D]/25 text-[#FF8A80] border border-[#FF4D4D]/35"
                        : "bg-white/[0.08] hover:bg-white/[0.15] text-white/85"
                    }`}
                  >
                    {isProd ? (
                      <Lock className="w-3 h-3" />
                    ) : (
                      <RotateCcw className="w-3 h-3" />
                    )}
                    <span>回滚</span>
                  </button>
                </div>

                {expanded && (
                  <div className="px-3 pb-2.5 pt-2 border-t border-white/[0.06] bg-black/25 text-[11px] space-y-1.5">
                    {diffLoading === item.filename ? (
                      <div className="text-white/45">正在分析变更摘要…</div>
                    ) : diff ? (
                      diff.is_identical ? (
                        <div className="text-white/55">
                          该备份与当前 .env 内容完全一致。
                        </div>
                      ) : (
                        <>
                          <div className="text-white/65">
                            数据库：
                            <span className="font-mono-code text-white/80">
                              {diff.current_db}
                            </span>{" "}
                            →{" "}
                            <span
                              className={`font-mono-code font-semibold ${
                                isProd ? "text-[#FF8A80]" : "text-[#B6FF3B]"
                              }`}
                            >
                              {diff.backup_db}
                            </span>
                          </div>
                          {diff.changed_keys.length > 0 && (
                            <div className="text-white/55">
                              变更键：
                              <span className="font-mono-code text-amber-300/90">
                                {diff.changed_keys.join(", ")}
                              </span>
                            </div>
                          )}
                          {diff.added_keys.length > 0 && (
                            <div className="text-white/55">
                              恢复后新增键：
                              <span className="font-mono-code text-emerald-300/90">
                                {diff.added_keys.join(", ")}
                              </span>
                            </div>
                          )}
                          {diff.removed_keys.length > 0 && (
                            <div className="text-white/55">
                              恢复后移除键：
                              <span className="font-mono-code text-rose-300/90">
                                {diff.removed_keys.join(", ")}
                              </span>
                            </div>
                          )}
                          {diff.changed_keys.length === 0 &&
                            diff.added_keys.length === 0 &&
                            diff.removed_keys.length === 0 && (
                              <div className="text-white/45">
                                仅注释、空行或换行格式存在差异。
                              </div>
                            )}
                        </>
                      )
                    ) : (
                      <div className="text-white/45">暂无差异详情</div>
                    )}
                    <div className="text-[10px] font-mono-code text-white/30 truncate">
                      文件：{item.filename}
                    </div>
                  </div>
                )}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}
