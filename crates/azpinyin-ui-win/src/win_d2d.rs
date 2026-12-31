use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::ptr;

use crate::PopupAction;
use azpinyin_config::{CandidateLayout, ColorRgba, Theme};
use azpinyin_proto::{CaretRect, PopupModel};
use windows::core::{w, Interface, PCWSTR};
use windows_numerics::Vector2;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{
    D2D1_ALPHA_MODE_PREMULTIPLIED, D2D1_COLOR_F, D2D1_PIXEL_FORMAT, D2D_RECT_F, D2D_SIZE_U,
};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_PRESENT_OPTIONS_NONE, D2D1_RENDER_TARGET_PROPERTIES,
    D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, IDWriteTextLayout,
    DWRITE_FACTORY_TYPE_SHARED, DWRITE_FONT_STRETCH_NORMAL, DWRITE_FONT_STYLE_NORMAL,
    DWRITE_FONT_WEIGHT_NORMAL, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_METRICS,
};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::{
    BeginPaint, EndPaint, GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST,
    PAINTSTRUCT,
};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, SetProcessDpiAwarenessContext,
    DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW, GetWindowLongPtrW,
    PeekMessageW, RegisterClassExW, SetWindowLongPtrW, SetWindowPos, ShowWindow, TranslateMessage,
    CS_HREDRAW, CS_VREDRAW, GWLP_USERDATA, HWND_TOPMOST, MA_NOACTIVATE, MSG, PM_REMOVE,
    SWP_NOACTIVATE, SWP_NOREDRAW, SW_HIDE, SW_SHOWNOACTIVATE, WM_DPICHANGED, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_PAINT, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW,
    WS_EX_TOPMOST, WS_POPUP,
};

const WINDOW_CLASS: PCWSTR = w!("AzPinyinCandidatePopup");
const CARET_GAP_DIP: f32 = 6.0;

struct MeasuredItem {
    text: String,
    comment: Option<String>,
    text_w: f32,
    text_h: f32,
    comment_w: f32,
    item_w: f32,
    item_h: f32,
}

struct LayoutPlan {
    width_dip: f32,
    height_dip: f32,
    pad_y: f32,
    show_header: bool,
    header_h: f32,
    preedit_w: f32,
    badge_text: String,
    badge_w: f32,
    cands_h: f32,
    items: Vec<MeasuredItem>,
}

struct RendererState {
    theme: Theme,
    model: PopupModel,
    current_dpi: f32,
    max_content_w_dip: f32,
    d2d_factory: ID2D1Factory,
    dwrite_factory: IDWriteFactory,
    render_target: Option<ID2D1HwndRenderTarget>,
    cand_format: IDWriteTextFormat,
    preedit_format: IDWriteTextFormat,
    comment_format: IDWriteTextFormat,
    badge_format: IDWriteTextFormat,
    /// Hit-test rects in DIP coordinates updated on every paint (for zero-focus-steal mouse clicks).
    item_rects: Vec<D2D_RECT_F>,
    prev_rect: Option<D2D_RECT_F>,
    next_rect: Option<D2D_RECT_F>,
    pending_actions: Vec<PopupAction>,
}

impl RendererState {
    fn new(theme: Theme) -> windows::core::Result<Self> {
        let d2d_factory: ID2D1Factory =
            unsafe { D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)? };
        let dwrite_factory: IDWriteFactory =
            unsafe { DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)? };

        let (cand_format, preedit_format, comment_format, badge_format) =
            create_text_formats(&dwrite_factory, &theme)?;

        Ok(Self {
            theme,
            model: PopupModel::hidden(),
            current_dpi: 96.0,
            max_content_w_dip: 1400.0,
            d2d_factory,
            dwrite_factory,
            render_target: None,
            cand_format,
            preedit_format,
            comment_format,
            badge_format,
            item_rects: Vec::new(),
            prev_rect: None,
            next_rect: None,
            pending_actions: Vec::new(),
        })
    }

    fn set_theme(&mut self, theme: Theme) -> windows::core::Result<()> {
        let (cand_format, preedit_format, comment_format, badge_format) =
            create_text_formats(&self.dwrite_factory, &theme)?;
        self.theme = theme;
        self.cand_format = cand_format;
        self.preedit_format = preedit_format;
        self.comment_format = comment_format;
        self.badge_format = badge_format;
        Ok(())
    }

    fn ensure_target(
        &mut self,
        hwnd: HWND,
        width_px: u32,
        height_px: u32,
        dpi: f32,
    ) -> windows::core::Result<()> {
        let size = D2D_SIZE_U {
            width: width_px.max(1),
            height: height_px.max(1),
        };
        if let Some(rt) = &self.render_target {
            if unsafe { rt.Resize(&size) }.is_ok() {
                // Critical for multi-monitor mixed DPI: keep Direct2D DIP scale synchronized with target monitor!
                unsafe {
                    rt.SetDpi(dpi, dpi);
                }
                return Ok(());
            }
            self.render_target = None;
        }

        let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
            pixelFormat: D2D1_PIXEL_FORMAT {
                format: DXGI_FORMAT_B8G8R8A8_UNORM,
                alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
            },
            dpiX: dpi,
            dpiY: dpi,
            ..Default::default()
        };
        let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
            hwnd,
            pixelSize: size,
            presentOptions: D2D1_PRESENT_OPTIONS_NONE,
        };
        let rt = unsafe { self.d2d_factory.CreateHwndRenderTarget(&rt_props, &hwnd_props)? };
        unsafe {
            rt.SetDpi(dpi, dpi);
        }
        self.render_target = Some(rt);
        Ok(())
    }

    fn compute_layout(&self) -> LayoutPlan {
        let t = &self.theme;
        let badge_text = format!("{} · {}", self.model.language_badge, self.model.punct_badge);
        let (pre_w, pre_h) = measure_text(&self.dwrite_factory, &self.preedit_format, &self.model.preedit);
        let (badge_txt_w, badge_txt_h) = measure_text(&self.dwrite_factory, &self.badge_format, &badge_text);
        let badge_w = badge_txt_w + 12.0;
        let header_h = pre_h.max(badge_txt_h + 4.0).max(20.0);

        let mut items = Vec::with_capacity(self.model.candidates.len());
        for c in &self.model.candidates {
            let main_txt = format!("{}. {}", c.label, c.text);
            let (tw, th) = measure_text(&self.dwrite_factory, &self.cand_format, &main_txt);
            let (cw, ch) = match &c.comment {
                Some(cm) if !cm.is_empty() => measure_text(&self.dwrite_factory, &self.comment_format, cm),
                _ => (0.0, 0.0),
            };
            let gap_c = if cw > 0.0 { 5.0 } else { 0.0 };
            let item_w = tw + gap_c + cw + 14.0;
            let item_h = th.max(ch) + 8.0;
            items.push(MeasuredItem {
                text: main_txt,
                comment: c.comment.clone(),
                text_w: tw,
                text_h: th,
                comment_w: cw,
                item_w,
                item_h,
            });
        }

        let show_header = t.show_preedit_in_popup || items.is_empty();
        let has_pager = self.model.has_prev_page || self.model.has_next_page;
        let pager_w = if has_pager { 40.0 } else { 0.0 };
        let header_row_w = if show_header {
            pre_w + 16.0 + pager_w + badge_w
        } else {
            0.0
        };
        let (cands_w, cands_h) = match t.layout {
            CandidateLayout::Horizontal => {
                let mut total_w = 0.0f32;
                let mut max_h = 0.0f32;
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        total_w += t.item_gap;
                    }
                    total_w += it.item_w;
                    max_h = max_h.max(it.item_h);
                }
                (total_w, max_h)
            }
            CandidateLayout::Vertical => {
                let mut max_w = 0.0f32;
                let mut total_h = 0.0f32;
                for (i, it) in items.iter().enumerate() {
                    if i > 0 {
                        total_h += 4.0;
                    }
                    max_w = max_w.max(it.item_w);
                    total_h += it.item_h;
                }
                (max_w, total_h)
            }
        };

        let inline_pager_w = if !show_header && has_pager && t.layout == CandidateLayout::Horizontal
        {
            38.0
        } else {
            0.0
        };
        let footer_pager_h = if !show_header && has_pager && t.layout == CandidateLayout::Vertical {
            22.0
        } else {
            0.0
        };

        let min_content_w = if show_header { 150.0 } else { 88.0 };
        let content_w = header_row_w
            .max(cands_w + inline_pager_w)
            .clamp(min_content_w, self.max_content_w_dip.max(480.0));
        let width_dip = (content_w + t.padding_x * 2.0).ceil();
        let pad_y = if show_header {
            t.padding_y
        } else {
            t.padding_y.min(6.5)
        };
        let height_dip = if show_header {
            let sep_gap = if items.is_empty() { 0.0 } else { 8.0 };
            (pad_y * 2.0 + header_h + sep_gap + cands_h).ceil()
        } else {
            (pad_y * 2.0 + cands_h + footer_pager_h).ceil()
        };

        LayoutPlan {
            width_dip,
            height_dip,
            pad_y,
            show_header,
            header_h,
            preedit_w: pre_w,
            badge_text,
            badge_w,
            cands_h,
            items,
        }
    }

    fn paint(&mut self, hwnd: HWND) {
        let plan = self.compute_layout();
        let dpi = self.current_dpi.max(96.0);
        let scale = dpi / 96.0;
        let width_px = (plan.width_dip * scale).ceil() as u32;
        let height_px = (plan.height_dip * scale).ceil() as u32;

        if self.ensure_target(hwnd, width_px, height_px, dpi).is_err() {
            return;
        }
        let Some(rt) = &self.render_target else {
            return;
        };

        let t = &self.theme;
        unsafe {
            rt.BeginDraw();
            rt.Clear(Some(&to_d2d_color(t.background)));

            // Outer rounded card border
            let card_rect = D2D1_ROUNDED_RECT {
                rect: D2D_RECT_F {
                    left: 0.5,
                    top: 0.5,
                    right: plan.width_dip - 0.5,
                    bottom: plan.height_dip - 0.5,
                },
                radiusX: t.corner_radius,
                radiusY: t.corner_radius,
            };
            if let Ok(border_brush) = make_brush(rt, t.border) {
                rt.DrawRoundedRectangle(&card_rect, &border_brush, 1.0, None);
            }

            self.prev_rect = None;
            self.next_rect = None;
            let has_pager = self.model.has_prev_page || self.model.has_next_page;

            if plan.show_header {
                // Preedit text (left)
                if let Ok(pre_brush) = make_brush(rt, t.preedit_text) {
                    if let Ok(layout) = make_text_layout(
                        &self.dwrite_factory,
                        &self.preedit_format,
                        &self.model.preedit,
                        plan.preedit_w + 4.0,
                        plan.header_h,
                    ) {
                        rt.DrawTextLayout(
                            Vector2 {
                                X: t.padding_x,
                                Y: plan.pad_y + 1.0,
                            },
                            &layout,
                            &pre_brush,
                            Default::default(),
                        );
                    }
                }

                // Language & Punctuation badge (top-right pill)
                let badge_x = plan.width_dip - t.padding_x - plan.badge_w;

                if has_pager {
                    let prev_r = D2D_RECT_F {
                        left: badge_x - 38.0,
                        top: plan.pad_y,
                        right: badge_x - 21.0,
                        bottom: plan.pad_y + plan.header_h,
                    };
                    let next_r = D2D_RECT_F {
                        left: badge_x - 20.0,
                        top: plan.pad_y,
                        right: badge_x - 3.0,
                        bottom: plan.pad_y + plan.header_h,
                    };
                    if self.model.has_prev_page {
                        self.prev_rect = Some(prev_r);
                    }
                    if self.model.has_next_page {
                        self.next_rect = Some(next_r);
                    }
                    if let Ok(active_b) = make_brush(rt, t.preedit_text) {
                        if let Ok(muted_b) = make_brush(rt, t.comment_text) {
                            if let Ok(l) = make_text_layout(
                                &self.dwrite_factory,
                                &self.badge_format,
                                "‹",
                                16.0,
                                plan.header_h,
                            ) {
                                rt.DrawTextLayout(
                                    Vector2 {
                                        X: prev_r.left + 4.0,
                                        Y: prev_r.top + 1.0,
                                    },
                                    &l,
                                    if self.model.has_prev_page {
                                        &active_b
                                    } else {
                                        &muted_b
                                    },
                                    Default::default(),
                                );
                            }
                            if let Ok(l) = make_text_layout(
                                &self.dwrite_factory,
                                &self.badge_format,
                                "›",
                                16.0,
                                plan.header_h,
                            ) {
                                rt.DrawTextLayout(
                                    Vector2 {
                                        X: next_r.left + 4.0,
                                        Y: next_r.top + 1.0,
                                    },
                                    &l,
                                    if self.model.has_next_page {
                                        &active_b
                                    } else {
                                        &muted_b
                                    },
                                    Default::default(),
                                );
                            }
                        }
                    }
                }

                let badge_rect = D2D1_ROUNDED_RECT {
                    rect: D2D_RECT_F {
                        left: badge_x,
                        top: plan.pad_y,
                        right: badge_x + plan.badge_w,
                        bottom: plan.pad_y + plan.header_h - 1.0,
                    },
                    radiusX: 4.0,
                    radiusY: 4.0,
                };
                if let Ok(bg_b) = make_brush(rt, t.badge_bg) {
                    rt.FillRoundedRectangle(&badge_rect, &bg_b);
                }
                if let Ok(txt_b) = make_brush(rt, t.badge_text) {
                    if let Ok(layout) = make_text_layout(
                        &self.dwrite_factory,
                        &self.badge_format,
                        &plan.badge_text,
                        plan.badge_w,
                        plan.header_h,
                    ) {
                        rt.DrawTextLayout(
                            Vector2 {
                                X: badge_x + 6.0,
                                Y: plan.pad_y + 2.0,
                            },
                            &layout,
                            &txt_b,
                            Default::default(),
                        );
                    }
                }
            } else if has_pager {
                // Sleek single-row / compact mode pager arrows (inline right for horizontal, bottom right for vertical)
                let (pager_top, pager_h) = match t.layout {
                    CandidateLayout::Horizontal => (plan.pad_y, plan.cands_h.max(20.0)),
                    CandidateLayout::Vertical => (plan.pad_y + plan.cands_h + 2.0, 20.0),
                };
                let right_edge = plan.width_dip - t.padding_x;
                let prev_r = D2D_RECT_F {
                    left: right_edge - 34.0,
                    top: pager_top,
                    right: right_edge - 17.0,
                    bottom: pager_top + pager_h,
                };
                let next_r = D2D_RECT_F {
                    left: right_edge - 17.0,
                    top: pager_top,
                    right: right_edge,
                    bottom: pager_top + pager_h,
                };
                if self.model.has_prev_page {
                    self.prev_rect = Some(prev_r);
                }
                if self.model.has_next_page {
                    self.next_rect = Some(next_r);
                }
                if let Ok(active_b) = make_brush(rt, t.preedit_text) {
                    if let Ok(muted_b) = make_brush(rt, t.comment_text) {
                        let arrow_y = pager_top + ((pager_h - 16.0) * 0.5).max(0.0);
                        if let Ok(l) = make_text_layout(
                            &self.dwrite_factory,
                            &self.badge_format,
                            "‹",
                            16.0,
                            18.0,
                        ) {
                            rt.DrawTextLayout(
                                Vector2 {
                                    X: prev_r.left + 4.0,
                                    Y: arrow_y,
                                },
                                &l,
                                if self.model.has_prev_page {
                                    &active_b
                                } else {
                                    &muted_b
                                },
                                Default::default(),
                            );
                        }
                        if let Ok(l) = make_text_layout(
                            &self.dwrite_factory,
                            &self.badge_format,
                            "›",
                            16.0,
                            18.0,
                        ) {
                            rt.DrawTextLayout(
                                Vector2 {
                                    X: next_r.left + 4.0,
                                    Y: arrow_y,
                                },
                                &l,
                                if self.model.has_next_page {
                                    &active_b
                                } else {
                                    &muted_b
                                },
                                Default::default(),
                            );
                        }
                    }
                }
            }

            // Candidates
            let Ok(text_brush) = make_brush(rt, t.text) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(hl_bg_brush) = make_brush(rt, t.highlight_bg) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(hl_txt_brush) = make_brush(rt, t.highlight_text) else {
                let _ = rt.EndDraw(None, None);
                return;
            };
            let Ok(cmt_brush) = make_brush(rt, t.comment_text) else {
                let _ = rt.EndDraw(None, None);
                return;
            };

            let mut cur_x = t.padding_x;
            let mut cur_y = if plan.show_header {
                plan.pad_y + plan.header_h + 8.0
            } else {
                plan.pad_y
            };
            let full_row_w = plan.width_dip - t.padding_x * 2.0;
            self.item_rects.clear();

            for (idx, item) in plan.items.iter().enumerate() {
                let is_hl = idx == self.model.highlighted;
                let box_w = match t.layout {
                    CandidateLayout::Horizontal => item.item_w,
                    CandidateLayout::Vertical => full_row_w,
                };
                let item_rect = D2D_RECT_F {
                    left: cur_x,
                    top: cur_y,
                    right: cur_x + box_w,
                    bottom: cur_y + item.item_h,
                };
                self.item_rects.push(item_rect);
                if is_hl {
                    let pill = D2D1_ROUNDED_RECT {
                        rect: item_rect,
                        radiusX: t.item_radius,
                        radiusY: t.item_radius,
                    };
                    rt.FillRoundedRectangle(&pill, &hl_bg_brush);
                }

                let fg = if is_hl { &hl_txt_brush } else { &text_brush };
                if let Ok(layout) = make_text_layout(
                    &self.dwrite_factory,
                    &self.cand_format,
                    &item.text,
                    item.text_w + 4.0,
                    item.item_h,
                ) {
                    rt.DrawTextLayout(
                        Vector2 {
                            X: cur_x + 7.0,
                            Y: cur_y + (item.item_h - item.text_h) * 0.5,
                        },
                        &layout,
                        fg,
                        D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
                    );
                }

                if let Some(cm) = &item.comment {
                    if !cm.is_empty() {
                        let c_fg = if is_hl { &hl_txt_brush } else { &cmt_brush };
                        if let Ok(layout) = make_text_layout(
                            &self.dwrite_factory,
                            &self.comment_format,
                            cm,
                            item.comment_w + 4.0,
                            item.item_h,
                        ) {
                            rt.DrawTextLayout(
                                Vector2 {
                                    X: cur_x + 7.0 + item.text_w + 5.0,
                                    Y: cur_y + (item.item_h - item.text_h) * 0.5 + 2.0,
                                },
                                &layout,
                                c_fg,
                                Default::default(),
                            );
                        }
                    }
                }

                match t.layout {
                    CandidateLayout::Horizontal => cur_x += item.item_w + t.item_gap,
                    CandidateLayout::Vertical => cur_y += item.item_h + 4.0,
                }
            }

            if rt.EndDraw(None, None).is_err() {
                self.render_target = None;
            }
        }
    }
}

/// Hardware-accelerated Direct2D / DirectWrite non-activating floating IME candidate window.
pub struct CandidatePopup {
    hwnd: HWND,
    is_shown: bool,
    state: Box<RendererState>,
}

impl CandidatePopup {
    pub fn new(theme: Theme) -> windows::core::Result<Self> {
        unsafe {
            let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        }

        let hinstance = unsafe { GetModuleHandleW(None)? };
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance.into(),
            lpszClassName: WINDOW_CLASS,
            ..Default::default()
        };
        unsafe {
            RegisterClassExW(&wc);
        }

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
                WINDOW_CLASS,
                w!("azpinyin"),
                WS_POPUP,
                -10000,
                -10000,
                220,
                72,
                None,
                None,
                Some(hinstance.into()),
                None,
            )?
        };

        // Enable native Windows 11 rounded corners + shadow cleanly (no-op on Windows 10)
        unsafe {
            let pref = DWMWCP_ROUND;
            let _ = DwmSetWindowAttribute(
                hwnd,
                DWMWA_WINDOW_CORNER_PREFERENCE,
                &pref as *const _ as *const std::ffi::c_void,
                std::mem::size_of_val(&pref) as u32,
            );
        }

        let mut state = Box::new(RendererState::new(theme)?);
        let state_ptr: *mut RendererState = &mut *state;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr as isize);
        }

        Ok(Self {
            hwnd,
            is_shown: false,
            state,
        })
    }

    pub fn set_theme(&mut self, theme: Theme) -> windows::core::Result<()> {
        self.state.set_theme(theme)?;
        if self.state.model.visible {
            let model = self.state.model.clone();
            self.update(&model);
        }
        Ok(())
    }

    pub fn update(&mut self, model: &PopupModel) {
        self.state.model = model.clone();
        if !model.visible || (model.preedit.is_empty() && model.candidates.is_empty()) {
            self.hide();
            return;
        }

        // Query DPI & work-area width of the destination monitor BEFORE laying out and moving the popup
        let mut dpi = dpi_for_caret(model.caret, self.hwnd);
        let mut scale = dpi / 96.0;
        self.state.max_content_w_dip = monitor_max_content_dip(model.caret, scale);
        let plan = self.state.compute_layout();
        let mut w_px = (plan.width_dip * scale).ceil() as i32;
        let mut h_px = (plan.height_dip * scale).ceil() as i32;
        let (mut x, mut y) =
            place_near_caret(model.caret, w_px, h_px, (CARET_GAP_DIP * scale).round() as i32);

        self.state.current_dpi = dpi;
        unsafe {
            // Move & resize without revealing yet so Direct2D paints fresh content BEFORE the window appears
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                x,
                y,
                w_px,
                h_px,
                SWP_NOACTIVATE | SWP_NOREDRAW,
            );
            // Re-verify actual window DPI after cross-monitor move in case monitor boundary shifted it
            let actual_dpi = GetDpiForWindow(self.hwnd).max(96) as f32;
            if (actual_dpi - dpi).abs() > 0.5 {
                dpi = actual_dpi;
                scale = dpi / 96.0;
                w_px = (plan.width_dip * scale).ceil() as i32;
                h_px = (plan.height_dip * scale).ceil() as i32;
                let (nx, ny) = place_near_caret(
                    model.caret,
                    w_px,
                    h_px,
                    (CARET_GAP_DIP * scale).round() as i32,
                );
                x = nx;
                y = ny;
                self.state.current_dpi = dpi;
                let _ = SetWindowPos(
                    self.hwnd,
                    Some(HWND_TOPMOST),
                    x,
                    y,
                    w_px,
                    h_px,
                    SWP_NOACTIVATE | SWP_NOREDRAW,
                );
            }
        }
        self.state.paint(self.hwnd);
        if !self.is_shown {
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
            self.is_shown = true;
        }
    }

    pub fn hide(&mut self) {
        self.state.model.visible = false;
        if self.is_shown {
            self.is_shown = false;
            unsafe {
                let _ = ShowWindow(self.hwnd, SW_HIDE);
            }
        }
    }

    pub fn pump_messages(&self) -> bool {
        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, None, 0, 0, PM_REMOVE).as_bool() {
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        true
    }

    pub fn drain_actions(&mut self) -> Vec<PopupAction> {
        std::mem::take(&mut self.state.pending_actions)
    }
}

impl Drop for CandidatePopup {
    fn drop(&mut self) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            let _ = DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_DPICHANGED => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut RendererState;
            if !ptr.is_null() {
                let new_dpi = ((wparam.0 & 0xFFFF) as u32).max(96) as f32;
                unsafe {
                    (*ptr).current_dpi = new_dpi;
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let ptr = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *mut RendererState;
            if !ptr.is_null() {
                let st = unsafe { &mut *ptr };
                let scale = st.current_dpi.max(96.0) / 96.0;
                let x_dip = ((lparam.0 & 0xFFFF) as i16 as f32) / scale;
                let y_dip = (((lparam.0 >> 16) & 0xFFFF) as i16 as f32) / scale;
                if st.prev_rect.is_some_and(|r| hit_rect(r, x_dip, y_dip)) {
                    st.pending_actions.push(PopupAction::PagePrev);
                } else if st.next_rect.is_some_and(|r| hit_rect(r, x_dip, y_dip)) {
                    st.pending_actions.push(PopupAction::PageNext);
                } else if let Some((idx, _)) = st
                    .item_rects
                    .iter()
                    .enumerate()
                    .find(|(_, r)| hit_rect(**r, x_dip, y_dip))
                {
                    st.pending_actions.push(PopupAction::SelectCandidate(idx));
                }
            }
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let _ = BeginPaint(hwnd, &mut ps);
                let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *mut RendererState;
                if !ptr.is_null() {
                    (*ptr).paint(hwnd);
                }
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

fn monitor_max_content_dip(caret: CaretRect, scale: f32) -> f32 {
    let pt = POINT {
        x: caret.x,
        y: caret.y,
    };
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    if unsafe { GetMonitorInfoW(hmon, &mut info).as_bool() } {
        let work_w = (info.rcWork.right - info.rcWork.left).max(600) as f32;
        return ((work_w / scale.max(1.0)) * 0.88).clamp(480.0, 1600.0);
    }
    1200.0
}

fn dpi_for_caret(caret: CaretRect, fallback_hwnd: HWND) -> f32 {
    let pt = POINT {
        x: caret.x,
        y: caret.y,
    };
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut dpi_x = 96u32;
    let mut dpi_y = 96u32;
    if unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) }.is_ok()
        && dpi_x >= 96
    {
        return dpi_x as f32;
    }
    unsafe { GetDpiForWindow(fallback_hwnd) }.max(96) as f32
}

/// Position candidate box below caret, flipping above caret or shifting left if it would clip the monitor work area.
fn place_near_caret(caret: CaretRect, w_px: i32, h_px: i32, gap_px: i32) -> (i32, i32) {
    let pt = POINT {
        x: caret.x,
        y: caret.y,
    };
    let hmon = unsafe { MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST) };
    let mut info = MONITORINFO {
        cbSize: std::mem::size_of::<MONITORINFO>() as u32,
        ..Default::default()
    };
    let work: RECT = if unsafe { GetMonitorInfoW(hmon, &mut info).as_bool() } {
        info.rcWork
    } else {
        RECT {
            left: 0,
            top: 0,
            right: 1920,
            bottom: 1080,
        }
    };

    let mut x = caret.x;
    let mut y = caret.y + caret.height.max(16) + gap_px;

    if x + w_px > work.right {
        x = (work.right - w_px).max(work.left);
    }
    if x < work.left {
        x = work.left;
    }
    if y + h_px > work.bottom {
        let above = caret.y - h_px - gap_px;
        y = if above >= work.top {
            above
        } else {
            (work.bottom - h_px).max(work.top)
        };
    }
    (x, y)
}

fn create_text_formats(
    dw: &IDWriteFactory,
    theme: &Theme,
) -> windows::core::Result<(
    IDWriteTextFormat,
    IDWriteTextFormat,
    IDWriteTextFormat,
    IDWriteTextFormat,
)> {
    let font_wide = to_wide(&theme.font_family);
    let font_pcwstr = PCWSTR(font_wide.as_ptr());
    let locale = w!("zh-CN");

    unsafe {
        let cand = dw.CreateTextFormat(
            font_pcwstr,
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            theme.font_size,
            locale,
        )?;
        let preedit = dw.CreateTextFormat(
            font_pcwstr,
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            theme.preedit_font_size,
            locale,
        )?;
        let comment = dw.CreateTextFormat(
            font_pcwstr,
            None,
            DWRITE_FONT_WEIGHT_NORMAL,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            (theme.font_size * 0.72).max(10.0),
            locale,
        )?;
        let badge = dw.CreateTextFormat(
            font_pcwstr,
            None,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_FONT_STYLE_NORMAL,
            DWRITE_FONT_STRETCH_NORMAL,
            11.5,
            locale,
        )?;
        Ok((cand, preedit, comment, badge))
    }
}

fn make_text_layout(
    dw: &IDWriteFactory,
    fmt: &IDWriteTextFormat,
    text: &str,
    max_w: f32,
    max_h: f32,
) -> windows::core::Result<IDWriteTextLayout> {
    let wide = to_wide_no_nul(text);
    unsafe { dw.CreateTextLayout(&wide, fmt, max_w.max(1.0), max_h.max(1.0)) }
}

fn measure_text(dw: &IDWriteFactory, fmt: &IDWriteTextFormat, text: &str) -> (f32, f32) {
    if text.is_empty() {
        return (0.0, 0.0);
    }
    let Ok(layout) = make_text_layout(dw, fmt, text, 2000.0, 200.0) else {
        return (text.len() as f32 * 8.0, 18.0);
    };
    let mut metrics = DWRITE_TEXT_METRICS::default();
    if unsafe { layout.GetMetrics(&mut metrics) }.is_ok() {
        (metrics.widthIncludingTrailingWhitespace.ceil(), metrics.height.ceil())
    } else {
        (text.len() as f32 * 8.0, 18.0)
    }
}

fn make_brush(
    rt: &ID2D1HwndRenderTarget,
    color: ColorRgba,
) -> windows::core::Result<ID2D1SolidColorBrush> {
    let c = to_d2d_color(color);
    unsafe { rt.CreateSolidColorBrush(&c, None) }
}

fn to_d2d_color(c: ColorRgba) -> D2D1_COLOR_F {
    let (r, g, b, a) = c.to_f32_rgba();
    D2D1_COLOR_F { r, g, b, a }
}

fn hit_rect(r: D2D_RECT_F, x: f32, y: f32) -> bool {
    x >= r.left && x <= r.right && y >= r.top && y <= r.bottom
}

fn to_wide(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().chain(Some(0)).collect()
}

fn to_wide_no_nul(s: &str) -> Vec<u16> {
    OsStr::new(s).encode_wide().collect()
}

#[allow(dead_code)]
fn _assert_interface_import<T: Interface>() {}
#[allow(dead_code)]
fn _assert_ptr_import() {
    let _ = ptr::null::<u8>();
}
