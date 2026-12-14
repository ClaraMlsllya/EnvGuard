import { invoke } from "@tauri-apps/api/core";
import type {
  AlertSettingsPayload,
  BackupDiffPreview,
  BackupItem,
  DetectResponse,
  EnvSnapshot,
  RollbackPreparation,
  RollbackResult,
  SettingsPayload,
  SwitchPreparation,
  SwitchResult,
  UpdateInfo,
} from "./types";

export const api = {
  getInitialState: () => invoke<EnvSnapshot>("get_initial_state"),
  detectLaravelProjects: (path: string) =>
    invoke<DetectResponse>("detect_laravel_projects", { path }),
  saveSettings: (payload: SettingsPayload) =>
    invoke<EnvSnapshot>("save_settings", { payload }),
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
  collapseToOrb: () => invoke<void>("cmd_collapse_to_orb"),
  expandFromOrb: () => invoke<void>("cmd_expand_from_orb"),
  orbDragStart: () => invoke<void>("cmd_orb_drag_start"),
  orbDragMove: () => invoke<void>("cmd_orb_drag_move"),
  orbDragEnd: () => invoke<void>("cmd_orb_drag_end"),
  orbContextMenu: () => invoke<void>("cmd_orb_context_menu"),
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
