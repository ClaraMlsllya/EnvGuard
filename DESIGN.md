# EnvGuard Design System (`DESIGN.md`)

> Single source of truth for EnvGuard's desktop UI, inspired by Refero Styles (`styles.refero.design`) optical cool-blue alpha neutrality, Linear's dark hairline precision, and Vercel UI's restrained light surfaces — paired with safety-critical production alert prominence.

---

## 1. Visual Identity & Core Principles

- **Brand Emblem**: *Sentinel Owl* (`OwlBadge`), porcelain squircle with state-reactive eyes (`dev` emerald, `prod` crimson alert, `unknown` amber, `error` muted slate).
- **Porcelain & Obsidian Dual Theme**: Follows Windows Light/Dark mode by default (`system`), with explicit `light` (Porcelain) and `dark` (Obsidian) overrides synced directly to WebView2 and Win11 DWM (`cmd_sync_window_theme`).
- **Restraint in Dev, Unmistakable in Prod**:
  - Development & neutral states stay quiet, monochrome-first, and optical (`0.5px` ring-shadows, cool-blue alpha neutrals).
  - Production state breaks calm intentionally: crimson top hazard bar (`3px`), rose ambient wash, breathing hero border glow, and mandatory password confirmation.
- **Zero-Flash & High-DPI Native Craft**:
  - Canvas hex matches native Win32/WebView2 background (`#F7F8FB` light / `#101216` dark).
  - All numbers, ports, timestamps, counts, and percentages use `tabular-nums`.

---

## 2. Semantic Color & Surface Ladder

### 4-Tier Surface Hierarchy

| Token | Role | Light (Porcelain) | Dark (Obsidian) |
| --- | --- | --- | --- |
| `--bg-canvas` | Window & drawer base | `#f7f8fb` | `#101216` |
| `--bg-canvas-prod` | Window base in production | `#fff6f7` | `#160e11` |
| `--bg-surface` | Primary Bento cards & list items | `#ffffff` | `#181a20` |
| `--bg-surface-prod` | Primary Bento card in production | `#ffffff` | `#1d1216` |
| `--bg-recessed` | Segmented wells, DB bar, inputs | `#eef0f6` | `#121419` |
| `--bg-recessed-prod` | Segmented well in production | `#fcecef` | `#140c0f` |
| `--bg-elevated` | Popovers, modals, toasts | `#ffffff` | `#232630` |

### Cool-Blue Alpha Neutrals & Borders

| Token | Light | Dark |
| --- | --- | --- |
| `--bg-subtle` | `rgba(12, 41, 126, 0.03)` | `rgba(185, 201, 247, 0.04)` |
| `--bg-hover` | `rgba(12, 41, 126, 0.055)` | `rgba(185, 201, 247, 0.08)` |
| `--border-hairline` | `rgba(12, 41, 126, 0.085)` | `rgba(222, 210, 241, 0.085)` |
| `--border-strong` | `rgba(12, 26, 105, 0.16)` | `rgba(185, 201, 247, 0.16)` |

### Typography Hierarchy

| Token | Role | Light | Dark |
| --- | --- | --- | --- |
| `--text-primary` | Headings, active DB, primary labels | `#0d0f15` | `#f5f7fc` |
| `--text-secondary` | Secondary labels, descriptions | `#525769` | `#a8b0c6` |
| `--text-muted` | Metadata, helper text, inactive tabs | `#6f7179` | `#7c849c` |
| `--text-subtle` | Placeholders, uppercase field labels | `#8b90a2` | `#5d657c` |

### Semantic Status Accents

- **Safe / Dev (Emerald)**: `#059669` / `#10b981` (text `#047857` light, `#6ee7b7` dark)
- **Danger / Prod (Rose)**: `#e11d48` / `#f43f5e` (text `#be123c` light, `#fda4af` dark)
- **Risk / Cache (Amber)**: `#d97706` / `#f59e0b` (text `#92400e` light, `#fde68a` dark)
- **Info / WSL / Update (Sky)**: `#0284c7` / `#38bdf8`

---

## 3. Elevation & Optical Shadows

In Light mode, elevation combines a soft cool-blue shadow with a `0.5px` optical ring so borders stay razor-thin at 100%/125%/150% DPI. In Dark mode, elevation uses a `1px` top inner sheen paired with deep drop shadow.

- `--shadow-card`: Card surface rest state
- `--shadow-control`: Active segmented tab & tactile pills
- `--shadow-popover`: Quick alert control popover & floating menus
- `--shadow-modal`: Password confirmation & update dialogs

---

## 4. Concentric Radius Scale

Always obey **outer radius = inner radius + padding**:

| Tier | Value | Usage |
| --- | --- | --- |
| Container | `12px` (`rounded-xl`) / `14px` (`rounded-[14px]`) | Bento cards, modals, outer segmented wells |
| Control | `8px` (`rounded-lg`) / `10px` (`rounded-[10px]`) | Buttons, inputs, inner segmented tabs, DB bar |
| Micro | `6px` (`rounded-md`) | Toolbar icon buttons, status badges, metadata chips |

---

## 5. Typography, Scale & Hit Targets (Win11 Fluent 2 Compact)

- **UI Sans**: `"Microsoft YaHei UI", "Microsoft YaHei", "Segoe UI", system-ui, -apple-system, sans-serif`
- **Monospace**: `"Cascadia Code", "JetBrains Mono", Consolas, ui-monospace, monospace`
- **Tabular Numerals**: Mandatory (`tabular-nums`) for `synced_at`, `backup_count`, `DB_HOST:PORT`, `watermark_opacity`, `poll_ms`, file sizes, and versions.
- **Integer 6-Step Type Ramp** (avoid fractional `.5px` sizes on Windows ClearType; enforce **`12px` floor for Chinese body copy and primary controls**, allowing `11px` for compact status badges & secondary card sublabels):

| Step | Size | Usage |
| --- | --- | --- |
| Display / Hero | `22px` bold | Dashboard primary environment heading |
| Title / Active DB | `15px–16px` bold | Modal titles (`15px`), Dashboard active DB (`16px` mono) |
| Primary / Section | `14px` semibold | Dual-DB switcher titles, Flyout brand & active DB, Drawer titles |
| Body / Action | `13px` medium/regular | TitleBar brand, primary CTA buttons, inputs, runtime meta values, backup DB |
| Caption (Body Floor) | `12px` medium/regular | Secondary labels, DB subtext, Flyout controls, warnings, helper text, footer |
| Micro / Compact Tag | `10px–11px` | Compact status badges, secondary card hints, uppercase ASCII keys (`DB_HOST`, `WSL`), numeric badge counts |

- **Window & Control Dimensions**:
  - **Tray Flyout**: `380px` logical width (`220px–640px` adaptive height, zero scrollbar on normal screens).
  - **Main Dashboard**: `540×560` default (`500×500` min), `40px` frameless titlebar.
  - **Hit Targets**: Standard inputs & modal/drawer buttons `36px` (`h-9`, password emphasis input `40px` / `h-10`), toolbar & Flyout primary strips `28px` (`h-7`), compact controls `≥ 24px` (meets WCAG 2.2 AA minimum).

---

## 6. Motion Timings

| Token | Duration | Usage |
| --- | --- | --- |
| `--eg-duration-instant` | `90ms` | Hover highlights, active press feedback (`.pressable` `scale-[0.985]`) |
| `--eg-duration-fast` | `150ms` | Segmented switch transitions, icon toggles, chevron rotation |
| `--eg-duration-normal` | `200ms` | Popovers, drawers, progress bars, theme color transitions |

All decorative infinite animations (`prod-card-pulse`, `animate-pulse`) pause automatically when `.animations-paused` is applied (window hidden or occluded).

---

## 7. Do / Don't

- **Do** use semantic CSS tokens (`bg-canvas`, `bg-surface`, `bg-recessed`, `bg-elevated`, `border-hairline`, `text-ink`, `text-ink-secondary`, `text-ink-muted`, `shadow-card`, `shadow-control`) across all components.
- **Do** preserve high-contrast crimson visual cues in `prod` across Dashboard, Flyout, Taskbar/Orb, and ConfirmModal.
- **Don't** introduce marketing-site flourishes (editorial serifs, giant `32px+` radii, rainbow text sweeps) into dense desktop utility views.
- **Don't** hardcode `#F4F7FB` or `#0B0D11` in individual components; update root tokens and `cmd_sync_window_theme` together.
