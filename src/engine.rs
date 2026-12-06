use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::sync::{mpsc, Arc, RwLock};

use base64::Engine as _;
use tao::platform::windows::WindowExtWindows;
use tao::window::Window;
use url::Url;
use webview2_com::Microsoft::Web::WebView2::Win32::{
    CreateCoreWebView2EnvironmentWithOptions, ICoreWebView2, ICoreWebView2Controller,
    ICoreWebView2Environment, ICoreWebView2EnvironmentOptions, ICoreWebView2Profile7,
    ICoreWebView2_13, ICoreWebView2_15, ICoreWebView2_8,
    COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG, COREWEBVIEW2_KEY_EVENT_KIND,
    COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN, COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN,
    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO, COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
    COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT, COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT,
    COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY, COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
};
use webview2_com::{
    take_pwstr, AcceleratorKeyPressedEventHandler, BrowserExtensionEnableCompletedHandler,
    BrowserExtensionRemoveCompletedHandler, CapturePreviewCompletedHandler,
    ContainsFullScreenElementChangedEventHandler, CoreWebView2EnvironmentOptions,
    CreateCoreWebView2EnvironmentCompletedHandler, FaviconChangedEventHandler,
    HistoryChangedEventHandler, IsDocumentPlayingAudioChangedEventHandler,
    ProfileAddBrowserExtensionCompletedHandler, ProfileGetBrowserExtensionsCompletedHandler,
    WebResourceRequestedEventHandler,
};
use windows::Win32::Foundation::{CloseHandle, COLORREF, E_POINTER, E_UNEXPECTED, HGLOBAL, HWND};
use windows::Win32::Graphics::Dwm::{
    DwmExtendFrameIntoClientArea, DwmSetWindowAttribute, DWMSBT_MAINWINDOW, DWMSBT_NONE,
    DWMWCP_ROUND, DWMWA_SYSTEMBACKDROP_TYPE, DWMWA_USE_IMMERSIVE_DARK_MODE,
    DWMWA_WINDOW_CORNER_PREFERENCE,
};
use windows::Win32::Graphics::Gdi::{CreateSolidBrush, DeleteObject, HGDIOBJ};
use windows::Win32::Networking::WinHttp::{
    WinHttpCloseHandle, WinHttpConnect, WinHttpOpen, WinHttpOpenRequest, WinHttpQueryDataAvailable,
    WinHttpReadData, WinHttpReceiveResponse, WinHttpSendRequest, WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
    WINHTTP_FLAG_SECURE, WINHTTP_OPEN_REQUEST_FLAGS,
};
use windows::Win32::System::Com::StructuredStorage::{CreateStreamOnHGlobal, GetHGlobalFromStream};
use windows::Win32::System::Com::{CoInitializeEx, COINIT_APARTMENTTHREADED};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
use windows::Win32::System::ProcessStatus::{
    EmptyWorkingSet, GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS,
};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetCurrentProcessId, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    PROCESS_SET_QUOTA, PROCESS_VM_READ,
};
use windows::Win32::UI::Controls::MARGINS;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    GetKeyState, VK_ADD, VK_CONTROL, VK_ESCAPE, VK_F11, VK_F12, VK_F5, VK_LEFT, VK_MENU,
    VK_NUMPAD0, VK_OEM_2, VK_OEM_4, VK_OEM_5, VK_OEM_6, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PLUS,
    VK_RIGHT, VK_SHIFT, VK_SUBTRACT, VK_TAB,
};
use windows::Win32::UI::WindowsAndMessaging::{
    SetClassLongPtrW, SetWindowPos, GCLP_HBRBACKGROUND, HWND_TOP, SWP_NOACTIVATE, SWP_NOMOVE,
    SWP_NOSIZE,
};
use windows_core::{Interface, BOOL, HSTRING, PCWSTR, PWSTR};
use wry::{MemoryUsageLevel, WebView, WebViewExtWindows};

use crate::prefs::GpuMode;
use crate::shield::Shield;

#[derive(Debug, Clone)]
pub enum PreviewPurpose {
    OverlayBackdrop(u64),
    TabThumbnail(String),
    SaveCapture { title: String },
    VerifyFile(String),
    RecordFrame { clip: String, idx: u32, t_ms: u64 },
    RecordOverlay { clip: String, idx: u32, slot: u8, px: i32, py: i32 },
}

#[derive(Debug, Clone, serde::Serialize)]
pub struct RssEntry {
    pub title: String,
    pub url: String,
}

#[derive(Debug, Clone)]
pub enum EngineEvent {
    TabTitle { tab_id: String, title: String },
    TabLoad { tab_id: String, started: bool, url: String },
    TabHistory { tab_id: String, url: String, can_back: bool, can_forward: bool },
    TabAudio { tab_id: String, playing: bool },
    TabFavicon { tab_id: String, favicon_url: String },
    TabFullscreen { fullscreen: bool },
    OpenLinkInTab { url: String, space_id: String, background: bool },
    DownloadStarted { id: String, url: String, filename: String, save_path: String },
    DownloadFinished { url: String, path: Option<String>, success: bool },
    PageMessage { raw: String },
    ChromeIpc { raw: String },
    Accelerator { vk: u16, ctrl: bool, shift: bool, alt: bool },
    PreviewReady { purpose: PreviewPurpose, png_bytes: Vec<u8> },
    SuggestionsReady { seq: u64, items: Vec<String> },
    RssFeedReady { folder_id: String, items: Vec<RssEntry> },
    SourcesReady(Vec<crate::store::BrowserImportSource>),
    ExtensionInstallDone {
        ext_id: String,
        name: String,
        version: String,
        description: String,
        dir_path: String,
        store_url: Option<String>,
        error: Option<String>,
    },
    GlobalHotkeyPressed,
    RevealStartup,
    WakeTick,
    AnimTick(u64),
    VerifyStep(u8),
}

#[derive(Debug)]
pub struct FilterContext {
    pub shield: Shield,
    pub sends_gpc: bool,
    pub tab_urls: HashMap<String, String>,
}

/// Creates a shared WebView2 environment configured for Sift's low-resource / GPU-off policy.
pub fn create_shared_environment(
    data_dir: &Path,
    gpu_mode: GpuMode,
    scrollbars_fade: bool,
    waits_for_play: bool,
) -> Result<ICoreWebView2Environment, String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    }
    let mut args = String::from(
        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
         --disable-background-networking --no-default-browser-check \
         --renderer-process-limit=2 --process-per-site --js-flags=--optimize-for-size \
         --disable-component-update --disable-domain-reliability --disable-breakpad \
         --disk-cache-size=33554432 --media-cache-size=33554432",
    );
    match gpu_mode {
        GpuMode::Off => {
            args.push_str(" --disable-gpu --disable-gpu-compositing");
        }
        GpuMode::Low => {
            // Keep hardware DXVA video decode, DirectComposition video overlays, and D3D11 VSync on
            // for locked 60fps video while disabling heavy 3D/WebGL shaders and VRAM bloat.
            args.push_str(" --disable-webgl --disable-webgl2 --disable-3d-apis");
        }
        GpuMode::On => {}
    }
    if !waits_for_play {
        args.push_str(" --autoplay-policy=no-user-gesture-required");
    }

    let options = CoreWebView2EnvironmentOptions::default();
    unsafe {
        options.set_additional_browser_arguments(args);
        options.set_enable_tracking_prevention(true);
        options.set_are_browser_extensions_enabled(true);
        options.set_scroll_bar_style(if scrollbars_fade {
            COREWEBVIEW2_SCROLLBAR_STYLE_FLUENT_OVERLAY
        } else {
            COREWEBVIEW2_SCROLLBAR_STYLE_DEFAULT
        });
    }

    let data_hstring = HSTRING::from(data_dir.to_string_lossy().as_ref());
    let (tx, rx) = mpsc::channel();
    unsafe {
        CreateCoreWebView2EnvironmentWithOptions(
            PCWSTR::null(),
            &data_hstring,
            &ICoreWebView2EnvironmentOptions::from(options),
            &CreateCoreWebView2EnvironmentCompletedHandler::create(Box::new(
                move |error_code, environment| {
                    let res = (|| -> windows_core::Result<ICoreWebView2Environment> {
                        error_code?;
                        environment.ok_or_else(|| windows_core::Error::from(E_POINTER))
                    })();
                    tx.send(res)
                        .map_err(|_| windows_core::Error::from(E_UNEXPECTED))
                },
            )),
        )
        .map_err(|e| format!("WebView2 CreateEnvironment failed: {e}"))?;
    }

    webview2_com::wait_with_pump(rx)
        .map_err(|e| format!("WebView2 pump failed: {e}"))?
        .map_err(|e| format!("WebView2 environment error: {e}"))
}

/// Applies Windows 11 rounded corners, dark/light titlebar attribute, and genuine DWM Acrylic Glass.
pub fn apply_dwm_window_style(window: &Window, dark: bool, glass: bool) {
    let hwnd = HWND(window.hwnd() as _);
    let corner = DWMWCP_ROUND.0;
    let dark_val: BOOL = if dark { BOOL(1) } else { BOOL(0) };
    let backdrop = if glass {
        DWMSBT_MAINWINDOW.0
    } else {
        DWMSBT_NONE.0
    };
    let margins = if glass {
        MARGINS {
            cxLeftWidth: -1,
            cxRightWidth: -1,
            cyTopHeight: -1,
            cyBottomHeight: -1,
        }
    } else {
        MARGINS {
            cxLeftWidth: 0,
            cxRightWidth: 0,
            cyTopHeight: 0,
            cyBottomHeight: 0,
        }
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &corner as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &dark_val as *const _ as *const _,
            std::mem::size_of::<BOOL>() as u32,
        );
        let _ = DwmExtendFrameIntoClientArea(hwnd, &margins);
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const _ as *const _,
            std::mem::size_of::<i32>() as u32,
        );
    }
}

pub fn set_window_class_bg(window: &Window, dark: bool) {
    static CUSTOM_BG_BRUSH: AtomicIsize = AtomicIsize::new(0);
    let hwnd = HWND(window.hwnd() as _);
    let color = if dark {
        COLORREF(0x001B1818) // BGR for #18181b
    } else {
        COLORREF(0x00F5F3F3) // BGR for #f3f3f5
    };
    unsafe {
        let brush = CreateSolidBrush(color);
        if !brush.is_invalid() {
            let new_ptr = brush.0 as isize;
            let _ = SetClassLongPtrW(hwnd, GCLP_HBRBACKGROUND, new_ptr);
            let old = CUSTOM_BG_BRUSH.swap(new_ptr, Ordering::Relaxed);
            if old != 0 {
                let _ = DeleteObject(HGDIOBJ(old as _));
            }
        }
    }
}

/// Switches the chrome WebView2 background between transparent (showing DWM Mica behind Glass UI)
/// and opaque solid color matching the current look.
pub fn set_chrome_transparent(webview: &WebView, transparent: bool, dark: bool) {
    let rgba = if transparent {
        (0, 0, 0, 0)
    } else if dark {
        (24, 24, 27, 255)
    } else {
        (243, 243, 245, 255)
    };
    let _ = webview.set_background_color(rgba);
}

pub fn set_preferred_color_scheme(webview: &WebView, look: crate::prefs::Look) {
    let scheme = match look {
        crate::prefs::Look::Dark => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_DARK,
        crate::prefs::Look::Light => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_LIGHT,
        crate::prefs::Look::System => COREWEBVIEW2_PREFERRED_COLOR_SCHEME_AUTO,
    };
    unsafe {
        if let Ok(wv13) = webview.webview().cast::<ICoreWebView2_13>() {
            if let Ok(profile) = wv13.Profile() {
                let _ = profile.SetPreferredColorScheme(scheme);
            }
        }
    }
}

pub fn bring_webview_to_front(webview: &WebView) {
    let hwnd = webview.hwnd();
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            Some(HWND_TOP),
            0,
            0,
            0,
            0,
            SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
        );
    }
}

/// Decides whether Sift should handle a native WebView2 accelerator key and whether Edge's
/// built-in handler should be suppressed (`consume = true`).
fn classify_accelerator(vk: u16, ctrl: bool, shift: bool, alt: bool) -> (bool, bool) {
    if vk == VK_ESCAPE.0 && !ctrl && !shift && !alt {
        // Notify Sift to dismiss Peek/Find/Overlay while still letting pages see Escape if needed
        return (true, false);
    }
    if (vk == VK_F11.0 || vk == VK_F12.0) && !ctrl && !shift && !alt {
        return (true, true);
    }
    if vk == VK_F5.0 && !alt {
        return (true, true);
    }
    if alt && !ctrl && !shift && (vk == VK_LEFT.0 || vk == VK_RIGHT.0) {
        return (true, true);
    }
    if ctrl && !alt {
        let is_letter = u8::try_from(vk).ok().is_some_and(|ch| {
            matches!(
                ch,
                b'L' | b'T' | b'W' | b'R' | b'F' | b'S' | b'D' | b'B' | b'H' | b'J' | b'N'
                    | b'O' | b'P' | b'K' | b'U' | b'Y' | b'G'
            ) || (ch == b'C' && shift) // Reserve Ctrl+C for copy; Ctrl+Shift+C copies clean URL
        });
        let digit = (0x30..=0x39).contains(&vk);
        let special = vk == VK_TAB.0
            || vk == VK_NUMPAD0.0
            || vk == VK_OEM_COMMA.0
            || vk == VK_OEM_4.0
            || vk == VK_OEM_6.0
            || vk == VK_OEM_5.0
            || vk == VK_OEM_2.0
            || vk == VK_OEM_PLUS.0
            || vk == VK_OEM_MINUS.0
            || vk == VK_ADD.0
            || vk == VK_SUBTRACT.0;
        if is_letter || digit || special {
            return (true, true);
        }
    }
    (false, false)
}

/// Attaches a controller-level accelerator interceptor so `Ctrl+L/T/W/...`, `Ctrl+Tab`,
/// and `F12` fire reliably regardless of whether focus is in Sift chrome or a webpage.
pub fn attach_accelerator_hook(
    webview: &WebView,
    proxy: tao::event_loop::EventLoopProxy<EngineEvent>,
) {
    let ctrl_com: ICoreWebView2Controller = webview.controller();
    let mut token: i64 = 0;
    unsafe {
        let _ = ctrl_com.add_AcceleratorKeyPressed(
            &AcceleratorKeyPressedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let mut kind = COREWEBVIEW2_KEY_EVENT_KIND::default();
                if args.KeyEventKind(&mut kind).is_err() {
                    return Ok(());
                }
                if kind != COREWEBVIEW2_KEY_EVENT_KIND_KEY_DOWN
                    && kind != COREWEBVIEW2_KEY_EVENT_KIND_SYSTEM_KEY_DOWN
                {
                    return Ok(());
                }
                let mut vk: u32 = 0;
                if args.VirtualKey(&mut vk).is_err() {
                    return Ok(());
                }
                let ctrl = GetKeyState(VK_CONTROL.0 as i32) < 0;
                let shift = GetKeyState(VK_SHIFT.0 as i32) < 0;
                let alt = GetKeyState(VK_MENU.0 as i32) < 0;

                let (notify, consume) = classify_accelerator(vk as u16, ctrl, shift, alt);
                if consume {
                    let _ = args.SetHandled(true);
                }
                if notify {
                    let _ = proxy.send_event(EngineEvent::Accelerator {
                        vk: vk as u16,
                        ctrl,
                        shift,
                        alt,
                    });
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Wires native WebView2 COM hooks onto a tab's WebView:
/// - Pre-network request blocking (`Shield`) + `Sec-GPC: 1`
/// - Back/forward history state updates
/// - Audio playing indicator
/// - Favicon URI updates
/// - Fullscreen element transitions
pub fn attach_tab_com_hooks(
    tab_id: String,
    webview: &WebView,
    env: &ICoreWebView2Environment,
    filter_ctx: Arc<RwLock<FilterContext>>,
    proxy: tao::event_loop::EventLoopProxy<EngineEvent>,
) {
    attach_accelerator_hook(webview, proxy.clone());

    let core: ICoreWebView2 = webview.webview();
    let mut token: i64 = 0;

    unsafe {
        let _ = core.AddWebResourceRequestedFilter(
            &HSTRING::from("*"),
            COREWEBVIEW2_WEB_RESOURCE_CONTEXT_ALL,
        );
        let tid_req = tab_id.clone();
        let env_req = env.clone();
        let filter_req = filter_ctx.clone();
        let _ = core.add_WebResourceRequested(
            &WebResourceRequestedEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let req = args.Request()?;
                let mut uri_ptr = PWSTR::null();
                req.Uri(&mut uri_ptr)?;
                let uri = take_pwstr(uri_ptr);

                let guard = filter_req.read().ok();
                if let Some(ctx) = guard.as_ref() {
                    let page_url = ctx.tab_urls.get(&tid_req).map(String::as_str).unwrap_or("");
                    if ctx.shield.should_block(&uri, page_url) {
                        if let Ok(resp) = env_req.CreateWebResourceResponse(
                            None,
                            403,
                            &HSTRING::from("Blocked by Sift Shield"),
                            &HSTRING::from(""),
                        ) {
                            let _ = args.SetResponse(&resp);
                            return Ok(());
                        }
                    }
                    if ctx.sends_gpc {
                        if let Ok(headers) = req.Headers() {
                            let _ = headers.SetHeader(&HSTRING::from("Sec-GPC"), &HSTRING::from("1"));
                        }
                    }
                }
                Ok(())
            })),
            &mut token,
        );

        let tid_hist = tab_id.clone();
        let proxy_hist = proxy.clone();
        let filter_hist = filter_ctx.clone();
        let _ = core.add_HistoryChanged(
            &HistoryChangedEventHandler::create(Box::new(move |wv, _| {
                let Some(wv) = wv else { return Ok(()) };
                let mut can_back = BOOL(0);
                let mut can_fwd = BOOL(0);
                let _ = wv.CanGoBack(&mut can_back);
                let _ = wv.CanGoForward(&mut can_fwd);
                let mut src_ptr = PWSTR::null();
                let url = if wv.Source(&mut src_ptr).is_ok() {
                    take_pwstr(src_ptr)
                } else {
                    String::new()
                };
                if let Ok(mut ctx) = filter_hist.write() {
                    ctx.tab_urls.insert(tid_hist.clone(), url.clone());
                }
                let _ = proxy_hist.send_event(EngineEvent::TabHistory {
                    tab_id: tid_hist.clone(),
                    url,
                    can_back: can_back.as_bool(),
                    can_forward: can_fwd.as_bool(),
                });
                Ok(())
            })),
            &mut token,
        );

        if let Ok(wv8) = core.cast::<ICoreWebView2_8>() {
            let tid_aud = tab_id.clone();
            let proxy_aud = proxy.clone();
            let _ = wv8.add_IsDocumentPlayingAudioChanged(
                &IsDocumentPlayingAudioChangedEventHandler::create(Box::new(move |wv, _| {
                    let Some(wv) = wv else { return Ok(()) };
                    if let Ok(v8) = wv.cast::<ICoreWebView2_8>() {
                        let mut playing = BOOL(0);
                        if v8.IsDocumentPlayingAudio(&mut playing).is_ok() {
                            let _ = proxy_aud.send_event(EngineEvent::TabAudio {
                                tab_id: tid_aud.clone(),
                                playing: playing.as_bool(),
                            });
                        }
                    }
                    Ok(())
                })),
                &mut token,
            );
        }

        if let Ok(wv15) = core.cast::<ICoreWebView2_15>() {
            let tid_fav = tab_id.clone();
            let proxy_fav = proxy.clone();
            let _ = wv15.add_FaviconChanged(
                &FaviconChangedEventHandler::create(Box::new(move |wv, _| {
                    let Some(wv) = wv else { return Ok(()) };
                    if let Ok(v15) = wv.cast::<ICoreWebView2_15>() {
                        let mut fav_ptr = PWSTR::null();
                        if v15.FaviconUri(&mut fav_ptr).is_ok() {
                            let fav = take_pwstr(fav_ptr);
                            if !fav.is_empty() {
                                let _ = proxy_fav.send_event(EngineEvent::TabFavicon {
                                    tab_id: tid_fav.clone(),
                                    favicon_url: fav,
                                });
                            }
                        }
                    }
                    Ok(())
                })),
                &mut token,
            );
        }

        let proxy_fs = proxy;
        let _ = core.add_ContainsFullScreenElementChanged(
            &ContainsFullScreenElementChangedEventHandler::create(Box::new(move |wv, _| {
                let Some(wv) = wv else { return Ok(()) };
                let mut fs = BOOL(0);
                if wv.ContainsFullScreenElement(&mut fs).is_ok() {
                    let _ = proxy_fs.send_event(EngineEvent::TabFullscreen {
                        fullscreen: fs.as_bool(),
                    });
                }
                Ok(())
            })),
            &mut token,
        );
    }
}

/// Captures the visible viewport of a WebView asynchronously as PNG bytes and posts
/// `EngineEvent::PreviewReady` on completion (non-blocking, zero event-loop pump recursion).
pub fn capture_preview_async(
    webview: &WebView,
    proxy: tao::event_loop::EventLoopProxy<EngineEvent>,
    purpose: PreviewPurpose,
) {
    unsafe {
        let Ok(stream) = CreateStreamOnHGlobal(HGLOBAL::default(), true) else {
            return;
        };
        let stream_for_cb = stream.clone();
        let core = webview.webview();
        let _ = core.CapturePreview(
            COREWEBVIEW2_CAPTURE_PREVIEW_IMAGE_FORMAT_PNG,
            &stream,
            &CapturePreviewCompletedHandler::create(Box::new(move |res| {
                if res.is_err() {
                    return Ok(());
                }
                if let Ok(hmem) = GetHGlobalFromStream(&stream_for_cb) {
                    let size = GlobalSize(hmem);
                    if size > 0 {
                        let ptr = GlobalLock(hmem);
                        if !ptr.is_null() {
                            let slice = std::slice::from_raw_parts(ptr as *const u8, size);
                            let png_bytes = slice.to_vec();
                            let _ = GlobalUnlock(hmem);
                            let _ = proxy.send_event(EngineEvent::PreviewReady {
                                purpose: purpose.clone(),
                                png_bytes,
                            });
                        }
                    }
                }
                Ok(())
            })),
        );
    }
}

pub fn encode_png_data_url(bytes: &[u8]) -> String {
    format!(
        "data:image/png;base64,{}",
        base64::engine::general_purpose::STANDARD.encode(bytes)
    )
}

pub fn go_back(webview: &WebView) {
    unsafe {
        let _ = webview.webview().GoBack();
    }
}

pub fn go_forward(webview: &WebView) {
    unsafe {
        let _ = webview.webview().GoForward();
    }
}

pub fn reload(webview: &WebView) {
    unsafe {
        let _ = webview.webview().Reload();
    }
}

pub fn stop_loading(webview: &WebView) {
    unsafe {
        let _ = webview.webview().Stop();
    }
}

pub fn set_muted(webview: &WebView, muted: bool) {
    unsafe {
        if let Ok(wv8) = webview.webview().cast::<ICoreWebView2_8>() {
            let _ = wv8.SetIsMuted(muted);
        }
    }
}

pub fn set_zoom(webview: &WebView, zoom: f64) {
    let ctrl: ICoreWebView2Controller = webview.controller();
    unsafe {
        let _ = ctrl.SetZoomFactor(zoom.clamp(0.5, 3.0));
    }
}

pub fn set_low_memory(webview: &WebView, low: bool) {
    let _ = webview.set_memory_usage_level(if low {
        MemoryUsageLevel::Low
    } else {
        MemoryUsageLevel::Normal
    });
}

pub fn query_webview_favicon(webview: &WebView) -> Option<String> {
    unsafe {
        let v15 = webview.webview().cast::<ICoreWebView2_15>().ok()?;
        let mut fav_ptr = PWSTR::null();
        v15.FaviconUri(&mut fav_ptr).ok()?;
        let fav = take_pwstr(fav_ptr);
        if fav.is_empty() {
            None
        } else {
            Some(fav)
        }
    }
}

fn collect_tree_pids(webview: Option<&WebView>) -> Vec<u32> {
    let self_pid = unsafe { GetCurrentProcessId() };
    let mut browser_pid: u32 = 0;
    if let Some(wv) = webview {
        unsafe {
            let _ = wv.webview().BrowserProcessId(&mut browser_pid);
        }
    }

    let mut children: HashMap<u32, Vec<u32>> = HashMap::new();
    unsafe {
        if let Ok(snap) = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) {
            let mut entry = PROCESSENTRY32W {
                dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
                ..Default::default()
            };
            if Process32FirstW(snap, &mut entry).is_ok() {
                loop {
                    children
                        .entry(entry.th32ParentProcessID)
                        .or_default()
                        .push(entry.th32ProcessID);
                    if Process32NextW(snap, &mut entry).is_err() {
                        break;
                    }
                }
            }
            let _ = CloseHandle(snap);
        }
    }

    let mut seen = HashSet::new();
    let mut stack = vec![self_pid];
    if browser_pid != 0 {
        stack.push(browser_pid);
    }
    let mut pids = Vec::new();
    while let Some(pid) = stack.pop() {
        if seen.insert(pid) {
            pids.push(pid);
            if let Some(kids) = children.get(&pid) {
                for &k in kids {
                    stack.push(k);
                }
            }
        }
    }
    pids
}

/// Trims unused physical RAM pages from Sift and its WebView2 browser/renderer/GPU tree.
pub fn trim_process_tree_working_set(webview: &WebView) -> (f64, usize) {
    unsafe {
        let _ = EmptyWorkingSet(GetCurrentProcess());
    }
    let pids = collect_tree_pids(Some(webview));
    for &pid in &pids {
        unsafe {
            if let Ok(handle) = OpenProcess(
                PROCESS_SET_QUOTA | PROCESS_QUERY_LIMITED_INFORMATION,
                false,
                pid,
            ) {
                let _ = EmptyWorkingSet(handle);
                let _ = CloseHandle(handle);
            }
        }
    }
    query_total_tree_memory_mb(Some(webview))
}

pub fn query_total_tree_memory_mb(webview: Option<&WebView>) -> (f64, usize) {
    let pids = collect_tree_pids(webview);
    let mut total_bytes: u64 = 0;
    let mut count = 0usize;
    for pid in pids {
        unsafe {
            if let Ok(handle) = OpenProcess(
                PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ,
                false,
                pid,
            ) {
                let mut pmc = PROCESS_MEMORY_COUNTERS {
                    cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
                    ..Default::default()
                };
                if GetProcessMemoryInfo(handle, &mut pmc, pmc.cb).is_ok() {
                    total_bytes += pmc.WorkingSetSize as u64;
                    count += 1;
                }
                let _ = CloseHandle(handle);
            }
        }
    }
    ((total_bytes as f64) / (1024.0 * 1024.0), count)
}

pub fn query_renderer_memory_mb(webview: &WebView) -> Option<f64> {
    unsafe {
        let mut pid: u32 = 0;
        webview.webview().BrowserProcessId(&mut pid).ok()?;
        if pid == 0 {
            return None;
        }
        let handle = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION | PROCESS_VM_READ, false, pid).ok()?;
        let mut pmc = PROCESS_MEMORY_COUNTERS {
            cb: std::mem::size_of::<PROCESS_MEMORY_COUNTERS>() as u32,
            ..Default::default()
        };
        let res = GetProcessMemoryInfo(handle, &mut pmc, pmc.cb);
        let _ = CloseHandle(handle);
        res.ok()?;
        Some((pmc.WorkingSetSize as f64) / (1024.0 * 1024.0))
    }
}

/// Fetches small UTF-8 HTTP/HTTPS payloads via WinHTTP (search suggestions & Live RSS folders).
pub fn fetch_http_text(raw_url: &str) -> Result<String, String> {
    let parsed = Url::parse(raw_url).map_err(|e| e.to_string())?;
    let host = parsed.host_str().ok_or_else(|| "missing host".to_string())?;
    let is_https = parsed.scheme() == "https";
    let port = parsed.port_or_known_default().unwrap_or(if is_https { 443 } else { 80 });
    let mut path = parsed.path().to_string();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(q) = parsed.query() {
        path.push('?');
        path.push_str(q);
    }

    unsafe {
        let agent = HSTRING::from("Sift/1.0");
        let h_session = WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("WinHttpOpen failed".into());
        }

        let host_h = HSTRING::from(host);
        let h_connect = WinHttpConnect(h_session, &host_h, port, 0);
        if h_connect.is_null() {
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpConnect failed".into());
        }

        let verb_h = HSTRING::from("GET");
        let path_h = HSTRING::from(path);
        let flags = if is_https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let h_request = WinHttpOpenRequest(
            h_connect,
            &verb_h,
            &path_h,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if h_request.is_null() {
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpOpenRequest failed".into());
        }

        let ok = WinHttpSendRequest(h_request, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(h_request, std::ptr::null_mut()).is_ok();
        let mut body = Vec::new();
        if ok {
            loop {
                let mut avail: u32 = 0;
                if WinHttpQueryDataAvailable(h_request, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let to_read = avail.min(64 * 1024) as usize;
                let mut chunk = vec![0u8; to_read];
                let mut read: u32 = 0;
                if WinHttpReadData(
                    h_request,
                    chunk.as_mut_ptr() as *mut _,
                    to_read as u32,
                    &mut read,
                )
                .is_err()
                    || read == 0
                {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > 512 * 1024 {
                    break;
                }
            }
        }

        let _ = WinHttpCloseHandle(h_request);
        let _ = WinHttpCloseHandle(h_connect);
        let _ = WinHttpCloseHandle(h_session);

        if !ok {
            return Err("WinHttp request failed".into());
        }
        Ok(String::from_utf8_lossy(&body).into_owned())
    }
}

pub fn fetch_suggestions_async(
    seq: u64,
    query: String,
    suggest_url_template: String,
    proxy: tao::event_loop::EventLoopProxy<EngineEvent>,
) {
    let encoded: String = url::form_urlencoded::byte_serialize(query.as_bytes()).collect();
    let url = suggest_url_template.replace("%s", &encoded);
    std::thread::spawn(move || {
        let Ok(body) = fetch_http_text(&url) else { return };
        let items = parse_opensearch_suggestions(&body);
        if !items.is_empty() {
            let _ = proxy.send_event(EngineEvent::SuggestionsReady { seq, items });
        }
    });
}

pub fn fetch_rss_feed_async(
    folder_id: String,
    feed_url: String,
    proxy: tao::event_loop::EventLoopProxy<EngineEvent>,
) {
    std::thread::spawn(move || {
        let Ok(xml) = fetch_http_text(&feed_url) else { return };
        let items = parse_feed_items(&xml);
        if !items.is_empty() {
            let _ = proxy.send_event(EngineEvent::RssFeedReady { folder_id, items });
        }
    });
}

pub fn parse_opensearch_suggestions(body: &str) -> Vec<String> {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(body) else {
        return Vec::new();
    };
    // OpenSearch format: ["query", ["s1", "s2", ...]]
    if let Some(arr) = val.as_array() {
        if let Some(list) = arr.get(1).and_then(|v| v.as_array()) {
            return list
                .iter()
                .filter_map(|v| v.as_str().map(ToString::to_string))
                .take(6)
                .collect();
        }
        // DuckDuckGo format: [{"phrase": "..."}, ...]
        let phrases: Vec<String> = arr
            .iter()
            .filter_map(|v| v.get("phrase").and_then(|p| p.as_str()).map(ToString::to_string))
            .take(6)
            .collect();
        if !phrases.is_empty() {
            return phrases;
        }
    }
    Vec::new()
}

pub fn parse_feed_items(xml: &str) -> Vec<RssEntry> {
    let mut out = Vec::new();
    // Parse RSS <item> blocks or Atom <entry> blocks cleanly
    let item_re = regex::Regex::new(r"(?is)<(?:item|entry)\b[^>]*>(.*?)</(?:item|entry)>").unwrap();
    let title_re = regex::Regex::new(r"(?is)<title\b[^>]*>(?:<!\[CDATA\[)?(.*?)(?:\]\]>)?</title>").unwrap();
    let link_text_re = regex::Regex::new(r"(?is)<link\b[^>]*>(?:<!\[CDATA\[)?(https?://[^<\s]+)(?:\]\]>)?</link>").unwrap();
    let link_href_re = regex::Regex::new(r#"(?is)<link\b[^>]*href=["'](https?://[^"']+)["']"#).unwrap();

    for cap in item_re.captures_iter(xml).take(12) {
        let block = &cap[1];
        let title = title_re
            .captures(block)
            .and_then(|c| c.get(1))
            .map(|m| decode_xml_entities(m.as_str().trim()))
            .unwrap_or_default();
        let url = link_text_re
            .captures(block)
            .or_else(|| link_href_re.captures(block))
            .and_then(|c| c.get(1))
            .map(|m| m.as_str().trim().to_string())
            .unwrap_or_default();
        if !title.is_empty() && !url.is_empty() {
            out.push(RssEntry { title, url });
        }
    }
    out
}

fn decode_xml_entities(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
}

/// Downloads raw bytes (e.g. a CRX3 extension package) over WinHTTP with redirect support.
pub fn fetch_http_bytes(raw_url: &str, max_bytes: usize) -> Result<Vec<u8>, String> {
    let parsed = Url::parse(raw_url).map_err(|e| e.to_string())?;
    let host = parsed.host_str().ok_or_else(|| "missing host".to_string())?;
    let is_https = parsed.scheme() == "https";
    let port = parsed.port_or_known_default().unwrap_or(if is_https { 443 } else { 80 });
    let mut path = parsed.path().to_string();
    if path.is_empty() {
        path.push('/');
    }
    if let Some(q) = parsed.query() {
        path.push('?');
        path.push_str(q);
    }

    unsafe {
        let agent = HSTRING::from("Sift/1.0 Chrome/131.0.6778.204");
        let h_session = WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_DEFAULT_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        );
        if h_session.is_null() {
            return Err("WinHttpOpen failed".into());
        }
        let host_h = HSTRING::from(host);
        let h_connect = WinHttpConnect(h_session, &host_h, port, 0);
        if h_connect.is_null() {
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpConnect failed".into());
        }
        let verb_h = HSTRING::from("GET");
        let path_h = HSTRING::from(path);
        let flags = if is_https {
            WINHTTP_FLAG_SECURE
        } else {
            WINHTTP_OPEN_REQUEST_FLAGS(0)
        };
        let h_request = WinHttpOpenRequest(
            h_connect,
            &verb_h,
            &path_h,
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            flags,
        );
        if h_request.is_null() {
            let _ = WinHttpCloseHandle(h_connect);
            let _ = WinHttpCloseHandle(h_session);
            return Err("WinHttpOpenRequest failed".into());
        }

        let ok = WinHttpSendRequest(h_request, None, None, 0, 0, 0).is_ok()
            && WinHttpReceiveResponse(h_request, std::ptr::null_mut()).is_ok();
        let mut body = Vec::new();
        if ok {
            loop {
                let mut avail: u32 = 0;
                if WinHttpQueryDataAvailable(h_request, &mut avail).is_err() || avail == 0 {
                    break;
                }
                let to_read = avail.min(64 * 1024) as usize;
                let mut chunk = vec![0u8; to_read];
                let mut read: u32 = 0;
                if WinHttpReadData(
                    h_request,
                    chunk.as_mut_ptr() as *mut _,
                    to_read as u32,
                    &mut read,
                )
                .is_err()
                    || read == 0
                {
                    break;
                }
                body.extend_from_slice(&chunk[..read as usize]);
                if body.len() > max_bytes {
                    break;
                }
            }
        }
        let _ = WinHttpCloseHandle(h_request);
        let _ = WinHttpCloseHandle(h_connect);
        let _ = WinHttpCloseHandle(h_session);
        if !ok {
            return Err("WinHTTP binary download failed".into());
        }
        Ok(body)
    }
}

/// Extracts a 32-char Chrome Web Store ID from a Store URL or bare ID string.
pub fn parse_store_extension_id(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if is_crx_id(trimmed) {
        return Some(trimmed.to_string());
    }
    let parsed = Url::parse(trimmed).ok()?;
    let host = parsed.host_str()?.to_ascii_lowercase();
    if host != "chromewebstore.google.com" && host != "chrome.google.com" {
        return None;
    }
    for seg in parsed.path_segments()? {
        if is_crx_id(seg) {
            return Some(seg.to_string());
        }
    }
    None
}

fn is_crx_id(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| (b'a'..=b'p').contains(&b))
}

#[derive(Debug, Clone)]
pub struct ExtensionManifestInfo {
    pub name: String,
    pub version: String,
    pub description: String,
    pub content_scripts: Vec<(Vec<String>, Vec<String>, bool)>,
}

/// Reads an unpacked Chromium extension's `manifest.json` (and `_locales/en/messages.json` if used).
pub fn inspect_unpacked_extension(dir: &Path) -> Result<ExtensionManifestInfo, String> {
    let manifest_path = dir.join("manifest.json");
    let raw = std::fs::read_to_string(&manifest_path)
        .map_err(|_| "Selected folder has no manifest.json".to_string())?;
    let val: serde_json::Value =
        serde_json::from_str(&raw).map_err(|e| format!("Invalid manifest.json: {e}"))?;

    let locales_json: Option<serde_json::Value> = ["en", "en_US", "en_GB"]
        .iter()
        .find_map(|loc| std::fs::read_to_string(dir.join("_locales").join(loc).join("messages.json")).ok())
        .and_then(|s| serde_json::from_str(&s).ok());

    let resolve_msg = |s: &str| -> String {
        if let Some(key) = s.strip_prefix("__MSG_").and_then(|r| r.strip_suffix("__")) {
            if let Some(loc) = &locales_json {
                if let Some(m) = loc.get(key).or_else(|| loc.get(key.to_ascii_lowercase().as_str())) {
                    if let Some(text) = m.get("message").and_then(|v| v.as_str()) {
                        return text.to_string();
                    }
                }
            }
        }
        s.to_string()
    };

    let name_raw = val
        .get("name")
        .and_then(|v| v.as_str())
        .unwrap_or("Extension");
    let version = val
        .get("version")
        .and_then(|v| v.as_str())
        .unwrap_or("1.0")
        .to_string();
    let desc_raw = val
        .get("description")
        .and_then(|v| v.as_str())
        .unwrap_or("");

    let mut content_scripts = Vec::new();
    if let Some(arr) = val.get("content_scripts").and_then(|v| v.as_array()) {
        for item in arr {
            let matches: Vec<String> = item
                .get("matches")
                .and_then(|v| v.as_array())
                .map(|m| {
                    m.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let js_files: Vec<String> = item
                .get("js")
                .and_then(|v| v.as_array())
                .map(|m| {
                    m.iter()
                        .filter_map(|x| x.as_str().map(ToString::to_string))
                        .collect()
                })
                .unwrap_or_default();
            let run_start = item
                .get("run_at")
                .and_then(|v| v.as_str())
                .is_some_and(|r| r == "document_start");
            if !matches.is_empty() && !js_files.is_empty() {
                content_scripts.push((matches, js_files, run_start));
            }
        }
    }

    Ok(ExtensionManifestInfo {
        name: resolve_msg(name_raw),
        version,
        description: resolve_msg(desc_raw),
        content_scripts,
    })
}

/// Strips CRX3 header (`"Cr24"` magic + u32 version 3 + u32 header_len) and returns the inner ZIP slice.
pub fn parse_crx3_zip(bytes: &[u8]) -> Result<&[u8], String> {
    if bytes.len() < 12 || &bytes[0..4] != b"Cr24" {
        return Err("Not a valid CRX3 archive".into());
    }
    let version = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]);
    if version != 3 {
        return Err(format!("Unsupported CRX version {version}"));
    }
    let hdr_len = u32::from_le_bytes([bytes[8], bytes[9], bytes[10], bytes[11]]) as usize;
    let zip_start = 12usize
        .checked_add(hdr_len)
        .ok_or_else(|| "Corrupt CRX3 header".to_string())?;
    if zip_start >= bytes.len() {
        return Err("CRX3 header exceeds file size".into());
    }
    Ok(&bytes[zip_start..])
}

/// Unpacks a CRX3 extension downloaded from the Chrome Web Store into `extensions_root/<id>`.
pub fn install_extension_from_store_async(
    input: String,
    extensions_root: std::path::PathBuf,
    proxy: tao::event_loop::EventLoopProxy<EngineEvent>,
) {
    std::thread::spawn(move || {
        let Some(ext_id) = parse_store_extension_id(&input) else {
            let _ = proxy.send_event(EngineEvent::ExtensionInstallDone {
                ext_id: String::new(),
                name: String::new(),
                version: String::new(),
                description: String::new(),
                dir_path: String::new(),
                store_url: None,
                error: Some("Paste a Chrome Web Store link or 32-letter extension ID".into()),
            });
            return;
        };
        let crx_url = format!(
            "https://clients2.google.com/service/update2/crx?response=redirect&prodversion=131.0.6778.204&acceptformat=crx3&x=id%3D{ext_id}%26installsource%3Dondemand%26uc"
        );
        let bytes = match fetch_http_bytes(&crx_url, 64 * 1024 * 1024) {
            Ok(b) => b,
            Err(e) => {
                let _ = proxy.send_event(EngineEvent::ExtensionInstallDone {
                    ext_id,
                    name: String::new(),
                    version: String::new(),
                    description: String::new(),
                    dir_path: String::new(),
                    store_url: Some(input),
                    error: Some(format!("Download failed: {e}")),
                });
                return;
            }
        };
        let zip_slice = match parse_crx3_zip(&bytes) {
            Ok(z) => z,
            Err(e) => {
                let _ = proxy.send_event(EngineEvent::ExtensionInstallDone {
                    ext_id,
                    name: String::new(),
                    version: String::new(),
                    description: String::new(),
                    dir_path: String::new(),
                    store_url: Some(input),
                    error: Some(e),
                });
                return;
            }
        };
        let target_dir = extensions_root.join(&ext_id);
        let _ = std::fs::remove_dir_all(&target_dir);
        if std::fs::create_dir_all(&target_dir).is_err() {
            let _ = proxy.send_event(EngineEvent::ExtensionInstallDone {
                ext_id,
                name: String::new(),
                version: String::new(),
                description: String::new(),
                dir_path: String::new(),
                store_url: Some(input),
                error: Some("Could not create extension directory".into()),
            });
            return;
        }
        let cursor = std::io::Cursor::new(zip_slice);
        let Ok(mut archive) = zip::ZipArchive::new(cursor) else {
            let _ = proxy.send_event(EngineEvent::ExtensionInstallDone {
                ext_id,
                name: String::new(),
                version: String::new(),
                description: String::new(),
                dir_path: String::new(),
                store_url: Some(input),
                error: Some("Could not open extension ZIP payload".into()),
            });
            return;
        };
        for idx in 0..archive.len() {
            let Ok(mut entry) = archive.by_index(idx) else {
                continue;
            };
            let Some(rel_path) = entry.enclosed_name().map(|p| p.to_path_buf()) else {
                continue;
            };
            let out_path = target_dir.join(rel_path);
            if entry.is_dir() {
                let _ = std::fs::create_dir_all(&out_path);
            } else {
                if let Some(p) = out_path.parent() {
                    let _ = std::fs::create_dir_all(p);
                }
                if let Ok(mut out_file) = std::fs::File::create(&out_path) {
                    let _ = std::io::copy(&mut entry, &mut out_file);
                }
            }
        }
        match inspect_unpacked_extension(&target_dir) {
            Ok(info) => {
                let _ = proxy.send_event(EngineEvent::ExtensionInstallDone {
                    ext_id,
                    name: info.name,
                    version: info.version,
                    description: info.description,
                    dir_path: target_dir.to_string_lossy().into_owned(),
                    store_url: Some(input),
                    error: None,
                });
            }
            Err(e) => {
                let _ = proxy.send_event(EngineEvent::ExtensionInstallDone {
                    ext_id,
                    name: String::new(),
                    version: String::new(),
                    description: String::new(),
                    dir_path: String::new(),
                    store_url: Some(input),
                    error: Some(e),
                });
            }
        }
    });
}

/// Registers an unpacked extension folder with WebView2's native `ICoreWebView2Profile7::AddBrowserExtension`.
pub fn add_browser_extension_to_webview(webview: &WebView, dir: &Path) -> Result<String, String> {
    unsafe {
        let wv13 = webview
            .webview()
            .cast::<ICoreWebView2_13>()
            .map_err(|e| format!("ICoreWebView2_13 unavailable: {e}"))?;
        let profile = wv13
            .Profile()
            .map_err(|e| format!("WebView2 Profile unavailable: {e}"))?;
        let profile7 = profile
            .cast::<ICoreWebView2Profile7>()
            .map_err(|e| format!("ICoreWebView2Profile7 unavailable: {e}"))?;
        let path_hs = HSTRING::from(dir.to_string_lossy().as_ref());
        let (tx, rx) = mpsc::channel();
        let handler = ProfileAddBrowserExtensionCompletedHandler::create(Box::new(
            move |err, ext| {
                let res = (|| -> Result<String, String> {
                    err.map_err(|e| format!("{e}"))?;
                    if let Some(ext) = ext {
                        let mut id_pwstr = PWSTR::null();
                        ext.Id(&mut id_pwstr).map_err(|e| format!("{e}"))?;
                        Ok(take_pwstr(id_pwstr))
                    } else {
                        Ok(String::new())
                    }
                })();
                let _ = tx.send(res);
                Ok(())
            },
        ));
        profile7
            .AddBrowserExtension(&path_hs, &handler)
            .map_err(|e| format!("AddBrowserExtension failed: {e}"))?;
        webview2_com::wait_with_pump(rx)
            .map_err(|e| format!("wait_with_pump failed: {e}"))?
    }
}

/// Toggles or removes a loaded WebView2 browser extension by native ID.
pub fn manage_webview_extension(
    webview: &WebView,
    native_id: &str,
    remove: bool,
    enable: bool,
) -> Result<(), String> {
    if native_id.is_empty() {
        return Ok(());
    }
    let target = native_id.to_string();
    unsafe {
        let wv13 = webview
            .webview()
            .cast::<ICoreWebView2_13>()
            .map_err(|e| format!("{e}"))?;
        let profile = wv13.Profile().map_err(|e| format!("{e}"))?;
        let profile7 = profile
            .cast::<ICoreWebView2Profile7>()
            .map_err(|e| format!("{e}"))?;
        let (tx, rx) = mpsc::channel();
        let handler = ProfileGetBrowserExtensionsCompletedHandler::create(Box::new(
            move |err, list| {
                if err.is_ok() {
                    if let Some(list) = list {
                        let mut count = 0u32;
                        let _ = list.Count(&mut count);
                        for i in 0..count {
                            if let Ok(ext) = list.GetValueAtIndex(i) {
                                let mut id_pwstr = PWSTR::null();
                                if ext.Id(&mut id_pwstr).is_ok() {
                                    let id = take_pwstr(id_pwstr);
                                    if id == target {
                                        if remove {
                                            let h = BrowserExtensionRemoveCompletedHandler::create(
                                                Box::new(|_| Ok(())),
                                            );
                                            let _ = ext.Remove(&h);
                                        } else {
                                            let h = BrowserExtensionEnableCompletedHandler::create(
                                                Box::new(|_| Ok(())),
                                            );
                                            let _ = ext.Enable(enable, &h);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
                let _ = tx.send(());
                Ok(())
            },
        ));
        profile7
            .GetBrowserExtensions(&handler)
            .map_err(|e| format!("{e}"))?;
        let _ = webview2_com::wait_with_pump(rx);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crx3_and_store_id_parse() {
        assert_eq!(
            parse_store_extension_id(
                "https://chromewebstore.google.com/detail/ublock-origin/cjpalhdlnbpafiamejdnhcphjbkeiagm"
            ),
            Some("cjpalhdlnbpafiamejdnhcphjbkeiagm".to_string())
        );
        let mut fake_crx = Vec::from(*b"Cr24");
        fake_crx.extend_from_slice(&3u32.to_le_bytes());
        fake_crx.extend_from_slice(&2u32.to_le_bytes());
        fake_crx.extend_from_slice(&[0xAA, 0xBB]);
        fake_crx.extend_from_slice(b"PK\x03\x04test");
        let zip_slice = parse_crx3_zip(&fake_crx).expect("valid crx3");
        assert!(zip_slice.starts_with(b"PK\x03\x04"));
    }
}
