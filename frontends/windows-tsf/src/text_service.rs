use std::cell::RefCell;
use std::ffi::OsStr;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::rc::Rc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use azpinyin_proto::{
    CaretRect, DaemonRequest, DaemonResponse, MOD_ALT, MOD_CTRL, MOD_META, MOD_SHIFT,
};
use windows::Win32::Foundation::{LPARAM, MAX_PATH, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::ClientToScreen;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, GetKeyboardState, MapVirtualKeyW, ToUnicode, MAPVK_VK_TO_VSC, VK_CONTROL,
    VK_LCONTROL, VK_LSHIFT, VK_LWIN, VK_MENU, VK_OEM_PERIOD, VK_RCONTROL, VK_RSHIFT, VK_RWIN,
    VK_SHIFT, VK_SPACE,
};
use windows::Win32::UI::TextServices::{
    ITfCompartment, ITfCompartmentEventSink, ITfCompartmentEventSink_Impl, ITfCompartmentMgr,
    ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl, ITfContext,
    ITfContextComposition, ITfDocumentMgr, ITfEditSession, ITfEditSession_Impl,
    ITfInsertAtSelection, ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfSource,
    ITfTextInputProcessorEx, ITfTextInputProcessorEx_Impl, ITfTextInputProcessor_Impl,
    ITfThreadMgr, ITfThreadMgrEventSink, ITfThreadMgrEventSink_Impl,
    GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION, GUID_COMPARTMENT_KEYBOARD_OPENCLOSE,
    INSERT_TEXT_AT_SELECTION_FLAGS, TF_ANCHOR_END, TF_ANCHOR_START, TF_CONVERSIONMODE_NATIVE,
    TF_CONVERSIONMODE_SYMBOL, TF_DEFAULT_SELECTION, TF_ES_ASYNCDONTCARE, TF_ES_READ,
    TF_ES_READWRITE, TF_ES_SYNC, TF_INVALID_COOKIE, TF_MOD_CONTROL, TF_PRESERVEDKEY, TF_SELECTION,
    TF_SELECTIONSTYLE,
};
use windows::Win32::UI::WindowsAndMessaging::{GetCaretPos, GetCursorPos, GetForegroundWindow};
use windows_core::{implement, IUnknownImpl, Interface, Ref, BOOL};

use crate::pipe_client::PipeClient;
use crate::{
    DLL_REF_COUNT, GUID_PRESERVEDKEY_CTRL_PERIOD, GUID_PRESERVEDKEY_CTRL_SPACE,
};

struct ServiceInner {
    thread_mgr: Option<ITfThreadMgr>,
    client_id: u32,
    thread_mgr_cookie: u32,
    openclose_comp: Option<ITfCompartment>,
    openclose_cookie: u32,
    conv_comp: Option<ITfCompartment>,
    conv_cookie: u32,
    last_conv_value: u32,
    suppress_compartment_sync: bool,
    last_lang_toggle: Option<Instant>,
    last_punct_toggle: Option<Instant>,
    last_focus_change: Option<Instant>,
    composition: Rc<RefCell<Option<ITfComposition>>>,
    pipe: PipeClient,
    app_id: String,
    /// Tracks solo Shift press (without eating VK_SHIFT in OnTestKeyDown) so Shift+Click/Shift+A never break.
    shift_tap_armed: Option<u16>,
}

#[implement(
    ITfTextInputProcessorEx,
    ITfThreadMgrEventSink,
    ITfKeyEventSink,
    ITfCompositionSink,
    ITfCompartmentEventSink
)]
pub struct AzPinyinTextService {
    inner: RefCell<ServiceInner>,
}

impl AzPinyinTextService {
    pub fn new() -> Self {
        DLL_REF_COUNT.fetch_add(1, Ordering::Relaxed);
        Self {
            inner: RefCell::new(ServiceInner {
                thread_mgr: None,
                client_id: 0,
                thread_mgr_cookie: TF_INVALID_COOKIE,
                openclose_comp: None,
                openclose_cookie: TF_INVALID_COOKIE,
                conv_comp: None,
                conv_cookie: TF_INVALID_COOKIE,
                last_conv_value: TF_CONVERSIONMODE_NATIVE,
                suppress_compartment_sync: false,
                last_lang_toggle: None,
                last_punct_toggle: None,
                last_focus_change: None,
                composition: Rc::new(RefCell::new(None)),
                pipe: PipeClient::new(),
                app_id: current_process_basename(),
                shift_tap_armed: None,
            }),
        }
    }
}

impl AzPinyinTextService_Impl {
    fn activate_common(
        &self,
        ptim: Ref<'_, ITfThreadMgr>,
        tid: u32,
    ) -> windows_core::Result<()> {
        let Some(tm) = ptim.as_ref() else {
            return Ok(());
        };
        let app_id = {
            let mut inner = self.inner.borrow_mut();
            inner.thread_mgr = Some(tm.clone());
            inner.client_id = tid;
            inner.app_id.clone()
        };

        // Advise ITfThreadMgrEventSink without holding RefCell borrow (guards against reentrant callbacks)
        if let Ok(source) = tm.cast::<ITfSource>() {
            let sink_iface: ITfThreadMgrEventSink = self.to_interface();
            let sink_unk: windows_core::IUnknown = sink_iface.into();
            if let Ok(cookie) = unsafe { source.AdviseSink(&ITfThreadMgrEventSink::IID, &sink_unk) }
            {
                self.inner.borrow_mut().thread_mgr_cookie = cookie;
            }
        }

        // Advise ITfKeyEventSink and register PreservedKeys (Ctrl+Space, Ctrl+.) without holding RefCell borrow
        if let Ok(km) = tm.cast::<ITfKeystrokeMgr>() {
            let key_sink: ITfKeyEventSink = self.to_interface();
            let _ = unsafe { km.AdviseKeyEventSink(tid, &key_sink, true) };

            let pk_space = TF_PRESERVEDKEY {
                uVKey: VK_SPACE.0 as u32,
                uModifiers: TF_MOD_CONTROL,
            };
            let desc_space: Vec<u16> = OsStr::new("Toggle Chinese/English").encode_wide().collect();
            let _ = unsafe {
                km.PreserveKey(tid, &GUID_PRESERVEDKEY_CTRL_SPACE, &pk_space, &desc_space)
            };

            let pk_period = TF_PRESERVEDKEY {
                uVKey: VK_OEM_PERIOD.0 as u32,
                uModifiers: TF_MOD_CONTROL,
            };
            let desc_period: Vec<u16> = OsStr::new("Toggle Punctuation").encode_wide().collect();
            let _ = unsafe {
                km.PreserveKey(tid, &GUID_PRESERVEDKEY_CTRL_PERIOD, &pk_period, &desc_period)
            };
        }

        // Initialize and advise GUID_COMPARTMENT_KEYBOARD_OPENCLOSE & INPUTMODE_CONVERSION
        // so Windows 10/11 system-intercepted Ctrl+Space (Hot Key 00000010), Ctrl+. (00000012),
        // and taskbar CN/EN clicks are always captured cleanly without breaking PerWindow memory.
        if let Ok(cm) = tm.cast::<ITfCompartmentMgr>() {
            let comp_sink: ITfCompartmentEventSink = self.to_interface();
            let comp_unk: windows_core::IUnknown = comp_sink.into();

            if let Ok(comp) = unsafe { cm.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_OPENCLOSE) } {
                let cookie = comp
                    .cast::<ITfSource>()
                    .ok()
                    .and_then(|s| unsafe { s.AdviseSink(&ITfCompartmentEventSink::IID, &comp_unk) }.ok())
                    .unwrap_or(TF_INVALID_COOKIE);
                {
                    let mut inner = self.inner.borrow_mut();
                    inner.openclose_comp = Some(comp.clone());
                    inner.openclose_cookie = cookie;
                    inner.suppress_compartment_sync = true;
                }
                let open_val = VARIANT::from(1i32);
                let _ = unsafe { comp.SetValue(tid, &open_val) };
                self.inner.borrow_mut().suppress_compartment_sync = false;
            }

            if let Ok(conv) =
                unsafe { cm.GetCompartment(&GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION) }
            {
                let cookie = conv
                    .cast::<ITfSource>()
                    .ok()
                    .and_then(|s| unsafe { s.AdviseSink(&ITfCompartmentEventSink::IID, &comp_unk) }.ok())
                    .unwrap_or(TF_INVALID_COOKIE);
                {
                    let mut inner = self.inner.borrow_mut();
                    inner.conv_comp = Some(conv.clone());
                    inner.conv_cookie = cookie;
                    inner.last_conv_value = TF_CONVERSIONMODE_NATIVE;
                    inner.suppress_compartment_sync = true;
                }
                let init_conv = VARIANT::from(TF_CONVERSIONMODE_NATIVE as i32);
                let _ = unsafe { conv.SetValue(tid, &init_conv) };
                self.inner.borrow_mut().suppress_compartment_sync = false;
            }
        }

        // Notify initial window focus immediately
        let hwnd = unsafe { GetForegroundWindow() }.0 as u64;
        {
            let mut inner = self.inner.borrow_mut();
            inner.last_focus_change = Some(Instant::now());
            let _ = inner
                .pipe
                .send(&DaemonRequest::FocusChange { app_id, window_id: hwnd });
        }

        Ok(())
    }
}

impl Drop for AzPinyinTextService {
    fn drop(&mut self) {
        DLL_REF_COUNT.fetch_sub(1, Ordering::Relaxed);
    }
}

impl ITfTextInputProcessor_Impl for AzPinyinTextService_Impl {
    fn Activate(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32) -> windows_core::Result<()> {
        self.activate_common(ptim, tid)
    }

    fn Deactivate(&self) -> windows_core::Result<()> {
        let (tm_opt, client_id, cookie, oc_comp, oc_cookie, cv_comp, cv_cookie) = {
            let mut inner = self.inner.borrow_mut();
            let tm = inner.thread_mgr.take();
            let cid = inner.client_id;
            let ck = inner.thread_mgr_cookie;
            let occ = inner.openclose_comp.take();
            let ock = inner.openclose_cookie;
            let cvc = inner.conv_comp.take();
            let cvk = inner.conv_cookie;
            inner.thread_mgr_cookie = TF_INVALID_COOKIE;
            inner.openclose_cookie = TF_INVALID_COOKIE;
            inner.conv_cookie = TF_INVALID_COOKIE;
            *inner.composition.borrow_mut() = None;
            (tm, cid, ck, occ, ock, cvc, cvk)
        };
        if let Some(comp) = oc_comp {
            if oc_cookie != TF_INVALID_COOKIE {
                if let Ok(source) = comp.cast::<ITfSource>() {
                    let _ = unsafe { source.UnadviseSink(oc_cookie) };
                }
            }
        }
        if let Some(comp) = cv_comp {
            if cv_cookie != TF_INVALID_COOKIE {
                if let Ok(source) = comp.cast::<ITfSource>() {
                    let _ = unsafe { source.UnadviseSink(cv_cookie) };
                }
            }
        }
        if let Some(tm) = tm_opt {
            if let Ok(km) = tm.cast::<ITfKeystrokeMgr>() {
                let pk_space = TF_PRESERVEDKEY {
                    uVKey: VK_SPACE.0 as u32,
                    uModifiers: TF_MOD_CONTROL,
                };
                let _ = unsafe { km.UnpreserveKey(&GUID_PRESERVEDKEY_CTRL_SPACE, &pk_space) };
                let pk_period = TF_PRESERVEDKEY {
                    uVKey: VK_OEM_PERIOD.0 as u32,
                    uModifiers: TF_MOD_CONTROL,
                };
                let _ = unsafe { km.UnpreserveKey(&GUID_PRESERVEDKEY_CTRL_PERIOD, &pk_period) };
                let _ = unsafe { km.UnadviseKeyEventSink(client_id) };
            }
            if cookie != TF_INVALID_COOKIE {
                if let Ok(source) = tm.cast::<ITfSource>() {
                    let _ = unsafe { source.UnadviseSink(cookie) };
                }
            }
        }
        let mut inner = self.inner.borrow_mut();
        let _ = inner.pipe.send(&DaemonRequest::Blur);
        inner.pipe.disconnect();
        Ok(())
    }
}

impl ITfTextInputProcessorEx_Impl for AzPinyinTextService_Impl {
    fn ActivateEx(
        &self,
        ptim: Ref<'_, ITfThreadMgr>,
        tid: u32,
        _dwflags: u32,
    ) -> windows_core::Result<()> {
        self.activate_common(ptim, tid)
    }
}

impl ITfThreadMgrEventSink_Impl for AzPinyinTextService_Impl {
    fn OnInitDocumentMgr(&self, _pdim: Ref<'_, ITfDocumentMgr>) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnUninitDocumentMgr(&self, _pdim: Ref<'_, ITfDocumentMgr>) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnSetFocus(
        &self,
        pdimfocus: Ref<'_, ITfDocumentMgr>,
        _pdimprevfocus: Ref<'_, ITfDocumentMgr>,
    ) -> windows_core::Result<()> {
        let mut inner = self.inner.borrow_mut();
        inner.shift_tap_armed = None;
        if pdimfocus.is_none() {
            let _ = inner.pipe.send(&DaemonRequest::Blur);
            return Ok(());
        }
        let hwnd = unsafe { GetForegroundWindow() }.0 as u64;
        let app_id = inner.app_id.clone();
        inner.last_focus_change = Some(Instant::now());
        let _ = inner
            .pipe
            .send(&DaemonRequest::FocusChange { app_id, window_id: hwnd });
        Ok(())
    }

    fn OnPushContext(&self, _pic: Ref<'_, ITfContext>) -> windows_core::Result<()> {
        Ok(())
    }

    fn OnPopContext(&self, _pic: Ref<'_, ITfContext>) -> windows_core::Result<()> {
        Ok(())
    }
}

impl ITfKeyEventSink_Impl for AzPinyinTextService_Impl {
    fn OnSetFocus(&self, fforeground: BOOL) -> windows_core::Result<()> {
        if !fforeground.as_bool() {
            let mut inner = self.inner.borrow_mut();
            inner.shift_tap_armed = None;
            let _ = inner.pipe.send(&DaemonRequest::Blur);
        }
        Ok(())
    }

    fn OnTestKeyDown(
        &self,
        _pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows_core::Result<BOOL> {
        let vkey = wparam.0 as u16;
        let mods = current_modifiers();
        let mut inner = self.inner.borrow_mut();

        // Never eat Shift/Ctrl down (keeps Shift+Click, Ctrl+C, Ctrl+. native); just arm solo-tap tracker
        if is_tap_modifier_vk(vkey) {
            let exact_vk = resolve_tap_modifier_side(vkey, lparam);
            let other_mods = if is_shift_vk(vkey) {
                mods & (MOD_CTRL | MOD_ALT | MOD_META)
            } else {
                mods & (MOD_SHIFT | MOD_ALT | MOD_META)
            };
            if other_mods == 0 {
                if inner.shift_tap_armed.is_none() {
                    inner.shift_tap_armed = Some(exact_vk);
                }
            } else {
                inner.shift_tap_armed = None;
            }
            return Ok(false.into());
        }

        // Any other key cancels pending Shift tap
        inner.shift_tap_armed = None;

        let ch = translate_vk_char(vkey, lparam);
        let eat = match inner.pipe.send(&DaemonRequest::TestKey {
            vkey,
            ch,
            mods,
            pressed: true,
        }) {
            Some(DaemonResponse::TestResult { eat }) => eat,
            _ => false,
        };
        Ok(eat.into())
    }

    fn OnTestKeyUp(
        &self,
        _pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows_core::Result<BOOL> {
        let vkey = wparam.0 as u16;
        let inner = self.inner.borrow();
        if is_tap_modifier_vk(vkey) && inner.shift_tap_armed.is_some() {
            let _ = resolve_tap_modifier_side(vkey, lparam);
            return Ok(true.into());
        }
        Ok(false.into())
    }

    fn OnKeyDown(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows_core::Result<BOOL> {
        let Some(context) = pic.as_ref() else {
            return Ok(false.into());
        };
        let vkey = wparam.0 as u16;
        let mods = current_modifiers();
        let ch = translate_vk_char(vkey, lparam);
        let client_id = self.inner.borrow().client_id;
        let need_ctx = self.inner.borrow().composition.borrow().is_none()
            && ((0x41..=0x5A).contains(&vkey) || vkey == 0x08);
        let (caret, prev_ctx) = query_caret_and_context(context, client_id, need_ctx);

        let resp = {
            let mut inner = self.inner.borrow_mut();
            if let Some(ctx_str) = prev_ctx {
                let _ = inner.pipe.send(&DaemonRequest::SetContext(ctx_str));
            }
            if vkey == VK_SPACE.0 && (mods & MOD_CTRL) != 0 {
                inner.last_lang_toggle = Some(Instant::now());
            } else if vkey == VK_OEM_PERIOD.0 && (mods & MOD_CTRL) != 0 {
                inner.last_punct_toggle = Some(Instant::now());
            }
            inner.pipe.send(&DaemonRequest::KeyEvent {
                vkey,
                ch,
                mods,
                pressed: true,
                caret,
            })
        };

        let Some(DaemonResponse::KeyResult {
            handled,
            preedit,
            commit_text,
        }) = resp
        else {
            return Ok(false.into());
        };

        if handled
            && (!preedit.is_empty()
                || commit_text.is_some()
                || self.inner.borrow().composition.borrow().is_some())
        {
            let comp_sink: ITfCompositionSink = self.to_interface();
            apply_text_update(self, context, client_id, comp_sink, preedit, commit_text);
        }
        Ok(handled.into())
    }

    fn OnKeyUp(
        &self,
        pic: Ref<'_, ITfContext>,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> windows_core::Result<BOOL> {
        let vkey = wparam.0 as u16;
        let armed = {
            let mut inner = self.inner.borrow_mut();
            if is_tap_modifier_vk(vkey) {
                inner.shift_tap_armed.take()
            } else {
                None
            }
        };
        let Some(shift_vk) = armed else {
            return Ok(false.into());
        };
        let _ = lparam;

        let client_id = self.inner.borrow().client_id;
        let caret = pic
            .as_ref()
            .map(|ctx| query_caret_rect(ctx, client_id))
            .unwrap_or_default();

        let resp = {
            let mut inner = self.inner.borrow_mut();
            inner.pipe.send(&DaemonRequest::KeyEvent {
                vkey: shift_vk,
                ch: None,
                mods: 0,
                pressed: false,
                caret,
            })
        };

        if let Some(DaemonResponse::KeyResult {
            handled: true,
            preedit,
            commit_text,
        }) = resp
        {
            if let Some(context) = pic.as_ref() {
                let comp_sink: ITfCompositionSink = self.to_interface();
                apply_text_update(self, context, client_id, comp_sink, preedit, commit_text);
            }
            return Ok(true.into());
        }
        Ok(false.into())
    }

    fn OnPreservedKey(
        &self,
        pic: Ref<'_, ITfContext>,
        rguid: *const windows_core::GUID,
    ) -> windows_core::Result<BOOL> {
        if rguid.is_null() {
            return Ok(false.into());
        }
        let guid = unsafe { *rguid };
        let (vkey, ch) = if guid == GUID_PRESERVEDKEY_CTRL_SPACE {
            (VK_SPACE.0, Some(' '))
        } else if guid == GUID_PRESERVEDKEY_CTRL_PERIOD {
            (VK_OEM_PERIOD.0, Some('.'))
        } else {
            return Ok(false.into());
        };

        let client_id = self.inner.borrow().client_id;
        let caret = pic
            .as_ref()
            .map(|ctx| query_caret_rect(ctx, client_id))
            .unwrap_or_default();

        let resp = {
            let mut inner = self.inner.borrow_mut();
            inner.shift_tap_armed = None;
            if guid == GUID_PRESERVEDKEY_CTRL_SPACE {
                inner.last_lang_toggle = Some(Instant::now());
            } else if guid == GUID_PRESERVEDKEY_CTRL_PERIOD {
                inner.last_punct_toggle = Some(Instant::now());
            }
            inner.pipe.send(&DaemonRequest::KeyEvent {
                vkey,
                ch,
                mods: MOD_CTRL,
                pressed: true,
                caret,
            })
        };

        if let Some(DaemonResponse::KeyResult {
            handled,
            preedit,
            commit_text,
        }) = resp
        {
            if handled
                && (!preedit.is_empty()
                    || commit_text.is_some()
                    || self.inner.borrow().composition.borrow().is_some())
            {
                if let Some(context) = pic.as_ref() {
                    let comp_sink: ITfCompositionSink = self.to_interface();
                    apply_text_update(self, context, client_id, comp_sink, preedit, commit_text);
                }
            }
            return Ok(handled.into());
        }
        Ok(false.into())
    }
}

impl ITfCompositionSink_Impl for AzPinyinTextService_Impl {
    fn OnCompositionTerminated(
        &self,
        _ecwrite: u32,
        _pcomposition: Ref<'_, ITfComposition>,
    ) -> windows_core::Result<()> {
        let mut inner = self.inner.borrow_mut();
        *inner.composition.borrow_mut() = None;
        let _ = inner.pipe.send(&DaemonRequest::Blur);
        Ok(())
    }
}

impl ITfCompartmentEventSink_Impl for AzPinyinTextService_Impl {
    fn OnChange(&self, rguid: *const windows_core::GUID) -> windows_core::Result<()> {
        if rguid.is_null() {
            return Ok(());
        }
        let guid = unsafe { *rguid };
        let is_openclose = guid == GUID_COMPARTMENT_KEYBOARD_OPENCLOSE;
        let is_conv = guid == GUID_COMPARTMENT_KEYBOARD_INPUTMODE_CONVERSION;
        if !is_openclose && !is_conv {
            return Ok(());
        }

        // Determine whether this compartment change corresponds to CN/EN toggle or punctuation toggle
        let mut trigger: Option<(u16, Option<char>)> = None;
        let (tm_opt, client_id) = {
            let mut inner = self.inner.borrow_mut();
            if inner.suppress_compartment_sync {
                return Ok(());
            }
            let now = Instant::now();
            // Ignore OS-induced compartment flips right after window focus switch (preserves PerWindow memory)
            if inner
                .last_focus_change
                .is_some_and(|t| now.duration_since(t) < Duration::from_millis(180))
            {
                return Ok(());
            }

            if is_openclose {
                if inner
                    .last_lang_toggle
                    .is_some_and(|t| now.duration_since(t) < Duration::from_millis(180))
                {
                    return Ok(());
                }
                inner.last_lang_toggle = Some(now);
                trigger = Some((VK_SPACE.0, Some(' ')));
            } else if is_conv {
                let new_val = inner
                    .conv_comp
                    .as_ref()
                    .and_then(|c| unsafe { c.GetValue() }.ok())
                    .and_then(|v| i32::try_from(&v).ok())
                    .map(|n| n as u32);
                if let Some(nv) = new_val {
                    let prev = inner.last_conv_value;
                    inner.last_conv_value = nv;
                    if (nv & TF_CONVERSIONMODE_NATIVE) != (prev & TF_CONVERSIONMODE_NATIVE) {
                        if !inner
                            .last_lang_toggle
                            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(180))
                        {
                            inner.last_lang_toggle = Some(now);
                            trigger = Some((VK_SPACE.0, Some(' ')));
                        }
                    } else if (nv & TF_CONVERSIONMODE_SYMBOL) != (prev & TF_CONVERSIONMODE_SYMBOL)
                    {
                        if !inner
                            .last_punct_toggle
                            .is_some_and(|t| now.duration_since(t) < Duration::from_millis(180))
                        {
                            inner.last_punct_toggle = Some(now);
                            trigger = Some((VK_OEM_PERIOD.0, Some('.')));
                        }
                    }
                }
            }

            if trigger.is_none() {
                return Ok(());
            }
            inner.shift_tap_armed = None;
            (inner.thread_mgr.clone(), inner.client_id)
        };

        let Some((vkey, ch)) = trigger else {
            return Ok(());
        };

        // Locate focused context (if any) for caret rect & optional raw commit
        let ctx_opt = tm_opt.and_then(|tm| {
            unsafe { tm.GetFocus() }
                .ok()
                .and_then(|dm| unsafe { dm.GetTop() }.ok())
        });
        let caret = ctx_opt
            .as_ref()
            .map(|ctx| query_caret_rect(ctx, client_id))
            .unwrap_or_else(fallback_caret_rect);

        let resp = self.inner.borrow_mut().pipe.send(&DaemonRequest::KeyEvent {
            vkey,
            ch,
            mods: MOD_CTRL,
            pressed: true,
            caret,
        });

        if let Some(DaemonResponse::KeyResult {
            handled: true,
            preedit,
            commit_text,
        }) = resp
        {
            if !preedit.is_empty()
                || commit_text.is_some()
                || self.inner.borrow().composition.borrow().is_some()
            {
                if let Some(context) = ctx_opt.as_ref() {
                    let comp_sink: ITfCompositionSink = self.to_interface();
                    apply_text_update(self, context, client_id, comp_sink, preedit, commit_text);
                }
            }
        }
        Ok(())
    }
}

// --- Edit Sessions for Caret Query and Inline Preedit / Commit ---

#[implement(ITfEditSession)]
struct GetCaretEditSession {
    context: ITfContext,
    want_prev_text: bool,
    result: Rc<RefCell<Option<CaretRect>>>,
    prev_text: Rc<RefCell<Option<String>>>,
}

impl ITfEditSession_Impl for GetCaretEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> windows_core::Result<()> {
        let mut sel = [TF_SELECTION::default()];
        let mut fetched = 0u32;
        if unsafe {
            self.context
                .GetSelection(ec, TF_DEFAULT_SELECTION, &mut sel, &mut fetched)
        }
        .is_ok()
            && fetched > 0
        {
            if let Some(range) = sel[0].range.as_ref() {
                if let Ok(view) = unsafe { self.context.GetActiveView() } {
                    let mut rc = RECT::default();
                    let mut clipped = BOOL::default();
                    if unsafe { view.GetTextExt(ec, range, &mut rc, &mut clipped) }.is_ok()
                        && (rc.right > rc.left || rc.bottom > rc.top)
                    {
                        *self.result.borrow_mut() = Some(CaretRect {
                            x: rc.left,
                            y: rc.top,
                            width: (rc.right - rc.left).max(1),
                            height: (rc.bottom - rc.top).max(18),
                        });
                    }
                }
                if self.want_prev_text {
                    if let Ok(cloned) = unsafe { range.Clone() } {
                        if unsafe { cloned.Collapse(ec, TF_ANCHOR_START) }.is_ok() {
                            let mut shifted = 0i32;
                            if unsafe { cloned.ShiftStart(ec, -12, &mut shifted, std::ptr::null()) }
                                .is_ok()
                                && shifted < 0
                            {
                                let mut buf = [0u16; 16];
                                let mut chars_read = 0u32;
                                if unsafe { cloned.GetText(ec, 0, &mut buf, &mut chars_read) }
                                    .is_ok()
                                    && chars_read > 0
                                {
                                    let raw =
                                        String::from_utf16_lossy(&buf[..chars_read as usize]);
                                    let cleaned = extract_context_tail(&raw);
                                    if !cleaned.is_empty() {
                                        *self.prev_text.borrow_mut() = Some(cleaned);
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        Ok(())
    }
}

/// Keep only the trailing contiguous CJK/alphanumeric phrase after any newline or sentence punctuation.
fn extract_context_tail(raw: &str) -> String {
    let tail = raw
        .rsplit(|c: char| {
            matches!(
                c,
                '\r' | '\n' | '\t' | '。' | '！' | '？' | '，' | '；' | '：' | '.' | '!' | '?' | ',' | ';' | ':'
            )
        })
        .next()
        .unwrap_or("")
        .trim();
    let chars: Vec<char> = tail.chars().collect();
    let start = chars.len().saturating_sub(10);
    chars[start..].iter().collect()
}

fn query_caret_rect(context: &ITfContext, client_id: u32) -> CaretRect {
    query_caret_and_context(context, client_id, false).0
}

fn query_caret_and_context(
    context: &ITfContext,
    client_id: u32,
    want_prev_text: bool,
) -> (CaretRect, Option<String>) {
    let shared = Rc::new(RefCell::new(None));
    let shared_ctx = Rc::new(RefCell::new(None));
    let session = GetCaretEditSession {
        context: context.clone(),
        want_prev_text,
        result: Rc::clone(&shared),
        prev_text: Rc::clone(&shared_ctx),
    };
    let session_obj: ITfEditSession = session.into();
    let _ = unsafe { context.RequestEditSession(client_id, &session_obj, TF_ES_SYNC | TF_ES_READ) };
    let prev_ctx = shared_ctx.borrow_mut().take();
    if let Some(rc) = *shared.borrow() {
        return (rc, prev_ctx);
    }

    (fallback_caret_rect(), prev_ctx)
}

fn fallback_caret_rect() -> CaretRect {
    // Fallback to Win32 caret or mouse cursor position if app doesn't report TSF text extents
    let mut pt = POINT::default();
    let hwnd = unsafe { GetForegroundWindow() };
    if unsafe { GetCaretPos(&mut pt) }.is_ok() && (pt.x != 0 || pt.y != 0) {
        let _ = unsafe { ClientToScreen(hwnd, &mut pt) };
        return CaretRect {
            x: pt.x,
            y: pt.y,
            width: 2,
            height: 22,
        };
    }
    if unsafe { GetCursorPos(&mut pt) }.is_ok() {
        return CaretRect {
            x: pt.x,
            y: pt.y,
            width: 2,
            height: 22,
        };
    }
    CaretRect::default()
}

#[implement(ITfEditSession)]
struct TextUpdateEditSession {
    context: ITfContext,
    comp_sink: ITfCompositionSink,
    existing_comp: Rc<RefCell<Option<ITfComposition>>>,
    preedit: String,
    commit_text: Option<String>,
}

impl ITfEditSession_Impl for TextUpdateEditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> windows_core::Result<()> {
        let mut comp_opt = self.existing_comp.borrow_mut();

        if let Some(commit) = &self.commit_text {
            let wide: Vec<u16> = OsStr::new(commit).encode_wide().collect();
            if let Some(comp) = comp_opt.take() {
                if let Ok(range) = unsafe { comp.GetRange() } {
                    let _ = unsafe { range.SetText(ec, 0, &wide) };
                    let _ = unsafe { range.Collapse(ec, TF_ANCHOR_END) };
                    let mut sels = [TF_SELECTION {
                        range: std::mem::ManuallyDrop::new(Some(range)),
                        style: TF_SELECTIONSTYLE::default(),
                    }];
                    let _ = unsafe { self.context.SetSelection(ec, &sels) };
                    unsafe {
                        std::mem::ManuallyDrop::drop(&mut sels[0].range);
                    }
                }
                let _ = unsafe { comp.EndComposition(ec) };
            } else if let Ok(inserter) = self.context.cast::<ITfInsertAtSelection>() {
                let _ = unsafe {
                    inserter.InsertTextAtSelection(ec, INSERT_TEXT_AT_SELECTION_FLAGS(0), &wide)
                };
            }
        }

        if !self.preedit.is_empty() {
            let wide: Vec<u16> = OsStr::new(&self.preedit).encode_wide().collect();
            if comp_opt.is_none() {
                if let (Ok(inserter), Ok(ctx_comp)) = (
                    self.context.cast::<ITfInsertAtSelection>(),
                    self.context.cast::<ITfContextComposition>(),
                ) {
                    if let Ok(range) = unsafe {
                        inserter.InsertTextAtSelection(
                            ec,
                            INSERT_TEXT_AT_SELECTION_FLAGS(0),
                            &wide,
                        )
                    } {
                        if let Ok(new_comp) =
                            unsafe { ctx_comp.StartComposition(ec, &range, &self.comp_sink) }
                        {
                            *comp_opt = Some(new_comp);
                        }
                    }
                }
            } else if let Some(comp) = comp_opt.as_ref() {
                if let Ok(range) = unsafe { comp.GetRange() } {
                    let _ = unsafe { range.SetText(ec, 0, &wide) };
                    let _ = unsafe { range.Collapse(ec, TF_ANCHOR_END) };
                    let mut sels = [TF_SELECTION {
                        range: std::mem::ManuallyDrop::new(Some(range)),
                        style: TF_SELECTIONSTYLE::default(),
                    }];
                    let _ = unsafe { self.context.SetSelection(ec, &sels) };
                    unsafe {
                        std::mem::ManuallyDrop::drop(&mut sels[0].range);
                    }
                }
            }
        } else if self.commit_text.is_none() {
            // Cleared composition (e.g. Escape / Backspace to empty)
            if let Some(comp) = comp_opt.take() {
                if let Ok(range) = unsafe { comp.GetRange() } {
                    let _ = unsafe { range.SetText(ec, 0, &[]) };
                }
                let _ = unsafe { comp.EndComposition(ec) };
            }
        }

        Ok(())
    }
}

fn apply_text_update(
    service: &AzPinyinTextService_Impl,
    context: &ITfContext,
    client_id: u32,
    comp_sink: ITfCompositionSink,
    preedit: String,
    commit_text: Option<String>,
) {
    let shared_comp = Rc::clone(&service.inner.borrow().composition);
    let session = TextUpdateEditSession {
        context: context.clone(),
        comp_sink,
        existing_comp: shared_comp,
        preedit,
        commit_text,
    };
    let session_obj: ITfEditSession = session.into();
    // TF_ES_ASYNCDONTCARE works synchronously in classic Win32 apps AND asynchronously in XAML / Windows Terminal / UWP!
    let _ = unsafe {
        context.RequestEditSession(client_id, &session_obj, TF_ES_ASYNCDONTCARE | TF_ES_READWRITE)
    };
}

fn is_shift_vk(vk: u16) -> bool {
    vk == VK_SHIFT.0 || vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0
}

fn is_ctrl_vk(vk: u16) -> bool {
    vk == VK_CONTROL.0 || vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0
}

fn is_tap_modifier_vk(vk: u16) -> bool {
    is_shift_vk(vk) || is_ctrl_vk(vk)
}

fn resolve_tap_modifier_side(vk: u16, lparam: LPARAM) -> u16 {
    if vk == VK_LSHIFT.0 || vk == VK_RSHIFT.0 || vk == VK_LCONTROL.0 || vk == VK_RCONTROL.0 {
        return vk;
    }
    if is_ctrl_vk(vk) {
        let extended = ((lparam.0 >> 24) & 1) != 0;
        return if extended { VK_RCONTROL.0 } else { VK_LCONTROL.0 };
    }
    let scancode = ((lparam.0 >> 16) & 0xFF) as u32;
    let rshift_sc = unsafe { MapVirtualKeyW(VK_RSHIFT.0 as u32, MAPVK_VK_TO_VSC) };
    if scancode == rshift_sc && rshift_sc != 0 {
        VK_RSHIFT.0
    } else {
        VK_LSHIFT.0
    }
}

fn current_modifiers() -> u8 {
    let mut mods = 0u8;
    unsafe {
        if (GetKeyState(VK_CONTROL.0 as i32) as u16 & 0x8000) != 0 {
            mods |= MOD_CTRL;
        }
        if (GetKeyState(VK_SHIFT.0 as i32) as u16 & 0x8000) != 0 {
            mods |= MOD_SHIFT;
        }
        if (GetKeyState(VK_MENU.0 as i32) as u16 & 0x8000) != 0 {
            mods |= MOD_ALT;
        }
        if ((GetKeyState(VK_LWIN.0 as i32) as u16 | GetKeyState(VK_RWIN.0 as i32) as u16) & 0x8000)
            != 0
        {
            mods |= MOD_META;
        }
    }
    mods
}

fn translate_vk_char(vk: u16, lparam: LPARAM) -> Option<char> {
    let mut kb = [0u8; 256];
    if unsafe { GetKeyboardState(&mut kb) }.is_err() {
        return None;
    }
    let scancode = ((lparam.0 >> 16) & 0xFF) as u32;
    let mut out = [0u16; 4];
    let n = unsafe { ToUnicode(vk as u32, scancode, Some(&kb), &mut out, 0) };
    if n == 1 {
        char::from_u32(out[0] as u32)
    } else {
        None
    }
}

fn current_process_basename() -> String {
    let mut buf = vec![0u16; MAX_PATH as usize * 2];
    let len = unsafe { GetModuleFileNameW(None, &mut buf) } as usize;
    let full = String::from_utf16_lossy(&buf[..len]);
    Path::new(&full)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("unknown.exe")
        .to_ascii_lowercase()
}
