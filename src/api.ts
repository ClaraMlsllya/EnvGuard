import { invoke } from "@tauri-apps/api/core";
import type {
  AlertSettingsPayload,
  BackupDiffPreview,
  BackupItem,
  CreateBackupResult,
  DetectResponse,
  EnvSnapshot,
  RollbackPreparation,
  RollbackResult,
  SettingsPayload,
  SwitchPreparation,
  SwitchResult,
  TaskbarSettingsPayload,
  UpdateInfo,
} from "./types";

export const api = {
  getInitialState: () => invoke<EnvSnapshot>("get_initial_state"),
  frontendReady: () => invoke<void>("cmd_frontend_ready"),
  detectLaravelProjects: (path: string) =>
    invoke<DetectResponse>("detect_laravel_projects", { path }),
  saveSettings: (payload: SettingsPayload) =>
    invoke<EnvSnapshot>("save_settings", { payload }),
  trustDevHost: (host: string) =>
    invoke<EnvSnapshot>("cmd_trust_dev_host", { host }),
  prepareSwitch: (targetKind: "dev" | "prod") =>
    invoke<SwitchPreparation>("cmd_prepare_switch", { targetKind }),
  executeSwitch: (
    targetKind: "dev" | "prod",
    password: string | null,
    expectedHash: string
  ) =>
    invoke<SwitchResult>("cmd_execute_switch", {
      targetKind,
      password,
      expectedHash,
    }),
  runConfigClear: () => invoke<void>("cmd_run_config_clear"),
  listBackups: () => invoke<BackupItem[]>("cmd_list_backups"),
  createManualBackup: (note: string | null) =>
    invoke<CreateBackupResult>("cmd_create_manual_backup", { note }),
  deleteBackup: (filename: string) =>
    invoke<void>("cmd_delete_backup", { filename }),
  deduplicateBackups: () => invoke<number>("cmd_deduplicate_backups"),
  previewBackup: (filename: string) =>
    invoke<BackupDiffPreview>("cmd_preview_backup", { filename }),
  prepareRollback: (filename: string) =>
    invoke<RollbackPreparation>("cmd_prepare_rollback", { filename }),
  executeRollback: (
    filename: string,
    password: string | null,
    expectedHash: string
  ) =>
    invoke<RollbackResult>("cmd_execute_rollback", {
      filename,
      password,
      expectedHash,
    }),
  openFolder: (kind: "project" | "backups") =>
    invoke<void>("cmd_open_folder", { kind }),
  toggleTopmost: () => invoke<boolean>("cmd_toggle_topmost"),
  updateAlertSettings: (payload: AlertSettingsPayload) =>
    invoke<EnvSnapshot>("cmd_update_alert_settings", { payload }),
  toggleAlertMute: () => invoke<void>("cmd_toggle_alert_mute"),
  updateTaskbarSettings: (payload: TaskbarSettingsPayload) =>
    invoke<EnvSnapshot>("cmd_update_taskbar_settings", { payload }),
  syncWindowTheme: (dark: boolean, followSystem = false) =>
    invoke<void>("cmd_sync_window_theme", { dark, followSystem }),
  showDashboard: () => invoke<void>("cmd_show_dashboard"),
  hideToTaskbar: () => invoke<void>("cmd_hide_to_taskbar"),
  resizeFlyout: (logicalHeight: number) =>
    invoke<number | null>("cmd_resize_flyout", { logicalHeight }),
  setFlyoutBlurLock: (locked: boolean) =>
    invoke<void>("cmd_set_flyout_blur_lock", { locked }),
  hideToTray: () => invoke<void>("cmd_hide_to_tray"),
  handleCloseButton: () => invoke<void>("cmd_handle_close_button"),
  exitApp: () => invoke<void>("cmd_exit_app"),
  refreshNow: () => invoke<void>("cmd_refresh_now"),
  getPendingUpdate: () => invoke<UpdateInfo | null>("cmd_get_pending_update"),
  checkUpdate: () => invoke<UpdateInfo>("cmd_check_update"),
  installUpdate: () => invoke<void>("cmd_install_update"),
  openReleasePage: (version?: string | null) =>
    invoke<void>("cmd_open_release_page", { version: version ?? null }),
};
