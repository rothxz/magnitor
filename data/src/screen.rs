//! Magnitor Remote's screen view (share.rs's `GET /v1/screen?app=<bundle path>&k=<key>`, or
//! `?desktop=1&k=<key>`, once control is allowed): one app's window, or the Mac's whole main
//! display, captured by ScreenCaptureKit and sent to the phone as JPEG frames that only that
//! phone can read. While it is shown, the pointer's `a:` ops land in it (`pointer::set_view`), so
//! a finger on the picture clicks the spot under it.
//!
//! **The window.** Only an app `control::apps` lists. It is opened, or brought to the front, and
//! its largest ordinary window on screen is the one shown, waited for up to `WINDOW_WAIT`. A
//! capture needs Screen Recording access (System Settings › Privacy & Security › Screen & System
//! Audio Recording); the first request asks macOS, which shows its prompt on the Mac.
//!
//! **Sealed.** share.rs's traffic is plain HTTP on the promise that no secret crosses it, and a
//! window is one. `k` is a P-256 key the phone made for this view alone (base64url of SEC1,
//! uncompressed, 65 bytes). It is part of the signed query, so no one else can swap theirs in.
//! The Mac answers with an ephemeral key of its own (`X-Magnitor-Key`), and both derive an
//! AES-256-GCM key: HKDF-SHA256 of their ECDH secret, salt `SALT`, info the phone's key then the
//! Mac's. The network sees only the frames' sizes and timing. (Someone able to answer in the
//! Mac's place could show the phone a picture of their own, but never read the Mac's.)
//!
//! **The stream** (`CONTENT_TYPE`), after the head: records, each a 4-byte big-endian length and
//! that many sealed bytes, whose nonce is 4 zero bytes and the record's index (from 0) as 8
//! big-endian bytes, so a record dropped, repeated or moved fails to open. Opened, a record is a
//! kind byte and its body: `INFO` first (JSON: `name`, `width`, `height`, the frames' size in
//! pixels), then `FRAME` (a JPEG) as the window changes, `ALIVE` (empty) when it hasn't for
//! `ALIVE_EVERY`, so a phone that left is noticed, and `END` (why, as text) last. A refusal before
//! the stream (no access, no window) is JSON, `{ ok: false, message }`, as a control's.
//!
//! The phone opens records with CryptoKit: remote/tools/window-interop.swift writes
//! `window-interop.json`, which the tests seal and open here, byte for byte.
use std::time::Duration;

pub const CONTENT_TYPE: &str = "application/x-magnitor-window";
pub const INFO: u8 = 1;
pub const FRAME: u8 = 2;
pub const ALIVE: u8 = 3;
pub const END: u8 = 4;
pub const SALT: &[u8] = b"magnitor-window-v1";
/// The frames' longer side at most, in pixels: sharp across a phone held sideways, and a frame
/// of a hundred-odd kilobytes.
pub const MAX_SIDE: f64 = 1600.0;
/// The desktop's frames' longer side at most: a whole display is read zoomed in on the phone.
pub const DESKTOP_SIDE: f64 = 1920.0;
/// What the desktop view is called.
pub const DESKTOP: &str = "Desktop";
/// Frames a second at most; a window that doesn't change sends none.
pub const FPS: i32 = 12;
pub const ALIVE_EVERY: Duration = Duration::from_secs(2);
/// How long an app just opened has to show a window.
pub const WINDOW_WAIT: Duration = Duration::from_secs(8);
/// JPEG's quality, 0 to 1.
pub const QUALITY: f64 = 0.6;

/// The frames' size in pixels for a window `width` × `height` points at `scale` pixels a point:
/// at most `side` on the longer side, each side even.
pub fn fit(width: f64, height: f64, scale: f64, side: f64) -> (usize, usize) {
    let (w, h) = (width.max(1.0) * scale.max(1.0), height.max(1.0) * scale.max(1.0));
    let k = (side / w.max(h)).min(1.0);
    let even = |v: f64| (((v * k) / 2.0).round() as usize * 2).max(2);
    (even(w), even(h))
}

/// The stream's first record: what the phone shows before the first frame.
pub fn info_json(name: &str, width: usize, height: usize) -> String {
    serde_json::json!({ "name": name, "width": width, "height": height }).to_string()
}

#[cfg(not(target_arch = "wasm32"))]
mod seal {
    use ring::{aead, agreement, hkdf, rand};

    /// Seals the stream's records, numbering them as it goes.
    pub struct Sealer {
        key: aead::LessSafeKey,
        next: u64,
    }

    /// The Mac's half of the handshake for the phone's key `phone` (SEC1, 65 bytes): its own
    /// public key, for `X-Magnitor-Key`, and the sealer; `None` for a key that isn't a P-256 point.
    pub fn handshake(phone: &[u8]) -> Option<(Vec<u8>, Sealer)> {
        if phone.len() != 65 || phone[0] != 4 {
            return None;
        }
        let rng = rand::SystemRandom::new();
        let mine = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).ok()?;
        let public = mine.compute_public_key().ok()?.as_ref().to_vec();
        let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, phone);
        let key = agreement::agree_ephemeral(mine, &peer, |secret| derive(secret, phone, &public)).ok()??;
        Some((public, Sealer { key, next: 0 }))
    }

    /// Both sides' key: HKDF-SHA256 of the ECDH secret, info the phone's key then the Mac's.
    pub fn derive(secret: &[u8], phone: &[u8], mac: &[u8]) -> Option<aead::LessSafeKey> {
        let info = [phone, mac];
        let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, super::SALT).extract(secret);
        let okm = prk.expand(&info, &aead::AES_256_GCM).ok()?;
        Some(aead::LessSafeKey::new(aead::UnboundKey::from(okm)))
    }

    /// Record `n`'s nonce: 4 zero bytes, then `n`.
    pub fn nonce(n: u64) -> aead::Nonce {
        let mut bytes = [0u8; aead::NONCE_LEN];
        bytes[4..].copy_from_slice(&n.to_be_bytes());
        aead::Nonce::assume_unique_for_key(bytes)
    }

    impl Sealer {
        /// A sealer for a key both sides already hold: the phone's vector, in tests.
        #[cfg(test)]
        pub fn with_key(key: aead::LessSafeKey) -> Sealer {
            Sealer { key, next: 0 }
        }

        /// The next record, as it goes on the wire: its length, then `kind` and `body` sealed.
        pub fn seal(&mut self, kind: u8, body: &[u8]) -> Vec<u8> {
            let mut sealed = Vec::with_capacity(body.len() + 1 + aead::MAX_TAG_LEN);
            sealed.push(kind);
            sealed.extend_from_slice(body);
            // Fails only past GCM's 64 GB a record.
            self.key.seal_in_place_append_tag(nonce(self.next), aead::Aad::empty(), &mut sealed).expect("a record under GCM's limit");
            self.next += 1;
            let mut out = Vec::with_capacity(sealed.len() + 4);
            out.extend_from_slice(&(sealed.len() as u32).to_be_bytes());
            out.extend_from_slice(&sealed);
            out
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub use seal::{handshake, Sealer};

/// The web build serves no phone.
#[cfg(target_arch = "wasm32")]
pub struct Sealer;
#[cfg(target_arch = "wasm32")]
impl Sealer {
    pub fn seal(&mut self, _kind: u8, _body: &[u8]) -> Vec<u8> {
        Vec::new()
    }
}
#[cfg(target_arch = "wasm32")]
pub fn handshake(_phone: &[u8]) -> Option<(Vec<u8>, Sealer)> {
    None
}

/// What a window gave the stream: a frame (a JPEG), nothing new for a while, or its end.
pub enum Next {
    Frame(Vec<u8>),
    Quiet,
    Stopped,
}

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use crate::control;
    use block2::RcBlock;
    use objc2::rc::Retained;
    use objc2::runtime::{NSObject, NSObjectProtocol, ProtocolObject};
    use objc2::{define_class, msg_send, AnyThread, DefinedClass};
    use objc2_core_foundation::CFRetained;
    use objc2_core_media::{CMSampleBuffer, CMTime, CMTimeFlags};
    use objc2_core_video::CVImageBuffer;
    use objc2_foundation::{NSArray, NSBundle, NSError, NSString};
    use objc2_screen_capture_kit::{
        SCContentFilter, SCFrameStatus, SCShareableContent, SCStream, SCStreamConfiguration, SCStreamDelegate, SCStreamOutput,
        SCStreamOutputType, SCWindow,
    };
    use objc2_core_foundation::CGRect;
    use std::ffi::{c_char, c_void};
    use std::sync::OnceLock;
    use std::ptr::{addr_of, null, NonNull};
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{mpsc, Arc, Condvar, Mutex, MutexGuard};
    use std::time::Instant;

    extern "C" {
        // <dlfcn.h>, in libSystem.
        fn dlopen(path: *const c_char, mode: i32) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
    }
    const RTLD_LAZY: i32 = 1;

    /// ScreenCaptureKit, loaded the first time a window is asked for, and its frame-status key
    /// (`SCStreamFrameInfoStatus`). The host's link names only the frameworks it uses itself,
    /// which this isn't one of, and objc2 finds its classes at run time: so it is opened here,
    /// as control.rs opens login.framework, rather than linked. `None` on a macOS without it.
    fn kit() -> Option<&'static NSString> {
        static KEY: OnceLock<usize> = OnceLock::new();
        let key = *KEY.get_or_init(|| {
            // SAFETY: NUL-terminated strings; the framework stays loaded (never `dlclose`d), and
            // the symbol, when found, is `NSString * const`, a constant string that lives as long.
            unsafe {
                let handle = dlopen(c"/System/Library/Frameworks/ScreenCaptureKit.framework/ScreenCaptureKit".as_ptr(), RTLD_LAZY);
                if handle.is_null() {
                    return 0;
                }
                let symbol = dlsym(handle, c"SCStreamFrameInfoStatus".as_ptr()) as *const *const NSString;
                if symbol.is_null() { 0 } else { *symbol as usize }
            }
        });
        // SAFETY: a constant NSString, never released (above).
        (key != 0).then(|| unsafe { &*(key as *const NSString) })
    }

    const ACCESS: &str = "Allow Magnitor in System Settings › Privacy & Security › Screen & System Audio Recording on your Mac, then quit and reopen Magnitor there.";

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGPreflightScreenCaptureAccess() -> bool;
        fn CGRequestScreenCaptureAccess() -> bool;
        fn CGMainDisplayID() -> u32;
    }
    /// VideoToolbox's `VTCreateCGImageFromCVPixelBuffer`, opened like ScreenCaptureKit (`kit`).
    /// A `#[link]` here doesn't reach the app's final link (this crate ends up in a static library,
    /// and the host's Package.swift names only the frameworks it uses), so a Mac SDK that doesn't
    /// pull VideoToolbox in on its own (Xcode 26's) failed the link. `None` if it can't be found.
    type CreateImage = unsafe extern "C" fn(pixel_buffer: *const c_void, options: *const c_void, image: *mut *const c_void) -> i32;
    fn create_image() -> Option<CreateImage> {
        static FUNCTION: OnceLock<usize> = OnceLock::new();
        let function = *FUNCTION.get_or_init(|| {
            // SAFETY: NUL-terminated strings; the framework stays loaded (never `dlclose`d).
            unsafe {
                let handle = dlopen(c"/System/Library/Frameworks/VideoToolbox.framework/VideoToolbox".as_ptr(), RTLD_LAZY);
                if handle.is_null() { 0 } else { dlsym(handle, c"VTCreateCGImageFromCVPixelBuffer".as_ptr()) as usize }
            }
        });
        // SAFETY: a non-null address dlsym gave for that function, whose C signature `CreateImage` is.
        (function != 0).then(|| unsafe { std::mem::transmute::<usize, CreateImage>(function) })
    }
    /// CoreMedia's two reads of a sample, opened like VideoToolbox (`create_image`) and called in
    /// place of objc2-core-media's, which link it: the desktop widget's library takes this crate
    /// whole and links no CoreMedia, so its link failed. `None` if CoreMedia can't be found.
    struct Media {
        image_buffer: unsafe extern "C" fn(sample: *const c_void) -> *mut CVImageBuffer,
        attachments: unsafe extern "C" fn(sample: *const c_void, create: u8) -> *const c_void,
    }
    fn media() -> Option<&'static Media> {
        static MEDIA: OnceLock<Option<Media>> = OnceLock::new();
        MEDIA
            .get_or_init(|| {
                // SAFETY: NUL-terminated strings; the framework stays loaded (never `dlclose`d), and
                // each non-null address is that function, whose C signature its field's type is.
                unsafe {
                    let handle = dlopen(c"/System/Library/Frameworks/CoreMedia.framework/CoreMedia".as_ptr(), RTLD_LAZY);
                    if handle.is_null() {
                        return None;
                    }
                    let image_buffer = dlsym(handle, c"CMSampleBufferGetImageBuffer".as_ptr());
                    let attachments = dlsym(handle, c"CMSampleBufferGetSampleAttachmentsArray".as_ptr());
                    if image_buffer.is_null() || attachments.is_null() {
                        return None;
                    }
                    Some(Media { image_buffer: std::mem::transmute(image_buffer), attachments: std::mem::transmute(attachments) })
                }
            })
            .as_ref()
    }
    #[link(name = "ImageIO", kind = "framework")]
    extern "C" {
        fn CGImageDestinationCreateWithData(data: *const c_void, kind: *const c_void, count: usize, options: *const c_void) -> *const c_void;
        fn CGImageDestinationAddImage(destination: *const c_void, image: *const c_void, properties: *const c_void);
        fn CGImageDestinationFinalize(destination: *const c_void) -> bool;
        static kCGImageDestinationLossyCompressionQuality: *const c_void;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
        fn CFDataCreateMutable(allocator: *const c_void, capacity: isize) -> *const c_void;
        fn CFDataGetLength(data: *const c_void) -> isize;
        fn CFDataGetBytePtr(data: *const c_void) -> *const u8;
        fn CFStringCreateWithCString(allocator: *const c_void, text: *const c_char, encoding: u32) -> *const c_void;
        fn CFNumberCreate(allocator: *const c_void, kind: isize, value: *const c_void) -> *const c_void;
        fn CFNumberGetValue(number: *const c_void, kind: isize, value: *mut c_void) -> bool;
        fn CFDictionaryCreate(
            allocator: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            count: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> *const c_void;
        fn CFDictionaryGetValue(dictionary: *const c_void, key: *const c_void) -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, index: isize) -> *const c_void;
        // Only their addresses are taken.
        static kCFTypeDictionaryKeyCallBacks: u8;
        static kCFTypeDictionaryValueCallBacks: u8;
    }
    const UTF8: u32 = 0x0800_0100;
    const SINT64: isize = 4;
    const FLOAT64: isize = 6;

    /// An object or buffer handed to the thread that waits for it. ScreenCaptureKit's objects are
    /// safe to use from any thread; objc2 only can't know it.
    struct Sent<T>(T);
    // SAFETY: as above; each is used by one thread at a time.
    unsafe impl<T> Send for Sent<T> {}

    fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
        m.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// The newest frame not yet sent (an older one is dropped for it), and whether the capture
    /// stopped (the window closed).
    #[derive(Default)]
    struct Latest {
        frame: Mutex<Option<Sent<CFRetained<CVImageBuffer>>>>,
        ready: Condvar,
        stopped: AtomicBool,
    }

    define_class!(
        // SAFETY: NSObject has no subclassing requirements, and `Output` doesn't implement Drop.
        #[unsafe(super(NSObject))]
        #[name = "MagnitorWindowOutput"]
        #[ivars = Arc<Latest>]
        struct Output;

        unsafe impl NSObjectProtocol for Output {}

        unsafe impl SCStreamOutput for Output {
            #[unsafe(method(stream:didOutputSampleBuffer:ofType:))]
            fn did_output(&self, _stream: &SCStream, sample: &CMSampleBuffer, kind: SCStreamOutputType) {
                if kind != SCStreamOutputType::Screen || !complete(sample) {
                    return;
                }
                let Some(media) = media() else { return };
                // SAFETY: a screen sample's buffer (CoreMedia's Get rule: not ours until retained),
                // retained here for as long as it is kept.
                let buffer = unsafe { (media.image_buffer)(sample as *const CMSampleBuffer as *const c_void) };
                let Some(buffer) = NonNull::new(buffer).map(|b| unsafe { CFRetained::retain(b) }) else { return };
                let latest = self.ivars();
                *lock(&latest.frame) = Some(Sent(buffer));
                latest.ready.notify_one();
            }
        }

        unsafe impl SCStreamDelegate for Output {
            #[unsafe(method(stream:didStopWithError:))]
            fn did_stop(&self, _stream: &SCStream, _error: &NSError) {
                let latest = self.ivars();
                latest.stopped.store(true, Ordering::SeqCst);
                latest.ready.notify_one();
            }
        }
    );

    impl Output {
        fn new(latest: Arc<Latest>) -> Retained<Self> {
            let this = Self::alloc().set_ivars(latest);
            // SAFETY: NSObject's `init`, on a fresh allocation.
            unsafe { msg_send![super(this), init] }
        }
    }

    /// Whether a sample is a new picture: ScreenCaptureKit also sends one when nothing changed
    /// (`Idle`), or the window is hidden (`Blank`, `Suspended`).
    fn complete(sample: &CMSampleBuffer) -> bool {
        // SAFETY: the array and its first dictionary are the sample's, alive while it is; the
        // status is a CFNumber, read as the integer it is.
        let Some(media) = media() else { return false };
        unsafe {
            let array = (media.attachments)(sample as *const CMSampleBuffer as *const c_void, 0);
            if array.is_null() || CFArrayGetCount(array) < 1 {
                return false;
            }
            let info = CFArrayGetValueAtIndex(array, 0);
            let Some(key) = kit() else { return false };
            let value = CFDictionaryGetValue(info, key as *const NSString as *const c_void);
            let mut status: i64 = -1;
            !value.is_null() && CFNumberGetValue(value, SINT64, &mut status as *mut i64 as *mut c_void) && status == SCFrameStatus::Complete.0 as i64
        }
    }

    /// A frame as a JPEG at `QUALITY`, by ImageIO.
    fn jpeg(buffer: &CVImageBuffer) -> Option<Vec<u8>> {
        let create_image = create_image()?;
        // SAFETY: each object made here is released once, below; `buffer` is alive throughout.
        unsafe {
            let mut image: *const c_void = null();
            if create_image(buffer as *const CVImageBuffer as *const c_void, null(), &mut image) != 0 || image.is_null() {
                return None;
            }
            let data = CFDataCreateMutable(null(), 0);
            let kind = CFStringCreateWithCString(null(), c"public.jpeg".as_ptr(), UTF8);
            let destination = CGImageDestinationCreateWithData(data, kind, 1, null());
            let quality = QUALITY;
            let number = CFNumberCreate(null(), FLOAT64, &quality as *const f64 as *const c_void);
            let keys = [kCGImageDestinationLossyCompressionQuality];
            let values = [number];
            let options = CFDictionaryCreate(
                null(),
                keys.as_ptr(),
                values.as_ptr(),
                1,
                addr_of!(kCFTypeDictionaryKeyCallBacks) as *const c_void,
                addr_of!(kCFTypeDictionaryValueCallBacks) as *const c_void,
            );
            let made = !destination.is_null() && {
                CGImageDestinationAddImage(destination, image, options);
                CGImageDestinationFinalize(destination)
            };
            let out = made.then(|| std::slice::from_raw_parts(CFDataGetBytePtr(data), CFDataGetLength(data) as usize).to_vec());
            for cf in [options, number, destination, kind, data, image] {
                if !cf.is_null() {
                    CFRelease(cf);
                }
            }
            out
        }
    }

    fn describe(error: *mut NSError) -> String {
        // SAFETY: an error ScreenCaptureKit handed back, or null.
        unsafe { error.as_ref() }.map_or_else(|| "ScreenCaptureKit didn’t say why.".into(), |e| e.localizedDescription().to_string())
    }

    /// The windows and apps there are to capture, as ScreenCaptureKit lists them.
    fn shareable() -> Result<Retained<SCShareableContent>, String> {
        let (tx, rx) = mpsc::channel::<Result<Sent<Retained<SCShareableContent>>, String>>();
        let done = RcBlock::new(move |content: *mut SCShareableContent, error: *mut NSError| {
            // SAFETY: the content handed to the block, retained to outlive it.
            let content = unsafe { Retained::retain(content) };
            let _ = tx.send(content.map(Sent).ok_or_else(|| describe(error)));
        });
        // SAFETY: the block is retained by the call until it runs.
        unsafe { SCShareableContent::getShareableContentExcludingDesktopWindows_onScreenWindowsOnly_completionHandler(true, true, &done) };
        match rx.recv_timeout(Duration::from_secs(5)) {
            Ok(r) => r.map(|c| c.0).map_err(|e| format!("Couldn’t list the Mac’s windows: {e}")),
            Err(_) => Err("Your Mac didn’t list its windows in time.".into()),
        }
    }

    /// The app's largest ordinary window on screen: the document, not a palette or a menu.
    fn largest(content: &SCShareableContent, bundle: &str) -> Option<Retained<SCWindow>> {
        // SAFETY: plain reads of ScreenCaptureKit's objects.
        unsafe {
            let windows = content.windows();
            (0..windows.count())
                .map(|i| windows.objectAtIndex(i))
                .filter(|w| w.windowLayer() == 0 && w.isOnScreen())
                .filter(|w| w.owningApplication().is_some_and(|a| a.bundleIdentifier().to_string() == bundle))
                .filter(|w| w.frame().size.width >= 80.0 && w.frame().size.height >= 60.0)
                .max_by(|a, b| {
                    let area = |w: &SCWindow| w.frame().size.width * w.frame().size.height;
                    area(&**a).total_cmp(&area(&**b))
                })
        }
    }

    fn bundle_id(path: &str) -> Option<String> {
        // A bundle that is a link (Safari's) is read at its target.
        let path = std::fs::canonicalize(path).map_or_else(|_| path.to_owned(), |p| p.to_string_lossy().into_owned());
        NSBundle::bundleWithPath(&NSString::from_str(&path))?.bundleIdentifier().map(|s| s.to_string())
    }

    /// One app's window, being captured until dropped.
    pub struct Window {
        stream: Retained<SCStream>,
        _output: Retained<Output>,
        latest: Arc<Latest>,
        view: u64,
        pub name: String,
        pub width: usize,
        pub height: usize,
    }

    impl Window {
        /// `app`'s window, the app opened or brought to the front first; or what to tell the phone.
        pub fn open(app: &str, apps: &[control::App]) -> Result<Window, String> {
            let Some(listed) = apps.iter().find(|a| a.path == app) else {
                return Err("Only apps in the Applications folders open from your iPhone.".into());
            };
            can_capture()?;
            let bundle = bundle_id(app).ok_or_else(|| format!("Couldn’t read {}’s bundle.", listed.name))?;
            control::open(app, apps)?;
            let deadline = Instant::now() + WINDOW_WAIT;
            let window = loop {
                let content = shareable()?;
                if let Some(w) = largest(&content, &bundle) {
                    break w;
                }
                if Instant::now() >= deadline {
                    return Err(format!("{} has no window open. Open one on your Mac, then try again.", listed.name));
                }
                std::thread::sleep(Duration::from_millis(400));
            };
            // SAFETY: a window ScreenCaptureKit listed; the filter is made as its documentation says.
            let (filter, frame) = unsafe { (SCContentFilter::initWithDesktopIndependentWindow(SCContentFilter::alloc(), &window), window.frame()) };
            Self::capture(&filter, frame, MAX_SIDE, listed.name.clone())
        }

        /// The Mac's main display, all of it: its apps, the Dock and the menu bar.
        pub fn desktop() -> Result<Window, String> {
            can_capture()?;
            let content = shareable()?;
            // SAFETY: plain reads of ScreenCaptureKit's objects; the filter is made as its
            // documentation says, excluding no window.
            let (filter, frame) = unsafe {
                let displays = content.displays();
                let main = CGMainDisplayID();
                let all: Vec<_> = (0..displays.count()).map(|i| displays.objectAtIndex(i)).collect();
                let display = all.iter().find(|d| d.displayID() == main).or(all.first()).ok_or("Your Mac has no display to show.")?;
                let none: Retained<NSArray<SCWindow>> = NSArray::new();
                (SCContentFilter::initWithDisplay_excludingWindows(SCContentFilter::alloc(), display, &none), display.frame())
            };
            Self::capture(&filter, frame, DESKTOP_SIDE, DESKTOP.into())
        }

        fn capture(filter: &SCContentFilter, frame: CGRect, side: f64, name: String) -> Result<Window, String> {
            // SAFETY: ScreenCaptureKit's objects, made and configured as its documentation says;
            // the output outlives the stream (both are kept in the Window, the stream dropped first).
            unsafe {
                let scale = SCShareableContent::infoForFilter(filter).pointPixelScale() as f64;
                let (width, height) = fit(frame.size.width, frame.size.height, scale, side);
                let config = SCStreamConfiguration::new();
                config.setWidth(width);
                config.setHeight(height);
                // CMTimeMake(1, FPS), written out: calling it would link CoreMedia (`media`).
                config.setMinimumFrameInterval(CMTime { value: 1, timescale: FPS, flags: CMTimeFlags::Valid, epoch: 0 });
                config.setPixelFormat(u32::from_be_bytes(*b"BGRA"));
                config.setShowsCursor(true);
                config.setQueueDepth(5);
                config.setScalesToFit(true);
                config.setPreservesAspectRatio(true);
                config.setIgnoreShadowsSingleWindow(true);
                let latest = Arc::new(Latest::default());
                let output = Output::new(latest.clone());
                let delegate: &ProtocolObject<dyn SCStreamDelegate> = ProtocolObject::from_ref(&*output);
                let stream = SCStream::initWithFilter_configuration_delegate(SCStream::alloc(), filter, &config, Some(delegate));
                let sink: &ProtocolObject<dyn SCStreamOutput> = ProtocolObject::from_ref(&*output);
                stream
                    .addStreamOutput_type_sampleHandlerQueue_error(sink, SCStreamOutputType::Screen, None)
                    .map_err(|e| format!("Couldn’t capture {name}: {}", e.localizedDescription()))?;
                let (tx, rx) = mpsc::channel::<Option<String>>();
                let started = RcBlock::new(move |error: *mut NSError| {
                    let _ = tx.send((!error.is_null()).then(|| describe(error)));
                });
                stream.startCaptureWithCompletionHandler(Some(&*started));
                match rx.recv_timeout(Duration::from_secs(5)) {
                    Ok(None) => {
                        let view = crate::pointer::set_view([frame.origin.x, frame.origin.y, frame.size.width, frame.size.height]);
                        Ok(Window { stream, _output: output, latest, view, name, width, height })
                    }
                    Ok(Some(e)) => Err(format!("Couldn’t capture {name}: {e}")),
                    Err(_) => Err(format!("Couldn’t capture {name}: it didn’t start in time.")),
                }
            }
        }

        /// The next frame, waiting up to `wait` for the window to change.
        pub fn next(&self, wait: Duration) -> Next {
            let deadline = Instant::now() + wait;
            let mut slot = lock(&self.latest.frame);
            while slot.is_none() && !self.latest.stopped.load(Ordering::SeqCst) {
                let left = deadline.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    return Next::Quiet;
                }
                slot = self.latest.ready.wait_timeout(slot, left).unwrap_or_else(|e| e.into_inner()).0;
            }
            let Some(frame) = slot.take() else { return Next::Stopped };
            drop(slot);
            // A frame ImageIO can't encode is skipped, as an unchanged one is.
            jpeg(&frame.0).map_or(Next::Quiet, Next::Frame)
        }
    }

    /// Whether this Mac can capture its screen: ScreenCaptureKit there, and Magnitor allowed.
    fn can_capture() -> Result<(), String> {
        if kit().is_none() {
            return Err("This Mac can’t show its screen: its macOS has no ScreenCaptureKit.".into());
        }
        // SAFETY: no arguments; the process's own access, asked once by macOS.
        if !unsafe { CGPreflightScreenCaptureAccess() } {
            unsafe { CGRequestScreenCaptureAccess() };
            return Err(ACCESS.into());
        }
        Ok(())
    }

    impl Drop for Window {
        fn drop(&mut self) {
            crate::pointer::clear_view(self.view);
            // SAFETY: stopping a stream that was started; no completion needed.
            unsafe { self.stream.stopCaptureWithCompletionHandler(None) };
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::Window;

#[cfg(not(target_os = "macos"))]
mod other {
    use super::Next;
    use crate::control;
    use std::time::Duration;

    pub struct Window {
        pub name: String,
        pub width: usize,
        pub height: usize,
    }

    impl Window {
        pub fn open(_app: &str, _apps: &[control::App]) -> Result<Window, String> {
            Err("Only a Mac shows its windows on your iPhone.".into())
        }
        pub fn desktop() -> Result<Window, String> {
            Err("Only a Mac shows its screen on your iPhone.".into())
        }
        pub fn next(&self, _wait: Duration) -> Next {
            Next::Stopped
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub use other::Window;

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use ring::{aead, agreement, rand};

    /// The phone's side: its key, then a reader of the Mac's records.
    struct Phone {
        key: aead::LessSafeKey,
        next: u64,
    }

    fn pair() -> (Phone, Sealer) {
        let rng = rand::SystemRandom::new();
        let mine = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).unwrap();
        let public = mine.compute_public_key().unwrap().as_ref().to_vec();
        let (mac, sealer) = handshake(&public).unwrap();
        let peer = agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, mac.clone());
        let key = agreement::agree_ephemeral(mine, &peer, |s| seal::derive(s, &public, &mac)).unwrap().unwrap();
        (Phone { key, next: 0 }, sealer)
    }

    impl Phone {
        fn open(&mut self, record: &[u8]) -> Option<(u8, Vec<u8>)> {
            let len = u32::from_be_bytes(record.get(..4)?.try_into().ok()?) as usize;
            let mut sealed = record.get(4..4 + len)?.to_vec();
            let plain = self.key.open_in_place(seal::nonce(self.next), aead::Aad::empty(), &mut sealed).ok()?;
            self.next += 1;
            Some((plain[0], plain[1..].to_vec()))
        }
    }

    #[test]
    fn the_phone_opens_what_the_mac_seals() {
        let (mut phone, mut mac) = pair();
        let info = mac.seal(INFO, info_json("Notes", 1600, 1000).as_bytes());
        let frame = mac.seal(FRAME, &[0xff, 0xd8, 1, 2, 3]);
        let alive = mac.seal(ALIVE, &[]);
        let (kind, body) = phone.open(&info).unwrap();
        let j: serde_json::Value = serde_json::from_slice(&body).unwrap();
        assert_eq!((kind, &j["name"], &j["width"], &j["height"]), (INFO, &serde_json::json!("Notes"), &serde_json::json!(1600), &serde_json::json!(1000)));
        assert_eq!(phone.open(&frame).unwrap(), (FRAME, vec![0xff, 0xd8, 1, 2, 3]));
        assert_eq!(phone.open(&alive).unwrap(), (ALIVE, vec![]));
        // The body never crosses in the clear.
        assert!(!info.windows(5).any(|w| w == b"Notes"));
    }

    #[test]
    fn a_record_changed_dropped_or_replayed_fails() {
        let (mut phone, mut mac) = pair();
        let first = mac.seal(FRAME, b"one");
        let second = mac.seal(FRAME, b"two");
        let mut changed = first.clone();
        *changed.last_mut().unwrap() ^= 1;
        assert!(phone.open(&changed).is_none());
        // Out of order: the second record under the first's number.
        assert!(phone.open(&second).is_none());
        assert_eq!(phone.open(&first).unwrap().1, b"one");
        assert!(phone.open(&first).is_none());
        assert_eq!(phone.open(&second).unwrap().1, b"two");
    }

    #[test]
    fn another_phone_cant_read_it() {
        let (_, mut mac) = pair();
        let (mut other, _) = pair();
        assert!(other.open(&mac.seal(FRAME, b"secret")).is_none());
    }

    #[test]
    fn only_a_p256_point_is_a_key() {
        assert!(handshake(&[4; 65]).is_none());
        assert!(handshake(&[4; 33]).is_none());
        assert!(handshake(&[]).is_none());
    }

    /// remote/tools/window-interop.swift's vector: CryptoKit, as the phone's view uses it, derives
    /// the key ring does from the same secret, opens what ring seals, and ring opens what it seals.
    #[test]
    fn the_phones_cryptokit_opens_what_ring_seals() {
        let v: serde_json::Value = serde_json::from_str(include_str!("window-interop.json")).unwrap();
        let bytes = |k: &str| -> Vec<u8> {
            let s = v[k].as_str().unwrap();
            (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
        };
        let records: Vec<Vec<u8>> = v["records"].as_array().unwrap().iter().map(|r| {
            let s = r.as_str().unwrap();
            (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
        }).collect();
        let (phone, mac, secret) = (bytes("phone"), bytes("mac"), bytes("secret"));
        let info = v["info"].as_str().unwrap().as_bytes();
        let frame = bytes("frame");
        // The Mac's records are byte for byte the phone's.
        let mut sealer = Sealer::with_key(seal::derive(&secret, &phone, &mac).unwrap());
        assert_eq!(sealer.seal(INFO, info), records[0]);
        assert_eq!(sealer.seal(FRAME, &frame), records[1]);
        // And the phone's open here.
        let mut reader = Phone { key: seal::derive(&secret, &phone, &mac).unwrap(), next: 0 };
        assert_eq!(reader.open(&records[0]).unwrap(), (INFO, info.to_vec()));
        assert_eq!(reader.open(&records[1]).unwrap(), (FRAME, frame));
    }

    #[test]
    fn frames_fit_and_are_even() {
        assert_eq!(fit(1440.0, 900.0, 2.0, MAX_SIDE), (1600, 1000));
        assert_eq!(fit(500.0, 301.0, 1.0, MAX_SIDE), (500, 302));
        assert_eq!(fit(900.0, 1440.0, 2.0, MAX_SIDE), (1000, 1600));
        assert_eq!(fit(0.0, 0.0, 0.0, MAX_SIDE), (2, 2));
        assert_eq!(fit(1512.0, 982.0, 2.0, DESKTOP_SIDE), (1920, 1246));
    }
}
