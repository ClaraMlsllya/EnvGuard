export type EnvLevel = "dev" | "prod" | "unknown" | "error";
export type WindowMode = "dashboard" | "flyout";
export type WidgetMode = "taskbar" | "orb" | "none";
export type ThemeMode = "system" | "light" | "dark";
export type TaskbarPosition = "right" | "left";
export type TaskbarDensity = "standard" | "compact";

export interface EnvMetaPreview {
  app_env: string | null;
  app_debug: string | null;
  db_host: string | null;
  db_port: string | null;
}

export interface EnvSnapshot {
  initialized: boolean;
  config_error: string | null;
  level: EnvLevel;
  badge: string;
  db_value: string;
  db_display: string;
  warnings: string[];
  risk_warnings: string[];
  meta: EnvMetaPreview;
  config_cached: boolean;
  error_reason: string | null;
  synced_at: string;
  is_wsl: boolean;
  wsl_distro: string | null;
  watch_mode: string;
  busy: boolean;
  window_mode: WindowMode;
  main_visible: boolean;
  alert_muted: boolean;
  alert_active: boolean;
  alert_border_enabled: boolean;
  alert_watermark_enabled: boolean;
  alert_watermark_opacity: number;
  alert_watermark_show_db: boolean;
  project_name: string;
  project_path: string;
  env_field: string;
  dev_db: string;
  prod_db: string;
  trusted_dev_hosts: string[];
  has_password: boolean;
  topmost: boolean;
  close_action: "exit" | "minimize" | string;
  poll_ms: number;
  php_bin: string;
  auto_hide_after_switch: boolean;
  theme_mode: ThemeMode | string;
  system_dark: boolean;
  widget_mode: WidgetMode | string;
  taskbar_enabled: boolean;
  taskbar_position: TaskbarPosition | string;
  taskbar_density: TaskbarDensity | string;
  taskbar_offset_x: number;
  autostart: boolean;
  auto_check_updates: boolean;
  global_shortcut: string;
  shortcut_active: boolean;
  shortcut_error: string | null;
  backup_count: number;
  app_version: string;
  is_portable: boolean;
}

export interface ToastPayload {
  text: string;
  kind: "info" | "success" | "warning" | "error" | string;
}

export interface DetectedProject {
  name: string;
  path: string;
  current_db: string;
  env_status: string;
  is_wsl: boolean;
}

export interface DetectResponse {
  ok: boolean;
  message: string;
  candidates: DetectedProject[];
}

export interface AlertSettingsPayload {
  border_enabled: boolean;
  watermark_enabled: boolean;
  watermark_opacity: number;
  watermark_show_db: boolean;
  persist?: boolean;
  unmute_if_enabled?: boolean;
}

export interface TaskbarSettingsPayload {
  mode?: WidgetMode;
  enabled: boolean;
  position: TaskbarPosition;
  density: TaskbarDensity;
  offset_x: number;
  persist?: boolean;
}

export interface SettingsPayload {
  project_path: string;
  dev_db: string;
  prod_db: string;
  current_password: string;
  password: string;
  password_confirm: string;
  close_action: "exit" | "minimize";
  topmost: boolean;
  poll_ms: number;
  php_bin: string;
  auto_hide_after_switch: boolean;
  autostart: boolean;
  auto_check_updates: boolean;
  global_shortcut: string;
  alert_border_enabled?: boolean;
  alert_watermark_enabled?: boolean;
  alert_watermark_opacity?: number;
  alert_watermark_show_db?: boolean;
  theme_mode?: ThemeMode;
  widget_mode?: WidgetMode;
  taskbar_enabled?: boolean;
  taskbar_position?: TaskbarPosition;
  taskbar_density?: TaskbarDensity;
  taskbar_offset_x?: number;
  trusted_dev_hosts?: string[];
}

export interface SwitchPreview {
  project_name: string;
  from_label: string;
  to_label: string;
  current_value: string;
  target_value: string;
  target_level: string;
}

export interface SwitchPreparation {
  ok: boolean;
  already_current: boolean;
  needs_password: boolean;
  missing_password_config: boolean;
  snapshot_hash: string;
  message: string;
  preview: SwitchPreview | null;
}

export interface SwitchResult {
  ok: boolean;
  invalid_password: boolean;
  message: string;
  backup_path: string | null;
  target_label: string | null;
}

export interface BackupItem {
  filename: string;
  created_at: string;
  size_bytes: number;
  db_value: string;
  level: EnvLevel;
  badge: string;
  is_current_same: boolean;
  is_manual: boolean;
  note: string | null;
  is_duplicate: boolean;
}

export interface CreateBackupResult {
  filename: string;
  promoted_existing: boolean;
  updated_note: boolean;
  message: string;
}

export interface BackupDiffPreview {
  filename: string;
  current_db: string;
  backup_db: string;
  backup_level: EnvLevel;
  backup_badge: string;
  changed_keys: string[];
  added_keys: string[];
  removed_keys: string[];
  is_identical: boolean;
}

export interface RollbackPreparation {
  ok: boolean;
  already_same: boolean;
  needs_password: boolean;
  missing_password_config: boolean;
  snapshot_hash: string;
  message: string;
  filename: string;
  current_db: string;
  target_db: string;
  target_level: EnvLevel;
  target_badge: string;
}

export interface RollbackResult {
  ok: boolean;
  invalid_password: boolean;
  message: string;
  pre_rollback_backup: string | null;
}

export interface UpdateInfo {
  available: boolean;
  current_version: string;
  latest_version: string | null;
  notes: string | null;
  pub_date: string | null;
  release_url: string;
  can_auto_install: boolean;
}

export interface UpdateProgressPayload {
  downloaded: number;
  total: number | null;
  percent: number | null;
  phase: "downloading" | "verifying" | "installing" | string;
}
