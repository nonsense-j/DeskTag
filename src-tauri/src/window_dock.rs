#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::sync::Mutex;
use std::sync::{Arc, RwLock};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use std::time::{Duration, Instant};

use tauri::{AppHandle, Emitter};
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use tokio::sync::Notify;

use crate::models::{DeviceSettings, DockMode, DockState, TabWidthMode};
pub use crate::platform_win::WorkAreaRect;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
use crate::storage::StorageManager;

pub const DEFAULT_PANEL_WIDTH: u32 = 480;
pub const DEFAULT_PANEL_HEIGHT: u32 = 680;
pub const DEFAULT_TAB_WIDTH: u32 = 64;
pub const TOP_TAB_HEIGHT: u32 = 40;
pub const DOCK_TRANSITION_EVENT: &str = "desktag://dock-transition";
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const COLLAPSE_ANIM_MS: u64 = 290;
#[cfg(target_os = "windows")]
const EXPAND_CLOAK_FAILSAFE_MS: u64 = 180;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MIN_PANEL_WIDTH: f64 = 360.0;
#[cfg(not(any(target_os = "android", target_os = "ios")))]
const MIN_PANEL_HEIGHT: f64 = 460.0;

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DockTransitionEvent {
    pub phase: &'static str, // "expanding" | "collapsing" | "idle"
    pub mode: DockMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

pub fn is_full_hide_mode(mode: DockMode) -> bool {
    matches!(
        mode,
        DockMode::RightHide | DockMode::LeftHide | DockMode::TopHide
    )
}

pub fn is_top_mode(mode: DockMode) -> bool {
    matches!(mode, DockMode::TopTabs | DockMode::TopHide)
}

fn effective_tab_width(device: &DeviceSettings) -> u32 {
    device.uniform_tab_width.clamp(48, 120)
}

/// Compute expanded physical window rectangle for any of the 6 DeskTag edge-docking modes,
/// clamped cleanly inside `work` (the active monitor's WorkArea).
pub fn compute_expanded_rect(device: &DeviceSettings, work: &WorkAreaRect) -> PhysicalRect {
    compute_expanded_rect_with_anchor(device, work, None, None)
}

/// Compute expanded physical window rectangle while optionally anchoring to the current
/// collapsed strip position (`anchor_y` for Right/Left dock modes, `anchor_x` for Top dock modes)
/// so expanding preserves exact cross-axis continuity (`ΔY = 0` / `ΔX = 0`) within `work`.
pub fn compute_expanded_rect_with_anchor(
    device: &DeviceSettings,
    work: &WorkAreaRect,
    anchor_x: Option<i32>,
    anchor_y: Option<i32>,
) -> PhysicalRect {
    let scale = work.scale_factor.max(0.5);
    let tab_w = effective_tab_width(device);
    let panel_w = device.panel_width.clamp(340, 1200);
    let panel_h = device.panel_height.clamp(420, 1400);

    let (logical_w, logical_h) = if is_top_mode(device.dock_mode) {
        (panel_w, panel_h + TOP_TAB_HEIGHT)
    } else {
        (panel_w + tab_w, panel_h)
    };

    let max_w = work.width().max(200);
    let max_h = work.height().max(200);
    let phys_w = ((logical_w as f64 * scale).round() as i32).clamp(200, max_w);
    let phys_h = ((logical_h as f64 * scale).round() as i32).clamp(200, max_h);

    let default_x = work.left + (work.width() - phys_w) / 2;
    let default_y = work.top + (work.height() - phys_h) / 2;

    let (x, y) = match device.dock_mode {
        DockMode::RightTabs | DockMode::RightHide => {
            let x = work.right - phys_w;
            let y = anchor_y
                .or(device.panel_y)
                .unwrap_or(default_y)
                .clamp(work.top, (work.bottom - phys_h).max(work.top));
            (x, y)
        }
        DockMode::LeftTabs | DockMode::LeftHide => {
            let x = work.left;
            let y = anchor_y
                .or(device.panel_y)
                .unwrap_or(default_y)
                .clamp(work.top, (work.bottom - phys_h).max(work.top));
            (x, y)
        }
        DockMode::TopTabs | DockMode::TopHide => {
            let x = anchor_x
                .or(device.panel_x)
                .unwrap_or(default_x)
                .clamp(work.left, (work.right - phys_w).max(work.left));
            let y = work.top;
            (x, y)
        }
    };

    PhysicalRect {
        x,
        y,
        width: phys_w as u32,
        height: phys_h as u32,
    }
}

/// Compute collapsed protruding-tab-strip physical rectangle for `*_tabs` docking modes,
/// flush against the docked edge so it NEVER bleeds onto adjacent monitors.
pub fn compute_collapsed_tabs_rect(
    device: &DeviceSettings,
    work: &WorkAreaRect,
    anchor_x: Option<i32>,
    anchor_y: Option<i32>,
) -> PhysicalRect {
    let scale = work.scale_factor.max(0.5);
    let expanded = compute_expanded_rect(device, work);
    let tab_w_phys = ((effective_tab_width(device) as f64 * scale).round() as i32)
        .clamp(36, work.width().max(36));
    let top_h_phys =
        ((TOP_TAB_HEIGHT as f64 * scale).round() as i32).clamp(32, work.height().max(32));

    match device.dock_mode {
        DockMode::RightTabs | DockMode::RightHide => {
            let h = expanded.height as i32;
            let y = anchor_y
                .unwrap_or(expanded.y)
                .clamp(work.top, (work.bottom - h).max(work.top));
            PhysicalRect {
                x: work.right - tab_w_phys,
                y,
                width: tab_w_phys as u32,
                height: h as u32,
            }
        }
        DockMode::LeftTabs | DockMode::LeftHide => {
            let h = expanded.height as i32;
            let y = anchor_y
                .unwrap_or(expanded.y)
                .clamp(work.top, (work.bottom - h).max(work.top));
            PhysicalRect {
                x: work.left,
                y,
                width: tab_w_phys as u32,
                height: h as u32,
            }
        }
        DockMode::TopTabs | DockMode::TopHide => {
            let w = expanded.width as i32;
            let x = anchor_x
                .unwrap_or(expanded.x)
                .clamp(work.left, (work.right - w).max(work.left));
            PhysicalRect {
                x,
                y: work.top,
                width: w as u32,
                height: top_h_phys as u32,
            }
        }
    }
}

/// Check if physical cursor coordinates `(cx, cy)` are within `threshold_px` of the
/// docked screen edge on `work`.
pub fn cursor_at_dock_edge(
    mode: DockMode,
    work: &WorkAreaRect,
    cx: i32,
    cy: i32,
    threshold_px: i32,
) -> bool {
    let t = threshold_px.max(1);
    match mode {
        DockMode::RightTabs | DockMode::RightHide => {
            cx >= work.right - t && cx <= work.right + t && cy >= work.top && cy <= work.bottom
        }
        DockMode::LeftTabs | DockMode::LeftHide => {
            cx >= work.left - t && cx <= work.left + t && cy >= work.top && cy <= work.bottom
        }
        DockMode::TopTabs | DockMode::TopHide => {
            cy >= work.top - t && cy <= work.top + t && cx >= work.left && cx <= work.right
        }
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
const BLUR_LOW_MEMORY_DELAY: Duration = Duration::from_secs(30);

#[cfg(not(any(target_os = "android", target_os = "ios")))]
struct WindowCreateGuard<'a> {
    set: &'a Mutex<HashSet<String>>,
    label: String,
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
impl Drop for WindowCreateGuard<'_> {
    fn drop(&mut self) {
        if let Ok(mut guard) = self.set.lock() {
            guard.remove(&self.label);
        }
    }
}

pub struct DockController {
    state: RwLock<DockState>,
    device_cache: RwLock<DeviceSettings>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    last_work_area: RwLock<Option<WorkAreaRect>>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    suppress_persist_until: Mutex<Instant>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    last_expand_at: Mutex<Instant>,
    auto_hide_paused: AtomicBool,
    hidden_to_tray: AtomicBool,
    collapse_anim_gen: Arc<AtomicU64>,
    collapsing: Arc<AtomicBool>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    geometry_gen: AtomicU64,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    creating_windows: Mutex<HashSet<String>>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    hide_trim_gen: Arc<AtomicU64>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    blur_low_gen: Arc<AtomicU64>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    expand_cloak_gen: Arc<AtomicU64>,
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    watcher_notify: Arc<Notify>,
}

impl DockController {
    pub fn new(device: &DeviceSettings) -> Self {
        Self {
            state: RwLock::new(DockState::from_device(device)),
            device_cache: RwLock::new(device.clone()),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            last_work_area: RwLock::new(None),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            suppress_persist_until: Mutex::new(Instant::now()),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            last_expand_at: Mutex::new(Instant::now()),
            auto_hide_paused: AtomicBool::new(false),
            hidden_to_tray: AtomicBool::new(false),
            collapse_anim_gen: Arc::new(AtomicU64::new(0)),
            collapsing: Arc::new(AtomicBool::new(false)),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            geometry_gen: AtomicU64::new(0),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            creating_windows: Mutex::new(HashSet::new()),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            hide_trim_gen: Arc::new(AtomicU64::new(0)),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            blur_low_gen: Arc::new(AtomicU64::new(0)),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            expand_cloak_gen: Arc::new(AtomicU64::new(0)),
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            watcher_notify: Arc::new(Notify::new()),
        }
    }

    pub fn is_collapsing(&self) -> bool {
        self.collapsing.load(Ordering::SeqCst)
    }

    fn bump_collapse_anim_gen(&self) -> u64 {
        self.collapse_anim_gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    /// Cancel any in-flight slide-out collapse animation and return whether one was active.
    fn cancel_collapse_animation(&self) -> bool {
        self.bump_collapse_anim_gen();
        self.collapsing.swap(false, Ordering::SeqCst)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn bump_hide_trim_gen(&self) -> u64 {
        self.hide_trim_gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn bump_blur_low_gen(&self) -> u64 {
        self.blur_low_gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn bump_expand_cloak_gen(&self) -> u64 {
        self.expand_cloak_gen.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn reveal_expanded_window(&self, app: &AppHandle) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        let _ = self.bump_expand_cloak_gen();
        #[cfg(target_os = "windows")]
        {
            use tauri::Manager;
            if let Some(win) = app.get_webview_window("main") {
                crate::platform_win::set_window_cloaked(&win, false);
            }
        }
        #[cfg(not(target_os = "windows"))]
        let _ = app;
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn notify_watcher(&self) {
        self.watcher_notify.notify_one();
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn watcher_needs_polling(&self) -> bool {
        if self.hidden_to_tray.load(Ordering::SeqCst) || self.is_collapsing() {
            return false;
        }
        let st = self.get_state();
        if st.collapsed && is_full_hide_mode(st.mode) {
            return true;
        }
        !st.collapsed && st.auto_hide && !self.auto_hide_paused.load(Ordering::SeqCst)
    }

    pub fn get_state(&self) -> DockState {
        self.state
            .read()
            .map(|g| g.clone())
            .unwrap_or_else(|_| DockState::from_device(&DeviceSettings::default()))
    }

    fn current_device(&self) -> DeviceSettings {
        self.device_cache
            .read()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    fn update_device_cache(&self, device: &DeviceSettings) {
        if let Ok(mut guard) = self.device_cache.write() {
            *guard = device.clone();
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn suppress_persist_briefly(&self) {
        if let Ok(mut guard) = self.suppress_persist_until.lock() {
            *guard = Instant::now() + Duration::from_millis(350);
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn is_persist_suppressed(&self) -> bool {
        self.suppress_persist_until
            .lock()
            .map(|t| Instant::now() < *t)
            .unwrap_or(false)
    }

    fn emit_dock_state(&self, app: &AppHandle, state: &DockState) {
        let _ = app.emit("desktag://dock-state", state);
    }

    fn emit_dock_transition(&self, app: &AppHandle, phase: &'static str, mode: DockMode) {
        let _ = app.emit(DOCK_TRANSITION_EVENT, DockTransitionEvent { phase, mode });
    }

    pub fn set_auto_hide_paused(&self, paused: bool) {
        self.auto_hide_paused.store(paused, Ordering::SeqCst);
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.notify_watcher();
    }

    /// Apply initial docked position, size, and always-on-top state on desktop startup.
    pub fn apply_initial_layout(&self, app: &AppHandle, device: &DeviceSettings) {
        self.update_device_cache(device);
        let next = {
            let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
            self.cancel_collapse_animation();
            guard.mode = device.dock_mode;
            guard.auto_hide = device.auto_hide;
            guard.always_on_top = device.always_on_top;
            guard.collapsed = false;
            guard.clone()
        };

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::Manager;
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_always_on_top(device.always_on_top);
                #[cfg(target_os = "macos")]
                crate::platform_mac::apply_window_spaces_behavior(&win, device.always_on_top);

                if let Some(work) = self.resolve_work_area_for_device(&win, device) {
                    self.store_work_area(work.clone());
                    let rect = compute_expanded_rect(device, &work);
                    self.apply_window_rect(&win, rect, true);
                }
            }
            self.notify_watcher();
        }

        self.emit_dock_transition(app, "idle", next.mode);
        self.emit_dock_state(app, &next);
    }

    pub fn sync_from_device(&self, app: &AppHandle, device: &DeviceSettings) -> DockState {
        let prev_device = self.current_device();
        self.update_device_cache(device);

        let size_changed = prev_device.panel_width != device.panel_width
            || prev_device.panel_height != device.panel_height
            || prev_device.uniform_tab_width != device.uniform_tab_width;

        let (mode_changed, was_collapsing, next) = {
            let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
            let mode_changed = guard.mode != device.dock_mode;
            let was_collapsing = if mode_changed || size_changed {
                self.cancel_collapse_animation()
            } else {
                false
            };
            guard.mode = device.dock_mode;
            guard.auto_hide = device.auto_hide;
            guard.always_on_top = device.always_on_top;
            (mode_changed, was_collapsing, guard.clone())
        };

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::Manager;
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_always_on_top(device.always_on_top);
                #[cfg(target_os = "macos")]
                crate::platform_mac::apply_window_spaces_behavior(&win, device.always_on_top);

                if mode_changed || size_changed {
                    self.reapply_geometry_for_state(&win, &next, device);
                }
            }
            self.notify_watcher();
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = (mode_changed, size_changed);

        if was_collapsing {
            self.emit_dock_transition(app, "idle", next.mode);
        }
        self.emit_dock_state(app, &next);
        next
    }

    pub fn set_mode(&self, app: &AppHandle, mode: DockMode) -> DockState {
        let mut device = self.current_device();
        device.dock_mode = mode;
        self.update_device_cache(&device);

        let (was_collapsing, next) = {
            let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
            let was_collapsing = self.cancel_collapse_animation();
            guard.mode = mode;
            // Expanding when switching docking mode gives immediate visual feedback at the new edge.
            guard.collapsed = false;
            self.hidden_to_tray.store(false, Ordering::SeqCst);
            (was_collapsing, guard.clone())
        };

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::Manager;
            self.bump_hide_trim_gen();
            self.bump_blur_low_gen();
            if let Some(win) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    let _ = self.bump_expand_cloak_gen();
                    crate::platform_win::set_window_cloaked(&win, false);
                    crate::platform_win::set_window_no_activate(&win, false);
                    crate::platform_win::resume_webview(&win);
                }
                self.reapply_geometry_for_state(&win, &next, &device);
                let _ = win.show();
            }
            if let Ok(mut t) = self.last_expand_at.lock() {
                *t = Instant::now();
            }
            self.notify_watcher();
        }
        if was_collapsing {
            self.emit_dock_transition(app, "idle", next.mode);
        }
        self.emit_dock_state(app, &next);
        next
    }

    pub fn set_auto_hide(&self, app: &AppHandle, enabled: bool) -> DockState {
        let mut device = self.current_device();
        device.auto_hide = enabled;
        self.update_device_cache(&device);

        let mut next = self.get_state();
        next.auto_hide = enabled;
        if let Ok(mut guard) = self.state.write() {
            *guard = next.clone();
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        self.notify_watcher();
        self.emit_dock_state(app, &next);
        next
    }

    pub fn set_always_on_top(&self, app: &AppHandle, enabled: bool) -> DockState {
        let mut device = self.current_device();
        device.always_on_top = enabled;
        self.update_device_cache(&device);

        let mut next = self.get_state();
        next.always_on_top = enabled;
        if let Ok(mut guard) = self.state.write() {
            *guard = next.clone();
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::Manager;
            if let Some(win) = app.get_webview_window("main") {
                let _ = win.set_always_on_top(enabled);
                #[cfg(target_os = "macos")]
                crate::platform_mac::apply_window_spaces_behavior(&win, enabled);
            }
        }
        self.emit_dock_state(app, &next);
        next
    }

    pub fn expand(&self, app: &AppHandle) -> DockState {
        let device = self.current_device();
        let (was_collapsed, was_collapsing, was_hidden_to_tray, next) = {
            let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
            let was_collapsed = guard.collapsed;
            let was_collapsing = self.cancel_collapse_animation();
            let was_hidden_to_tray = self.hidden_to_tray.swap(false, Ordering::SeqCst);
            guard.collapsed = false;
            (
                was_collapsed,
                was_collapsing,
                was_hidden_to_tray,
                guard.clone(),
            )
        };

        let should_animate_expand = was_collapsed || was_collapsing || was_hidden_to_tray;

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::Manager;
            self.bump_hide_trim_gen();
            self.bump_blur_low_gen();
            if let Ok(mut t) = self.last_expand_at.lock() {
                *t = Instant::now();
            }
            if let Some(win) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                let cloaked_for_expand = if was_collapsed || was_hidden_to_tray {
                    // Cloak on DWM across the sliver -> full-width SetWindowPos so Windows never
                    // paints the stale sliver swapchain at the new expanded origin before WebView2
                    // commits its parked full-width frame. Frontend calls `reveal_expanded_window`
                    // as soon as the parked frame paints; failsafe timer guarantees uncloak.
                    let cloak_gen = self.bump_expand_cloak_gen();
                    crate::platform_win::set_window_cloaked(&win, true);
                    let app_uncloak = app.clone();
                    let gen_ref = Arc::clone(&self.expand_cloak_gen);
                    tauri::async_runtime::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(EXPAND_CLOAK_FAILSAFE_MS)).await;
                        if gen_ref.load(Ordering::SeqCst) == cloak_gen {
                            if let Some(w) = app_uncloak.get_webview_window("main") {
                                crate::platform_win::set_window_cloaked(&w, false);
                            }
                        }
                    });
                    true
                } else {
                    let _ = self.bump_expand_cloak_gen();
                    crate::platform_win::set_window_cloaked(&win, false);
                    false
                };
                #[cfg(target_os = "windows")]
                {
                    let _ = cloaked_for_expand;
                    crate::platform_win::set_window_no_activate(&win, false);
                    crate::platform_win::resume_webview(&win);
                }

                // When reversing mid-collapse (`was_collapsing && !was_collapsed && !was_hidden_to_tray`),
                // the OS window is STILL at full expanded geometry — skip resize/reposition completely.
                if was_collapsed || was_hidden_to_tray {
                    let anchor_pos = if was_collapsed && !is_full_hide_mode(next.mode) {
                        win.outer_position()
                            .ok()
                            .filter(|p| p.x > -16_000 && p.y > -16_000)
                    } else {
                        None
                    };
                    if let Some(work) = self.resolve_work_area_for_window(&win) {
                        self.store_work_area(work.clone());
                        let rect = compute_expanded_rect_with_anchor(
                            &device,
                            &work,
                            anchor_pos.map(|p| p.x),
                            anchor_pos.map(|p| p.y),
                        );
                        self.apply_window_rect(&win, rect, true);
                    }
                }
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
            self.notify_watcher();
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = device;

        if should_animate_expand {
            self.emit_dock_transition(app, "expanding", next.mode);
        }
        self.emit_dock_state(app, &next);
        next
    }

    pub fn collapse(self: &Arc<Self>, app: &AppHandle) -> DockState {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let (current, gen) = {
                let guard = self.state.read().unwrap_or_else(|e| e.into_inner());
                if guard.collapsed
                    || self.hidden_to_tray.load(Ordering::SeqCst)
                    || self
                        .collapsing
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_err()
                {
                    return guard.clone();
                }
                let gen = self.bump_collapse_anim_gen();
                (guard.clone(), gen)
            };

            // Emit collapsing phase immediately while keeping `collapsed: false` so the frontend
            // plays the 155ms GPU slide-out back to the docked edge before OS window trimming.
            self.emit_dock_transition(app, "collapsing", current.mode);
            self.notify_watcher();

            let dock = Arc::clone(self);
            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(Duration::from_millis(COLLAPSE_ANIM_MS)).await;
                dock.commit_collapse_if_current(&app_handle, gen);
            });

            current
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            self.cancel_collapse_animation();
            let mut next = self.get_state();
            next.collapsed = true;
            if let Ok(mut guard) = self.state.write() {
                *guard = next.clone();
            }
            self.emit_dock_state(app, &next);
            self.emit_dock_transition(app, "idle", next.mode);
            next
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn commit_collapse_if_current(&self, app: &AppHandle, gen: u64) {
        use tauri::Manager;

        let next = {
            let Ok(mut guard) = self.state.write() else {
                self.collapsing.store(false, Ordering::SeqCst);
                return;
            };
            if self.collapse_anim_gen.load(Ordering::SeqCst) != gen
                || self.hidden_to_tray.load(Ordering::SeqCst)
            {
                return;
            }
            self.collapsing.store(false, Ordering::SeqCst);
            guard.collapsed = true;
            guard.clone()
        };

        let device = self.current_device();
        self.bump_blur_low_gen();

        if self.collapse_anim_gen.load(Ordering::SeqCst) != gen
            || self.hidden_to_tray.load(Ordering::SeqCst)
        {
            return;
        }

        if let Some(win) = app.get_webview_window("main") {
            #[cfg(target_os = "windows")]
            {
                let _ = self.bump_expand_cloak_gen();
                crate::platform_win::set_window_cloaked(&win, false);
            }
            let full_hide = is_full_hide_mode(next.mode);
            if let Some(work) = self.resolve_work_area_for_window(&win) {
                self.store_work_area(work.clone());
                if full_hide {
                    let _ = win.hide();
                } else {
                    let pos = win
                        .outer_position()
                        .ok()
                        .filter(|p| p.x > -16_000 && p.y > -16_000);
                    let rect = compute_collapsed_tabs_rect(
                        &device,
                        &work,
                        pos.map(|p| p.x),
                        pos.map(|p| p.y),
                    );
                    #[cfg(target_os = "windows")]
                    crate::platform_win::set_window_no_activate(&win, true);
                    self.apply_window_rect(&win, rect, false);
                }
            } else if full_hide {
                let _ = win.hide();
            }

            #[cfg(target_os = "windows")]
            if full_hide {
                let trim_gen = self.bump_hide_trim_gen();
                crate::platform_win::suspend_webview(&win);
                crate::platform_win::schedule_hidden_trim(
                    app.clone(),
                    trim_gen,
                    Arc::clone(&self.hide_trim_gen),
                );
            } else {
                // Protruding tabs remain visible -> lower cache target without suspending.
                crate::platform_win::set_memory_usage_low(&win);
            }
        }

        if self.collapse_anim_gen.load(Ordering::SeqCst) != gen
            || self.hidden_to_tray.load(Ordering::SeqCst)
        {
            return;
        }

        self.notify_watcher();
        self.emit_dock_state(app, &next);
        self.emit_dock_transition(app, "idle", next.mode);
    }

    /// Toggle between expanded and collapsed (or reveal if hidden to tray).
    /// Triggering mid-collapse immediately cancels the slide-out and expands back open.
    pub fn toggle_expand(self: &Arc<Self>, app: &AppHandle) -> DockState {
        let current = self.get_state();
        let hidden = self.hidden_to_tray.load(Ordering::SeqCst);
        if hidden || current.collapsed || self.is_collapsing() {
            self.expand(app)
        } else {
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                use tauri::Manager;
                let visible = app
                    .get_webview_window("main")
                    .and_then(|w| w.is_visible().ok())
                    .unwrap_or(false);
                if !visible {
                    return self.expand(app);
                }
            }
            self.collapse(app)
        }
    }

    pub fn hide_to_tray(&self, app: &AppHandle) -> Result<(), String> {
        let (was_collapsing, mode) = {
            let guard = self.state.write().unwrap_or_else(|e| e.into_inner());
            let was_collapsing = self.cancel_collapse_animation();
            self.hidden_to_tray.store(true, Ordering::SeqCst);
            (was_collapsing, guard.mode)
        };
        if was_collapsing {
            self.emit_dock_transition(app, "idle", mode);
        }
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::Manager;
            self.bump_blur_low_gen();
            self.notify_watcher();
            if let Some(win) = app.get_webview_window("main") {
                win.hide().map_err(|e| format!("failed to hide window: {e}"))?;
                #[cfg(target_os = "windows")]
                {
                    let trim_gen = self.bump_hide_trim_gen();
                    crate::platform_win::suspend_webview(&win);
                    crate::platform_win::schedule_hidden_trim(
                        app.clone(),
                        trim_gen,
                        Arc::clone(&self.hide_trim_gen),
                    );
                }
            }
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = app;
        Ok(())
    }

    pub fn reset_layout(&self, app: &AppHandle, current: &DeviceSettings) -> DeviceSettings {
        let mut reset = current.clone();
        reset.panel_width = DEFAULT_PANEL_WIDTH;
        reset.panel_height = DEFAULT_PANEL_HEIGHT;
        reset.panel_x = None;
        reset.panel_y = None;
        reset.uniform_tab_width = DEFAULT_TAB_WIDTH;
        reset.tab_width_mode = TabWidthMode::Uniform;

        self.update_device_cache(&reset);

        let (was_collapsing, next) = {
            let mut guard = self.state.write().unwrap_or_else(|e| e.into_inner());
            let was_collapsing = self.cancel_collapse_animation();
            self.hidden_to_tray.store(false, Ordering::SeqCst);
            guard.mode = reset.dock_mode;
            guard.collapsed = false;
            guard.auto_hide = reset.auto_hide;
            guard.always_on_top = reset.always_on_top;
            (was_collapsing, guard.clone())
        };

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::Manager;
            self.bump_hide_trim_gen();
            self.bump_blur_low_gen();
            if let Ok(mut t) = self.last_expand_at.lock() {
                *t = Instant::now();
            }
            if let Some(win) = app.get_webview_window("main") {
                #[cfg(target_os = "windows")]
                {
                    let _ = self.bump_expand_cloak_gen();
                    crate::platform_win::set_window_cloaked(&win, false);
                    crate::platform_win::set_window_no_activate(&win, false);
                    crate::platform_win::resume_webview(&win);
                }
                if let Some(work) = self.resolve_work_area_for_window(&win) {
                    self.store_work_area(work.clone());
                    let rect = compute_expanded_rect(&reset, &work);
                    self.apply_window_rect(&win, rect, true);
                }
                let _ = win.show();
                let _ = win.unminimize();
                let _ = win.set_focus();
            }
            self.notify_watcher();
        }

        if was_collapsing {
            self.emit_dock_transition(app, "idle", next.mode);
        }
        self.emit_dock_state(app, &next);
        reset
    }

    /// Open (or focus) the standalone Calendar window.
    /// Thread-safe to call from `tauri::async_runtime::spawn_blocking` (off the Windows UI
    /// thread to prevent WebView2 `CreateCoreWebView2Controller` deadlocks) and guarded
    /// against duplicate rapid-click races.
    pub fn open_calendar_window(&self, app: &AppHandle) -> Result<(), String> {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
            const LABEL: &str = "calendar";

            if let Some(existing) = app.get_webview_window(LABEL) {
                let _ = existing.show();
                let _ = existing.unminimize();
                let _ = existing.set_focus();
                return Ok(());
            }

            {
                let mut creating = self
                    .creating_windows
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if !creating.insert(LABEL.to_string()) {
                    return Ok(());
                }
            }
            let _guard = WindowCreateGuard {
                set: &self.creating_windows,
                label: LABEL.to_string(),
            };

            if let Some(existing) = app.get_webview_window(LABEL) {
                let _ = existing.show();
                let _ = existing.unminimize();
                let _ = existing.set_focus();
                return Ok(());
            }

            self.bump_hide_trim_gen();

            let builder = WebviewWindowBuilder::new(
                app,
                LABEL,
                WebviewUrl::App("index.html?window=calendar".into()),
            )
            .title("DeskTag — 日历视图")
            .inner_size(960.0, 660.0)
            .min_inner_size(680.0, 520.0)
            .center()
            .decorations(false);

            #[cfg(target_os = "windows")]
            let builder = builder.transparent(false).shadow(true);
            #[cfg(not(target_os = "windows"))]
            let builder = builder.transparent(true);

            let win = builder
                .build()
                .map_err(|e| format!("failed to open calendar window: {e}"))?;

            #[cfg(target_os = "windows")]
            {
                crate::platform_win::apply_rounded_corners(&win);
                crate::platform_win::configure_webview_settings(&win);
            }
            #[cfg(not(target_os = "windows"))]
            let _ = win;
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = app;
        Ok(())
    }

    /// Open (or focus) a standalone popped-out Note window.
    /// Thread-safe to call from `tauri::async_runtime::spawn_blocking` and guarded against
    /// rapid duplicate creation races.
    pub fn open_note_window(&self, app: &AppHandle, note_id: &str) -> Result<(), String> {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            use tauri::{Manager, WebviewUrl, WebviewWindowBuilder};
            let safe_label: String = note_id
                .chars()
                .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
                .take(40)
                .collect();
            let label = format!("note-{safe_label}");

            if let Some(existing) = app.get_webview_window(&label) {
                let _ = existing.show();
                let _ = existing.unminimize();
                let _ = existing.set_focus();
                return Ok(());
            }

            {
                let mut creating = self
                    .creating_windows
                    .lock()
                    .unwrap_or_else(|e| e.into_inner());
                if !creating.insert(label.clone()) {
                    return Ok(());
                }
            }
            let _guard = WindowCreateGuard {
                set: &self.creating_windows,
                label: label.clone(),
            };

            if let Some(existing) = app.get_webview_window(&label) {
                let _ = existing.show();
                let _ = existing.unminimize();
                let _ = existing.set_focus();
                return Ok(());
            }

            self.bump_hide_trim_gen();

            let url = format!("index.html?window=note&noteId={safe_label}");
            let builder = WebviewWindowBuilder::new(app, &label, WebviewUrl::App(url.into()))
                .title("DeskTag — 便签")
                .inner_size(520.0, 660.0)
                .min_inner_size(340.0, 400.0)
                .center()
                .decorations(false);

            #[cfg(target_os = "windows")]
            let builder = builder.transparent(false).shadow(true);
            #[cfg(not(target_os = "windows"))]
            let builder = builder.transparent(true);

            let win = builder
                .build()
                .map_err(|e| format!("failed to open note window: {e}"))?;

            #[cfg(target_os = "windows")]
            {
                crate::platform_win::apply_rounded_corners(&win);
                crate::platform_win::configure_webview_settings(&win);
            }
            #[cfg(not(target_os = "windows"))]
            let _ = win;
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        {
            let _ = (app, note_id);
        }
        Ok(())
    }

    /// Handle focus transitions on the `main` window: after 30 seconds unfocused, drop WebView2
    /// memory usage target to `LOW`; restore `NORMAL` immediately on focus gain.
    pub fn on_main_focus_changed(self: &Arc<Self>, app: &AppHandle, focused: bool) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let gen = self.bump_blur_low_gen();
            if focused {
                #[cfg(target_os = "windows")]
                if !self.hidden_to_tray.load(Ordering::SeqCst)
                    && !self.get_state().collapsed
                    && !self.is_collapsing()
                {
                    use tauri::Manager;
                    if let Some(win) = app.get_webview_window("main") {
                        crate::platform_win::set_memory_usage_normal(&win);
                    }
                }
                #[cfg(not(target_os = "windows"))]
                let _ = (app, gen);
                return;
            }

            let dock = Arc::clone(self);
            let app_handle = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(BLUR_LOW_MEMORY_DELAY).await;
                if dock.blur_low_gen.load(Ordering::SeqCst) != gen {
                    return;
                }
                if dock.hidden_to_tray.load(Ordering::SeqCst) {
                    return;
                }
                #[cfg(target_os = "windows")]
                {
                    use tauri::Manager;
                    if let Some(win) = app_handle.get_webview_window("main") {
                        if !win.is_focused().unwrap_or(false) {
                            crate::platform_win::set_memory_usage_low(&win);
                        }
                    }
                }
                #[cfg(not(target_os = "windows"))]
                let _ = app_handle;
            });
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = (app, focused);
    }

    /// Persist user move/resize events debounced by 500ms (Magpie `keepAt` pattern),
    /// ignoring minimized (`-32000`), hidden, collapsed, or programmatic changes, and
    /// forward focus transitions for unfocused low-memory throttling.
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    pub fn handle_window_event(
        self: &Arc<Self>,
        app: &AppHandle,
        storage: &Arc<StorageManager>,
        event: &tauri::WindowEvent,
    ) {
        if let tauri::WindowEvent::Focused(focused) = event {
            self.on_main_focus_changed(app, *focused);
            return;
        }
        if !matches!(
            event,
            tauri::WindowEvent::Moved(_) | tauri::WindowEvent::Resized(_)
        ) {
            return;
        }
        if self.is_persist_suppressed() || self.get_state().collapsed || self.is_collapsing() {
            return;
        }

        let gen = self.geometry_gen.fetch_add(1, Ordering::SeqCst) + 1;
        let dock = Arc::clone(self);
        let app_handle = app.clone();
        let storage_ref = Arc::clone(storage);

        tauri::async_runtime::spawn(async move {
            tokio::time::sleep(Duration::from_millis(500)).await;
            if dock.geometry_gen.load(Ordering::SeqCst) != gen {
                return;
            }
            if dock.is_persist_suppressed() || dock.get_state().collapsed || dock.is_collapsing() {
                return;
            }
            dock.persist_current_geometry(&app_handle, &storage_ref);
        });
    }

    /// Spawn the Notify-gated desktop watcher handling:
    /// 1) Auto-hide collapse when cursor leaves expanded panel (+16px margin) for ~500ms
    /// 2) Full-hide (`*_hide`) screen-edge hover expand when cursor dwells within 3px for ~150ms.
    /// Parks completely (0 wakeups/sec) when hidden to tray or when neither mode needs polling.
    pub fn spawn_auto_hide_watcher(self: &Arc<Self>, app: AppHandle) {
        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            let dock = Arc::clone(self);
            tauri::async_runtime::spawn(async move {
                use tauri::Manager;
                let mut outside_since: Option<Instant> = None;
                let mut edge_dwell_since: Option<Instant> = None;

                loop {
                    if !dock.watcher_needs_polling() {
                        outside_since = None;
                        edge_dwell_since = None;
                        dock.watcher_notify.notified().await;
                        continue;
                    }

                    tokio::select! {
                        () = tokio::time::sleep(Duration::from_millis(150)) => {}
                        () = dock.watcher_notify.notified() => {
                            continue;
                        }
                    }

                    let st = dock.get_state();
                    let paused = dock.auto_hide_paused.load(Ordering::SeqCst);
                    let hidden_tray = dock.hidden_to_tray.load(Ordering::SeqCst);

                    if hidden_tray {
                        outside_since = None;
                        edge_dwell_since = None;
                        continue;
                    }

                    // Case 1: Full-hide collapsed -> detect cursor dwelling within 3px of docked edge.
                    if st.collapsed && is_full_hide_mode(st.mode) {
                        outside_since = None;
                        let Some((cx, cy)) = get_global_cursor_pos(&app) else {
                            edge_dwell_since = None;
                            continue;
                        };
                        let work = dock.get_cached_work_area().or_else(|| {
                            app.get_webview_window("main")
                                .and_then(|w| dock.resolve_work_area_for_window(&w))
                        });
                        if let Some(w) = work {
                            if cursor_at_dock_edge(st.mode, &w, cx, cy, 3) {
                                let started = edge_dwell_since.get_or_insert_with(Instant::now);
                                if started.elapsed() >= Duration::from_millis(140) {
                                    edge_dwell_since = None;
                                    dock.expand(&app);
                                }
                            } else {
                                edge_dwell_since = None;
                            }
                        }
                        continue;
                    }

                    edge_dwell_since = None;

                    // Case 2: Expanded with auto-hide enabled -> collapse if cursor stays outside for ~500ms.
                    if !st.collapsed && st.auto_hide && !paused && !dock.is_collapsing() {
                        let recently_expanded = dock
                            .last_expand_at
                            .lock()
                            .map(|t| t.elapsed() < Duration::from_millis(800))
                            .unwrap_or(false);
                        if recently_expanded {
                            outside_since = None;
                            continue;
                        }

                        let Some(win) = app.get_webview_window("main") else {
                            continue;
                        };
                        if !win.is_visible().unwrap_or(false) {
                            outside_since = None;
                            continue;
                        }
                        let Some((cx, cy)) = get_global_cursor_pos(&app) else {
                            continue;
                        };
                        let (Ok(pos), Ok(size)) = (win.outer_position(), win.outer_size()) else {
                            continue;
                        };
                        let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
                        let margin = (16.0 * scale).round() as i32;
                        let inside = cx >= pos.x - margin
                            && cx <= pos.x + size.width as i32 + margin
                            && cy >= pos.y - margin
                            && cy <= pos.y + size.height as i32 + margin;

                        if inside {
                            outside_since = None;
                        } else {
                            let started = outside_since.get_or_insert_with(Instant::now);
                            if started.elapsed() >= Duration::from_millis(500) {
                                outside_since = None;
                                dock.collapse(&app);
                            }
                        }
                    } else {
                        outside_since = None;
                    }
                }
            });
        }
        #[cfg(any(target_os = "android", target_os = "ios"))]
        let _ = app;
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn persist_current_geometry(&self, app: &AppHandle, storage: &Arc<StorageManager>) {
        use tauri::Manager;
        let Some(win) = app.get_webview_window("main") else {
            return;
        };
        if !win.is_visible().unwrap_or(false) || win.is_minimized().unwrap_or(false) {
            return;
        }
        let (Ok(pos), Ok(size)) = (win.outer_position(), win.inner_size()) else {
            return;
        };
        // Ignore Windows minimized sentinel (-32000, -32000) or collapsed sliver dimensions.
        if pos.x <= -16_000 || pos.y <= -16_000 || size.width < 200 || size.height < 200 {
            return;
        }

        let scale = win.scale_factor().unwrap_or(1.0).max(0.5);
        let logical_w = (size.width as f64 / scale).round() as u32;
        let logical_h = (size.height as f64 / scale).round() as u32;

        let mut device = storage.load_device_settings();
        let tab_w = effective_tab_width(&device);
        if is_top_mode(device.dock_mode) {
            device.panel_width = logical_w.clamp(340, 1200);
            device.panel_height = logical_h.saturating_sub(TOP_TAB_HEIGHT).clamp(420, 1400);
        } else {
            device.panel_width = logical_w.saturating_sub(tab_w).clamp(340, 1200);
            device.panel_height = logical_h.clamp(420, 1400);
        }
        device.panel_x = Some(pos.x);
        device.panel_y = Some(pos.y);

        if let Some(work) = self.resolve_work_area_for_window(&win) {
            device.monitor_name = work.monitor_name.clone();
            self.store_work_area(work);
        }

        self.update_device_cache(&device);
        let _ = storage.save_device_settings(&device);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn reapply_geometry_for_state(
        &self,
        win: &tauri::WebviewWindow,
        st: &DockState,
        device: &DeviceSettings,
    ) {
        let Some(work) = self.resolve_work_area_for_window(win) else {
            return;
        };
        self.store_work_area(work.clone());
        if st.collapsed {
            if is_full_hide_mode(st.mode) {
                let _ = win.hide();
                #[cfg(target_os = "windows")]
                crate::platform_win::suspend_webview(win);
            } else {
                let pos = win.outer_position().ok();
                let rect = compute_collapsed_tabs_rect(
                    device,
                    &work,
                    pos.map(|p| p.x),
                    pos.map(|p| p.y),
                );
                self.apply_window_rect(win, rect, false);
            }
        } else {
            let rect = compute_expanded_rect(device, &work);
            self.apply_window_rect(win, rect, true);
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn apply_window_rect(
        &self,
        win: &tauri::WebviewWindow,
        rect: PhysicalRect,
        expanded: bool,
    ) {
        use tauri::{LogicalSize, PhysicalPosition, PhysicalSize, Position, Size};
        self.suppress_persist_briefly();
        if !expanded {
            // Remove min-size constraint BEFORE shrinking so collapsed tab strip can shrink to ~64px or ~40px.
            let _ = win.set_min_size(None::<Size>);
        }

        #[cfg(target_os = "windows")]
        let applied_atomic =
            crate::platform_win::set_window_rect(win, rect.x, rect.y, rect.width, rect.height);
        #[cfg(not(target_os = "windows"))]
        let applied_atomic = false;

        if !applied_atomic {
            let _ = win.set_size(Size::Physical(PhysicalSize::new(rect.width, rect.height)));
            let _ = win.set_position(Position::Physical(PhysicalPosition::new(rect.x, rect.y)));
        }

        if expanded {
            // Re-apply min-size constraint AFTER atomic expansion so `set_min_size` never triggers
            // an intermediate resize frame from the collapsed sliver width.
            let _ = win.set_min_size(Some(Size::Logical(LogicalSize::new(
                MIN_PANEL_WIDTH,
                MIN_PANEL_HEIGHT,
            ))));
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn store_work_area(&self, work: WorkAreaRect) {
        if let Ok(mut guard) = self.last_work_area.write() {
            *guard = Some(work);
        }
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn get_cached_work_area(&self) -> Option<WorkAreaRect> {
        self.last_work_area.read().ok().and_then(|g| g.clone())
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn resolve_work_area_for_device(
        &self,
        win: &tauri::WebviewWindow,
        device: &DeviceSettings,
    ) -> Option<WorkAreaRect> {
        // Prefer saved monitor name if still attached.
        if let Some(ref target_name) = device.monitor_name {
            if let Ok(monitors) = win.available_monitors() {
                if let Some(m) = monitors
                    .into_iter()
                    .find(|m| m.name().map(|n| n == target_name).unwrap_or(false))
                {
                    let area = m.work_area();
                    return Some(WorkAreaRect {
                        left: area.position.x,
                        top: area.position.y,
                        right: area.position.x + area.size.width as i32,
                        bottom: area.position.y + area.size.height as i32,
                        scale_factor: m.scale_factor().max(0.5),
                        monitor_name: m.name().cloned(),
                    });
                }
            }
        }
        // Else if saved coordinates exist on Windows, probe monitor at that point.
        #[cfg(target_os = "windows")]
        if let (Some(x), Some(y)) = (device.panel_x, device.panel_y) {
            if x > -16_000 && y > -16_000 {
                let scale = win.scale_factor().unwrap_or(1.0);
                if let Some(w) = crate::platform_win::get_monitor_work_area_at_point(x, y, scale) {
                    return Some(w);
                }
            }
        }
        self.resolve_work_area_for_window(win)
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn resolve_work_area_for_window(&self, win: &tauri::WebviewWindow) -> Option<WorkAreaRect> {
        #[cfg(target_os = "windows")]
        if let Some(w) = crate::platform_win::get_monitor_work_area(win) {
            return Some(w);
        }

        #[cfg(target_os = "macos")]
        if let Some(w) = crate::platform_mac::get_monitor_work_area(win) {
            return Some(w);
        }

        let monitor = win
            .current_monitor()
            .ok()
            .flatten()
            .or_else(|| win.primary_monitor().ok().flatten())?;
        let area = monitor.work_area();
        Some(WorkAreaRect {
            left: area.position.x,
            top: area.position.y,
            right: area.position.x + area.size.width as i32,
            bottom: area.position.y + area.size.height as i32,
            scale_factor: monitor.scale_factor().max(0.5),
            monitor_name: monitor.name().cloned(),
        })
    }
}

#[cfg(not(any(target_os = "android", target_os = "ios")))]
fn get_global_cursor_pos(app: &AppHandle) -> Option<(i32, i32)> {
    #[cfg(target_os = "windows")]
    {
        let _ = app;
        crate::platform_win::get_cursor_pos()
    }
    #[cfg(not(target_os = "windows"))]
    {
        app.cursor_position()
            .ok()
            .map(|p| (p.x.round() as i32, p.y.round() as i32))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_work_area(scale: f64) -> WorkAreaRect {
        WorkAreaRect {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1040, // 40px taskbar excluded
            scale_factor: scale,
            monitor_name: Some("DISPLAY1".into()),
        }
    }

    #[test]
    fn test_all_six_dock_modes_geometry_clamped() {
        let work = sample_work_area(1.0);
        let mut dev = DeviceSettings::default();
        dev.panel_width = 480;
        dev.panel_height = 680;
        dev.uniform_tab_width = 64;

        // 1. RightTabs
        dev.dock_mode = DockMode::RightTabs;
        let exp = compute_expanded_rect(&dev, &work);
        assert_eq!(exp.width, 544);
        assert_eq!(exp.height, 680);
        assert_eq!(exp.x + exp.width as i32, 1920);
        let col = compute_collapsed_tabs_rect(&dev, &work, Some(exp.x), Some(exp.y));
        assert_eq!(col.width, 64);
        assert_eq!(col.height, 680);
        assert_eq!(col.x + col.width as i32, 1920);
        assert_eq!(col.y, exp.y);

        // 2. RightHide
        dev.dock_mode = DockMode::RightHide;
        assert!(is_full_hide_mode(dev.dock_mode));
        assert!(cursor_at_dock_edge(dev.dock_mode, &work, 1919, 500, 3));
        assert!(!cursor_at_dock_edge(dev.dock_mode, &work, 1900, 500, 3));

        // 3. LeftTabs
        dev.dock_mode = DockMode::LeftTabs;
        let exp_l = compute_expanded_rect(&dev, &work);
        assert_eq!(exp_l.x, 0);
        assert_eq!(exp_l.width, 544);
        let col_l = compute_collapsed_tabs_rect(&dev, &work, Some(0), Some(100));
        assert_eq!(col_l.x, 0);
        assert_eq!(col_l.width, 64);
        assert_eq!(col_l.y, 100);

        // 4. LeftHide
        dev.dock_mode = DockMode::LeftHide;
        assert!(cursor_at_dock_edge(dev.dock_mode, &work, 2, 300, 3));
        assert!(!cursor_at_dock_edge(dev.dock_mode, &work, 20, 300, 3));

        // 5. TopTabs
        dev.dock_mode = DockMode::TopTabs;
        let exp_t = compute_expanded_rect(&dev, &work);
        assert_eq!(exp_t.y, 0);
        assert_eq!(exp_t.width, 480);
        assert_eq!(exp_t.height, 680 + TOP_TAB_HEIGHT);
        let col_t = compute_collapsed_tabs_rect(&dev, &work, Some(500), Some(0));
        assert_eq!(col_t.y, 0);
        assert_eq!(col_t.x, 500);
        assert_eq!(col_t.height, TOP_TAB_HEIGHT);

        // 6. TopHide
        dev.dock_mode = DockMode::TopHide;
        assert!(cursor_at_dock_edge(dev.dock_mode, &work, 800, 1, 3));
        assert!(!cursor_at_dock_edge(dev.dock_mode, &work, 800, 20, 3));
    }

    #[test]
    fn test_high_dpi_and_small_monitor_clamping() {
        // Small secondary monitor at 1.5x DPI
        let work = WorkAreaRect {
            left: 1920,
            top: 0,
            right: 2920, // 1000px wide
            bottom: 700, // 700px tall
            scale_factor: 1.5,
            monitor_name: Some("DISPLAY2".into()),
        };
        let mut dev = DeviceSettings::default();
        dev.dock_mode = DockMode::RightTabs;
        dev.panel_y = Some(9999);
        let exp = compute_expanded_rect(&dev, &work);
        assert!(exp.x >= work.left);
        assert_eq!(exp.x + exp.width as i32, work.right);
        assert!(exp.y >= work.top);
        assert!(exp.y + exp.height as i32 <= work.bottom);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn test_watcher_polling_gate_and_window_create_guard() {
        // Default: RightTabs, expanded, auto_hide = false -> parks (false)
        let mut dev = DeviceSettings::default();
        dev.dock_mode = DockMode::RightTabs;
        dev.auto_hide = false;
        let ctrl = DockController::new(&dev);
        assert!(!ctrl.watcher_needs_polling());

        // Expanded + auto_hide = true -> polls unless paused or hidden to tray
        ctrl.state.write().unwrap().auto_hide = true;
        assert!(ctrl.watcher_needs_polling());
        ctrl.set_auto_hide_paused(true);
        assert!(!ctrl.watcher_needs_polling());
        ctrl.set_auto_hide_paused(false);
        assert!(ctrl.watcher_needs_polling());

        // Hidden to tray -> always parks even with auto_hide / full-hide collapsed
        ctrl.hidden_to_tray.store(true, Ordering::SeqCst);
        assert!(!ctrl.watcher_needs_polling());
        ctrl.hidden_to_tray.store(false, Ordering::SeqCst);

        // Collapsed in RightTabs -> parks (tabs visible on screen, no edge dwell needed)
        {
            let mut st = ctrl.state.write().unwrap();
            st.collapsed = true;
            st.mode = DockMode::RightTabs;
        }
        assert!(!ctrl.watcher_needs_polling());

        // Collapsed in RightHide -> polls to detect edge hover wake
        ctrl.state.write().unwrap().mode = DockMode::RightHide;
        assert!(ctrl.watcher_needs_polling());

        // WindowCreateGuard releases in-flight label cleanly on drop
        {
            assert!(ctrl.creating_windows.lock().unwrap().insert("calendar".into()));
            let _guard = WindowCreateGuard {
                set: &ctrl.creating_windows,
                label: "calendar".into(),
            };
            assert!(!ctrl.creating_windows.lock().unwrap().insert("calendar".into()));
        }
        assert!(ctrl.creating_windows.lock().unwrap().insert("calendar".into()));
    }

    #[test]
    fn test_expanded_rect_with_anchor_preserves_continuity_and_clamps() {
        let work = sample_work_area(1.0);
        let mut dev = DeviceSettings::default();
        dev.panel_width = 480;
        dev.panel_height = 680;
        dev.uniform_tab_width = 64;

        // RightTabs: anchor_y overrides stale/unpersisted device.panel_y so ΔY === 0px
        dev.dock_mode = DockMode::RightTabs;
        dev.panel_y = Some(120);
        let col_r = compute_collapsed_tabs_rect(&dev, &work, Some(1376), Some(260));
        assert_eq!(col_r.y, 260);
        let exp_r = compute_expanded_rect_with_anchor(&dev, &work, Some(col_r.x), Some(col_r.y));
        assert_eq!(exp_r.y, col_r.y);
        assert_eq!(exp_r.x + exp_r.width as i32, work.right);
        assert_eq!(exp_r.height, col_r.height);
        // None anchor falls back to device.panel_y (identical to compute_expanded_rect)
        assert_eq!(
            compute_expanded_rect_with_anchor(&dev, &work, None, None),
            compute_expanded_rect(&dev, &work)
        );
        // Out-of-bounds anchor_y clamps cleanly inside WorkArea
        let clamped_top = compute_expanded_rect_with_anchor(&dev, &work, None, Some(-80));
        assert_eq!(clamped_top.y, work.top);
        let clamped_bottom = compute_expanded_rect_with_anchor(&dev, &work, None, Some(9999));
        assert_eq!(clamped_bottom.y + clamped_bottom.height as i32, work.bottom);

        // LeftTabs: exact Y continuity
        dev.dock_mode = DockMode::LeftTabs;
        dev.panel_y = None;
        let col_l = compute_collapsed_tabs_rect(&dev, &work, Some(0), Some(310));
        let exp_l = compute_expanded_rect_with_anchor(&dev, &work, Some(col_l.x), Some(col_l.y));
        assert_eq!(exp_l.x, work.left);
        assert_eq!(exp_l.y, col_l.y);
        assert_eq!(exp_l.height, col_l.height);

        // TopTabs: exact X continuity & horizontal clamping
        dev.dock_mode = DockMode::TopTabs;
        dev.panel_x = Some(100);
        let col_t = compute_collapsed_tabs_rect(&dev, &work, Some(620), Some(0));
        let exp_t = compute_expanded_rect_with_anchor(&dev, &work, Some(col_t.x), Some(col_t.y));
        assert_eq!(exp_t.y, work.top);
        assert_eq!(exp_t.x, col_t.x);
        assert_eq!(exp_t.width, col_t.width);
        let clamped_left = compute_expanded_rect_with_anchor(&dev, &work, Some(-40), None);
        assert_eq!(clamped_left.x, work.left);
        let clamped_right = compute_expanded_rect_with_anchor(&dev, &work, Some(9999), None);
        assert_eq!(clamped_right.x + clamped_right.width as i32, work.right);

        // Fractional DPI (1.25x): collapse -> expand roundtrip preserves exact physical Y
        let hidpi = sample_work_area(1.25);
        dev.dock_mode = DockMode::RightTabs;
        dev.panel_y = Some(50);
        let col_hi = compute_collapsed_tabs_rect(&dev, &hidpi, None, Some(140));
        let exp_hi =
            compute_expanded_rect_with_anchor(&dev, &hidpi, Some(col_hi.x), Some(col_hi.y));
        assert_eq!(exp_hi.y, col_hi.y);
        assert_eq!(exp_hi.height, col_hi.height);
        assert_eq!(exp_hi.x + exp_hi.width as i32, hidpi.right);
    }

    #[test]
    fn test_dock_transition_event_serialization() {
        let ev = DockTransitionEvent {
            phase: "collapsing",
            mode: DockMode::RightTabs,
        };
        let json = serde_json::to_string(&ev).expect("serialize DockTransitionEvent");
        assert_eq!(json, r#"{"phase":"collapsing","mode":"right_tabs"}"#);

        let ev2 = DockTransitionEvent {
            phase: "expanding",
            mode: DockMode::TopHide,
        };
        let json2 = serde_json::to_string(&ev2).expect("serialize DockTransitionEvent");
        assert_eq!(json2, r#"{"phase":"expanding","mode":"top_hide"}"#);
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    #[test]
    fn test_collapse_anim_gen_cancellation_and_watcher_gating() {
        let mut dev = DeviceSettings::default();
        dev.dock_mode = DockMode::RightTabs;
        dev.auto_hide = true;
        let ctrl = DockController::new(&dev);

        assert!(!ctrl.is_collapsing());
        assert!(ctrl.watcher_needs_polling());

        // Enter collapsing animation phase -> watcher must park/gate so it never spams collapse()
        ctrl.collapsing.store(true, Ordering::SeqCst);
        let gen1 = ctrl.bump_collapse_anim_gen();
        assert!(ctrl.is_collapsing());
        assert!(!ctrl.watcher_needs_polling());
        assert_eq!(ctrl.collapse_anim_gen.load(Ordering::SeqCst), gen1);

        // Cancel animation (e.g. user re-expands mid-collapse) -> bumps gen, clears flag, re-enables watcher
        let was_collapsing = ctrl.cancel_collapse_animation();
        assert!(was_collapsing);
        assert!(!ctrl.is_collapsing());
        let gen2 = ctrl.collapse_anim_gen.load(Ordering::SeqCst);
        assert!(gen2 > gen1);
        assert!(ctrl.watcher_needs_polling());

        // Subsequent cancel reports false and keeps advancing generation monotonically
        assert!(!ctrl.cancel_collapse_animation());
        assert!(ctrl.collapse_anim_gen.load(Ordering::SeqCst) > gen2);
    }
}
