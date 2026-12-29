use crate::actions;
use crate::config::WheelItem;
use crate::foreground;
use crate::input_shared::{
    self, HELD_X1, HELD_X2, LayoutData, WM_APP_HOOK_CANCEL, WM_APP_HOOK_WHEEL_READY,
    WM_APP_PREVIEW_DONE, WM_APP_WHEEL_FINISH, WM_APP_WHEEL_OPEN, WM_APP_WHEEL_SELECT,
};
use crate::logging;
use crate::wheel_math::{DEFAULT_DEADZONE_DIP, WheelGeometry, WorkArea, compute_geometry, select_index};
use crate::win::{self, to_wide};
use std::cell::RefCell;
use std::f32::consts::{PI, TAU};
use std::ffi::c_void;
use std::sync::Mutex;
use std::time::Instant;
use windows::Foundation::Numerics::{Matrix3x2, Vector2};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_FIGURE_BEGIN_FILLED, D2D1_FIGURE_END_CLOSED,
    D2D1_FILL_MODE_ALTERNATE, D2D1_PIXEL_FORMAT, D2D_SIZE_F,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1_ARC_SEGMENT, D2D1_ARC_SIZE_LARGE, D2D1_ARC_SIZE_SMALL, D2D1_DRAW_TEXT_OPTIONS_NONE,
    D2D1_ELLIPSE, D2D1_FACTORY_TYPE_SINGLE_THREADED, D2D1_FEATURE_LEVEL_DEFAULT,
    D2D1_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_TYPE_DEFAULT, D2D1_RENDER_TARGET_USAGE_NONE,
    D2D1_SWEEP_DIRECTION_CLOCKWISE, D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE, D2D1CreateFactory,
    ID2D1Brush, ID2D1DCRenderTarget, ID2D1Factory, ID2D1PathGeometry, ID2D1SolidColorBrush,
    ID2D1StrokeStyle,
};
use windows::Win32::Graphics::DirectWrite::{
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_PARAGRAPH_ALIGNMENT_CENTER,
    DWRITE_TEXT_ALIGNMENT_CENTER, DWRITE_WORD_WRAPPING_NO_WRAP, DWRITE_WORD_WRAPPING_WRAP,
    DWriteCreateFactory, IDWriteFactory, IDWriteFontCollection, IDWriteTextFormat,
    IDWriteTextLayout,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    AC_SRC_ALPHA, AC_SRC_OVER, BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BLENDFUNCTION, CreateCompatibleDC,
    CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GetMonitorInfoW, HDC, HGDIOBJ,
    MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromPoint, SelectObject,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;
use windows::Win32::UI::WindowsAndMessaging::{
    CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow, GWL_EXSTYLE,
    GetCursorPos, GetWindowLongPtrW, HWND_TOPMOST, IDC_ARROW, KillTimer, LoadCursorW, MA_NOACTIVATE,
    PostMessageW, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_FRAMECHANGED, SWP_NOACTIVATE,
    SWP_NOMOVE, SWP_NOSIZE, SetTimer, SetWindowLongPtrW, SetWindowPos, ShowWindow, ULW_ALPHA,
    UpdateLayeredWindow, WINDOW_EX_STYLE, WINDOW_STYLE, WM_DESTROY, WM_ERASEBKGND, WM_LBUTTONUP,
    WM_MOUSEACTIVATE, WM_RBUTTONDOWN, WM_TIMER, WNDCLASSEXW, WS_EX_LAYERED, WS_EX_NOACTIVATE,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};
use windows::core::PCWSTR;

const WHEEL_CLASS: &str = "SideWheel.Wheel";
const TIMER_WHEEL: usize = 1;

thread_local! {
    static WHEEL: RefCell<WheelUi> = RefCell::new(WheelUi::new());
}

static PREVIEW_RESULT: Mutex<String> = Mutex::new(String::new());

pub fn take_preview_result() -> String {
    let mut guard = PREVIEW_RESULT.lock().unwrap_or_else(|e| e.into_inner());
    std::mem::take(&mut *guard)
}

fn set_preview_result(text: String) {
    let mut guard = PREVIEW_RESULT.lock().unwrap_or_else(|e| e.into_inner());
    *guard = text;
}

fn notify_preview_done() {
    let handle = {
        let st = win::state().lock().unwrap_or_else(|e| e.into_inner());
        st.settings_hwnd
    };
    if handle != 0 {
        unsafe {
            let _ = PostMessageW(Some(win::hwnd(handle)), WM_APP_PREVIEW_DONE, WPARAM(0), LPARAM(0));
        }
    }
}

#[derive(Clone)]
struct WheelItemView {
    item: WheelItem,
    label: String,
    glyph: char,
    summary: String,
    available: bool,
}

struct WheelUi {
    hwnd: isize,
    factory: Option<ID2D1Factory>,
    dwrite: Option<IDWriteFactory>,
    surface: Option<Surface>,
    brushes: Option<Brushes>,
    text: Option<WheelText>,
    center_layouts: Option<(IDWriteTextLayout, IDWriteTextLayout)>,
    wedges: Vec<ID2D1PathGeometry>,
    items: Vec<WheelItemView>,
    selected: Option<usize>,
    hover: Vec<f32>,
    velocity: Vec<f32>,
    open_time: f32,
    close_time: f32,
    open: bool,
    closing: bool,
    preview: bool,
    geometry: Option<WheelGeometry>,
    timer_on: bool,
    last_frame: Instant,
    both_up_ticks: u8,
}

impl WheelUi {
    fn new() -> Self {
        Self {
            hwnd: 0,
            factory: None,
            dwrite: None,
            surface: None,
            brushes: None,
            text: None,
            center_layouts: None,
            wedges: Vec::new(),
            items: Vec::new(),
            selected: None,
            hover: Vec::new(),
            velocity: Vec::new(),
            open_time: 0.0,
            close_time: 0.0,
            open: false,
            closing: false,
            preview: false,
            geometry: None,
            timer_on: false,
            last_frame: Instant::now(),
            both_up_ticks: 0,
        }
    }

    fn ensure_timer(&mut self) {
        if !self.timer_on && self.hwnd != 0 {
            unsafe {
                let _ = SetTimer(Some(win::hwnd(self.hwnd)), TIMER_WHEEL, 16, None);
            }
            self.timer_on = true;
            self.last_frame = Instant::now();
        }
    }

    fn stop_timer(&mut self) {
        if self.timer_on && self.hwnd != 0 {
            unsafe {
                let _ = KillTimer(Some(win::hwnd(self.hwnd)), TIMER_WHEEL);
            }
        }
        self.timer_on = false;
    }

    fn open_at_cursor(&mut self, preview: bool) {
        if self.open {
            self.finish_close_now();
        }
        let (cursor, work, dpi) = match cursor_context() {
            Ok(value) => value,
            Err(error) => {
                logging::error(&format!("wheel cursor context failed: {error}"));
                return;
            }
        };
        let (items, diameter) = {
            let st = win::state().lock().unwrap_or_else(|e| e.into_inner());
            (st.config.items.clone(), st.config.wheel.diameter)
        };
        let views = build_views(&items);
        if views.is_empty() {
            logging::error("wheel open skipped: no items");
            return;
        }
        let geometry = compute_geometry(cursor.x, cursor.y, diameter, dpi, work);
        let size = geometry.size_px;
        let scale = geometry.scale;
        let count = views.len();

        // Publish layout as soon as geometry is known, before any Direct2D
        // setup, so mouse motion and early button-release events during the
        // first open still resolve to the right sector.
        if !preview {
            input_shared::publish_layout(Some(LayoutData {
                top_left_x: geometry.top_left_x,
                top_left_y: geometry.top_left_y,
                size_px: size,
                count: count as u32,
                scale,
            }));
        } else {
            input_shared::publish_layout(None);
        }

        let surface = match Surface::new(self.factory.as_ref(), size) {
            Ok(s) => s,
            Err(error) => {
                input_shared::publish_layout(None);
                logging::error(&format!("wheel surface failed: {error}"));
                return;
            }
        };
        let brushes = match Brushes::new(surface.target.as_ref().unwrap()) {
            Ok(b) => b,
            Err(error) => {
                input_shared::publish_layout(None);
                logging::error(&format!("wheel brushes failed: {error}"));
                return;
            }
        };
        let text = match WheelText::new(self.dwrite.as_ref(), scale, size, &views) {
            Ok(t) => t,
            Err(error) => {
                input_shared::publish_layout(None);
                logging::error(&format!("wheel text failed: {error}"));
                return;
            }
        };
        let wedges = match build_wedges(self.factory.as_ref(), count, size, scale) {
            Ok(w) => w,
            Err(error) => {
                input_shared::publish_layout(None);
                logging::error(&format!("wheel geometry failed: {error}"));
                return;
            }
        };

        self.items = views;
        self.hover = vec![0.0; count];
        self.velocity = vec![0.0; count];
        self.wedges = wedges;
        self.surface = Some(surface);
        self.brushes = Some(brushes);
        self.text = Some(text);
        self.center_layouts = None;
        self.open_time = 0.0;
        self.close_time = 0.0;
        self.closing = false;
        self.preview = preview;
        self.open = true;
        self.both_up_ticks = 0;
        self.geometry = Some(geometry);
        self.selected = if count == 1 {
            Some(0)
        } else if preview {
            select_index(
                (cursor.x - geometry.top_left_x) as f32,
                (cursor.y - geometry.top_left_y) as f32,
                size as f32,
                scale,
                count,
                DEFAULT_DEADZONE_DIP,
            )
        } else {
            None
        };
        self.refresh_center();

        apply_window_mode(self.hwnd, preview);
        unsafe {
            let _ = ShowWindow(win::hwnd(self.hwnd), SW_SHOWNOACTIVATE);
        }
        if !preview {
            let _ = input_shared::post_hook_message(WM_APP_HOOK_WHEEL_READY, 0, 0);
        }
        if let Err(error) = self.render_frame() {
            logging::error(&format!("wheel first frame failed: {error}"));
        }
        self.last_frame = Instant::now();
        self.ensure_timer();
    }

    fn refresh_center(&mut self) {
        let Some(size_geom) = self.geometry else {
            return;
        };
        let Some(text) = self.text.as_ref() else {
            return;
        };
        let Some(dwrite) = self.dwrite.as_ref() else {
            return;
        };
        let scale = size_geom.scale;
        let inner = size_geom.size_px as f32 * 0.43 * 0.47;
        let width = (inner * 2.0 - 20.0 * scale).max(40.0);
        let selected_view = self
            .selected
            .and_then(|i| self.items.get(i))
            .cloned();
        let (title, hint) = match &selected_view {
            Some(view) => {
                let mut hint = view.summary.clone();
                if self.preview {
                    hint = format!("{hint} · 左键确认");
                }
                (view.label.clone(), truncate_chars(&hint, 18))
            }
            None => (
                "选择功能".to_string(),
                if self.preview {
                    "左键确认 · 右键取消".to_string()
                } else {
                    "移动选择 · 松开执行".to_string()
                },
            ),
        };
        let title_layout = create_layout(
            dwrite,
            &text.title_fmt,
            &title,
            width,
            42.0 * scale,
        );
        let hint_layout = create_layout(
            dwrite,
            &text.hint_fmt,
            &hint,
            width,
            18.0 * scale,
        );
        match (title_layout, hint_layout) {
            (Ok(t), Ok(h)) => self.center_layouts = Some((t, h)),
            (Err(error), _) | (_, Err(error)) => {
                logging::error(&format!("wheel center layout failed: {error}"));
                self.center_layouts = None;
            }
        }
    }

    fn on_select(&mut self, index: Option<usize>) {
        if !self.open || self.closing || self.preview {
            return;
        }
        let index = index.filter(|&i| i < self.items.len());
        if index == self.selected {
            return;
        }
        self.selected = index;
        self.refresh_center();
        self.last_frame = Instant::now();
        self.ensure_timer();
    }

    fn on_finish(&mut self, index: Option<usize>) {
        if !self.open || self.closing || self.preview {
            return;
        }
        let index = index.filter(|&i| i < self.items.len());
        let Some(i) = index else {
            self.begin_close(false);
            return;
        };
        let view = self.items[i].clone();
        if !view.available {
            logging::error(&format!("wheel item '{}' is unavailable: {}", view.label, view.summary));
            crate::tray::show_balloon("SideWheel", &format!("「{}」当前不可用：{}", view.label, view.summary));
            self.begin_close(false);
            return;
        }
        let item = view.item.clone();
        let closes_immediately = actions::item_closes_immediately(&item);
        self.selected = Some(i);
        self.refresh_center();
        self.begin_close(true);
        logging::info(&format!("action triggered: {} ({})", view.label, item.action_id));
        if closes_immediately {
            self.finish_close_now();
        }
        execute_item_async(item);
    }

    fn begin_close(&mut self, committed: bool) {
        if !self.open || self.closing {
            return;
        }
        self.closing = true;
        self.close_time = 0.0;
        input_shared::publish_layout(None);
        if !self.preview && !committed {
            let _ = input_shared::post_hook_message(WM_APP_HOOK_CANCEL, 0, 0);
        }
        self.last_frame = Instant::now();
        self.ensure_timer();
    }

    fn cancel_from_ui(&mut self) {
        if !self.open || self.closing {
            return;
        }
        if self.preview {
            set_preview_result("已取消预览".into());
            notify_preview_done();
        }
        self.begin_close(false);
    }

    fn preview_commit(&mut self) {
        if !self.open || self.closing || !self.preview {
            return;
        }
        let Some(index) = self.selected.filter(|&i| i < self.items.len()) else {
            return;
        };
        let view = self.items[index].clone();
        let message = if view.available {
            format!("将执行：{}（{}）—— 预览模式未实际执行", view.label, view.summary)
        } else {
            format!("「{}」不可用：{}", view.label, view.summary)
        };
        set_preview_result(message);
        notify_preview_done();
        self.begin_close(true);
    }

    fn finish_close_now(&mut self) {
        if !self.open {
            return;
        }
        self.stop_timer();
        input_shared::publish_layout(None);
        if self.hwnd != 0 {
            unsafe {
                let _ = ShowWindow(win::hwnd(self.hwnd), SW_HIDE);
            }
        }
        self.surface = None;
        self.brushes = None;
        self.text = None;
        self.center_layouts = None;
        self.wedges.clear();
        self.items.clear();
        self.hover.clear();
        self.velocity.clear();
        self.selected = None;
        self.open = false;
        self.closing = false;
        self.preview = false;
        self.geometry = None;
        self.both_up_ticks = 0;
    }

    fn on_tick(&mut self) {
        if !self.open {
            self.stop_timer();
            return;
        }
        if !self.closing {
            let esc = unsafe { (GetAsyncKeyState(0x1B) as u16 & 0x8000) != 0 };
            if esc {
                self.cancel_from_ui();
                return;
            }
        }
        let mut cursor = POINT::default();
        unsafe {
            let _ = GetCursorPos(&mut cursor);
        }
        if !self.closing && !self.preview {
            if foreground::blocked_at(cursor) || foreground::foreground_changed() {
                logging::info("wheel cancelled: foreground changed or blocked");
                self.cancel_from_ui();
                return;
            }
            let x_held = input_shared::read_hook_held() & (HELD_X1 | HELD_X2);
            if x_held == 0 {
                self.both_up_ticks = self.both_up_ticks.saturating_add(1);
                if self.both_up_ticks >= 6 {
                    logging::info("wheel cancelled by key watchdog");
                    self.cancel_from_ui();
                    return;
                }
            } else {
                self.both_up_ticks = 0;
            }
        }
        if self.preview && !self.closing
            && let Some(geometry) = self.geometry
        {
            let selected = if self.items.len() == 1 {
                Some(0)
            } else {
                select_index(
                    (cursor.x - geometry.top_left_x) as f32,
                    (cursor.y - geometry.top_left_y) as f32,
                    geometry.size_px as f32,
                    geometry.scale,
                    self.items.len(),
                    DEFAULT_DEADZONE_DIP,
                )
            };
            if selected != self.selected {
                self.selected = selected;
                self.refresh_center();
            }
        }
        let now = Instant::now();
        let dt = (now - self.last_frame).as_secs_f32().clamp(0.0, 0.05);
        self.last_frame = now;
        let keep = self.advance(dt);
        if !self.open {
            return;
        }
        if let Err(error) = self.render_frame() {
            logging::error(&format!("wheel render failed: {error}"));
        }
        if !keep {
            self.stop_timer();
        }
    }

    fn advance(&mut self, dt: f32) -> bool {
        if self.closing {
            self.close_time += dt;
            let total = 0.16 + 0.01 * self.items.len() as f32;
            if self.close_time >= total {
                self.finish_close_now();
                return false;
            }
            return true;
        }
        self.open_time += dt;
        let count = self.items.len();
        let mut moving = self.open_time < 0.42 + 0.028 * count as f32 || self.preview;
        for i in 0..count {
            let target = if self.selected == Some(i) { 1.0 } else { 0.0 };
            let damping = if target == 1.0 {
                24.0
            } else {
                2.0 * (320.0f32).sqrt()
            };
            let steps = ((dt / 0.008).ceil() as usize).max(1);
            let step = dt / steps as f32;
            for _ in 0..steps {
                self.velocity[i] += (320.0 * (target - self.hover[i]) - damping * self.velocity[i]) * step;
                self.hover[i] += self.velocity[i] * step;
            }
            if (self.hover[i] - target).abs() > 0.001 || self.velocity[i].abs() > 0.001 {
                moving = true;
            }
        }
        moving
    }

    fn render_frame(&self) -> Result<(), String> {
        let Some(surface) = self.surface.as_ref() else {
            return Ok(());
        };
        let Some(brushes) = self.brushes.as_ref() else {
            return Ok(());
        };
        let Some(text) = self.text.as_ref() else {
            return Ok(());
        };
        let Some(geometry) = self.geometry else {
            return Ok(());
        };
        let Some(target) = surface.target.as_ref() else {
            return Ok(());
        };
        let size = geometry.size_px as f32;
        let scale = geometry.scale;
        let center = Vector2 {
            x: size / 2.0,
            y: size / 2.0,
        };
        let outer = size * 0.43;
        let inner = outer * 0.47;
        let count = self.items.len();
        let closing_total = 0.16 + 0.01 * count as f32;

        unsafe {
            target.BeginDraw();
            target.SetTransform(&identity());
            target.Clear(Some(&D2D1_COLOR_F {
                r: 0.0,
                g: 0.0,
                b: 0.0,
                a: 0.0,
            }));

            // Instrument ticks around the rim.
            let tick_alpha = if self.closing {
                (1.0 - self.close_time / closing_total).clamp(0.0, 1.0)
            } else {
                ((self.open_time - 0.04) / 0.28).clamp(0.0, 1.0)
            };
            for i in 0..60 {
                let angle = i as f32 * TAU / 60.0;
                let major = i % 5 == 0;
                let r0 = outer + 11.0 * scale;
                let r1 = outer + if major { 16.0 } else { 13.0 } * scale;
                let brush = if major { &brushes.tick_major } else { &brushes.tick };
                brush.SetOpacity(tick_alpha * 0.95);
                let p0 = point_at(center, r0, angle);
                let p1 = point_at(center, r1, angle);
                target.DrawLine(p0, p1, brush, 1.0 * scale, None::<&ID2D1StrokeStyle>);
            }
            brushes.tick.SetOpacity(1.0);
            brushes.tick_major.SetOpacity(1.0);

            for i in 0..count {
                let (open_factor, opacity) = if self.closing {
                    let local = ((self.close_time - i as f32 * 0.01) / 0.16).clamp(0.0, 1.0);
                    let factor = 1.0 - local * local * local;
                    (factor, factor)
                } else {
                    let local = ((self.open_time - i as f32 * 0.028) / 0.42).clamp(0.0, 1.0);
                    let factor = ease_out_back(local);
                    (factor, local)
                };
                if opacity <= 0.001 {
                    continue;
                }
                let view = &self.items[i];
                let hover = self.hover.get(i).copied().unwrap_or(0.0).clamp(0.0, 1.1);
                let rot = (1.0 - open_factor.min(1.0)) * -0.35;
                let scale_factor = 0.55 + 0.45 * open_factor;
                let mid_angle = i as f32 * TAU / count as f32;
                let shift = point_at(Vector2 { x: 0.0, y: 0.0 }, hover * 7.0 * scale, mid_angle);
                let matrix = mat_mul(
                    &mat_mul(
                        &mat_mul(
                            &translation(-center.x, -center.y),
                            &rotation(rot),
                        ),
                        &scaling(scale_factor * (1.0 + hover * 0.025)),
                    ),
                    &translation(center.x + shift.x, center.y + shift.y),
                );
                target.SetTransform(&matrix);

                let wedge = &self.wedges[i];
                brushes.wedge.SetOpacity(opacity);
                target.FillGeometry(wedge, &brushes.wedge, None::<&ID2D1Brush>);
                if hover > 0.001 && view.available {
                    brushes.accent.SetOpacity((hover * 0.94 * opacity).clamp(0.0, 1.0));
                    target.FillGeometry(wedge, &brushes.accent, None::<&ID2D1Brush>);
                }
                brushes.border.SetOpacity(opacity * 0.9);
                target.DrawGeometry(
                    wedge,
                    &brushes.border,
                    1.0 * scale,
                    None::<&ID2D1StrokeStyle>,
                );

                let mid_radius = (inner + outer) / 2.0;
                let mid_point = point_at(center, mid_radius, mid_angle);
                let selected = self.selected == Some(i);
                let ink = if selected && view.available {
                    &brushes.on_accent
                } else if view.available {
                    &brushes.text
                } else {
                    &brushes.muted
                };
                ink.SetOpacity(opacity);
                if let Some(icon_layout) = text.icons.get(i) {
                    let origin = Vector2 {
                        x: mid_point.x - 22.0 * scale,
                        y: mid_point.y - 25.0 * scale,
                    };
                    target.DrawTextLayout(
                        origin,
                        icon_layout,
                        ink,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
                if let Some(label_layout) = text.labels.get(i) {
                    let origin = Vector2 {
                        x: mid_point.x - 39.0 * scale,
                        y: mid_point.y + 3.0 * scale,
                    };
                    target.DrawTextLayout(
                        origin,
                        label_layout,
                        ink,
                        D2D1_DRAW_TEXT_OPTIONS_NONE,
                    );
                }
                ink.SetOpacity(1.0);
            }

            target.SetTransform(&identity());

            // Centre disk, signal bars, selected label and hint.
            let center_alpha = if self.closing {
                (1.0 - self.close_time / closing_total).clamp(0.0, 1.0)
            } else {
                (self.open_time / 0.22).clamp(0.0, 1.0)
            };
            brushes.center_bg.SetOpacity(center_alpha);
            brushes.center_border.SetOpacity(center_alpha);
            let center_ellipse = D2D1_ELLIPSE {
                point: center,
                radiusX: (inner - 5.0 * scale).max(1.0),
                radiusY: (inner - 5.0 * scale).max(1.0),
            };
            target.FillEllipse(&center_ellipse, &brushes.center_bg);
            target.DrawEllipse(
                &center_ellipse,
                &brushes.center_border,
                1.0 * scale,
                None::<&ID2D1StrokeStyle>,
            );

            let bar_y = center.y - inner * 0.5;
            for (idx, brush) in [&brushes.signal1, &brushes.signal2, &brushes.signal3].iter().enumerate() {
                brush.SetOpacity(center_alpha);
                let x0 = center.x - 12.0 * scale + idx as f32 * 9.0 * scale;
                target.DrawLine(
                    Vector2 { x: x0, y: bar_y },
                    Vector2 { x: x0 + 6.0 * scale, y: bar_y },
                    *brush,
                    2.0 * scale,
                    None::<&ID2D1StrokeStyle>,
                );
            }
            if let Some((title_layout, hint_layout)) = &self.center_layouts {
                let width = (inner * 2.0 - 20.0 * scale).max(40.0);
                brushes.text.SetOpacity(center_alpha);
                target.DrawTextLayout(
                    Vector2 {
                        x: center.x - width / 2.0,
                        y: center.y - inner * 0.28,
                    },
                    title_layout,
                    &brushes.text,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                brushes.muted.SetOpacity(center_alpha);
                target.DrawTextLayout(
                    Vector2 {
                        x: center.x - width / 2.0,
                        y: center.y + inner * 0.34,
                    },
                    hint_layout,
                    &brushes.muted,
                    D2D1_DRAW_TEXT_OPTIONS_NONE,
                );
                brushes.text.SetOpacity(1.0);
                brushes.muted.SetOpacity(1.0);
            }
            let _ = target.EndDraw(None, None);
        }

        let dst = POINT {
            x: geometry.top_left_x,
            y: geometry.top_left_y,
        };
        let size_px = SIZE {
            cx: geometry.size_px,
            cy: geometry.size_px,
        };
        let src = POINT { x: 0, y: 0 };
        let blend = BLENDFUNCTION {
            BlendOp: AC_SRC_OVER as u8,
            BlendFlags: 0,
            SourceConstantAlpha: 255,
            AlphaFormat: AC_SRC_ALPHA as u8,
        };
        unsafe {
            UpdateLayeredWindow(
                win::hwnd(self.hwnd),
                None,
                Some(&dst),
                Some(&size_px),
                Some(surface.mem_dc),
                Some(&src),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            )
            .map_err(|e| format!("UpdateLayeredWindow: {e}"))
        }
    }
}

fn execute_item_async(item: WheelItem) {
    std::thread::Builder::new()
        .name("SideWheel.Action".into())
        .spawn(move || {
            let label = item.label.clone();
            match actions::execute_item(&item) {
                Ok(()) => logging::info(&format!("action completed: {label}")),
                Err(error) => {
                    logging::error(&format!("action failed ({label}): {error}"));
                    crate::tray::show_balloon("SideWheel 动作失败", &format!("{label}：{error}"));
                }
            }
        })
        .ok();
}

fn build_views(items: &[WheelItem]) -> Vec<WheelItemView> {
    items
        .iter()
        .map(|item| {
            let label = if item.label.trim().is_empty() {
                "未命名".to_string()
            } else {
                item.label.trim().to_string()
            };
            match actions::find_action(&item.action_id) {
                Some(def) => {
                    let validation = actions::validate_params(&def, &item.params);
                    let available = validation.is_ok();
                    let summary = match validation {
                        Ok(()) => actions::summarize(&def, &item.params),
                        Err(error) => error,
                    };
                    let icon_name = if item.icon.trim().is_empty() {
                        def.icon.as_str()
                    } else {
                        item.icon.trim()
                    };
                    WheelItemView {
                        item: item.clone(),
                        label,
                        glyph: actions::icon_glyph(icon_name),
                        summary,
                        available,
                    }
                }
                None => WheelItemView {
                    item: item.clone(),
                    label,
                    glyph: actions::icon_glyph("warning"),
                    summary: "动作不可用".into(),
                    available: false,
                },
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------
// Public entry points
// ---------------------------------------------------------------------------

pub fn init(hinstance: HINSTANCE) -> Result<(), String> {
    let class_w = to_wide(WHEEL_CLASS);
    let cursor = unsafe { LoadCursorW(None, IDC_ARROW) }.map_err(|e| format!("加载光标失败：{e}"))?;
    let wc = WNDCLASSEXW {
        cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(wheel_proc),
        cbClsExtra: 0,
        cbWndExtra: 0,
        hInstance: hinstance,
        hIcon: Default::default(),
        hCursor: cursor,
        hbrBackground: Default::default(),
        lpszMenuName: PCWSTR::null(),
        lpszClassName: PCWSTR(class_w.as_ptr()),
        hIconSm: Default::default(),
    };
    unsafe {
        if RegisterClassExW(&wc) == 0 {
            let error = windows::Win32::Foundation::GetLastError();
            return Err(format!("注册轮盘窗口类失败（错误码 {}）", error.0));
        }
    }
    let title = to_wide("SideWheel Wheel");
    let ex = WINDOW_EX_STYLE(
        WS_EX_LAYERED.0
            | WS_EX_TOOLWINDOW.0
            | WS_EX_NOACTIVATE.0
            | WS_EX_TOPMOST.0
            | WS_EX_TRANSPARENT.0,
    );
    let window = unsafe {
        CreateWindowExW(
            ex,
            PCWSTR(class_w.as_ptr()),
            PCWSTR(title.as_ptr()),
            WINDOW_STYLE(WS_POPUP.0),
            0,
            0,
            1,
            1,
            None,
            None,
            Some(hinstance),
            None,
        )
    }
    .map_err(|e| format!("创建轮盘窗口失败：{e}"))?;

    let factory: ID2D1Factory = unsafe {
        D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
    }
    .map_err(|e| format!("创建 Direct2D 工厂失败：{e}"))?;
    let dwrite: IDWriteFactory = unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED) }
        .map_err(|e| format!("创建 DirectWrite 工厂失败：{e}"))?;

    WHEEL.with(|cell| {
        let mut ui = cell.borrow_mut();
        ui.hwnd = win::hwnd_isize(window);
        ui.factory = Some(factory);
        ui.dwrite = Some(dwrite);
    });
    input_shared::set_wheel_hwnd(win::hwnd_isize(window));
    Ok(())
}

pub fn open_preview() {
    WHEEL.with(|cell| {
        if let Ok(mut ui) = cell.try_borrow_mut() {
            ui.open_at_cursor(true);
        }
    });
}

pub fn cancel() {
    WHEEL.with(|cell| {
        if let Ok(mut ui) = cell.try_borrow_mut() {
            ui.cancel_from_ui();
        }
    });
}

pub fn shutdown() {
    WHEEL.with(|cell| {
        if let Ok(mut ui) = cell.try_borrow_mut() {
            ui.finish_close_now();
            if ui.hwnd != 0 {
                unsafe {
                    let _ = DestroyWindow(win::hwnd(ui.hwnd));
                }
                ui.hwnd = 0;
            }
        }
    });
    input_shared::set_wheel_hwnd(0);
}

unsafe extern "system" fn wheel_proc(
    window: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_APP_WHEEL_OPEN => {
            WHEEL.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.open_at_cursor(false);
                }
            });
            LRESULT(0)
        }
        WM_APP_WHEEL_SELECT => {
            let raw = wparam.0;
            let index = if raw == 0 { None } else { Some(raw - 1) };
            WHEEL.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.on_select(index);
                }
            });
            LRESULT(0)
        }
        WM_APP_WHEEL_FINISH => {
            let raw = wparam.0;
            let index = if raw == 0 { None } else { Some(raw - 1) };
            WHEEL.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.on_finish(index);
                }
            });
            LRESULT(0)
        }
        WM_TIMER => {
            WHEEL.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.on_tick();
                }
            });
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            WHEEL.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.preview_commit();
                }
            });
            LRESULT(0)
        }
        WM_RBUTTONDOWN => {
            WHEEL.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.cancel_from_ui();
                }
            });
            LRESULT(0)
        }
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_DESTROY => {
            WHEEL.with(|cell| {
                if let Ok(mut ui) = cell.try_borrow_mut() {
                    ui.finish_close_now();
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(window, message, wparam, lparam) },
    }
}

// ---------------------------------------------------------------------------
// Geometry, text and surface helpers
// ---------------------------------------------------------------------------

fn cursor_context() -> Result<(POINT, WorkArea, u32), String> {
    let mut cursor = POINT::default();
    unsafe { GetCursorPos(&mut cursor) }.map_err(|e| format!("GetCursorPos: {e}"))?;
    let monitor = unsafe { MonitorFromPoint(cursor, MONITOR_DEFAULTTONEAREST) };
    if monitor.0.is_null() {
        return Err("MonitorFromPoint returned null".into());
    }
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if !unsafe { GetMonitorInfoW(monitor, &mut info) }.as_bool() {
        return Err("GetMonitorInfoW failed".into());
    }
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    let _ = unsafe { GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let dpi = if dpi_x >= 48 { dpi_x } else { 96 };
    let work = WorkArea {
        left: info.rcWork.left,
        top: info.rcWork.top,
        right: info.rcWork.right,
        bottom: info.rcWork.bottom,
    };
    Ok((cursor, work, dpi))
}

fn apply_window_mode(hwnd: isize, preview: bool) {
    if hwnd == 0 {
        return;
    }
    let mut ex = WS_EX_LAYERED.0 | WS_EX_TOOLWINDOW.0 | WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0;
    if !preview {
        ex |= WS_EX_TRANSPARENT.0;
    }
    unsafe {
        let handle = win::hwnd(hwnd);
        let _ = GetWindowLongPtrW(handle, GWL_EXSTYLE);
        SetWindowLongPtrW(handle, GWL_EXSTYLE, ex as isize);
        let _ = SetWindowPos(
            handle,
            Some(HWND_TOPMOST),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_FRAMECHANGED,
        );
    }
}

fn point_at(center: Vector2, radius: f32, angle: f32) -> Vector2 {
    Vector2 {
        x: center.x + radius * angle.sin(),
        y: center.y - radius * angle.cos(),
    }
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        text.to_string()
    } else {
        let mut out: String = text.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn ease_out_back(t: f32) -> f32 {
    1.0 + 2.55 * (t - 1.0).powi(3) + 1.55 * (t - 1.0).powi(2)
}

fn identity() -> Matrix3x2 {
    Matrix3x2 {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        m31: 0.0,
        m32: 0.0,
    }
}

fn translation(x: f32, y: f32) -> Matrix3x2 {
    Matrix3x2 {
        m11: 1.0,
        m12: 0.0,
        m21: 0.0,
        m22: 1.0,
        m31: x,
        m32: y,
    }
}

fn scaling(s: f32) -> Matrix3x2 {
    Matrix3x2 {
        m11: s,
        m12: 0.0,
        m21: 0.0,
        m22: s,
        m31: 0.0,
        m32: 0.0,
    }
}

fn rotation(angle: f32) -> Matrix3x2 {
    let (sin, cos) = angle.sin_cos();
    Matrix3x2 {
        m11: cos,
        m12: sin,
        m21: -sin,
        m22: cos,
        m31: 0.0,
        m32: 0.0,
    }
}

/// Direct2D uses row vectors: p' = p * A * B applies A first.
fn mat_mul(a: &Matrix3x2, b: &Matrix3x2) -> Matrix3x2 {
    Matrix3x2 {
        m11: a.m11 * b.m11 + a.m12 * b.m21,
        m12: a.m11 * b.m12 + a.m12 * b.m22,
        m21: a.m21 * b.m11 + a.m22 * b.m21,
        m22: a.m21 * b.m12 + a.m22 * b.m22,
        m31: a.m31 * b.m11 + a.m32 * b.m21 + b.m31,
        m32: a.m31 * b.m12 + a.m32 * b.m22 + b.m32,
    }
}

struct Surface {
    mem_dc: HDC,
    dib: windows::Win32::Graphics::Gdi::HBITMAP,
    old: HGDIOBJ,
    target: Option<ID2D1DCRenderTarget>,
}

impl Surface {
    fn new(factory: Option<&ID2D1Factory>, size: i32) -> Result<Self, String> {
        let factory = factory.ok_or_else(|| "Direct2D 工厂未初始化".to_string())?;
        let mem_dc = unsafe { CreateCompatibleDC(None) };
        if mem_dc.0.is_null() {
            return Err("CreateCompatibleDC failed".into());
        }
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: size,
                biHeight: -size,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                biSizeImage: 0,
                biXPelsPerMeter: 0,
                biYPelsPerMeter: 0,
                biClrUsed: 0,
                biClrImportant: 0,
            },
            ..Default::default()
        };
        let mut bits: *mut c_void = std::ptr::null_mut();
        let dib = unsafe { CreateDIBSection(Some(mem_dc), &bmi, DIB_RGB_COLORS, &mut bits, None, 0) }
            .map_err(|e| format!("CreateDIBSection: {e}"))?;
        let old = unsafe { SelectObject(mem_dc, HGDIOBJ(dib.0)) };
        let props = D2D1_RENDER_TARGET_PROPERTIES {
            r#type: D2D1_RENDER_TARGET_TYPE_DEFAULT,
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: 96.0,
            dpiY: 96.0,
            usage: D2D1_RENDER_TARGET_USAGE_NONE,
            minLevel: D2D1_FEATURE_LEVEL_DEFAULT,
        };
        let target = match unsafe { factory.CreateDCRenderTarget(&props) } {
            Ok(t) => t,
            Err(error) => {
                unsafe {
                    let _ = SelectObject(mem_dc, old);
                    let _ = DeleteObject(HGDIOBJ(dib.0));
                    let _ = DeleteDC(mem_dc);
                }
                return Err(format!("CreateDCRenderTarget: {error}"));
            }
        };
        let rect = RECT {
            left: 0,
            top: 0,
            right: size,
            bottom: size,
        };
        if let Err(error) = unsafe { target.BindDC(mem_dc, &rect) } {
            unsafe {
                let _ = SelectObject(mem_dc, old);
                let _ = DeleteObject(HGDIOBJ(dib.0));
                let _ = DeleteDC(mem_dc);
            }
            return Err(format!("BindDC: {error}"));
        }
        Ok(Self {
            mem_dc,
            dib,
            old,
            target: Some(target),
        })
    }
}

impl Drop for Surface {
    fn drop(&mut self) {
        self.target.take();
        unsafe {
            let _ = SelectObject(self.mem_dc, self.old);
            let _ = DeleteObject(HGDIOBJ(self.dib.0));
            let _ = DeleteDC(self.mem_dc);
        }
    }
}

struct Brushes {
    wedge: ID2D1SolidColorBrush,
    border: ID2D1SolidColorBrush,
    accent: ID2D1SolidColorBrush,
    text: ID2D1SolidColorBrush,
    muted: ID2D1SolidColorBrush,
    on_accent: ID2D1SolidColorBrush,
    tick: ID2D1SolidColorBrush,
    tick_major: ID2D1SolidColorBrush,
    center_bg: ID2D1SolidColorBrush,
    center_border: ID2D1SolidColorBrush,
    signal1: ID2D1SolidColorBrush,
    signal2: ID2D1SolidColorBrush,
    signal3: ID2D1SolidColorBrush,
}

fn color(r: f32, g: f32, b: f32, a: f32) -> D2D1_COLOR_F {
    D2D1_COLOR_F { r, g, b, a }
}

impl Brushes {
    fn new(target: &ID2D1DCRenderTarget) -> Result<Self, String> {
        let brush = |c: D2D1_COLOR_F| -> Result<ID2D1SolidColorBrush, String> {
            unsafe { target.CreateSolidColorBrush(&c, None) }.map_err(|e| format!("CreateSolidColorBrush: {e}"))
        };
        Ok(Self {
            wedge: brush(color(0.137, 0.153, 0.180, 0.98))?,
            border: brush(color(0.239, 0.267, 0.322, 1.0))?,
            accent: brush(color(0.949, 0.722, 0.294, 1.0))?,
            text: brush(color(0.949, 0.957, 0.969, 1.0))?,
            muted: brush(color(0.604, 0.639, 0.698, 1.0))?,
            on_accent: brush(color(0.075, 0.086, 0.106, 1.0))?,
            tick: brush(color(0.208, 0.231, 0.275, 1.0))?,
            tick_major: brush(color(0.376, 0.416, 0.482, 1.0))?,
            center_bg: brush(color(0.067, 0.078, 0.098, 0.98))?,
            center_border: brush(color(0.271, 0.306, 0.369, 1.0))?,
            signal1: brush(color(0.949, 0.722, 0.294, 1.0))?,
            signal2: brush(color(0.216, 0.788, 0.643, 1.0))?,
            signal3: brush(color(1.0, 0.420, 0.420, 1.0))?,
        })
    }
}

struct WheelText {
    title_fmt: IDWriteTextFormat,
    hint_fmt: IDWriteTextFormat,
    labels: Vec<IDWriteTextLayout>,
    icons: Vec<IDWriteTextLayout>,
}

impl WheelText {
    fn new(
        dwrite: Option<&IDWriteFactory>,
        scale: f32,
        _size_px: i32,
        items: &[WheelItemView],
    ) -> Result<Self, String> {
        let dwrite = dwrite.ok_or_else(|| "DirectWrite 工厂未初始化".to_string())?;
        let label_fmt = make_format(
            dwrite,
            "Microsoft YaHei UI",
            12.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        )?;
        let icon_fmt = make_format(
            dwrite,
            "Segoe MDL2 Assets",
            20.0 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        )?;
        let title_fmt = make_format(
            dwrite,
            "Microsoft YaHei UI",
            16.0 * scale,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_WORD_WRAPPING_WRAP,
        )?;
        let hint_fmt = make_format(
            dwrite,
            "Microsoft YaHei UI",
            10.5 * scale,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_WORD_WRAPPING_NO_WRAP,
        )?;

        let mut labels = Vec::with_capacity(items.len());
        let mut icons = Vec::with_capacity(items.len());
        for item in items {
            let short = truncate_chars(&item.label, 5);
            labels.push(create_layout(
                dwrite,
                &label_fmt,
                &short,
                78.0 * scale,
                20.0 * scale,
            )?);
            let glyph = item.glyph.to_string();
            icons.push(create_layout(
                dwrite,
                &icon_fmt,
                &glyph,
                44.0 * scale,
                28.0 * scale,
            )?);
        }
        Ok(Self {
            title_fmt,
            hint_fmt,
            labels,
            icons,
        })
    }
}

fn make_format(
    dwrite: &IDWriteFactory,
    family: &str,
    size: f32,
    weight: windows::Win32::Graphics::DirectWrite::DWRITE_FONT_WEIGHT,
    wrapping: windows::Win32::Graphics::DirectWrite::DWRITE_WORD_WRAPPING,
) -> Result<IDWriteTextFormat, String> {
    let family_w = to_wide(family);
    let locale_w = to_wide("zh-CN");
    let format = unsafe {
        dwrite.CreateTextFormat(
            PCWSTR(family_w.as_ptr()),
            None::<&IDWriteFontCollection>,
            weight,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            size,
            PCWSTR(locale_w.as_ptr()),
        )
    }
    .map_err(|e| format!("CreateTextFormat: {e}"))?;
    unsafe {
        let _ = format.SetTextAlignment(DWRITE_TEXT_ALIGNMENT_CENTER);
        let _ = format.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        let _ = format.SetWordWrapping(wrapping);
    }
    Ok(format)
}

fn create_layout(
    dwrite: &IDWriteFactory,
    format: &IDWriteTextFormat,
    text: &str,
    width: f32,
    height: f32,
) -> Result<IDWriteTextLayout, String> {
    let units: Vec<u16> = text.encode_utf16().collect();
    unsafe { dwrite.CreateTextLayout(&units, format, width.max(1.0), height.max(1.0)) }
        .map_err(|e| format!("CreateTextLayout: {e}"))
}

fn build_wedges(
    factory: Option<&ID2D1Factory>,
    count: usize,
    size_px: i32,
    scale: f32,
) -> Result<Vec<ID2D1PathGeometry>, String> {
    let factory = factory.ok_or_else(|| "Direct2D 工厂未初始化".to_string())?;
    let size = size_px as f32;
    let center = Vector2 {
        x: size / 2.0,
        y: size / 2.0,
    };
    let outer = size * 0.43;
    let inner = outer * 0.47;
    let gap = 4.0 * scale;
    let mut result = Vec::with_capacity(count);

    if count == 1 {
        let geometry = unsafe { factory.CreatePathGeometry() }.map_err(|e| e.to_string())?;
        let sink = unsafe { geometry.Open() }.map_err(|e| e.to_string())?;
        unsafe {
            sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);
            for radius in [outer, inner] {
                sink.BeginFigure(
                    Vector2 {
                        x: center.x,
                        y: center.y - radius,
                    },
                    D2D1_FIGURE_BEGIN_FILLED,
                );
                sink.AddArc(&arc_segment(
                    Vector2 {
                        x: center.x,
                        y: center.y + radius,
                    },
                    radius,
                    D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    D2D1_ARC_SIZE_SMALL,
                ));
                sink.AddArc(&arc_segment(
                    Vector2 {
                        x: center.x,
                        y: center.y - radius,
                    },
                    radius,
                    D2D1_SWEEP_DIRECTION_CLOCKWISE,
                    D2D1_ARC_SIZE_SMALL,
                ));
                sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            }
            sink.Close().map_err(|e| e.to_string())?;
        }
        result.push(geometry);
        return Ok(result);
    }

    let span = TAU / count as f32;
    for i in 0..count {
        let mid = i as f32 * span;
        let outer_half = (span / 2.0 - gap / 2.0 / outer).max(0.001);
        let inner_half = (span / 2.0 - gap / 2.0 / inner).max(0.001);
        let outer_start = point_at(center, outer, mid - outer_half);
        let outer_end = point_at(center, outer, mid + outer_half);
        let inner_end = point_at(center, inner, mid + inner_half);
        let inner_start = point_at(center, inner, mid - inner_half);

        let geometry = unsafe { factory.CreatePathGeometry() }.map_err(|e| e.to_string())?;
        let sink = unsafe { geometry.Open() }.map_err(|e| e.to_string())?;
        unsafe {
            sink.SetFillMode(D2D1_FILL_MODE_ALTERNATE);
            sink.BeginFigure(outer_start, D2D1_FIGURE_BEGIN_FILLED);
            sink.AddArc(&arc_segment(
                outer_end,
                outer,
                D2D1_SWEEP_DIRECTION_CLOCKWISE,
                if outer_half * 2.0 > PI {
                    D2D1_ARC_SIZE_LARGE
                } else {
                    D2D1_ARC_SIZE_SMALL
                },
            ));
            sink.AddLine(inner_end);
            sink.AddArc(&arc_segment(
                inner_start,
                inner,
                D2D1_SWEEP_DIRECTION_COUNTER_CLOCKWISE,
                if inner_half * 2.0 > PI {
                    D2D1_ARC_SIZE_LARGE
                } else {
                    D2D1_ARC_SIZE_SMALL
                },
            ));
            sink.AddLine(outer_start);
            sink.EndFigure(D2D1_FIGURE_END_CLOSED);
            sink.Close().map_err(|e| e.to_string())?;
        }
        result.push(geometry);
    }
    Ok(result)
}

fn arc_segment(
    point: Vector2,
    radius: f32,
    sweep: windows::Win32::Graphics::Direct2D::D2D1_SWEEP_DIRECTION,
    arc_size: windows::Win32::Graphics::Direct2D::D2D1_ARC_SIZE,
) -> D2D1_ARC_SEGMENT {
    D2D1_ARC_SEGMENT {
        point,
        size: D2D_SIZE_F {
            width: radius,
            height: radius,
        },
        rotationAngle: 0.0,
        sweepDirection: sweep,
        arcSize: arc_size,
    }
}
