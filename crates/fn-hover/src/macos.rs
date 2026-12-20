//! Native macOS hover resolver & non-activating `NSPanel` Peek Card renderer.
//!
//! Uses `CGEvent` (`CGEventGetLocation`) so cursor coordinates are already in
//! top-left global screen origin matching `AXUIElementCopyElementAtPosition`
//! (zero Y-axis flip across displays).

#![cfg(target_os = "macos")]

use crate::{HoverResolver, NativePeekRenderer, PeekCardPayload, ResolvedFolder, ScreenPoint};
use std::ffi::{CStr, CString};
use std::os::raw::{c_char, c_double, c_int, c_void};
use std::path::PathBuf;
use std::ptr;

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGPoint {
    x: c_double,
    y: c_double,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGSize {
    width: c_double,
    height: c_double,
}

#[repr(C)]
#[derive(Clone, Copy, Debug)]
struct CGRect {
    origin: CGPoint,
    size: CGSize,
}

type CFTypeRef = *const c_void;
type CFStringRef = *const c_void;
type CFURLRef = *const c_void;
type AXUIElementRef = *const c_void;
type CGEventRef = *const c_void;
type Id = *mut c_void;
type Sel = *mut c_void;

const K_AX_ERROR_SUCCESS: i32 = 0;
const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

#[link(name = "ApplicationServices", kind = "framework")]
unsafe extern "C" {
    fn AXIsProcessTrusted() -> bool;
    fn AXUIElementCreateSystemWide() -> AXUIElementRef;
    fn AXUIElementCopyElementAtPosition(
        application: AXUIElementRef,
        x: f32,
        y: f32,
        element: *mut AXUIElementRef,
    ) -> i32;
    fn AXUIElementCopyAttributeValue(
        element: AXUIElementRef,
        attribute: CFStringRef,
        value: *mut CFTypeRef,
    ) -> i32;
    fn AXUIElementGetPid(element: AXUIElementRef, pid: *mut c_int) -> i32;
    fn AXIsProcessTrustedWithOptions(options: CFTypeRef) -> bool;
}

#[link(name = "CoreGraphics", kind = "framework")]
unsafe extern "C" {
    fn CGEventCreate(source: CFTypeRef) -> CGEventRef;
    fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
    fn CGMainDisplayID() -> u32;
    fn CGDisplayBounds(display: u32) -> CGRect;
    fn CGGetDisplaysWithPoint(
        point: CGPoint,
        max_displays: u32,
        displays: *mut u32,
        matching_display_count: *mut u32,
    ) -> i32;
    fn CGPathCreateMutable() -> *mut c_void;
    fn CGPathMoveToPoint(path: *mut c_void, m: *const c_void, x: c_double, y: c_double);
    fn CGPathAddLineToPoint(path: *mut c_void, m: *const c_void, x: c_double, y: c_double);
    fn CGPathAddArcToPoint(
        path: *mut c_void,
        m: *const c_void,
        x1: c_double,
        y1: c_double,
        x2: c_double,
        y2: c_double,
        radius: c_double,
    );
    fn CGPathCloseSubpath(path: *mut c_void);
    fn CGPathRelease(path: *mut c_void);
}

#[link(name = "AppKit", kind = "framework")]
unsafe extern "C" {
    #[allow(dead_code)]
    fn NSApplicationLoad() -> bool;
}

#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFRelease(cf: CFTypeRef);
    fn CFGetTypeID(cf: CFTypeRef) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFURLGetTypeID() -> usize;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(the_array: CFTypeRef) -> isize;
    fn CFArrayGetValueAtIndex(the_array: CFTypeRef, idx: isize) -> CFTypeRef;
    fn CFStringCreateWithCString(
        alloc: CFTypeRef,
        c_str: *const c_char,
        encoding: u32,
    ) -> CFStringRef;
    fn CFStringGetCString(
        the_string: CFStringRef,
        buffer: *mut c_char,
        buffer_size: isize,
        encoding: u32,
    ) -> bool;
    fn CFURLCopyFileSystemPath(url: CFURLRef, path_style: isize) -> CFStringRef;
    fn CFDictionaryCreate(
        allocator: CFTypeRef,
        keys: *const *const c_void,
        values: *const *const c_void,
        num_values: isize,
        key_callbacks: CFTypeRef,
        value_callbacks: CFTypeRef,
    ) -> CFTypeRef;
    static kAXTrustedCheckOptionPrompt: CFStringRef;
    static kCFBooleanTrue: CFTypeRef;
    static kCFRunLoopDefaultMode: CFStringRef;
}

#[link(name = "objc", kind = "dylib")]
unsafe extern "C" {
    fn objc_getClass(name: *const c_char) -> Id;
    fn sel_registerName(name: *const c_char) -> Sel;
    fn objc_msgSend();
    fn objc_autoreleasePoolPush() -> *mut c_void;
    fn objc_autoreleasePoolPop(pool: *mut c_void);
    fn objc_allocateClassPair(superclass: Id, name: *const c_char, extra_bytes: usize) -> Id;
    fn objc_registerClassPair(cls: Id);
    fn class_addMethod(cls: Id, name: Sel, imp: *const c_void, types: *const c_char) -> bool;
}

#[link(name = "QuartzCore", kind = "framework")]
unsafe extern "C" {}

#[link(name = "PDFKit", kind = "framework")]
unsafe extern "C" {}

/// Extracts `(page_count, page_1_text_snippet)` from a PDF using native PDFKit.
/// Returns `None` if the file cannot be opened as a PDF.
pub fn pdf_preview_info(path: &std::path::Path) -> Option<(usize, String)> {
    with_autorelease_pool(|| unsafe {
        let p_str = path.to_str()?;
        let url_cls = objc_cls("NSURL");
        let pdf_cls = objc_cls("PDFDocument");
        if url_cls.is_null() || pdf_cls.is_null() {
            return None;
        }
        let url = msg_id1(url_cls, "fileURLWithPath:", nsstring(p_str));
        if url.is_null() {
            return None;
        }
        let raw = msg_id0(pdf_cls, "alloc");
        let doc = msg_id1(raw, "initWithURL:", url);
        if doc.is_null() {
            return None;
        }
        let _ = msg_id0(doc, "autorelease");
        let pages = msg_isize0(doc, "pageCount").max(0) as usize;
        if pages == 0 {
            return Some((0, String::new()));
        }
        let f_page: extern "C" fn(Id, Sel, usize) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let page0 = f_page(doc, objc_sel("pageAtIndex:"), 0);
        let mut snippet = String::new();
        if !page0.is_null() {
            let ns_text = msg_id0(page0, "string");
            if !ns_text.is_null() {
                let raw_text = msg_string_to_rust(ns_text);
                let normalized = raw_text.split_whitespace().collect::<Vec<_>>().join(" ");
                if normalized.chars().count() > 320 {
                    snippet = normalized.chars().take(320).collect::<String>();
                    snippet.push('…');
                } else {
                    snippet = normalized;
                }
            }
        }
        Some((pages, snippet))
    })
}

/// Renders page 1 of a PDF into a crisp `NSImage` thumbnail (autoreleased).
unsafe fn load_pdf_thumbnail(path: &str, max_w: f64, max_h: f64) -> Id {
    let url_cls = objc_cls("NSURL");
    let pdf_cls = objc_cls("PDFDocument");
    if !url_cls.is_null() && !pdf_cls.is_null() {
        let url = msg_id1(url_cls, "fileURLWithPath:", nsstring(path));
        if !url.is_null() {
            let doc = msg_id1(msg_id0(pdf_cls, "alloc"), "initWithURL:", url);
            if !doc.is_null() {
                let _ = msg_id0(doc, "autorelease");
                let pages = msg_isize0(doc, "pageCount");
                if pages > 0 {
                    let f_page: extern "C" fn(Id, Sel, usize) -> Id =
                        std::mem::transmute(objc_msgSend as *const ());
                    let page0 = f_page(doc, objc_sel("pageAtIndex:"), 0);
                    if !page0.is_null() {
                        let f_thumb: extern "C" fn(Id, Sel, CGSize, isize) -> Id =
                            std::mem::transmute(objc_msgSend as *const ());
                        // kPDFDisplayBoxCropBox = 1
                        let thumb = f_thumb(
                            page0,
                            objc_sel("thumbnailOfSize:forBox:"),
                            CGSize {
                                width: max_w * 2.0,
                                height: max_h * 2.0,
                            },
                            1,
                        );
                        if !thumb.is_null() {
                            return thumb;
                        }
                    }
                }
            }
        }
    }
    // Fallback: NSImage renders page 1 natively on macOS.
    let img = msg_id1(
        msg_id0(objc_cls("NSImage"), "alloc"),
        "initWithContentsOfFile:",
        nsstring(path),
    );
    if !img.is_null() {
        let _ = msg_id0(img, "autorelease");
    }
    img
}

/// Runs `f` inside an Objective-C autorelease pool so periodic AppKit polling
/// does not leak autoreleased objects.
pub fn with_autorelease_pool<R>(f: impl FnOnce() -> R) -> R {
    unsafe {
        let pool = objc_autoreleasePoolPush();
        let out = f();
        objc_autoreleasePoolPop(pool);
        out
    }
}

/// Percent-decodes UTF-8 URL path escapes (e.g. `%20` -> space).
fn percent_decode(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(10 + (b - b'a')),
        b'A'..=b'F' => Some(10 + (b - b'A')),
        _ => None,
    }
}

fn url_string_to_path(url_str: &str) -> Option<PathBuf> {
    let raw = url_str.trim();
    if raw.is_empty() {
        return None;
    }
    let without_scheme = raw
        .strip_prefix("file://localhost")
        .or_else(|| raw.strip_prefix("file://"))
        .unwrap_or(raw);
    // Strip query/fragment if any
    let no_frag = without_scheme
        .split('#')
        .next()
        .unwrap_or(without_scheme)
        .split('?')
        .next()
        .unwrap_or(without_scheme);
    let decoded = percent_decode(no_frag);
    let trimmed = decoded.trim_end_matches('/');
    let candidate = if trimmed.is_empty() && decoded.starts_with('/') {
        "/".to_string()
    } else {
        trimmed.to_string()
    };
    if candidate.is_empty() || !candidate.starts_with('/') {
        return None;
    }
    let pb = PathBuf::from(&candidate);
    if pb.exists() { Some(pb) } else { None }
}

fn url_string_to_dir(url_str: &str) -> Option<PathBuf> {
    let pb = url_string_to_path(url_str)?;
    if pb.is_dir() { Some(pb) } else { None }
}

unsafe fn cf_string_to_rust(cf_str: CFStringRef) -> Option<String> {
    if cf_str.is_null() {
        return None;
    }
    let mut buf = [0u8; 4096];
    let ok = CFStringGetCString(
        cf_str,
        buf.as_mut_ptr() as *mut c_char,
        buf.len() as isize,
        K_CF_STRING_ENCODING_UTF8,
    );
    if !ok {
        return None;
    }
    CStr::from_ptr(buf.as_ptr() as *const c_char)
        .to_str()
        .ok()
        .map(str::to_owned)
}

unsafe fn cf_string(s: &str) -> CFStringRef {
    let c = CString::new(s).unwrap_or_default();
    CFStringCreateWithCString(ptr::null(), c.as_ptr(), K_CF_STRING_ENCODING_UTF8)
}

/// Returns current global pointer position using `CGEvent` (top-left origin, no Y-flip).
pub fn current_cursor_top_left() -> Option<ScreenPoint> {
    unsafe {
        let ev = CGEventCreate(ptr::null());
        if ev.is_null() {
            return None;
        }
        let pt = CGEventGetLocation(ev);
        CFRelease(ev);
        Some(ScreenPoint {
            x: pt.x.round() as i32,
            y: pt.y.round() as i32,
        })
    }
}

/// Initializes AppKit for a background/CLI process so `NSPanel` windows can appear.
pub fn ensure_ns_application() {
    with_autorelease_pool(|| unsafe {
        NSApplicationLoad();
        let cls = objc_getClass(b"NSApplication\0".as_ptr() as *const c_char);
        if cls.is_null() {
            return;
        }
        let app = msg_id0(cls, "sharedApplication");
        if app.is_null() {
            return;
        }
        let f_policy: extern "C" fn(Id, Sel, isize) -> bool =
            std::mem::transmute(objc_msgSend as *const ());
        let _ = f_policy(app, objc_sel("setActivationPolicy:"), 1); // accessory
        let f_void0: extern "C" fn(Id, Sel) = std::mem::transmute(objc_msgSend as *const ());
        f_void0(app, objc_sel("finishLaunching"));
    });
}

/// Non-blocking pump of pending AppKit events so `NSPanel` updates and
/// `NSWorkspace` state stay fresh inside a headless daemon loop.
pub fn pump_appkit_events() {
    with_autorelease_pool(|| unsafe {
        let app_cls = objc_getClass(b"NSApplication\0".as_ptr() as *const c_char);
        if app_cls.is_null() {
            return;
        }
        let app = msg_id0(app_cls, "sharedApplication");
        if app.is_null() {
            return;
        }
        let date_cls = objc_cls("NSDate");
        let past = msg_id0(date_cls, "distantPast");
        let mode = kCFRunLoopDefaultMode as Id;
        let next_f: extern "C" fn(Id, Sel, u64, Id, Id, bool) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let send_sel = objc_sel("sendEvent:");
        let send_f: extern "C" fn(Id, Sel, Id) = std::mem::transmute(objc_msgSend as *const ());
        let next_sel = objc_sel("nextEventMatchingMask:untilDate:inMode:dequeue:");
        for _ in 0..8 {
            let ev = next_f(app, next_sel, u64::MAX, past, mode, true);
            if ev.is_null() {
                break;
            }
            send_f(app, send_sel, ev);
        }
    });
}

/// Returns `true` if the user has granted macOS Accessibility permission.
pub fn is_accessibility_trusted() -> bool {
    unsafe { AXIsProcessTrusted() }
}

/// Asks macOS to show the Accessibility permission prompt when not yet granted.
pub fn prompt_accessibility_if_needed() -> bool {
    if is_accessibility_trusted() {
        return true;
    }
    unsafe {
        let keys: [*const c_void; 1] = [kAXTrustedCheckOptionPrompt as *const c_void];
        let values: [*const c_void; 1] = [kCFBooleanTrue as *const c_void];
        let dict = CFDictionaryCreate(
            ptr::null(),
            keys.as_ptr(),
            values.as_ptr(),
            1,
            ptr::null(),
            ptr::null(),
        );
        if dict.is_null() {
            return false;
        }
        let result = AXIsProcessTrustedWithOptions(dict);
        CFRelease(dict);
        result
    }
}

/// Returns Finder's PID if Finder is currently running.
unsafe fn finder_pid() -> Option<c_int> {
    let cls = objc_cls("NSRunningApplication");
    if cls.is_null() {
        return None;
    }
    let arr = msg_id1(
        cls,
        "runningApplicationsWithBundleIdentifier:",
        nsstring("com.apple.finder"),
    );
    if arr.is_null() {
        return None;
    }
    let count_f: extern "C" fn(Id, Sel) -> usize = std::mem::transmute(objc_msgSend as *const ());
    if count_f(arr, objc_sel("count")) == 0 {
        return None;
    }
    let app = msg_id0(arr, "firstObject");
    if app.is_null() {
        return None;
    }
    let pid_f: extern "C" fn(Id, Sel) -> c_int = std::mem::transmute(objc_msgSend as *const ());
    let pid = pid_f(app, objc_sel("processIdentifier"));
    if pid > 0 { Some(pid) } else { None }
}

unsafe fn ax_attr_string(el: AXUIElementRef, attr_name: &str) -> Option<String> {
    let attr = cf_string(attr_name);
    let mut val: CFTypeRef = ptr::null();
    let err = AXUIElementCopyAttributeValue(el, attr, &mut val);
    CFRelease(attr);
    if err != K_AX_ERROR_SUCCESS || val.is_null() {
        return None;
    }
    let tid = CFGetTypeID(val);
    let out = if tid == CFStringGetTypeID() {
        cf_string_to_rust(val)
    } else if tid == CFURLGetTypeID() {
        let path_cf = CFURLCopyFileSystemPath(val, 0 /* kCFURLPOSIXPathStyle */);
        let s = cf_string_to_rust(path_cf);
        if !path_cf.is_null() {
            CFRelease(path_cf);
        }
        s
    } else {
        None
    };
    CFRelease(val);
    out
}

unsafe fn ax_parent(el: AXUIElementRef) -> Option<AXUIElementRef> {
    let attr = cf_string("AXParent");
    let mut val: CFTypeRef = ptr::null();
    let err = AXUIElementCopyAttributeValue(el, attr, &mut val);
    CFRelease(attr);
    if err != K_AX_ERROR_SUCCESS || val.is_null() {
        return None;
    }
    Some(val)
}

unsafe fn ax_is_finder_element(el: AXUIElementRef, target_pid: Option<c_int>) -> bool {
    let Some(fpid) = target_pid else { return false };
    let mut pid: c_int = 0;
    AXUIElementGetPid(el, &mut pid) == K_AX_ERROR_SUCCESS && pid == fpid
}

unsafe fn ax_url_path(el: AXUIElementRef) -> Option<PathBuf> {
    for attr in ["AXURL", "AXFilename"] {
        if let Some(s) = ax_attr_string(el, attr) {
            if let Some(p) = url_string_to_path(&s) {
                return Some(p);
            }
        }
    }
    None
}

unsafe fn ax_child_url_path(el: AXUIElementRef, depth_left: usize) -> Option<PathBuf> {
    if depth_left == 0 {
        return None;
    }
    let attr = cf_string("AXChildren");
    let mut val: CFTypeRef = ptr::null();
    let err = AXUIElementCopyAttributeValue(el, attr, &mut val);
    CFRelease(attr);
    if err != K_AX_ERROR_SUCCESS || val.is_null() {
        return None;
    }
    let mut found = None;
    if CFGetTypeID(val) == CFArrayGetTypeID() {
        let count = CFArrayGetCount(val).min(16);
        for i in 0..count {
            let child = CFArrayGetValueAtIndex(val, i);
            if child.is_null() {
                continue;
            }
            if let Some(p) = ax_url_path(child) {
                found = Some(p);
                break;
            }
            if depth_left > 1 {
                let role = ax_attr_string(child, "AXRole").unwrap_or_default();
                if matches!(role.as_str(), "AXCell" | "AXGroup" | "AXRow") {
                    if let Some(p) = ax_child_url_path(child, depth_left - 1) {
                        found = Some(p);
                        break;
                    }
                }
            }
        }
    }
    CFRelease(val);
    found
}

/// Resolves ANY Finder item (folder OR file — images, `.txt`, `.md`, `.svg`,
/// `.html`, code files, `.zip` archives) under `point`.
pub fn resolve_item_at(point: ScreenPoint) -> Option<ResolvedFolder> {
    if !is_accessibility_trusted() {
        return None;
    }
    with_autorelease_pool(|| unsafe {
        let fpid = finder_pid();
        let sys = AXUIElementCreateSystemWide();
        if sys.is_null() {
            return None;
        }
        let mut hit: AXUIElementRef = ptr::null();
        let err = AXUIElementCopyElementAtPosition(sys, point.x as f32, point.y as f32, &mut hit);
        CFRelease(sys);
        if err != K_AX_ERROR_SUCCESS || hit.is_null() {
            return None;
        }
        if !ax_is_finder_element(hit, fpid) {
            CFRelease(hit);
            return None;
        }

        let mut current = hit;
        let mut resolved: Option<ResolvedFolder> = None;
        let mut candidate_name: Option<String> = None;

        for depth in 0..12 {
            if let Some(pb) = ax_url_path(current) {
                resolved = Some(ResolvedFolder {
                    path: pb,
                    view_hint: if depth == 0 {
                        "ax_direct".into()
                    } else {
                        format!("ax_parent_{depth}")
                    },
                    used_fallback: false,
                });
                break;
            }
            let role = ax_attr_string(current, "AXRole").unwrap_or_default();
            if matches!(role.as_str(), "AXRow" | "AXCell" | "AXGroup") {
                let is_desktop_bg = role == "AXGroup"
                    && ax_attr_string(current, "AXDescription")
                        .map(|d| d.eq_ignore_ascii_case("desktop"))
                        .unwrap_or(false);
                if !is_desktop_bg {
                    if let Some(pb) = ax_child_url_path(current, 2) {
                        resolved = Some(ResolvedFolder {
                            path: pb,
                            view_hint: format!("ax_child_{depth}"),
                            used_fallback: false,
                        });
                        break;
                    }
                    if candidate_name.is_none() {
                        candidate_name = ax_item_name(current);
                    }
                }
            } else if depth <= 1
                && matches!(role.as_str(), "AXTextField" | "AXStaticText" | "AXImage")
                && candidate_name.is_none()
            {
                candidate_name = ax_item_name(current);
            }
            if matches!(role.as_str(), "AXWindow" | "AXApplication" | "AXScrollArea") {
                break;
            }
            match ax_parent(current) {
                Some(parent) => {
                    CFRelease(current);
                    current = parent;
                }
                None => break,
            }
        }

        if resolved.is_none() {
            if let Some(name) = candidate_name {
                if let Some(base) = ax_window_base_dir(current) {
                    let pb = base.join(&name);
                    if pb.exists() {
                        resolved = Some(ResolvedFolder {
                            path: pb,
                            view_hint: "ax_window_name_fallback".into(),
                            used_fallback: true,
                        });
                    }
                }
            }
        }

        CFRelease(current);
        resolved
    })
}

unsafe fn ax_url_dir(el: AXUIElementRef) -> Option<PathBuf> {
    for attr in ["AXURL", "AXFilename"] {
        if let Some(s) = ax_attr_string(el, attr) {
            if let Some(dir) = url_string_to_dir(&s) {
                return Some(dir);
            }
        }
    }
    None
}

/// Scans immediate children of a container (`AXRow` / `AXCell` / `AXGroup`) for
/// `AXURL`/`AXFilename`, because Finder List and Column views often place the
/// URL on a child `AXTextField` or `AXImage` instead of the hovered row/cell.
unsafe fn ax_child_url_dir(el: AXUIElementRef, depth_left: usize) -> Option<PathBuf> {
    if depth_left == 0 {
        return None;
    }
    let attr = cf_string("AXChildren");
    let mut val: CFTypeRef = ptr::null();
    let err = AXUIElementCopyAttributeValue(el, attr, &mut val);
    CFRelease(attr);
    if err != K_AX_ERROR_SUCCESS || val.is_null() {
        return None;
    }
    let mut found = None;
    if CFGetTypeID(val) == CFArrayGetTypeID() {
        let count = CFArrayGetCount(val).min(16);
        for i in 0..count {
            let child = CFArrayGetValueAtIndex(val, i);
            if child.is_null() {
                continue;
            }
            if let Some(dir) = ax_url_dir(child) {
                found = Some(dir);
                break;
            }
            if depth_left > 1 {
                let role = ax_attr_string(child, "AXRole").unwrap_or_default();
                if matches!(role.as_str(), "AXCell" | "AXGroup" | "AXRow") {
                    if let Some(dir) = ax_child_url_dir(child, depth_left - 1) {
                        found = Some(dir);
                        break;
                    }
                }
            }
        }
    }
    CFRelease(val);
    found
}

/// Extracts a candidate item name from a Finder AX element (excluding container labels).
unsafe fn ax_item_name(el: AXUIElementRef) -> Option<String> {
    for attr in ["AXTitle", "AXValue", "AXDescription"] {
        if let Some(s) = ax_attr_string(el, attr) {
            let trimmed = s.trim();
            if !trimmed.is_empty()
                && !trimmed.contains('/')
                && !matches!(
                    trimmed.to_ascii_lowercase().as_str(),
                    "desktop"
                        | "finder"
                        | "icon view"
                        | "list view"
                        | "column view"
                        | "gallery view"
                )
            {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

/// Finds the folder currently open in an ancestor `AXWindow` (`AXDocument`) or
/// returns `~/Desktop` if the element is inside Finder's Desktop scroll area.
unsafe fn ax_window_base_dir(start: AXUIElementRef) -> Option<PathBuf> {
    let mut cur = start;
    // Retain a handle by calling ax_parent safely (don't release caller's `start`).
    let mut owned: Option<AXUIElementRef> = None;
    for _ in 0..14 {
        let role = ax_attr_string(cur, "AXRole").unwrap_or_default();
        if role == "AXScrollArea" {
            let desc = ax_attr_string(cur, "AXDescription")
                .unwrap_or_default()
                .to_ascii_lowercase();
            if desc == "desktop" {
                if let Some(p) = owned {
                    CFRelease(p);
                }
                let home = std::env::var("HOME").ok()?;
                let desktop = PathBuf::from(home).join("Desktop");
                return desktop.is_dir().then_some(desktop);
            }
        }
        if role == "AXWindow" {
            if let Some(doc) = ax_attr_string(cur, "AXDocument") {
                if let Some(dir) = url_string_to_dir(&doc) {
                    if let Some(p) = owned {
                        CFRelease(p);
                    }
                    return Some(dir);
                }
            }
            break;
        }
        match ax_parent(cur) {
            Some(parent) => {
                if let Some(p) = owned {
                    CFRelease(p);
                }
                owned = Some(parent);
                cur = parent;
            }
            None => break,
        }
    }
    if let Some(p) = owned {
        CFRelease(p);
    }
    None
}

/// Returns `true` if the Accessibility element directly under `point` belongs
/// to Finder (works even when Finder is behind another window, and rejects
/// stale `NSWorkspace.frontmostApplication` races over other apps).
pub fn is_finder_element_at(point: ScreenPoint) -> bool {
    if !is_accessibility_trusted() {
        return false;
    }
    with_autorelease_pool(|| unsafe {
        let fpid = finder_pid();
        let Some(_) = fpid else { return false };
        let sys = AXUIElementCreateSystemWide();
        if sys.is_null() {
            return false;
        }
        let mut hit: AXUIElementRef = ptr::null();
        let err = AXUIElementCopyElementAtPosition(sys, point.x as f32, point.y as f32, &mut hit);
        CFRelease(sys);
        if err != K_AX_ERROR_SUCCESS || hit.is_null() {
            return false;
        }
        let ok = ax_is_finder_element(hit, fpid);
        CFRelease(hit);
        ok
    })
}

unsafe fn nsstring(s: &str) -> Id {
    let cls = objc_getClass(b"NSString\0".as_ptr() as *const c_char);
    let sel = sel_registerName(b"stringWithUTF8String:\0".as_ptr() as *const c_char);
    let msg: extern "C" fn(Id, Sel, *const c_char) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    let c = CString::new(s).unwrap_or_default();
    msg(cls, sel, c.as_ptr())
}

pub struct MacHoverResolver;

impl MacHoverResolver {
    pub fn new() -> Self {
        Self
    }
}

impl Default for MacHoverResolver {
    fn default() -> Self {
        Self::new()
    }
}

impl HoverResolver for MacHoverResolver {
    fn is_file_manager_frontmost(&self) -> bool {
        with_autorelease_pool(|| unsafe {
            let ws_cls = objc_getClass(b"NSWorkspace\0".as_ptr() as *const c_char);
            if ws_cls.is_null() {
                return false;
            }
            let shared_sel = sel_registerName(b"sharedWorkspace\0".as_ptr() as *const c_char);
            let front_sel = sel_registerName(b"frontmostApplication\0".as_ptr() as *const c_char);
            let bid_sel = sel_registerName(b"bundleIdentifier\0".as_ptr() as *const c_char);
            let utf8_sel = sel_registerName(b"UTF8String\0".as_ptr() as *const c_char);

            let msg0: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
            let msg_cstr: extern "C" fn(Id, Sel) -> *const c_char =
                std::mem::transmute(objc_msgSend as *const ());

            let ws = msg0(ws_cls, shared_sel);
            if ws.is_null() {
                return false;
            }
            let app = msg0(ws, front_sel);
            if app.is_null() {
                return false;
            }
            let bid = msg0(app, bid_sel);
            if bid.is_null() {
                return false;
            }
            let cstr = msg_cstr(bid, utf8_sel);
            if cstr.is_null() {
                return false;
            }
            CStr::from_ptr(cstr).to_str().ok() == Some("com.apple.finder")
        })
    }

    fn resolve_folder_at(&self, point: ScreenPoint) -> Option<ResolvedFolder> {
        if !is_accessibility_trusted() {
            return None;
        }
        with_autorelease_pool(|| unsafe {
            let fpid = finder_pid();
            let sys = AXUIElementCreateSystemWide();
            if sys.is_null() {
                return None;
            }
            let mut hit: AXUIElementRef = ptr::null();
            let err =
                AXUIElementCopyElementAtPosition(sys, point.x as f32, point.y as f32, &mut hit);
            CFRelease(sys);
            if err != K_AX_ERROR_SUCCESS || hit.is_null() {
                return None;
            }
            if !ax_is_finder_element(hit, fpid) {
                CFRelease(hit);
                return None;
            }

            let mut current = hit;
            let mut resolved: Option<ResolvedFolder> = None;
            let mut candidate_name: Option<String> = None;

            for depth in 0..12 {
                // 1. Direct AXURL / AXFilename (handles both CFURLRef and percent-encoded CFStringRef).
                if let Some(pb) = ax_url_dir(current) {
                    resolved = Some(ResolvedFolder {
                        path: pb,
                        view_hint: if depth == 0 {
                            "ax_direct".into()
                        } else {
                            format!("ax_parent_{depth}")
                        },
                        used_fallback: false,
                    });
                    break;
                }

                let role = ax_attr_string(current, "AXRole").unwrap_or_default();

                // 2. For Finder List/Column/Icon items, AXURL often sits on a child
                //    AXTextField/AXImage inside the AXRow/AXCell/AXGroup.
                if matches!(role.as_str(), "AXRow" | "AXCell" | "AXGroup") {
                    let is_desktop_bg = role == "AXGroup"
                        && ax_attr_string(current, "AXDescription")
                            .map(|d| d.eq_ignore_ascii_case("desktop"))
                            .unwrap_or(false);
                    if !is_desktop_bg {
                        if let Some(pb) = ax_child_url_dir(current, 2) {
                            resolved = Some(ResolvedFolder {
                                path: pb,
                                view_hint: format!("ax_child_{depth}"),
                                used_fallback: false,
                            });
                            break;
                        }
                        if candidate_name.is_none() {
                            candidate_name = ax_item_name(current);
                        }
                    }
                } else if depth <= 1
                    && matches!(role.as_str(), "AXTextField" | "AXStaticText" | "AXImage")
                    && candidate_name.is_none()
                {
                    candidate_name = ax_item_name(current);
                }

                // Stop before climbing into the whole window/app container.
                if matches!(role.as_str(), "AXWindow" | "AXApplication" | "AXScrollArea") {
                    break;
                }

                match ax_parent(current) {
                    Some(parent) => {
                        CFRelease(current);
                        current = parent;
                    }
                    None => break,
                }
            }

            // 3. Fallback: combine item name with the owning Finder window's AXDocument
            //    (or ~/Desktop when hovering a named desktop item).
            if resolved.is_none() {
                if let Some(name) = candidate_name {
                    if let Some(base) = ax_window_base_dir(current) {
                        let pb = base.join(&name);
                        if pb.is_dir() {
                            resolved = Some(ResolvedFolder {
                                path: pb,
                                view_hint: "ax_window_name_fallback".into(),
                                used_fallback: true,
                            });
                        }
                    }
                }
            }

            CFRelease(current);
            resolved
        })
    }
}

/// Diagnostic helper: walks the Accessibility hierarchy above a screen point and
/// returns a compact description of each ancestor. Used by hover debug logging.
pub fn debug_element_at(point: ScreenPoint) -> String {
    if !is_accessibility_trusted() {
        return "not accessibility-trusted".to_string();
    }
    unsafe {
        let sys = AXUIElementCreateSystemWide();
        if sys.is_null() {
            return "no system-wide AX element".to_string();
        }
        let mut hit: AXUIElementRef = ptr::null();
        let err = AXUIElementCopyElementAtPosition(sys, point.x as f32, point.y as f32, &mut hit);
        CFRelease(sys);
        if err != K_AX_ERROR_SUCCESS || hit.is_null() {
            return format!("AXUIElementCopyElementAtPosition err={err}");
        }
        let mut current = hit;
        let mut parts: Vec<String> = Vec::new();
        for depth in 0..12 {
            let role = ax_attr_string(current, "AXRole").unwrap_or_default();
            let subrole = ax_attr_string(current, "AXSubrole").unwrap_or_default();
            let title = ax_attr_string(current, "AXTitle").unwrap_or_default();
            let desc = ax_attr_string(current, "AXDescription").unwrap_or_default();
            let value = ax_attr_string(current, "AXValue").unwrap_or_default();
            let url = ax_attr_string(current, "AXURL").unwrap_or_default();
            parts.push(format!(
                "d{depth}[role={role} subrole={subrole} title={title} desc={desc} value={value} url={url}]"
            ));
            match ax_parent(current) {
                Some(parent) => {
                    CFRelease(current);
                    current = parent;
                }
                None => break,
            }
        }
        CFRelease(current);
        parts.join(" <- ")
    }
}

unsafe fn objc_cls(name: &str) -> Id {
    let c = CString::new(name).unwrap_or_default();
    objc_getClass(c.as_ptr())
}

unsafe fn objc_sel(name: &str) -> Sel {
    let c = CString::new(name).unwrap_or_default();
    sel_registerName(c.as_ptr())
}

unsafe fn msg_id0(obj: Id, s: &str) -> Id {
    let f: extern "C" fn(Id, Sel) -> Id = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s))
}

unsafe fn msg_id1(obj: Id, s: &str, a: Id) -> Id {
    let f: extern "C" fn(Id, Sel, Id) -> Id = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), a)
}

unsafe fn msg_void_id(obj: Id, s: &str, a: Id) {
    let f: extern "C" fn(Id, Sel, Id) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), a)
}

unsafe fn msg_id_f64(obj: Id, s: &str, v: f64) -> Id {
    let f: extern "C" fn(Id, Sel, f64) -> Id = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), v)
}

unsafe fn msg_id_rgba(obj: Id, s: &str, r: f64, g: f64, b: f64, a: f64) -> Id {
    let f: extern "C" fn(Id, Sel, f64, f64, f64, f64) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), r, g, b, a)
}

unsafe fn msg_void_bool(obj: Id, s: &str, a: bool) {
    let f: extern "C" fn(Id, Sel, bool) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), a)
}

unsafe fn msg_void_isize(obj: Id, s: &str, a: isize) {
    let f: extern "C" fn(Id, Sel, isize) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), a);
}

unsafe fn msg_void_rect(obj: Id, s: &str, r: CGRect) {
    let f: extern "C" fn(Id, Sel, CGRect) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), r);
}

unsafe fn msg_void_point(obj: Id, s: &str, p: CGPoint) {
    let f: extern "C" fn(Id, Sel, CGPoint) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), p);
}

unsafe fn msg_void_rect_display(obj: Id, r: CGRect, display: bool) {
    let f: extern "C" fn(Id, Sel, CGRect, bool) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel("setFrame:display:"), r, display);
}

unsafe fn msg_id_f64_f64(obj: Id, s: &str, a: f64, b: f64) -> Id {
    let f: extern "C" fn(Id, Sel, f64, f64) -> Id = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), a, b)
}

unsafe fn msg_void_f64(obj: Id, s: &str, v: f64) {
    let f: extern "C" fn(Id, Sel, f64) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), v);
}

unsafe fn msg_void_usize(obj: Id, s: &str, v: usize) {
    let f: extern "C" fn(Id, Sel, usize) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), v);
}

unsafe fn msg_bool0(obj: Id, s: &str) -> bool {
    let f: extern "C" fn(Id, Sel) -> bool = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s))
}

unsafe fn msg_isize0(obj: Id, s: &str) -> isize {
    let f: extern "C" fn(Id, Sel) -> isize = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s))
}

unsafe fn msg_id_size(obj: Id, s: &str, sz: CGSize) {
    let f: extern "C" fn(Id, Sel, CGSize) = std::mem::transmute(objc_msgSend as *const ());
    f(obj, objc_sel(s), sz);
}

unsafe fn msg_string_to_rust(ns_str: Id) -> String {
    if ns_str.is_null() {
        return String::new();
    }
    let f: extern "C" fn(Id, Sel) -> *const c_char = std::mem::transmute(objc_msgSend as *const ());
    let cstr = f(ns_str, objc_sel("UTF8String"));
    if cstr.is_null() {
        return String::new();
    }
    CStr::from_ptr(cstr).to_string_lossy().into_owned()
}

unsafe fn nscolor(r: f64, g: f64, b: f64, a: f64) -> Id {
    let cls = objc_cls("NSColor");
    msg_id_rgba(cls, "colorWithCalibratedRed:green:blue:alpha:", r, g, b, a)
}

unsafe fn nscolor_cg(r: f64, g: f64, b: f64, a: f64) -> Id {
    let c = nscolor(r, g, b, a);
    if c.is_null() {
        ptr::null_mut()
    } else {
        msg_id0(c, "CGColor")
    }
}

/// Auto-detects whether macOS is currently in Dark Mode.
pub fn is_dark_mode() -> bool {
    with_autorelease_pool(|| unsafe {
        let app_cls = objc_cls("NSApplication");
        if !app_cls.is_null() {
            let app = msg_id0(app_cls, "sharedApplication");
            if !app.is_null() {
                let eff = msg_id0(app, "effectiveAppearance");
                if !eff.is_null() {
                    let name = msg_string_to_rust(msg_id0(eff, "name"));
                    if name.contains("Dark") {
                        return true;
                    }
                    if name.contains("Aqua") && !name.contains("Dark") {
                        // Still double-check AppleInterfaceStyle in case a headless
                        // accessory process defaults to Aqua.
                        let ud_cls = objc_cls("NSUserDefaults");
                        if !ud_cls.is_null() {
                            let ud = msg_id0(ud_cls, "standardUserDefaults");
                            if !ud.is_null() {
                                let style = msg_string_to_rust(msg_id1(
                                    ud,
                                    "stringForKey:",
                                    nsstring("AppleInterfaceStyle"),
                                ));
                                if style.eq_ignore_ascii_case("Dark") {
                                    return true;
                                }
                            }
                        }
                        return false;
                    }
                }
            }
        }
        let ud_cls = objc_cls("NSUserDefaults");
        if !ud_cls.is_null() {
            let ud = msg_id0(ud_cls, "standardUserDefaults");
            if !ud.is_null() {
                let style = msg_string_to_rust(msg_id1(
                    ud,
                    "stringForKey:",
                    nsstring("AppleInterfaceStyle"),
                ));
                return style.eq_ignore_ascii_case("Dark");
            }
        }
        false
    })
}

/// Respects macOS "Reduce motion" accessibility preference.
pub fn is_reduced_motion() -> bool {
    with_autorelease_pool(|| unsafe {
        let ws_cls = objc_cls("NSWorkspace");
        if ws_cls.is_null() {
            return false;
        }
        let ws = msg_id0(ws_cls, "sharedWorkspace");
        if ws.is_null() {
            return false;
        }
        msg_bool0(ws, "accessibilityDisplayShouldReduceMotion")
    })
}

/// Explicit RGB theme palette so text/background contrast is always guaranteed
/// regardless of AppKit's cached `NSAppearance` in accessory daemon processes.
#[derive(Clone, Copy)]
struct ThemePalette {
    is_dark: bool,
    bg: (f64, f64, f64, f64),
    surface: (f64, f64, f64, f64),
    border: (f64, f64, f64, f64),
    divider: (f64, f64, f64, f64),
    title: (f64, f64, f64, f64),
    body: (f64, f64, f64, f64),
    muted: (f64, f64, f64, f64),
    accent_text: (f64, f64, f64, f64),
}

impl ThemePalette {
    fn current() -> Self {
        Self::for_mode("auto", None)
    }

    fn for_mode(mode: &str, accent_rgb: Option<(f64, f64, f64)>) -> Self {
        let dark = match mode {
            "dark" => true,
            "light" => false,
            _ => is_dark_mode(),
        };
        if dark {
            let at = accent_rgb
                .map(|(r, g, b)| (r.max(0.35), g.max(0.35), b.max(0.35), 1.0))
                .unwrap_or((0.941, 0.624, 0.380, 1.0));
            Self {
                is_dark: true,
                bg: (0.094, 0.102, 0.090, 0.97),     // #181A17
                surface: (0.133, 0.145, 0.125, 1.0), // #222520
                border: (0.235, 0.251, 0.220, 1.0),  // #3C4038
                divider: (0.188, 0.200, 0.176, 1.0), // #30332D
                title: (0.957, 0.945, 0.914, 1.0),   // #F4F1E9
                body: (0.835, 0.839, 0.808, 1.0),    // #D5D6CE
                muted: (0.616, 0.624, 0.584, 1.0),   // #9D9F95
                accent_text: at,
            }
        } else {
            let at = accent_rgb
                .map(|(r, g, b)| (r * 0.9, g * 0.9, b * 0.9, 1.0))
                .unwrap_or((0.765, 0.310, 0.067, 1.0));
            Self {
                is_dark: false,
                bg: (1.0, 1.0, 1.0, 0.99),           // #FFFFFF
                surface: (0.980, 0.982, 0.985, 1.0), // #FAFAFB
                border: (0.816, 0.824, 0.843, 1.0),  // #D0D2D7
                divider: (0.910, 0.914, 0.925, 1.0), // #E8E9EC
                title: (0.090, 0.094, 0.106, 1.0),   // #17181B
                body: (0.208, 0.216, 0.235, 1.0),    // #35373C
                muted: (0.435, 0.447, 0.478, 1.0),   // #6F727A
                accent_text: at,
            }
        }
    }
}

/// Live visual customization settings for `MacPanelPeekRenderer`.
#[derive(Debug, Clone)]
pub struct PeekStyle {
    pub width: f64,
    pub max_height: f64,
    pub font_scale: f64,
    pub corner_radius: f64,
    pub show_arrow: bool,
    pub theme: String,
    pub accent_rgb: Option<(f64, f64, f64)>,
}

impl Default for PeekStyle {
    fn default() -> Self {
        Self {
            width: 384.0,
            max_height: 316.0,
            font_scale: 1.0,
            corner_radius: 13.0,
            show_arrow: true,
            theme: "auto".to_string(),
            accent_rgb: None,
        }
    }
}

/// Applies the Motion Atlas cubic-bezier `(0.2, 0.78, 0.18, 1.0)` easing on an `NSAnimationContext`.
unsafe fn begin_native_anim(duration_s: f64) {
    let ctx_cls = objc_cls("NSAnimationContext");
    if ctx_cls.is_null() {
        return;
    }
    let f_void0: extern "C" fn(Id, Sel) = std::mem::transmute(objc_msgSend as *const ());
    f_void0(ctx_cls, objc_sel("beginGrouping"));
    let ctx = msg_id0(ctx_cls, "currentContext");
    if !ctx.is_null() {
        let d = if is_reduced_motion() {
            duration_s.min(0.04)
        } else {
            duration_s
        };
        msg_void_f64(ctx, "setDuration:", d);
        msg_void_bool(ctx, "setAllowsImplicitAnimation:", true);
        let tf_cls = objc_cls("CAMediaTimingFunction");
        if !tf_cls.is_null() {
            let f_tf: extern "C" fn(Id, Sel, f32, f32, f32, f32) -> Id =
                std::mem::transmute(objc_msgSend as *const ());
            let tf = f_tf(
                tf_cls,
                objc_sel("functionWithControlPoints::::"),
                0.2,
                0.78,
                0.18,
                1.0,
            );
            if !tf.is_null() {
                msg_void_id(ctx, "setTimingFunction:", tf);
            }
        }
    }
}

unsafe fn end_native_anim() {
    let ctx_cls = objc_cls("NSAnimationContext");
    if !ctx_cls.is_null() {
        let f_void0: extern "C" fn(Id, Sel) = std::mem::transmute(objc_msgSend as *const ());
        f_void0(ctx_cls, objc_sel("endGrouping"));
    }
}

unsafe fn animator_of(obj: Id) -> Id {
    let anim = msg_id0(obj, "animator");
    if anim.is_null() { obj } else { anim }
}

unsafe fn apply_panel_appearance(panel: Id, is_dark: bool) {
    let app_cls = objc_cls("NSAppearance");
    if app_cls.is_null() {
        return;
    }
    let name = if is_dark {
        "NSAppearanceNameDarkAqua"
    } else {
        "NSAppearanceNameAqua"
    };
    let ap = msg_id1(app_cls, "appearanceNamed:", nsstring(name));
    if !ap.is_null() {
        msg_void_id(panel, "setAppearance:", ap);
    }
}

unsafe fn quartz_to_appkit_rect(
    anchor: ScreenPoint,
    width: f64,
    height: f64,
    dx: f64,
    dy: f64,
) -> (f64, f64, CGRect) {
    let main_bounds = CGDisplayBounds(CGMainDisplayID());
    let main_h = if main_bounds.size.height > 0.0 {
        main_bounds.size.height
    } else {
        900.0
    };
    let cursor_pt = CGPoint {
        x: anchor.x as f64,
        y: anchor.y as f64,
    };
    let mut disp_id: u32 = 0;
    let mut disp_count: u32 = 0;
    let screen = if CGGetDisplaysWithPoint(cursor_pt, 1, &mut disp_id, &mut disp_count) == 0
        && disp_count > 0
    {
        CGDisplayBounds(disp_id)
    } else {
        main_bounds
    };
    let min_x = screen.origin.x + 10.0;
    let max_x = (screen.origin.x + screen.size.width - width - 10.0).max(min_x);
    let x = (cursor_pt.x + dx).clamp(min_x, max_x);

    let screen_top_appkit = main_h - screen.origin.y;
    let screen_bottom_appkit = main_h - (screen.origin.y + screen.size.height);
    let desired_top_y = main_h - (cursor_pt.y + dy);
    let min_top_y = screen_bottom_appkit + height + 10.0;
    let max_top_y = (screen_top_appkit - 10.0).max(min_top_y);
    let top_y = desired_top_y.clamp(min_top_y, max_top_y);

    // Quartz top-left rect for hit-testing (`is_cursor_inside`)
    let quartz_top = main_h - top_y;
    let qrect = CGRect {
        origin: CGPoint { x, y: quartz_top },
        size: CGSize { width, height },
    };
    (x, top_y, qrect)
}

const PEEK_WIDTH: f64 = 384.0;
const PEEK_ARROW_W: f64 = 11.0;
const PEEK_ARROW_H: f64 = 18.0;
const PEEK_SHADOW_PAD: f64 = 8.0;
const PEEK_MIN_HEIGHT: f64 = 128.0;
const PEEK_MAX_BODY_CHARS: usize = 4000;
const PEEK_PAD: f64 = 18.0;

#[derive(Clone, Copy)]
struct PanelHandles {
    panel: usize,
    content: usize,
    bubble_layer: usize,
    title: usize,
    meta: usize,
    divider: usize,
    image_view: usize,
    scroll: usize,
    text_view: usize,
    footer: usize,
    scroll_hint: usize,
    visible: bool,
    scrollable: bool,
    hide_at: Option<std::time::Instant>,
    quartz_rect: CGRect,
}

impl Default for PanelHandles {
    fn default() -> Self {
        Self {
            panel: 0,
            content: 0,
            bubble_layer: 0,
            title: 0,
            meta: 0,
            divider: 0,
            image_view: 0,
            scroll: 0,
            text_view: 0,
            footer: 0,
            scroll_hint: 0,
            visible: false,
            scrollable: false,
            hide_at: None,
            quartz_rect: CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 0.0,
                    height: 0.0,
                },
            },
        }
    }
}

/// Builds a rounded speech-bubble `CGPath` with a crisp triangular pointer tail
/// on the left edge (or right edge when `arrow_right` is true).
unsafe fn build_speech_bubble_path(
    width: f64,
    height: f64,
    arrow_y_center: f64,
    arrow_right: bool,
    show_arrow: bool,
    corner_radius: f64,
) -> *mut c_void {
    let p = CGPathCreateMutable();
    let r = corner_radius.clamp(6.0, 22.0);
    let sp = PEEK_SHADOW_PAD;
    let arrow_w = if show_arrow { PEEK_ARROW_W } else { 0.0 };
    let left = if arrow_right { sp } else { sp + arrow_w };
    let right = if arrow_right {
        width - sp - arrow_w
    } else {
        width - sp
    };
    let bottom = sp;
    let top = height - sp;
    let half_a = PEEK_ARROW_H * 0.5;
    let ay = arrow_y_center.clamp(bottom + r + half_a + 2.0, top - r - half_a - 2.0);

    // Start at top-left after corner arc, trace clockwise in AppKit bottom-left coords.
    CGPathMoveToPoint(p, ptr::null(), left + r, top);
    CGPathAddLineToPoint(p, ptr::null(), right - r, top);
    CGPathAddArcToPoint(p, ptr::null(), right, top, right, top - r, r);

    if show_arrow && arrow_right {
        CGPathAddLineToPoint(p, ptr::null(), right, ay + half_a);
        CGPathAddLineToPoint(p, ptr::null(), right + arrow_w, ay);
        CGPathAddLineToPoint(p, ptr::null(), right, ay - half_a);
    }

    CGPathAddLineToPoint(p, ptr::null(), right, bottom + r);
    CGPathAddArcToPoint(p, ptr::null(), right, bottom, right - r, bottom, r);
    CGPathAddLineToPoint(p, ptr::null(), left + r, bottom);
    CGPathAddArcToPoint(p, ptr::null(), left, bottom, left, bottom + r, r);

    if show_arrow && !arrow_right {
        CGPathAddLineToPoint(p, ptr::null(), left, ay - half_a);
        CGPathAddLineToPoint(p, ptr::null(), left - arrow_w, ay);
        CGPathAddLineToPoint(p, ptr::null(), left, ay + half_a);
    }

    CGPathAddLineToPoint(p, ptr::null(), left, top - r);
    CGPathAddArcToPoint(p, ptr::null(), left, top, left + r, top, r);
    CGPathCloseSubpath(p);
    p
}

/// Appends a styled segment into an `NSMutableAttributedString`.
unsafe fn append_attr_text(mas: Id, text: &str, font: Id, color: Id, para_style: Id) {
    if text.is_empty() {
        return;
    }
    let dict = msg_id0(objc_cls("NSMutableDictionary"), "dictionary");
    let set_obj: extern "C" fn(Id, Sel, Id, Id) = std::mem::transmute(objc_msgSend as *const ());
    if !font.is_null() {
        set_obj(
            dict,
            objc_sel("setObject:forKey:"),
            font,
            nsstring("NSFont"),
        );
    }
    if !color.is_null() {
        set_obj(
            dict,
            objc_sel("setObject:forKey:"),
            color,
            nsstring("NSColor"),
        );
    }
    if !para_style.is_null() {
        set_obj(
            dict,
            objc_sel("setObject:forKey:"),
            para_style,
            nsstring("NSParagraphStyle"),
        );
    }
    let raw = msg_id0(objc_cls("NSAttributedString"), "alloc");
    let init_f: extern "C" fn(Id, Sel, Id, Id) -> Id =
        std::mem::transmute(objc_msgSend as *const ());
    let attr_str = init_f(
        raw,
        objc_sel("initWithString:attributes:"),
        nsstring(text),
        dict,
    );
    if !attr_str.is_null() {
        msg_void_id(mas, "appendAttributedString:", attr_str);
    }
}

unsafe fn make_para_style(line_spacing: f64, paragraph_spacing: f64) -> Id {
    let cls = objc_cls("NSMutableParagraphStyle");
    let ps = msg_id0(msg_id0(cls, "alloc"), "init");
    if !ps.is_null() {
        msg_void_f64(ps, "setLineSpacing:", line_spacing);
        msg_void_f64(ps, "setParagraphSpacing:", paragraph_spacing);
    }
    ps
}

/// Parses structured Markdown/plain body into `(heading, body)` pairs so the
/// speech-bubble tooltip renders bold section labels matching the reference design.
fn parse_tooltip_sections(payload: &PeekCardPayload) -> Vec<(Option<String>, String)> {
    let mut sections: Vec<(Option<String>, String)> = Vec::new();
    let sum = payload.summary.trim();
    if !sum.is_empty() {
        sections.push((Some("Original Purpose".to_string()), sum.to_string()));
    }
    if let Some(body) = &payload.body_preview {
        let mut cur_heading: Option<String> = None;
        let mut cur_lines: Vec<String> = Vec::new();
        let flush = |h: &mut Option<String>,
                     lines: &mut Vec<String>,
                     out: &mut Vec<(Option<String>, String)>| {
            let text = lines.join("\n").trim().to_string();
            if !text.is_empty() || h.is_some() {
                if !text.is_empty() {
                    out.push((h.take(), text));
                } else {
                    *h = None;
                }
            }
            lines.clear();
        };
        let mut clipped = body.trim().to_string();
        if clipped.chars().count() > PEEK_MAX_BODY_CHARS {
            clipped = clipped
                .chars()
                .take(PEEK_MAX_BODY_CHARS)
                .collect::<String>();
            clipped.push_str("\n… (open Quick Note for full text)");
        }
        for raw_line in clipped.lines() {
            let t = raw_line.trim();
            if let Some(h) = t.strip_prefix('#') {
                let heading = h.trim_start_matches('#').trim();
                if !heading.is_empty() {
                    flush(&mut cur_heading, &mut cur_lines, &mut sections);
                    cur_heading = Some(heading.to_string());
                    continue;
                }
            }
            if t.starts_with("**") && t.ends_with("**") && t.len() > 4 {
                let heading = t[2..t.len() - 2].trim_end_matches(':').trim();
                if !heading.is_empty() && heading.len() <= 40 {
                    flush(&mut cur_heading, &mut cur_lines, &mut sections);
                    cur_heading = Some(heading.to_string());
                    continue;
                }
            }
            if t.is_empty() {
                if !cur_lines.is_empty() {
                    cur_lines.push(String::new());
                }
            } else {
                cur_lines.push(t.to_string());
            }
        }
        // If body had no explicit heading, label it cleanly if tasks exist, else "Notes".
        if cur_heading.is_none() && !cur_lines.is_empty() {
            let has_tasks = cur_lines.iter().any(|l| {
                l.starts_with("- [ ]") || l.starts_with("- [x]") || l.starts_with("- [X]")
            });
            cur_heading = Some(if has_tasks {
                "Next Steps".to_string()
            } else if sum.is_empty() {
                "Original Purpose".to_string()
            } else {
                "Notes".to_string()
            });
        }
        flush(&mut cur_heading, &mut cur_lines, &mut sections);
    }
    if !payload.family_lines.is_empty() {
        let heading = match &payload.family_label {
            Some(lbl) => format!("Version Family · {lbl}"),
            None => "Version Family".to_string(),
        };
        sections.push((Some(heading), payload.family_lines.join("\n")));
    }
    for (h, b) in &payload.extra_sections {
        if !b.trim().is_empty() {
            sections.push((Some(h.clone()), b.trim().to_string()));
        }
    }
    if sections.is_empty() {
        sections.push((
            Some("Original Purpose".to_string()),
            "No summary yet. Right-click → Edit FolderNote to add one.".to_string(),
        ));
    }
    sections
}

fn estimate_wrapped_lines(text: &str, chars_per_line: usize) -> usize {
    let cpl = chars_per_line.max(16);
    text.split('\n')
        .map(|line| {
            let len = line.chars().count();
            if len == 0 { 1 } else { (len + cpl - 1) / cpl }
        })
        .sum::<usize>()
        .max(1)
}

/// Lightweight non-activating floating `NSPanel` speech-bubble Peek Card renderer.
/// - Crisp macOS callout bubble with triangular pointer tail (auto-flips at screen edge).
/// - Auto-detects macOS Dark / Light mode on every reveal (never white-on-white).
/// - Bold section typography (**Original Purpose**, **Progress**, **Next Steps**, **Version Family**).
/// - Uses Motion Atlas cubic-bezier `(0.2, 0.78, 0.18, 1.0)` enter/exit/glide animations.
/// - Caps visible height and becomes vertically scrollable (`NSScrollView` + `NSTextView`)
///   when content overflows.
pub struct MacPanelPeekRenderer {
    handles: std::sync::Mutex<PanelHandles>,
    style: std::sync::Mutex<PeekStyle>,
}

unsafe impl Send for MacPanelPeekRenderer {}
unsafe impl Sync for MacPanelPeekRenderer {}

impl MacPanelPeekRenderer {
    pub fn new() -> Self {
        Self {
            handles: std::sync::Mutex::new(PanelHandles::default()),
            style: std::sync::Mutex::new(PeekStyle::default()),
        }
    }

    pub fn set_style(&self, style: PeekStyle) {
        if let Ok(mut s) = self.style.lock() {
            *s = style;
        }
    }

    /// Completes any pending smooth fade-out `orderOut:` on the main thread.
    pub fn tick_animations(&self) {
        let panel_to_hide = {
            let mut g = self.handles.lock().unwrap();
            if let Some(deadline) = g.hide_at {
                if std::time::Instant::now() >= deadline {
                    g.hide_at = None;
                    if !g.visible && g.panel != 0 {
                        Some(g.panel)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        };
        if let Some(panel_val) = panel_to_hide {
            with_autorelease_pool(|| unsafe {
                let f: extern "C" fn(Id, Sel, Id) = std::mem::transmute(objc_msgSend as *const ());
                f(panel_val as Id, objc_sel("orderOut:"), ptr::null_mut());
            });
        }
    }

    /// Returns `true` when the card is visible, scrollable, and `point` is inside its
    /// bounds (expanded by `margin` px so moving from a folder icon onto the card keeps it open).
    pub fn is_cursor_inside(&self, point: ScreenPoint, margin: f64) -> bool {
        let g = self.handles.lock().unwrap();
        if !g.visible || !g.scrollable {
            return false;
        }
        let r = g.quartz_rect;
        let x = point.x as f64;
        let y = point.y as f64;
        x >= r.origin.x - margin
            && x <= r.origin.x + r.size.width + margin
            && y >= r.origin.y - margin
            && y <= r.origin.y + r.size.height + margin
    }

    unsafe fn make_label(text: &str, frame: CGRect, size: f64, bold: bool) -> Id {
        let field_cls = objc_cls("NSTextField");
        let label = msg_id1(field_cls, "labelWithString:", nsstring(text));
        if label.is_null() {
            return label;
        }
        msg_void_rect(label, "setFrame:", frame);
        let font_cls = objc_cls("NSFont");
        let font = if bold {
            msg_id_f64(font_cls, "boldSystemFontOfSize:", size)
        } else {
            msg_id_f64(font_cls, "systemFontOfSize:", size)
        };
        if !font.is_null() {
            msg_void_id(label, "setFont:", font);
        }
        msg_void_isize(label, "setLineBreakMode:", 4 /* truncating tail */);
        msg_void_bool(label, "setUsesSingleLineMode:", true);
        msg_void_bool(label, "setBezeled:", false);
        msg_void_bool(label, "setDrawsBackground:", false);
        label
    }

    unsafe fn make_box_view(frame: CGRect) -> Id {
        let cls = objc_cls("NSView");
        let raw = msg_id0(cls, "alloc");
        let init_f: extern "C" fn(Id, Sel, CGRect) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let v = init_f(raw, objc_sel("initWithFrame:"), frame);
        if !v.is_null() {
            msg_void_bool(v, "setWantsLayer:", true);
        }
        v
    }

    unsafe fn ensure_handles(&self) -> PanelHandles {
        let mut guard = self.handles.lock().unwrap();
        if guard.panel != 0 {
            return *guard;
        }
        let panel_cls = objc_cls("NSPanel");
        if panel_cls.is_null() {
            return *guard;
        }
        let rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: PEEK_WIDTH,
                height: PEEK_MIN_HEIGHT,
            },
        };
        let raw = msg_id0(panel_cls, "alloc");
        let init_f: extern "C" fn(Id, Sel, CGRect, usize, usize, bool) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        // Borderless (0) | NSWindowStyleMaskNonactivatingPanel (1 << 7)
        let panel = init_f(
            raw,
            objc_sel("initWithContentRect:styleMask:backing:defer:"),
            rect,
            1 << 7,
            2, // NSBackingStoreBuffered
            false,
        );
        if panel.is_null() {
            return *guard;
        }
        msg_void_isize(panel, "setLevel:", 25); // NSStatusWindowLevel
        msg_void_usize(
            panel,
            "setCollectionBehavior:",
            (1 << 0) | (1 << 3) | (1 << 8),
        );
        msg_void_bool(panel, "setFloatingPanel:", true);
        msg_void_bool(panel, "setIgnoresMouseEvents:", true);
        msg_void_bool(panel, "setOpaque:", false);
        msg_void_bool(panel, "setHasShadow:", false); // CAShapeLayer draws crisp contour shadow
        msg_void_bool(panel, "setHidesOnDeactivate:", false);
        msg_void_bool(panel, "setReleasedWhenClosed:", false);
        msg_void_f64(panel, "setAlphaValue:", 0.0);
        let clear = msg_id0(objc_cls("NSColor"), "clearColor");
        if !clear.is_null() {
            msg_void_id(panel, "setBackgroundColor:", clear);
        }

        let content = msg_id0(panel, "contentView");
        let mut bubble_layer: Id = ptr::null_mut();
        if !content.is_null() {
            msg_void_bool(content, "setWantsLayer:", true);
            let root_layer = msg_id0(content, "layer");
            let shape_cls = objc_cls("CAShapeLayer");
            if !root_layer.is_null() && !shape_cls.is_null() {
                bubble_layer = msg_id0(shape_cls, "layer");
                if !bubble_layer.is_null() {
                    let f_f64: extern "C" fn(Id, Sel, f64) =
                        std::mem::transmute(objc_msgSend as *const ());
                    f_f64(bubble_layer, objc_sel("setLineWidth:"), 1.0);
                    msg_id_size(
                        bubble_layer,
                        "setShadowOffset:",
                        CGSize {
                            width: 0.0,
                            height: -2.0,
                        },
                    );
                    f_f64(bubble_layer, objc_sel("setShadowRadius:"), 5.0);
                    let f_f32: extern "C" fn(Id, Sel, f32) =
                        std::mem::transmute(objc_msgSend as *const ());
                    f_f32(bubble_layer, objc_sel("setShadowOpacity:"), 0.16);
                    msg_void_id(root_layer, "addSublayer:", bubble_layer);
                }
            }
        }

        let divider = Self::make_box_view(CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: 100.0,
                height: 1.0,
            },
        });
        let title = Self::make_label(
            "Project: FolderNote",
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 280.0,
                    height: 22.0,
                },
            },
            13.5,
            false,
        );
        let meta = Self::make_label(
            "",
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 120.0,
                    height: 16.0,
                },
            },
            10.5,
            false,
        );
        msg_void_isize(meta, "setAlignment:", 2 /* right */);
        let footer = Self::make_label(
            "",
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 240.0,
                    height: 15.0,
                },
            },
            10.0,
            false,
        );
        let scroll_hint = Self::make_label(
            "↓ Scroll",
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 64.0,
                    height: 15.0,
                },
            },
            10.0,
            true,
        );
        msg_void_isize(scroll_hint, "setAlignment:", 2 /* right */);

        // Optional native image thumbnail preview (PNG, JPG, GIF, WEBP, HEIC, SVG, TIFF, BMP).
        let iv_cls = objc_cls("NSImageView");
        let init_rect: extern "C" fn(Id, Sel, CGRect) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let image_view = init_rect(
            msg_id0(iv_cls, "alloc"),
            objc_sel("initWithFrame:"),
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 320.0,
                    height: 140.0,
                },
            },
        );
        msg_void_usize(
            image_view,
            "setImageScaling:",
            0, /* NSImageScaleProportionallyDown */
        );
        msg_void_bool(image_view, "setWantsLayer:", true);
        let iv_layer = msg_id0(image_view, "layer");
        if !iv_layer.is_null() {
            msg_void_f64(iv_layer, "setCornerRadius:", 8.0);
            msg_void_bool(iv_layer, "setMasksToBounds:", true);
        }
        msg_void_bool(image_view, "setHidden:", true);

        // Scrollable rich-text body (`NSScrollView` + `NSTextView` with `NSAttributedString`).
        let sv_cls = objc_cls("NSScrollView");
        let scroll = init_rect(
            msg_id0(sv_cls, "alloc"),
            objc_sel("initWithFrame:"),
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 320.0,
                    height: 60.0,
                },
            },
        );
        msg_void_bool(scroll, "setHasVerticalScroller:", true);
        msg_void_bool(scroll, "setHasHorizontalScroller:", false);
        msg_void_bool(scroll, "setAutohidesScrollers:", true);
        msg_void_bool(scroll, "setDrawsBackground:", false);
        msg_void_isize(scroll, "setBorderType:", 0 /* NSNoBorder */);

        let text_view = init_rect(
            msg_id0(objc_cls("NSTextView"), "alloc"),
            objc_sel("initWithFrame:"),
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: 320.0,
                    height: 60.0,
                },
            },
        );
        msg_void_bool(text_view, "setEditable:", false);
        msg_void_bool(text_view, "setSelectable:", false);
        msg_void_bool(text_view, "setDrawsBackground:", false);
        msg_void_bool(text_view, "setVerticallyResizable:", true);
        msg_void_bool(text_view, "setHorizontallyResizable:", false);
        msg_id_size(
            text_view,
            "setTextContainerInset:",
            CGSize {
                width: 0.0,
                height: 2.0,
            },
        );
        let tc = msg_id0(text_view, "textContainer");
        if !tc.is_null() {
            let f_f64: extern "C" fn(Id, Sel, f64) = std::mem::transmute(objc_msgSend as *const ());
            f_f64(tc, objc_sel("setLineFragmentPadding:"), 0.0);
            msg_void_bool(tc, "setWidthTracksTextView:", true);
        }
        msg_void_id(scroll, "setDocumentView:", text_view);

        for v in [
            divider,
            title,
            meta,
            image_view,
            scroll,
            footer,
            scroll_hint,
        ] {
            if !v.is_null() && !content.is_null() {
                msg_void_id(content, "addSubview:", v);
            }
        }

        guard.panel = panel as usize;
        guard.content = content as usize;
        guard.bubble_layer = bubble_layer as usize;
        guard.title = title as usize;
        guard.meta = meta as usize;
        guard.divider = divider as usize;
        guard.image_view = image_view as usize;
        guard.scroll = scroll as usize;
        guard.text_view = text_view as usize;
        guard.footer = footer as usize;
        guard.scroll_hint = scroll_hint as usize;
        *guard
    }

    unsafe fn apply_theme(h: PanelHandles, pal: ThemePalette) {
        let panel = h.panel as Id;
        apply_panel_appearance(panel, pal.is_dark);

        let bubble = h.bubble_layer as Id;
        if !bubble.is_null() {
            msg_void_id(
                bubble,
                "setFillColor:",
                nscolor_cg(pal.bg.0, pal.bg.1, pal.bg.2, pal.bg.3),
            );
            msg_void_id(
                bubble,
                "setStrokeColor:",
                nscolor_cg(pal.border.0, pal.border.1, pal.border.2, pal.border.3),
            );
            msg_void_id(
                bubble,
                "setShadowColor:",
                nscolor_cg(0.0, 0.0, 0.0, if pal.is_dark { 0.55 } else { 0.22 }),
            );
            let f_f32: extern "C" fn(Id, Sel, f32) = std::mem::transmute(objc_msgSend as *const ());
            f_f32(
                bubble,
                objc_sel("setShadowOpacity:"),
                if pal.is_dark { 0.55 } else { 0.20 },
            );
        }
        let div_layer = msg_id0(h.divider as Id, "layer");
        if !div_layer.is_null() {
            msg_void_id(
                div_layer,
                "setBackgroundColor:",
                nscolor_cg(pal.divider.0, pal.divider.1, pal.divider.2, pal.divider.3),
            );
        }
        msg_void_id(
            h.meta as Id,
            "setTextColor:",
            nscolor(
                pal.accent_text.0,
                pal.accent_text.1,
                pal.accent_text.2,
                pal.accent_text.3,
            ),
        );
        msg_void_id(
            h.footer as Id,
            "setTextColor:",
            nscolor(pal.muted.0, pal.muted.1, pal.muted.2, pal.muted.3),
        );
        msg_void_id(
            h.scroll_hint as Id,
            "setTextColor:",
            nscolor(
                pal.accent_text.0,
                pal.accent_text.1,
                pal.accent_text.2,
                pal.accent_text.3,
            ),
        );
        msg_void_isize(
            h.scroll as Id,
            "setScrollerKnobStyle:",
            if pal.is_dark { 2 } else { 1 },
        );
    }
}

impl Default for MacPanelPeekRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl NativePeekRenderer for MacPanelPeekRenderer {
    fn show(&self, payload: &PeekCardPayload, anchor: ScreenPoint) {
        with_autorelease_pool(|| unsafe {
            let h = self.ensure_handles();
            if h.panel == 0 {
                return;
            }
            let st = self.style.lock().unwrap().clone();
            let peek_w = st.width.clamp(280.0, 560.0);
            let peek_max_h = st.max_height.clamp(160.0, 520.0);
            let fscale = st.font_scale.clamp(0.85, 1.35);
            let arrow_w = if st.show_arrow { PEEK_ARROW_W } else { 0.0 };
            let pal = ThemePalette::for_mode(&st.theme, st.accent_rgb);
            Self::apply_theme(h, pal);

            let panel = h.panel as Id;
            let set_label = |label: usize, text: &str| {
                if label != 0 {
                    msg_void_id(label as Id, "setStringValue:", nsstring(text));
                }
            };

            let font_cls = objc_cls("NSFont");
            let title_bold = msg_id_f64(font_cls, "boldSystemFontOfSize:", 13.5 * fscale);
            let title_reg = msg_id_f64(font_cls, "systemFontOfSize:", 13.5 * fscale);
            let head_bold = msg_id_f64(font_cls, "boldSystemFontOfSize:", 12.5 * fscale);
            let body_reg = if payload.is_code {
                msg_id_f64_f64(
                    font_cls,
                    "monospacedSystemFontOfSize:weight:",
                    11.2 * fscale,
                    0.0,
                )
            } else {
                msg_id_f64(font_cls, "systemFontOfSize:", 12.2 * fscale)
            };
            let fam_font = msg_id_f64(font_cls, "systemFontOfSize:", 11.5 * fscale);
            let title_col = nscolor(pal.title.0, pal.title.1, pal.title.2, pal.title.3);
            let body_col = nscolor(pal.body.0, pal.body.1, pal.body.2, pal.body.3);
            let muted_col = nscolor(pal.muted.0, pal.muted.1, pal.muted.2, pal.muted.3);
            let accent_col = nscolor(
                pal.accent_text.0,
                pal.accent_text.1,
                pal.accent_text.2,
                pal.accent_text.3,
            );

            // Header: custom prefix (e.g. "Image: ", "Code: ", "ZIP: ") or "Project: " / "Family: ".
            let prefix = if let Some(p) = &payload.header_prefix {
                p.as_str()
            } else if !payload.family_lines.is_empty()
                && payload.body_preview.is_none()
                && payload.summary.is_empty()
            {
                "Family: "
            } else {
                "Project: "
            };

            // Load native image/PDF thumbnail if requested (PNG, JPG, GIF, WEBP, HEIC, SVG, TIFF, BMP, PDF).
            let mut img_h: f64 = 0.0;
            let iv_layer = msg_id0(h.image_view as Id, "layer");
            if let Some(img_path) = &payload.image_path {
                let is_pdf = img_path.to_ascii_lowercase().ends_with(".pdf");
                let ns_img = if is_pdf {
                    load_pdf_thumbnail(img_path, (peek_w - PEEK_PAD * 2.0).max(220.0), 190.0)
                } else {
                    let img = msg_id1(
                        msg_id0(objc_cls("NSImage"), "alloc"),
                        "initWithContentsOfFile:",
                        nsstring(img_path),
                    );
                    if !img.is_null() {
                        let _ = msg_id0(img, "autorelease");
                    }
                    img
                };
                if !ns_img.is_null() {
                    msg_void_id(h.image_view as Id, "setImage:", ns_img);
                    if !iv_layer.is_null() {
                        if is_pdf {
                            msg_void_id(
                                iv_layer,
                                "setBackgroundColor:",
                                nscolor_cg(1.0, 1.0, 1.0, 1.0),
                            );
                        } else {
                            msg_void_id(iv_layer, "setBackgroundColor:", ptr::null_mut());
                        }
                    }
                    msg_void_bool(h.image_view as Id, "setHidden:", false);
                    img_h = if is_pdf { 184.0 } else { 152.0 };
                } else {
                    msg_void_id(h.image_view as Id, "setImage:", ptr::null_mut());
                    if !iv_layer.is_null() {
                        msg_void_id(iv_layer, "setBackgroundColor:", ptr::null_mut());
                    }
                    msg_void_bool(h.image_view as Id, "setHidden:", true);
                }
            } else {
                msg_void_id(h.image_view as Id, "setImage:", ptr::null_mut());
                if !iv_layer.is_null() {
                    msg_void_id(iv_layer, "setBackgroundColor:", ptr::null_mut());
                }
                msg_void_bool(h.image_view as Id, "setHidden:", true);
            }
            let title_mas = msg_id0(
                msg_id0(objc_cls("NSMutableAttributedString"), "alloc"),
                "init",
            );
            let title_ps = make_para_style(0.0, 0.0);
            append_attr_text(title_mas, prefix, title_bold, title_col, title_ps);
            append_attr_text(title_mas, &payload.title, title_reg, title_col, title_ps);
            msg_void_id(h.title as Id, "setAttributedStringValue:", title_mas);

            // Compact right-aligned status / task badge in header.
            let mut badge_parts: Vec<String> = Vec::new();
            if let Some(st) = &payload.status {
                if !st.trim().is_empty() {
                    badge_parts.push(st.clone());
                }
            }
            if let Some(p) = &payload.task_progress {
                if !p.trim().is_empty() {
                    badge_parts.push(p.clone());
                }
            }
            let badge_line = badge_parts.join(" · ");
            let has_badge = !badge_line.is_empty();
            set_label(h.meta, &badge_line);
            msg_void_bool(h.meta as Id, "setHidden:", !has_badge);

            // Structured rich-text sections inside scrollable NSTextView.
            let sections = parse_tooltip_sections(payload);
            let body_mas = msg_id0(
                msg_id0(objc_cls("NSMutableAttributedString"), "alloc"),
                "init",
            );
            let head_ps = make_para_style(1.0, 2.0);
            let body_ps = make_para_style(2.5, 9.0);
            let mut est_height = 6.0_f64;

            for (i, (heading, text)) in sections.iter().enumerate() {
                let is_family = heading
                    .as_deref()
                    .map(|s| s.starts_with("Version Family"))
                    .unwrap_or(false);
                if let Some(hd) = heading {
                    let h_col = if is_family { accent_col } else { title_col };
                    append_attr_text(body_mas, &format!("{hd}\n"), head_bold, h_col, head_ps);
                    est_height += 19.0;
                }
                let lines = estimate_wrapped_lines(text, 44);
                let suffix = if i + 1 < sections.len() { "\n" } else { "" };
                let use_font = if is_family { fam_font } else { body_reg };
                let use_col = if is_family { muted_col } else { body_col };
                append_attr_text(
                    body_mas,
                    &format!("{text}{suffix}"),
                    use_font,
                    use_col,
                    body_ps,
                );
                est_height += lines as f64 * if is_family { 16.5 } else { 17.5 } + 9.0;
            }

            let tv = h.text_view as Id;
            let text_storage = msg_id0(tv, "textStorage");
            if !text_storage.is_null() {
                msg_void_id(text_storage, "setAttributedString:", body_mas);
            }

            // Footer: tags + stats (clean subtle metadata line).
            let mut foot_parts: Vec<String> = Vec::new();
            if !payload.tags.is_empty() {
                foot_parts.push(
                    payload
                        .tags
                        .iter()
                        .map(|t| format!("#{t}"))
                        .collect::<Vec<_>>()
                        .join(" "),
                );
            }
            if let Some(s) = &payload.stats_line {
                if !s.trim().is_empty() {
                    foot_parts.push(s.clone());
                }
            }
            let foot_line = foot_parts.join("  ·  ");
            let has_footer = !foot_line.is_empty();
            set_label(h.footer, &foot_line);

            // Calculate bubble dimensions (with shadow padding + pointer tail room + optional image).
            let header_h = (36.0 * fscale).max(34.0);
            let footer_h = if has_footer { 24.0 } else { 10.0 };
            let img_block = if img_h > 0.0 { img_h + 10.0 } else { 0.0 };
            let has_text = !payload.summary.trim().is_empty()
                || payload
                    .body_preview
                    .as_deref()
                    .map(|s| !s.trim().is_empty())
                    .unwrap_or(false)
                || !payload.family_lines.is_empty()
                || !payload.extra_sections.is_empty();
            let text_est = if img_h > 0.0 && !has_text {
                0.0
            } else {
                est_height * fscale
            };
            let effective_max_h = if img_h > 0.0 {
                peek_max_h.max(280.0)
            } else {
                peek_max_h
            };
            let natural_panel_h =
                PEEK_SHADOW_PAD * 2.0 + header_h + 10.0 + img_block + text_est + footer_h;
            let desired_panel_h = natural_panel_h.clamp(PEEK_MIN_HEIGHT, effective_max_h);
            let inner_h = desired_panel_h - PEEK_SHADOW_PAD * 2.0;
            let scroll_h = if img_h > 0.0 && !has_text {
                0.0
            } else {
                (inner_h - header_h - 10.0 - img_block - footer_h).max(34.0)
            };
            let is_scrollable = text_est > scroll_h + 6.0;

            // Determine display bounds & whether to flip the arrow to the right edge.
            let main_bounds = CGDisplayBounds(CGMainDisplayID());
            let main_h = if main_bounds.size.height > 0.0 {
                main_bounds.size.height
            } else {
                900.0
            };
            let cursor_pt = CGPoint {
                x: anchor.x as f64,
                y: anchor.y as f64,
            };
            let mut disp_id: u32 = 0;
            let mut disp_count: u32 = 0;
            let screen = if CGGetDisplaysWithPoint(cursor_pt, 1, &mut disp_id, &mut disp_count) == 0
                && disp_count > 0
            {
                CGDisplayBounds(disp_id)
            } else {
                main_bounds
            };
            let screen_right = screen.origin.x + screen.size.width;
            let arrow_right = (cursor_pt.x + 14.0 + peek_w) > (screen_right - 10.0);

            let desired_x = if arrow_right {
                cursor_pt.x - peek_w + PEEK_SHADOW_PAD - 6.0
            } else {
                cursor_pt.x + 6.0 - PEEK_SHADOW_PAD
            };
            let x = desired_x.clamp(
                screen.origin.x + 4.0,
                (screen_right - peek_w - 4.0).max(screen.origin.x + 4.0),
            );
            let screen_top_appkit = main_h - screen.origin.y;
            let screen_bottom_appkit = main_h - (screen.origin.y + screen.size.height);
            let desired_top_y = main_h - (cursor_pt.y - desired_panel_h * 0.44);
            let min_top_y = screen_bottom_appkit + desired_panel_h + 8.0;
            let max_top_y = (screen_top_appkit - 8.0).max(min_top_y);
            let top_y = desired_top_y.clamp(min_top_y, max_top_y);
            let panel_bottom_y = top_y - desired_panel_h;

            // Arrow points straight at cursor Y (in panel local AppKit coordinates).
            let cursor_appkit_y = main_h - cursor_pt.y;
            let arrow_local_y = cursor_appkit_y - panel_bottom_y;

            let bubble_left = PEEK_SHADOW_PAD + if arrow_right { 0.0 } else { arrow_w };
            let bubble_w = peek_w - PEEK_SHADOW_PAD * 2.0 - arrow_w;
            let inner_w = bubble_w - PEEK_PAD * 2.0;

            // Update speech-bubble CAShapeLayer path + shadow path.
            let bubble = h.bubble_layer as Id;
            if !bubble.is_null() {
                let cg_path = build_speech_bubble_path(
                    peek_w,
                    desired_panel_h,
                    arrow_local_y,
                    arrow_right,
                    st.show_arrow,
                    st.corner_radius,
                );
                msg_void_id(bubble, "setPath:", cg_path);
                msg_void_id(bubble, "setShadowPath:", cg_path);
                CGPathRelease(cg_path);
            }

            // Lay out header, divider, scrollable text view, footer inside the bubble.
            let bubble_top = desired_panel_h - PEEK_SHADOW_PAD;
            let badge_w = if has_badge { 112.0 } else { 0.0 };
            msg_void_rect(
                h.title as Id,
                "setFrame:",
                CGRect {
                    origin: CGPoint {
                        x: bubble_left + PEEK_PAD,
                        y: bubble_top - (header_h * 0.76),
                    },
                    size: CGSize {
                        width: inner_w - badge_w - if has_badge { 6.0 } else { 0.0 },
                        height: 22.0 * fscale,
                    },
                },
            );
            if has_badge {
                msg_void_rect(
                    h.meta as Id,
                    "setFrame:",
                    CGRect {
                        origin: CGPoint {
                            x: bubble_left + bubble_w - PEEK_PAD - badge_w,
                            y: bubble_top - 27.0,
                        },
                        size: CGSize {
                            width: badge_w,
                            height: 17.0,
                        },
                    },
                );
            }
            let div_y = bubble_top - header_h;
            msg_void_rect(
                h.divider as Id,
                "setFrame:",
                CGRect {
                    origin: CGPoint {
                        x: bubble_left + 1.0,
                        y: div_y,
                    },
                    size: CGSize {
                        width: bubble_w - 2.0,
                        height: 1.0,
                    },
                },
            );
            let scroll_y = PEEK_SHADOW_PAD + footer_h + 2.0;
            if img_h > 0.0 {
                let iv_y = if scroll_h > 0.0 {
                    scroll_y + scroll_h + 8.0
                } else {
                    PEEK_SHADOW_PAD + footer_h + 4.0
                };
                msg_void_rect(
                    h.image_view as Id,
                    "setFrame:",
                    CGRect {
                        origin: CGPoint {
                            x: bubble_left + PEEK_PAD,
                            y: iv_y,
                        },
                        size: CGSize {
                            width: inner_w,
                            height: img_h,
                        },
                    },
                );
            }
            msg_void_bool(h.scroll as Id, "setHidden:", scroll_h <= 0.0);
            if scroll_h > 0.0 {
                msg_void_rect(
                    h.scroll as Id,
                    "setFrame:",
                    CGRect {
                        origin: CGPoint {
                            x: bubble_left + PEEK_PAD,
                            y: scroll_y,
                        },
                        size: CGSize {
                            width: inner_w,
                            height: scroll_h,
                        },
                    },
                );
                let text_w = if is_scrollable {
                    inner_w - 12.0
                } else {
                    inner_w
                };
                msg_void_rect(
                    tv,
                    "setFrame:",
                    CGRect {
                        origin: CGPoint { x: 0.0, y: 0.0 },
                        size: CGSize {
                            width: text_w,
                            height: text_est.max(scroll_h),
                        },
                    },
                );
            }
            let content_clip = msg_id0(h.scroll as Id, "contentView");
            if !content_clip.is_null() {
                msg_void_point(content_clip, "scrollToPoint:", CGPoint { x: 0.0, y: 0.0 });
                let f_void0: extern "C" fn(Id, Sel) =
                    std::mem::transmute(objc_msgSend as *const ());
                f_void0(h.scroll as Id, objc_sel("reflectScrolledClipView:"));
            }

            let show_foot_row = has_footer || is_scrollable;
            msg_void_bool(h.footer as Id, "setHidden:", !has_footer);
            msg_void_bool(h.scroll_hint as Id, "setHidden:", !is_scrollable);
            if show_foot_row {
                let foot_w = if is_scrollable {
                    inner_w - 66.0
                } else {
                    inner_w
                };
                msg_void_rect(
                    h.footer as Id,
                    "setFrame:",
                    CGRect {
                        origin: CGPoint {
                            x: bubble_left + PEEK_PAD,
                            y: PEEK_SHADOW_PAD + 7.0,
                        },
                        size: CGSize {
                            width: foot_w,
                            height: 15.0,
                        },
                    },
                );
                msg_void_rect(
                    h.scroll_hint as Id,
                    "setFrame:",
                    CGRect {
                        origin: CGPoint {
                            x: bubble_left + bubble_w - PEEK_PAD - 62.0,
                            y: PEEK_SHADOW_PAD + 7.0,
                        },
                        size: CGSize {
                            width: 62.0,
                            height: 15.0,
                        },
                    },
                );
            }

            msg_void_bool(panel, "setIgnoresMouseEvents:", !is_scrollable);
            msg_void_bool(h.scroll as Id, "setHasVerticalScroller:", is_scrollable);

            let target_frame = CGRect {
                origin: CGPoint {
                    x,
                    y: panel_bottom_y,
                },
                size: CGSize {
                    width: peek_w,
                    height: desired_panel_h,
                },
            };
            let qrect = CGRect {
                origin: CGPoint {
                    x,
                    y: main_h - top_y,
                },
                size: CGSize {
                    width: peek_w,
                    height: desired_panel_h,
                },
            };

            let was_visible = self.handles.lock().unwrap().visible;
            if !was_visible {
                let slide_dx = if is_reduced_motion() {
                    0.0
                } else if arrow_right {
                    6.0
                } else {
                    -6.0
                };
                let start_frame = CGRect {
                    origin: CGPoint {
                        x: x + slide_dx,
                        y: panel_bottom_y,
                    },
                    size: target_frame.size,
                };
                msg_void_rect_display(panel, start_frame, false);
                msg_void_f64(panel, "setAlphaValue:", 0.0);
                let f_void0: extern "C" fn(Id, Sel) =
                    std::mem::transmute(objc_msgSend as *const ());
                f_void0(panel, objc_sel("orderFrontRegardless"));
                begin_native_anim(0.16);
                let anim = animator_of(panel);
                msg_void_rect_display(anim, target_frame, true);
                msg_void_f64(anim, "setAlphaValue:", 1.0);
                end_native_anim();
            } else {
                begin_native_anim(0.12);
                let anim = animator_of(panel);
                msg_void_rect_display(anim, target_frame, true);
                msg_void_f64(anim, "setAlphaValue:", 1.0);
                end_native_anim();
            }
            let f_void0: extern "C" fn(Id, Sel) = std::mem::transmute(objc_msgSend as *const ());
            f_void0(panel, objc_sel("displayIfNeeded"));

            let mut guard = self.handles.lock().unwrap();
            guard.visible = true;
            guard.scrollable = is_scrollable;
            guard.hide_at = None;
            guard.quartz_rect = qrect;
        });
    }

    fn hide(&self) {
        let (panel_val, was_visible) = {
            let mut g = self.handles.lock().unwrap();
            let v = g.visible;
            g.visible = false;
            g.scrollable = false;
            if v {
                let wait = if is_reduced_motion() { 0 } else { 110 };
                g.hide_at =
                    Some(std::time::Instant::now() + std::time::Duration::from_millis(wait));
            }
            (g.panel, v)
        };
        if panel_val == 0 || !was_visible {
            return;
        }
        with_autorelease_pool(|| unsafe {
            let panel = panel_val as Id;
            if is_reduced_motion() {
                let f: extern "C" fn(Id, Sel, Id) = std::mem::transmute(objc_msgSend as *const ());
                f(panel, objc_sel("orderOut:"), ptr::null_mut());
            } else {
                begin_native_anim(0.10);
                msg_void_f64(animator_of(panel), "setAlphaValue:", 0.0);
                end_native_anim();
            }
        });
    }
}

/* ------------------ Fast Native Floating Quick Note Panel ------------------ */

#[derive(Debug, Clone)]
pub struct QuickNoteInput {
    pub path: String,
    pub title: String,
    pub summary: String,
    pub body_md: String,
    pub status: Option<String>,
    pub tags: Vec<String>,
    pub exists: bool,
    pub stats_line: Option<String>,
    pub checklist_line: Option<String>,
    pub anchor: Option<ScreenPoint>,
}

#[derive(Debug, Clone)]
pub enum QuickNoteEvent {
    Save {
        path: String,
        title: String,
        summary: String,
        body_md: String,
        status: Option<String>,
        tags: Vec<String>,
    },
    Delete {
        path: String,
    },
    OpenFull {
        path: String,
    },
    CopyPath {
        path: String,
    },
    Cancel,
}

const QN_WIDTH: f64 = 460.0;
const QN_HEIGHT: f64 = 428.0;
const QN_STATUSES: [&str; 5] = ["None", "Active", "Waiting", "Archive", "Delete-later"];

#[derive(Default)]
struct QuickNoteHandles {
    panel: usize,
    content: usize,
    header_title: usize,
    header_sub: usize,
    stats_pill: usize,
    close_btn: usize,
    title_field: usize,
    summary_field: usize,
    status_seg: usize,
    tags_field: usize,
    body_scroll: usize,
    body_view: usize,
    feedback_lbl: usize,
    delete_btn: usize,
    copy_btn: usize,
    open_full_btn: usize,
    cancel_btn: usize,
    save_btn: usize,
    target_obj: usize,
    current_path: String,
    visible: bool,
}

static QN_EVENTS: std::sync::Mutex<Vec<QuickNoteEvent>> = std::sync::Mutex::new(Vec::new());
static QN_PANEL_GLOBAL: std::sync::Mutex<Option<usize>> = std::sync::Mutex::new(None);
static QN_CLASSES_INIT: std::sync::Once = std::sync::Once::new();

fn push_qn_event(ev: QuickNoteEvent) {
    if let Ok(mut q) = QN_EVENTS.lock() {
        q.push(ev);
    }
}

extern "C" fn qn_can_become_key(_self: Id, _cmd: Sel) -> bool {
    true
}

extern "C" fn qn_perform_key_equiv(this: Id, _cmd: Sel, event: Id) -> bool {
    unsafe {
        if event.is_null() {
            return false;
        }
        let mods_f: extern "C" fn(Id, Sel) -> usize =
            std::mem::transmute(objc_msgSend as *const ());
        let code_f: extern "C" fn(Id, Sel) -> u16 = std::mem::transmute(objc_msgSend as *const ());
        let mods = mods_f(event, objc_sel("modifierFlags"));
        let keycode = code_f(event, objc_sel("keyCode"));
        let cmd_down = (mods & (1 << 20)) != 0; // NSEventModifierFlagCommand
        // Escape (53) -> Cancel
        if keycode == 53 {
            push_qn_event(QuickNoteEvent::Cancel);
            return true;
        }
        // Cmd+S (1) or Cmd+Return (36) -> Save
        if cmd_down && (keycode == 1 || keycode == 36) {
            if let Ok(g) = QN_PANEL_GLOBAL.lock() {
                if let Some(raw) = *g {
                    let _ = raw;
                    let target = msg_id0(this, "delegate");
                    let _ = target;
                }
            }
            push_qn_event(QuickNoteEvent::Save {
                path: String::new(), // sentinel filled by read_form in drain hook
                title: String::new(),
                summary: String::new(),
                body_md: String::new(),
                status: None,
                tags: Vec::new(),
            });
            return true;
        }
        false
    }
}

extern "C" fn qn_on_save(_self: Id, _cmd: Sel, _sender: Id) {
    push_qn_event(QuickNoteEvent::Save {
        path: String::new(),
        title: String::new(),
        summary: String::new(),
        body_md: String::new(),
        status: None,
        tags: Vec::new(),
    });
}

extern "C" fn qn_on_cancel(_self: Id, _cmd: Sel, _sender: Id) {
    push_qn_event(QuickNoteEvent::Cancel);
}

extern "C" fn qn_on_delete(_self: Id, _cmd: Sel, _sender: Id) {
    push_qn_event(QuickNoteEvent::Delete {
        path: String::new(),
    });
}

extern "C" fn qn_on_open_full(_self: Id, _cmd: Sel, _sender: Id) {
    push_qn_event(QuickNoteEvent::OpenFull {
        path: String::new(),
    });
}

extern "C" fn qn_on_copy_path(_self: Id, _cmd: Sel, _sender: Id) {
    push_qn_event(QuickNoteEvent::CopyPath {
        path: String::new(),
    });
}

unsafe fn ensure_qn_objc_classes() {
    QN_CLASSES_INIT.call_once(|| {
        let super_panel = objc_cls("NSPanel");
        let panel_cls = objc_allocateClassPair(
            super_panel,
            b"FNQuickNotePanel\0".as_ptr() as *const c_char,
            0,
        );
        if !panel_cls.is_null() {
            class_addMethod(
                panel_cls,
                objc_sel("canBecomeKeyWindow"),
                qn_can_become_key as *const c_void,
                b"B@:\0".as_ptr() as *const c_char,
            );
            class_addMethod(
                panel_cls,
                objc_sel("canBecomeMainWindow"),
                qn_can_become_key as *const c_void,
                b"B@:\0".as_ptr() as *const c_char,
            );
            class_addMethod(
                panel_cls,
                objc_sel("performKeyEquivalent:"),
                qn_perform_key_equiv as *const c_void,
                b"B@:@\0".as_ptr() as *const c_char,
            );
            objc_registerClassPair(panel_cls);
        }

        let super_obj = objc_cls("NSObject");
        let tgt_cls = objc_allocateClassPair(
            super_obj,
            b"FNQuickNoteTarget\0".as_ptr() as *const c_char,
            0,
        );
        if !tgt_cls.is_null() {
            for (sel_name, imp) in [
                ("onSave:", qn_on_save as *const c_void),
                ("onCancel:", qn_on_cancel as *const c_void),
                ("onDelete:", qn_on_delete as *const c_void),
                ("onOpenFull:", qn_on_open_full as *const c_void),
                ("onCopyPath:", qn_on_copy_path as *const c_void),
            ] {
                class_addMethod(
                    tgt_cls,
                    objc_sel(sel_name),
                    imp,
                    b"v@:@\0".as_ptr() as *const c_char,
                );
            }
            objc_registerClassPair(tgt_cls);
        }
    });
}

/// Fast native floating Quick Note composer (`NSPanel`). Opens directly inside
/// `fn-agent` in milliseconds so right-clicking a folder never waits on the
/// full Tauri WebView dashboard.
pub struct MacQuickNotePanel {
    handles: std::sync::Mutex<QuickNoteHandles>,
}

unsafe impl Send for MacQuickNotePanel {}
unsafe impl Sync for MacQuickNotePanel {}

impl Default for MacQuickNotePanel {
    fn default() -> Self {
        Self::new()
    }
}

impl MacQuickNotePanel {
    pub fn new() -> Self {
        Self {
            handles: std::sync::Mutex::new(QuickNoteHandles::default()),
        }
    }

    unsafe fn make_button(
        title: &str,
        frame: CGRect,
        target: Id,
        action: &str,
        primary: bool,
    ) -> Id {
        let cls = objc_cls("NSButton");
        let btn = msg_id0(cls, "alloc");
        let init_f: extern "C" fn(Id, Sel, CGRect) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let btn = init_f(btn, objc_sel("initWithFrame:"), frame);
        msg_void_id(btn, "setTitle:", nsstring(title));
        msg_void_id(btn, "setTarget:", target);
        let f_sel: extern "C" fn(Id, Sel, Sel) = std::mem::transmute(objc_msgSend as *const ());
        f_sel(btn, objc_sel("setAction:"), objc_sel(action));
        msg_void_usize(btn, "setBezelStyle:", 1 /* NSBezelStyleRounded */);
        let font = msg_id_f64(
            objc_cls("NSFont"),
            if primary {
                "boldSystemFontOfSize:"
            } else {
                "systemFontOfSize:"
            },
            12.5,
        );
        if !font.is_null() {
            msg_void_id(btn, "setFont:", font);
        }
        if primary {
            let color = nscolor(0.851, 0.373, 0.118, 1.0);
            msg_void_id(btn, "setBezelColor:", color);
            msg_void_id(btn, "setKeyEquivalent:", nsstring("\r"));
        }
        btn
    }

    unsafe fn make_input(placeholder: &str, frame: CGRect) -> Id {
        let cls = objc_cls("NSTextField");
        let raw = msg_id0(cls, "alloc");
        let init_f: extern "C" fn(Id, Sel, CGRect) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let tf = init_f(raw, objc_sel("initWithFrame:"), frame);
        msg_void_id(tf, "setPlaceholderString:", nsstring(placeholder));
        msg_void_bool(tf, "setBezeled:", true);
        msg_void_usize(tf, "setBezelStyle:", 1 /* rounded */);
        let font = msg_id_f64(objc_cls("NSFont"), "systemFontOfSize:", 13.0);
        if !font.is_null() {
            msg_void_id(tf, "setFont:", font);
        }
        tf
    }

    unsafe fn ensure_handles(&self) -> bool {
        let mut g = self.handles.lock().unwrap();
        if g.panel != 0 {
            return true;
        }
        ensure_qn_objc_classes();
        let panel_cls = objc_cls("FNQuickNotePanel");
        let tgt_cls = objc_cls("FNQuickNoteTarget");
        if panel_cls.is_null() || tgt_cls.is_null() {
            return false;
        }
        let target = msg_id0(msg_id0(tgt_cls, "alloc"), "init");
        let rect = CGRect {
            origin: CGPoint { x: 0.0, y: 0.0 },
            size: CGSize {
                width: QN_WIDTH,
                height: QN_HEIGHT,
            },
        };
        let init_f: extern "C" fn(Id, Sel, CGRect, usize, usize, bool) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let panel = init_f(
            msg_id0(panel_cls, "alloc"),
            objc_sel("initWithContentRect:styleMask:backing:defer:"),
            rect,
            1 << 7, // Borderless | NonactivatingPanel (still key-capable via subclass)
            2,
            false,
        );
        if panel.is_null() {
            return false;
        }
        msg_void_isize(panel, "setLevel:", 25);
        msg_void_usize(
            panel,
            "setCollectionBehavior:",
            (1 << 0) | (1 << 3) | (1 << 8),
        );
        msg_void_bool(panel, "setFloatingPanel:", true);
        msg_void_bool(panel, "setOpaque:", false);
        msg_void_bool(panel, "setHasShadow:", true);
        msg_void_bool(panel, "setHidesOnDeactivate:", false);
        msg_void_bool(panel, "setReleasedWhenClosed:", false);
        msg_void_bool(panel, "setMovableByWindowBackground:", true);
        msg_void_id(
            panel,
            "setBackgroundColor:",
            msg_id0(objc_cls("NSColor"), "clearColor"),
        );
        msg_void_f64(panel, "setAlphaValue:", 0.0);

        let content = msg_id0(panel, "contentView");
        msg_void_bool(content, "setWantsLayer:", true);
        let layer = msg_id0(content, "layer");
        if !layer.is_null() {
            msg_void_f64(layer, "setCornerRadius:", 16.0);
            msg_void_bool(layer, "setMasksToBounds:", true);
            msg_void_f64(layer, "setBorderWidth:", 1.0);
        }

        let pad = 18.0;
        let full_w = QN_WIDTH - pad * 2.0;

        let header_title = MacPanelPeekRenderer::make_label(
            "Quick Note",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 36.0,
                },
                size: CGSize {
                    width: full_w - 110.0,
                    height: 22.0,
                },
            },
            15.0,
            true,
        );
        let header_sub = MacPanelPeekRenderer::make_label(
            "",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 54.0,
                },
                size: CGSize {
                    width: full_w - 110.0,
                    height: 16.0,
                },
            },
            10.5,
            false,
        );
        let stats_pill = MacPanelPeekRenderer::make_label(
            "",
            CGRect {
                origin: CGPoint {
                    x: QN_WIDTH - 146.0,
                    y: QN_HEIGHT - 36.0,
                },
                size: CGSize {
                    width: 92.0,
                    height: 18.0,
                },
            },
            10.5,
            false,
        );
        msg_void_isize(stats_pill, "setAlignment:", 2);
        let close_btn = Self::make_button(
            "✕",
            CGRect {
                origin: CGPoint {
                    x: QN_WIDTH - 46.0,
                    y: QN_HEIGHT - 41.0,
                },
                size: CGSize {
                    width: 30.0,
                    height: 28.0,
                },
            },
            target,
            "onCancel:",
            false,
        );

        let lbl_title = MacPanelPeekRenderer::make_label(
            "Title",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 78.0,
                },
                size: CGSize {
                    width: 80.0,
                    height: 15.0,
                },
            },
            11.0,
            true,
        );
        let title_field = Self::make_input(
            "Folder title",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 106.0,
                },
                size: CGSize {
                    width: full_w,
                    height: 26.0,
                },
            },
        );

        let lbl_summary = MacPanelPeekRenderer::make_label(
            "Summary (shown on hover)",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 129.0,
                },
                size: CGSize {
                    width: 200.0,
                    height: 15.0,
                },
            },
            11.0,
            true,
        );
        let summary_field = Self::make_input(
            "One-line summary",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 157.0,
                },
                size: CGSize {
                    width: full_w,
                    height: 26.0,
                },
            },
        );

        let lbl_status = MacPanelPeekRenderer::make_label(
            "Status",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 180.0,
                },
                size: CGSize {
                    width: 80.0,
                    height: 15.0,
                },
            },
            11.0,
            true,
        );
        let seg_cls = objc_cls("NSSegmentedControl");
        let seg_arr = msg_id0(objc_cls("NSMutableArray"), "array");
        for s in QN_STATUSES {
            msg_void_id(seg_arr, "addObject:", nsstring(s));
        }
        let seg_f: extern "C" fn(Id, Sel, Id, isize, Id, Sel) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let status_seg = seg_f(
            seg_cls,
            objc_sel("segmentedControlWithLabels:trackingMode:target:action:"),
            seg_arr,
            0, // SelectOne
            ptr::null_mut(),
            ptr::null_mut(),
        );
        msg_void_rect(
            status_seg,
            "setFrame:",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 208.0,
                },
                size: CGSize {
                    width: full_w,
                    height: 24.0,
                },
            },
        );

        let lbl_tags = MacPanelPeekRenderer::make_label(
            "Tags (comma separated)",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 231.0,
                },
                size: CGSize {
                    width: 200.0,
                    height: 15.0,
                },
            },
            11.0,
            true,
        );
        let tags_field = Self::make_input(
            "client, project, active",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 259.0,
                },
                size: CGSize {
                    width: full_w,
                    height: 26.0,
                },
            },
        );

        let lbl_body = MacPanelPeekRenderer::make_label(
            "Note body (Markdown · scrollable)",
            CGRect {
                origin: CGPoint {
                    x: pad,
                    y: QN_HEIGHT - 282.0,
                },
                size: CGSize {
                    width: 260.0,
                    height: 15.0,
                },
            },
            11.0,
            true,
        );
        let sv_cls = objc_cls("NSScrollView");
        let init_r: extern "C" fn(Id, Sel, CGRect) -> Id =
            std::mem::transmute(objc_msgSend as *const ());
        let body_scroll = init_r(
            msg_id0(sv_cls, "alloc"),
            objc_sel("initWithFrame:"),
            CGRect {
                origin: CGPoint { x: pad, y: 68.0 },
                size: CGSize {
                    width: full_w,
                    height: 74.0,
                },
            },
        );
        msg_void_bool(body_scroll, "setHasVerticalScroller:", true);
        msg_void_bool(body_scroll, "setAutohidesScrollers:", true);
        msg_void_isize(body_scroll, "setBorderType:", 1 /* NSLineBorder */);
        let body_view = init_r(
            msg_id0(objc_cls("NSTextView"), "alloc"),
            objc_sel("initWithFrame:"),
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: full_w - 6.0,
                    height: 74.0,
                },
            },
        );
        msg_void_bool(body_view, "setEditable:", true);
        msg_void_bool(body_view, "setSelectable:", true);
        msg_void_bool(body_view, "setRichText:", false);
        msg_void_bool(body_view, "setVerticallyResizable:", true);
        msg_void_bool(body_view, "setHorizontallyResizable:", false);
        msg_id_size(
            body_view,
            "setTextContainerInset:",
            CGSize {
                width: 4.0,
                height: 4.0,
            },
        );
        let body_font = msg_id_f64_f64(
            objc_cls("NSFont"),
            "monospacedSystemFontOfSize:weight:",
            12.0,
            0.0,
        );
        if !body_font.is_null() {
            msg_void_id(body_view, "setFont:", body_font);
        }
        let tc = msg_id0(body_view, "textContainer");
        if !tc.is_null() {
            msg_void_bool(tc, "setWidthTracksTextView:", true);
        }
        msg_void_id(body_scroll, "setDocumentView:", body_view);

        let feedback_lbl = MacPanelPeekRenderer::make_label(
            "⌘S / ⌘Enter to save · Esc to close",
            CGRect {
                origin: CGPoint { x: pad, y: 45.0 },
                size: CGSize {
                    width: full_w,
                    height: 16.0,
                },
            },
            10.5,
            false,
        );

        let delete_btn = Self::make_button(
            "Delete",
            CGRect {
                origin: CGPoint { x: pad, y: 12.0 },
                size: CGSize {
                    width: 70.0,
                    height: 28.0,
                },
            },
            target,
            "onDelete:",
            false,
        );
        let copy_btn = Self::make_button(
            "Copy Path",
            CGRect {
                origin: CGPoint {
                    x: pad + 76.0,
                    y: 12.0,
                },
                size: CGSize {
                    width: 84.0,
                    height: 28.0,
                },
            },
            target,
            "onCopyPath:",
            false,
        );
        let open_full_btn = Self::make_button(
            "Full App ↗",
            CGRect {
                origin: CGPoint {
                    x: pad + 166.0,
                    y: 12.0,
                },
                size: CGSize {
                    width: 86.0,
                    height: 28.0,
                },
            },
            target,
            "onOpenFull:",
            false,
        );
        let cancel_btn = Self::make_button(
            "Cancel",
            CGRect {
                origin: CGPoint {
                    x: QN_WIDTH - pad - 150.0,
                    y: 12.0,
                },
                size: CGSize {
                    width: 70.0,
                    height: 28.0,
                },
            },
            target,
            "onCancel:",
            false,
        );
        let save_btn = Self::make_button(
            "Save",
            CGRect {
                origin: CGPoint {
                    x: QN_WIDTH - pad - 74.0,
                    y: 12.0,
                },
                size: CGSize {
                    width: 74.0,
                    height: 28.0,
                },
            },
            target,
            "onSave:",
            true,
        );

        for v in [
            header_title,
            header_sub,
            stats_pill,
            close_btn,
            lbl_title,
            title_field,
            lbl_summary,
            summary_field,
            lbl_status,
            status_seg,
            lbl_tags,
            tags_field,
            lbl_body,
            body_scroll,
            feedback_lbl,
            delete_btn,
            copy_btn,
            open_full_btn,
            cancel_btn,
            save_btn,
        ] {
            if !v.is_null() {
                msg_void_id(content, "addSubview:", v);
            }
        }
        // Subtle label tinting stored dynamically in open()
        for l in [lbl_title, lbl_summary, lbl_status, lbl_tags, lbl_body] {
            msg_void_id(l, "setTextColor:", nscolor(0.55, 0.55, 0.52, 1.0));
        }

        g.panel = panel as usize;
        g.content = content as usize;
        g.header_title = header_title as usize;
        g.header_sub = header_sub as usize;
        g.stats_pill = stats_pill as usize;
        g.close_btn = close_btn as usize;
        g.title_field = title_field as usize;
        g.summary_field = summary_field as usize;
        g.status_seg = status_seg as usize;
        g.tags_field = tags_field as usize;
        g.body_scroll = body_scroll as usize;
        g.body_view = body_view as usize;
        g.feedback_lbl = feedback_lbl as usize;
        g.delete_btn = delete_btn as usize;
        g.copy_btn = copy_btn as usize;
        g.open_full_btn = open_full_btn as usize;
        g.cancel_btn = cancel_btn as usize;
        g.save_btn = save_btn as usize;
        g.target_obj = target as usize;
        if let Ok(mut slot) = QN_PANEL_GLOBAL.lock() {
            *slot = Some(panel as usize);
        }
        true
    }

    pub fn open(&self, input: &QuickNoteInput) {
        with_autorelease_pool(|| unsafe {
            if !self.ensure_handles() {
                return;
            }
            let pal = ThemePalette::current();
            let (panel, content, anchor) = {
                let mut g = self.handles.lock().unwrap();
                g.current_path = input.path.clone();
                g.visible = true;
                (g.panel as Id, g.content as Id, input.anchor)
            };
            apply_panel_appearance(panel, pal.is_dark);
            let layer = msg_id0(content, "layer");
            if !layer.is_null() {
                msg_void_id(
                    layer,
                    "setBackgroundColor:",
                    nscolor_cg(pal.bg.0, pal.bg.1, pal.bg.2, pal.bg.3),
                );
                msg_void_id(
                    layer,
                    "setBorderColor:",
                    nscolor_cg(pal.border.0, pal.border.1, pal.border.2, pal.border.3),
                );
            }

            let g = self.handles.lock().unwrap();
            let folder_name = std::path::Path::new(&input.path)
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("Folder");
            msg_void_id(
                g.header_title as Id,
                "setStringValue:",
                nsstring(&format!(
                    "{}  {}",
                    if input.exists {
                        "Edit Note"
                    } else {
                        "Quick Note"
                    },
                    folder_name
                )),
            );
            msg_void_id(
                g.header_title as Id,
                "setTextColor:",
                nscolor(pal.title.0, pal.title.1, pal.title.2, pal.title.3),
            );

            let short_path = if let Ok(home) = std::env::var("HOME") {
                input
                    .path
                    .strip_prefix(&home)
                    .map(|r| format!("~{r}"))
                    .unwrap_or_else(|| input.path.clone())
            } else {
                input.path.clone()
            };
            msg_void_id(g.header_sub as Id, "setStringValue:", nsstring(&short_path));
            msg_void_id(
                g.header_sub as Id,
                "setTextColor:",
                nscolor(pal.muted.0, pal.muted.1, pal.muted.2, pal.muted.3),
            );

            let pill_text = input
                .checklist_line
                .clone()
                .or_else(|| input.stats_line.clone())
                .unwrap_or_default();
            msg_void_id(g.stats_pill as Id, "setStringValue:", nsstring(&pill_text));
            msg_void_id(
                g.stats_pill as Id,
                "setTextColor:",
                nscolor(
                    pal.accent_text.0,
                    pal.accent_text.1,
                    pal.accent_text.2,
                    pal.accent_text.3,
                ),
            );

            msg_void_id(
                g.title_field as Id,
                "setStringValue:",
                nsstring(&input.title),
            );
            msg_void_id(
                g.summary_field as Id,
                "setStringValue:",
                nsstring(&input.summary),
            );
            msg_void_id(
                g.tags_field as Id,
                "setStringValue:",
                nsstring(&input.tags.join(", ")),
            );
            msg_void_id(g.body_view as Id, "setString:", nsstring(&input.body_md));
            msg_void_id(
                g.body_view as Id,
                "setTextColor:",
                nscolor(pal.title.0, pal.title.1, pal.title.2, pal.title.3),
            );
            msg_void_id(
                g.body_view as Id,
                "setBackgroundColor:",
                nscolor(pal.surface.0, pal.surface.1, pal.surface.2, pal.surface.3),
            );
            msg_void_bool(g.body_view as Id, "setDrawsBackground:", true);
            msg_void_isize(
                g.body_scroll as Id,
                "setScrollerKnobStyle:",
                if pal.is_dark { 2 } else { 1 },
            );

            let status_idx = input
                .status
                .as_deref()
                .and_then(|st| QN_STATUSES.iter().position(|x| x.eq_ignore_ascii_case(st)))
                .unwrap_or(1 /* Active */);
            msg_void_isize(
                g.status_seg as Id,
                "setSelectedSegment:",
                status_idx as isize,
            );

            msg_void_bool(g.delete_btn as Id, "setHidden:", !input.exists);
            msg_void_id(g.save_btn as Id, "setTitle:", nsstring("Save"));
            msg_void_id(
                g.feedback_lbl as Id,
                "setStringValue:",
                nsstring("⌘S / ⌘Enter to save · Esc to close"),
            );
            msg_void_id(
                g.feedback_lbl as Id,
                "setTextColor:",
                nscolor(pal.muted.0, pal.muted.1, pal.muted.2, pal.muted.3),
            );

            let pt = anchor
                .or_else(current_cursor_top_left)
                .unwrap_or(ScreenPoint { x: 640, y: 260 });
            let (x, top_y, _) = quartz_to_appkit_rect(pt, QN_WIDTH, QN_HEIGHT, 16.0, 24.0);
            let target_frame = CGRect {
                origin: CGPoint {
                    x,
                    y: top_y - QN_HEIGHT,
                },
                size: CGSize {
                    width: QN_WIDTH,
                    height: QN_HEIGHT,
                },
            };
            let start_frame = CGRect {
                origin: CGPoint {
                    x,
                    y: target_frame.origin.y - if is_reduced_motion() { 0.0 } else { 12.0 },
                },
                size: target_frame.size,
            };
            msg_void_rect_display(panel, start_frame, false);
            msg_void_f64(panel, "setAlphaValue:", 0.0);

            let app = msg_id0(objc_cls("NSApplication"), "sharedApplication");
            msg_void_bool(app, "activateIgnoringOtherApps:", true);
            msg_void_id(panel, "makeKeyAndOrderFront:", ptr::null_mut());
            msg_void_id(panel, "makeFirstResponder:", g.summary_field as Id);

            begin_native_anim(0.20);
            let anim = animator_of(panel);
            msg_void_rect_display(anim, target_frame, true);
            msg_void_f64(anim, "setAlphaValue:", 1.0);
            end_native_anim();
        });
    }

    pub fn set_feedback(&self, text: &str, is_error: bool) {
        let g = self.handles.lock().unwrap();
        if g.panel == 0 {
            return;
        }
        with_autorelease_pool(|| unsafe {
            let pal = ThemePalette::current();
            msg_void_id(g.feedback_lbl as Id, "setStringValue:", nsstring(text));
            let col = if is_error {
                nscolor(0.88, 0.32, 0.24, 1.0)
            } else if pal.is_dark {
                nscolor(0.45, 0.82, 0.56, 1.0)
            } else {
                nscolor(0.16, 0.52, 0.32, 1.0)
            };
            msg_void_id(g.feedback_lbl as Id, "setTextColor:", col);
        });
    }

    pub fn close(&self) {
        let (panel_val, was_vis) = {
            let mut g = self.handles.lock().unwrap();
            let v = g.visible;
            g.visible = false;
            (g.panel, v)
        };
        if panel_val == 0 || !was_vis {
            return;
        }
        with_autorelease_pool(|| unsafe {
            let panel = panel_val as Id;
            begin_native_anim(0.13);
            msg_void_f64(animator_of(panel), "setAlphaValue:", 0.0);
            end_native_anim();
            msg_void_id(panel, "orderOut:", ptr::null_mut());
        });
    }

    pub fn is_visible(&self) -> bool {
        self.handles.lock().unwrap().visible
    }

    /// Drains any pending UI actions triggered from buttons or keyboard shortcuts,
    /// reading live form values for `Save`.
    pub fn drain_events(&self) -> Vec<QuickNoteEvent> {
        let raw: Vec<QuickNoteEvent> = {
            let Ok(mut q) = QN_EVENTS.lock() else {
                return Vec::new();
            };
            std::mem::take(&mut *q)
        };
        if raw.is_empty() {
            return Vec::new();
        }
        with_autorelease_pool(|| unsafe {
            let g = self.handles.lock().unwrap();
            raw.into_iter()
                .map(|ev| match ev {
                    QuickNoteEvent::Save { .. } => {
                        let title = msg_string_to_rust(msg_id0(g.title_field as Id, "stringValue"))
                            .trim()
                            .to_string();
                        let summary =
                            msg_string_to_rust(msg_id0(g.summary_field as Id, "stringValue"))
                                .trim()
                                .to_string();
                        let tags_raw =
                            msg_string_to_rust(msg_id0(g.tags_field as Id, "stringValue"));
                        let tags = tags_raw
                            .split(',')
                            .map(|s| s.trim().to_string())
                            .filter(|s| !s.is_empty())
                            .collect();
                        let body_md = msg_string_to_rust(msg_id0(g.body_view as Id, "string"));
                        let seg_idx = msg_isize0(g.status_seg as Id, "selectedSegment");
                        let status = if seg_idx > 0 && (seg_idx as usize) < QN_STATUSES.len() {
                            Some(QN_STATUSES[seg_idx as usize].to_string())
                        } else {
                            None
                        };
                        let final_title = if title.is_empty() {
                            std::path::Path::new(&g.current_path)
                                .file_name()
                                .and_then(|s| s.to_str())
                                .unwrap_or("Untitled")
                                .to_string()
                        } else {
                            title
                        };
                        QuickNoteEvent::Save {
                            path: g.current_path.clone(),
                            title: final_title,
                            summary,
                            body_md,
                            status,
                            tags,
                        }
                    }
                    QuickNoteEvent::Delete { .. } => QuickNoteEvent::Delete {
                        path: g.current_path.clone(),
                    },
                    QuickNoteEvent::OpenFull { .. } => QuickNoteEvent::OpenFull {
                        path: g.current_path.clone(),
                    },
                    QuickNoteEvent::CopyPath { .. } => QuickNoteEvent::CopyPath {
                        path: g.current_path.clone(),
                    },
                    QuickNoteEvent::Cancel => QuickNoteEvent::Cancel,
                })
                .collect()
        })
    }

    pub fn copy_to_clipboard(text: &str) {
        with_autorelease_pool(|| unsafe {
            let pb = msg_id0(objc_cls("NSPasteboard"), "generalPasteboard");
            if pb.is_null() {
                return;
            }
            let _ = msg_id0(pb, "clearContents");
            let f: extern "C" fn(Id, Sel, Id, Id) -> bool =
                std::mem::transmute(objc_msgSend as *const ());
            let _ = f(
                pb,
                objc_sel("setString:forType:"),
                nsstring(text),
                nsstring("public.utf8-plain-text"),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_percent_encoded_spaces_and_unicode() {
        assert_eq!(
            percent_decode("/Users/test/untitled%20folder%203"),
            "/Users/test/untitled folder 3"
        );
        assert_eq!(percent_decode("/tmp/a%2Bb"), "/tmp/a+b");
        assert_eq!(percent_decode("/tmp/raw%ZZ"), "/tmp/raw%ZZ");
    }

    #[test]
    fn url_string_to_dir_resolves_real_dir_with_spaces() {
        let base = std::env::temp_dir().join("foldernote hover test dir");
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(&base).unwrap();
        let encoded = format!(
            "file://localhost{}/",
            base.to_string_lossy().replace(' ', "%20")
        );
        assert_eq!(url_string_to_dir(&encoded), Some(base.clone()));
        let _ = std::fs::remove_dir_all(&base);
    }

    #[test]
    fn estimate_wrapped_lines_handles_multiline_and_long_lines() {
        assert_eq!(estimate_wrapped_lines("", 48), 1);
        assert_eq!(estimate_wrapped_lines("a\nb\nc", 48), 3);
        assert_eq!(estimate_wrapped_lines(&"x".repeat(97), 48), 3);
    }
}
