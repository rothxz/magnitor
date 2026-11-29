//! Magnitor Remote's trackpad (share.rs's `POST /v1/pointer?ops=…`, once control is allowed):
//! the pointer moved, clicked, scrolled and held down for a drag, by CoreGraphics' events as a
//! mouse would post them.
//!
//! A request carries the moves and presses the phone gathered since its last one, in order,
//! as `ops`: `m:dx,dy` (move by points), `s:dx,dy` (scroll by pixels, content following the
//! finger), `c:l` or `c:r` (click left or right), `d` and `u` (the left button down and up,
//! for a drag). The pointer stays on a display: past every display's edge it stops at the
//! edge of the one it was on.
//!
//! The screen view (screen.rs) adds what a finger on the Mac's picture does: `a:fx,fy` moves
//! the pointer to that spot of what is shown, as fractions of its width and height (the desktop,
//! or the app's window as it was when the view opened: `set_view`), dragging if the button is
//! held; `k:name[,mods]` presses a key (`KEYS`, or a letter or digit, by a US layout) with
//! modifiers `c` ⌘, `s` ⇧, `o` ⌥, `t` ⌃; and `t:<base64url>` types that UTF-8 text as it is,
//! whatever the Mac's layout.
//!
//! Posting events needs Accessibility access (System Settings › Privacy & Security ›
//! Accessibility): `allowed` says whether Magnitor has it, and `ask_access` asks once.

/// One thing the phone's trackpad, or a finger on the Mac's picture, did.
#[derive(Debug, PartialEq, Clone)]
pub enum Op {
    Move(f64, f64),
    /// To a spot of what the screen view shows, as fractions of it.
    At(f64, f64),
    Scroll(i32, i32),
    Click(Button),
    Down,
    Up,
    Key(u16, Mods),
    Text(String),
}

/// A key's modifiers.
#[derive(Debug, PartialEq, Clone, Copy, Default)]
pub struct Mods {
    pub command: bool,
    pub shift: bool,
    pub option: bool,
    pub control: bool,
}

impl Mods {
    fn parse(text: &str) -> Option<Mods> {
        let mut m = Mods::default();
        for c in text.chars() {
            match c {
                'c' => m.command = true,
                's' => m.shift = true,
                'o' => m.option = true,
                't' => m.control = true,
                _ => return None,
            }
        }
        Some(m)
    }

    /// As CGEventFlags.
    pub fn flags(self) -> u64 {
        (if self.shift { 0x2_0000 } else { 0 })
            | (if self.control { 0x4_0000 } else { 0 })
            | (if self.option { 0x8_0000 } else { 0 })
            | (if self.command { 0x10_0000 } else { 0 })
    }
}

/// Keys by name, as macOS numbers them (<HIToolbox/Events.h>).
pub const KEYS: &[(&str, u16)] = &[
    ("return", 36),
    ("tab", 48),
    ("space", 49),
    ("delete", 51),
    ("escape", 53),
    ("forwarddelete", 117),
    ("home", 115),
    ("end", 119),
    ("pageup", 116),
    ("pagedown", 121),
    ("left", 123),
    ("right", 124),
    ("down", 125),
    ("up", 126),
];

/// A key `k:` names: one of `KEYS`, or a letter or digit.
pub fn key_code(name: &str) -> Option<u16> {
    if let Some((_, code)) = KEYS.iter().find(|(n, _)| *n == name) {
        return Some(*code);
    }
    let mut chars = name.chars();
    let c = chars.next()?.to_ascii_lowercase();
    if chars.next().is_some() || !c.is_ascii_alphanumeric() {
        return None;
    }
    US.iter().position(|k| *k == c as u8).map(|i| i as u16)
}

/// Key codes 0 to 47 on a US layout (`_` for none here), for shortcuts (⌘C), which name a key,
/// not a character.
const US: &[u8; 48] = b"asdfhgzxcv_bqweryt123465=97-80]ou[ip_lj'k;_,/nm.";

/// The most text one `t:` op types.
pub const MAX_TEXT: usize = 512;

#[derive(Debug, PartialEq, Clone, Copy)]
pub enum Button {
    Left,
    Right,
}

/// The most ops one request may carry.
pub const MAX_OPS: usize = 256;
/// The furthest one move or scroll may go, so a garbled request can't fling the pointer.
const MAX_STEP: f64 = 4000.0;

/// `ops` as the phone writes them, or `None` when any is malformed or there are too many.
pub fn parse_ops(text: &str) -> Option<Vec<Op>> {
    let pair = |v: &str| {
        let (x, y) = v.split_once(',')?;
        let (x, y) = (x.trim().parse::<f64>().ok()?, y.trim().parse::<f64>().ok()?);
        (x.is_finite() && y.is_finite()).then(|| (x.clamp(-MAX_STEP, MAX_STEP), y.clamp(-MAX_STEP, MAX_STEP)))
    };
    let ops: Option<Vec<Op>> = text
        .split(';')
        .filter(|s| !s.is_empty())
        .map(|op| match op.split_once(':') {
            Some(("m", v)) => pair(v).map(|(x, y)| Op::Move(x, y)),
            Some(("a", v)) => pair(v).map(|(x, y)| Op::At(x.clamp(0.0, 1.0), y.clamp(0.0, 1.0))),
            Some(("k", v)) => {
                let (name, mods) = v.split_once(',').unwrap_or((v, ""));
                Some(Op::Key(key_code(name)?, Mods::parse(mods)?))
            }
            Some(("t", v)) => {
                let text = String::from_utf8(crate::guard::unbase64url(v)?).ok()?;
                (!text.is_empty() && text.chars().count() <= MAX_TEXT).then_some(Op::Text(text))
            }
            Some(("s", v)) => pair(v).map(|(x, y)| Op::Scroll(x.round() as i32, y.round() as i32)),
            Some(("c", "l")) => Some(Op::Click(Button::Left)),
            Some(("c", "r")) => Some(Op::Click(Button::Right)),
            None if op == "d" => Some(Op::Down),
            None if op == "u" => Some(Op::Up),
            _ => None,
        })
        .collect();
    ops.filter(|o| !o.is_empty() && o.len() <= MAX_OPS)
}

/// How many clicks a click makes, as macOS counts a double-click: the same button again
/// within the interval counts on (up to three), else it starts at one.
pub fn click_count(last: Option<(std::time::Instant, Button, i64)>, button: Button, now: std::time::Instant) -> i64 {
    const DOUBLE: std::time::Duration = std::time::Duration::from_millis(500);
    match last {
        Some((at, b, n)) if b == button && now.duration_since(at) <= DOUBLE => (n % 3) + 1,
        _ => 1,
    }
}

/// What the screen view shows, in the Mac's global points (x, y, width, height), and which view
/// set it: `a:` ops land in it. None while nothing is shown (the main display then).
static VIEW: std::sync::Mutex<Option<(u64, [f64; 4])>> = std::sync::Mutex::new(None);
static VIEWS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A view now shows `rect`: its number, for `clear_view`.
pub fn set_view(rect: [f64; 4]) -> u64 {
    let n = VIEWS.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
    *VIEW.lock().unwrap_or_else(|e| e.into_inner()) = Some((n, rect));
    n
}

/// View `n` closed; a newer one's rect stays.
pub fn clear_view(n: u64) {
    let mut v = VIEW.lock().unwrap_or_else(|e| e.into_inner());
    if v.is_some_and(|(m, _)| m == n) {
        *v = None;
    }
}

fn view() -> Option<[f64; 4]> {
    VIEW.lock().unwrap_or_else(|e| e.into_inner()).map(|(_, r)| r)
}

/// The spot `fx`, `fy` (fractions) of `rect`, kept a point inside it.
pub fn spot(rect: [f64; 4], fx: f64, fy: f64) -> (f64, f64) {
    let [x, y, w, h] = rect;
    ((x + fx * w).clamp(x, x + (w - 1.0).max(0.0)), (y + fy * h).clamp(y, y + (h - 1.0).max(0.0)))
}

pub const NO_ACCESS: &str = "Magnitor needs Accessibility access on your Mac to move the pointer: allow it in System Settings › Privacy & Security › Accessibility, then try again.";

#[cfg(target_os = "macos")]
mod mac {
    use super::*;
    use std::ffi::c_void;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::Mutex;
    use std::time::Instant;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }
    type CGEventRef = *mut c_void;

    // <CoreGraphics/CGEventTypes.h> and <CGEvent.h>.
    const MOUSE_MOVED: u32 = 5;
    const LEFT_DOWN: u32 = 1;
    const LEFT_UP: u32 = 2;
    const RIGHT_DOWN: u32 = 3;
    const RIGHT_UP: u32 = 4;
    const LEFT_DRAGGED: u32 = 6;
    const BUTTON_LEFT: u32 = 0;
    const BUTTON_RIGHT: u32 = 1;
    const HID_TAP: u32 = 0;
    const FIELD_CLICK_STATE: u32 = 1;
    const FIELD_DELTA_X: u32 = 4;
    const FIELD_DELTA_Y: u32 = 5;
    const SCROLL_PIXEL: u32 = 0;

    #[link(name = "CoreGraphics", kind = "framework")]
    extern "C" {
        fn CGEventCreate(source: *const c_void) -> CGEventRef;
        fn CGEventGetLocation(event: CGEventRef) -> CGPoint;
        fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: CGPoint, button: u32) -> CGEventRef;
        fn CGEventCreateScrollWheelEvent2(source: *const c_void, units: u32, count: u32, wheel1: i32, wheel2: i32, wheel3: i32) -> CGEventRef;
        fn CGEventSetIntegerValueField(event: CGEventRef, field: u32, value: i64);
        fn CGEventCreateKeyboardEvent(source: *const c_void, key: u16, down: bool) -> CGEventRef;
        fn CGEventSetFlags(event: CGEventRef, flags: u64);
        fn CGEventKeyboardSetUnicodeString(event: CGEventRef, length: usize, text: *const u16);
        fn CGEventPost(tap: u32, event: CGEventRef);
        fn CGGetDisplaysWithPoint(point: CGPoint, max: u32, displays: *mut u32, count: *mut u32) -> i32;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> CGRect;
        fn CGPreflightPostEventAccess() -> bool;
        fn CGRequestPostEventAccess() -> bool;
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFRelease(cf: *const c_void);
    }

    /// Whether the left button is held for a drag, and the last click, for double-clicks.
    static HELD: AtomicBool = AtomicBool::new(false);
    static LAST: Mutex<Option<(Instant, Button, i64)>> = Mutex::new(None);

    pub fn allowed() -> bool {
        // SAFETY: no arguments; reads the process's own access.
        unsafe { CGPreflightPostEventAccess() }
    }

    /// Asks for Accessibility access unless Magnitor has it: macOS shows its prompt once, and
    /// lists Magnitor in the settings either way.
    pub fn ask_access() {
        // A test binary never asks: the prompt would name it, not Magnitor.
        if cfg!(test) {
            return;
        }
        // SAFETY: as above.
        unsafe {
            if !CGPreflightPostEventAccess() {
                CGRequestPostEventAccess();
            }
        }
    }

    fn display_of(p: CGPoint) -> Option<CGRect> {
        let (mut id, mut count) = (0u32, 0u32);
        // SAFETY: room for one display id; `count` says whether it was written.
        let err = unsafe { CGGetDisplaysWithPoint(p, 1, &mut id, &mut count) };
        // SAFETY: a display id the system just named.
        (err == 0 && count > 0).then(|| unsafe { CGDisplayBounds(id) })
    }

    fn location() -> CGPoint {
        // SAFETY: a null source makes a blank event, released once read.
        unsafe {
            let e = CGEventCreate(std::ptr::null());
            if e.is_null() {
                return CGPoint { x: 0.0, y: 0.0 };
            }
            let p = CGEventGetLocation(e);
            CFRelease(e);
            p
        }
    }

    /// Posts `event` and releases it; `false` when it couldn't be made.
    fn post(event: CGEventRef, fields: &[(u32, i64)]) -> bool {
        if event.is_null() {
            return false;
        }
        // SAFETY: a valid event, released once after posting.
        unsafe {
            for &(field, value) in fields {
                CGEventSetIntegerValueField(event, field, value);
            }
            CGEventPost(HID_TAP, event);
            CFRelease(event);
        }
        true
    }

    fn mouse(kind: u32, at: CGPoint, button: u32, fields: &[(u32, i64)]) -> bool {
        // SAFETY: a null source; the event is posted and released by `post`.
        post(unsafe { CGEventCreateMouseEvent(std::ptr::null(), kind, at, button) }, fields)
    }

    fn move_by(dx: f64, dy: f64) -> bool {
        let from = location();
        let mut to = CGPoint { x: from.x + dx, y: from.y + dy };
        if display_of(to).is_none() {
            // SAFETY: no arguments.
            let b = display_of(from).unwrap_or_else(|| unsafe { CGDisplayBounds(CGMainDisplayID()) });
            to.x = to.x.clamp(b.origin.x, b.origin.x + b.size.width - 1.0);
            to.y = to.y.clamp(b.origin.y, b.origin.y + b.size.height - 1.0);
        }
        let kind = if HELD.load(Ordering::SeqCst) { LEFT_DRAGGED } else { MOUSE_MOVED };
        mouse(kind, to, BUTTON_LEFT, &[(FIELD_DELTA_X, (to.x - from.x).round() as i64), (FIELD_DELTA_Y, (to.y - from.y).round() as i64)])
    }

    fn move_to(fx: f64, fy: f64) -> bool {
        // SAFETY: no arguments.
        let rect = view().unwrap_or_else(|| {
            let b = unsafe { CGDisplayBounds(CGMainDisplayID()) };
            [b.origin.x, b.origin.y, b.size.width, b.size.height]
        });
        let (x, y) = spot(rect, fx, fy);
        let from = location();
        let to = CGPoint { x, y };
        let kind = if HELD.load(Ordering::SeqCst) { LEFT_DRAGGED } else { MOUSE_MOVED };
        mouse(kind, to, BUTTON_LEFT, &[(FIELD_DELTA_X, (to.x - from.x).round() as i64), (FIELD_DELTA_Y, (to.y - from.y).round() as i64)])
    }

    /// One keyboard event, `down` or up, with `flags`, and `text` for what it types if any.
    fn key_event(code: u16, down: bool, flags: u64, text: Option<&[u16]>) -> bool {
        // SAFETY: a null source; the event is posted and released by `post`, and `text` outlives
        // the call that copies it.
        unsafe {
            let e = CGEventCreateKeyboardEvent(std::ptr::null(), code, down);
            if e.is_null() {
                return false;
            }
            CGEventSetFlags(e, flags);
            if let Some(t) = text {
                CGEventKeyboardSetUnicodeString(e, t.len(), t.as_ptr());
            }
            post(e, &[])
        }
    }

    fn key(code: u16, mods: Mods) -> bool {
        key_event(code, true, mods.flags(), None) && key_event(code, false, mods.flags(), None)
    }

    /// `text` typed as it is: a line break as Return, a tab as Tab, the rest a few characters
    /// an event (macOS reads up to 20 UTF-16 units of one).
    fn type_text(text: &str) -> bool {
        let mut run: Vec<u16> = Vec::new();
        let flush = |run: &mut Vec<u16>| {
            let ok = run.chunks(16).all(|c| key_event(0, true, 0, Some(c)) && key_event(0, false, 0, Some(c)));
            run.clear();
            ok
        };
        for c in text.chars() {
            let named = match c {
                '\n' | '\r' => Some(36),
                '\t' => Some(48),
                _ => None,
            };
            match named {
                Some(code) => {
                    if !flush(&mut run) || !key(code, Mods::default()) {
                        return false;
                    }
                }
                None => {
                    let mut units = [0u16; 2];
                    run.extend_from_slice(c.encode_utf16(&mut units));
                }
            }
        }
        flush(&mut run)
    }

    fn count_click(button: Button) -> i64 {
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        let now = Instant::now();
        let n = click_count(*last, button, now);
        *last = Some((now, button, n));
        n
    }

    fn click(button: Button) -> bool {
        let at = location();
        let n = count_click(button);
        let (down, up, b) = match button {
            Button::Left => (LEFT_DOWN, LEFT_UP, BUTTON_LEFT),
            Button::Right => (RIGHT_DOWN, RIGHT_UP, BUTTON_RIGHT),
        };
        mouse(down, at, b, &[(FIELD_CLICK_STATE, n)]) && mouse(up, at, b, &[(FIELD_CLICK_STATE, n)])
    }

    fn scroll(dx: i32, dy: i32) -> bool {
        // SAFETY: a null source; posted and released by `post`.
        post(unsafe { CGEventCreateScrollWheelEvent2(std::ptr::null(), SCROLL_PIXEL, 2, dy, dx, 0) }, &[])
    }

    pub fn run(ops: &[Op]) -> crate::control::Done {
        if !allowed() {
            ask_access();
            return Err(NO_ACCESS.into());
        }
        for op in ops {
            let ok = match *op {
                Op::Move(dx, dy) => move_by(dx, dy),
                Op::At(fx, fy) => move_to(fx, fy),
                Op::Key(code, mods) => key(code, mods),
                Op::Text(ref text) => type_text(text),
                Op::Scroll(dx, dy) => scroll(dx, dy),
                Op::Click(b) => click(b),
                Op::Down => {
                    let n = count_click(Button::Left);
                    HELD.store(true, Ordering::SeqCst);
                    mouse(LEFT_DOWN, location(), BUTTON_LEFT, &[(FIELD_CLICK_STATE, n)])
                }
                Op::Up => {
                    let held = HELD.swap(false, Ordering::SeqCst);
                    !held || mouse(LEFT_UP, location(), BUTTON_LEFT, &[(FIELD_CLICK_STATE, 1)])
                }
            };
            if !ok {
                return Err("Couldn’t move the pointer.".into());
            }
        }
        Ok(String::new())
    }

    /// Lets go of a drag the phone left held (sharing stopped, control turned off).
    pub fn release() {
        if HELD.swap(false, Ordering::SeqCst) {
            mouse(LEFT_UP, location(), BUTTON_LEFT, &[(FIELD_CLICK_STATE, 1)]);
        }
    }
}

#[cfg(target_os = "macos")]
pub use mac::{allowed, ask_access, release, run};

#[cfg(not(target_os = "macos"))]
#[allow(dead_code)]
fn _unused() -> Option<[f64; 4]> {
    view()
}

#[cfg(not(target_os = "macos"))]
mod other {
    pub fn allowed() -> bool {
        false
    }
    pub fn ask_access() {}
    pub fn release() {}
    pub fn run(_: &[super::Op]) -> crate::control::Done {
        Err("Only a Mac’s pointer can be moved from your iPhone.".into())
    }
}

#[cfg(not(target_os = "macos"))]
pub use other::{allowed, ask_access, release, run};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, Instant};

    #[test]
    fn reads_the_phones_ops() {
        assert_eq!(
            parse_ops("m:3.5,-2;s:0,12;c:l;c:r;d;m:1,1;u"),
            Some(vec![Op::Move(3.5, -2.0), Op::Scroll(0, 12), Op::Click(Button::Left), Op::Click(Button::Right), Op::Down, Op::Move(1.0, 1.0), Op::Up])
        );
        assert_eq!(parse_ops("m:99999,0"), Some(vec![Op::Move(MAX_STEP, 0.0)]));
        assert_eq!(parse_ops(""), None);
        assert_eq!(parse_ops("m:1"), None);
        assert_eq!(parse_ops("m:NaN,1"), None);
        assert_eq!(parse_ops("c:x"), None);
        assert_eq!(parse_ops("x:a"), None);
        assert_eq!(parse_ops(&"c:l;".repeat(MAX_OPS + 1)), None);
    }

    #[test]
    fn reads_spots_keys_and_text() {
        let cmd = Mods { command: true, ..Mods::default() };
        assert_eq!(
            parse_ops("a:0.25,1.5;d;a:0.5,0.5;u;k:return;k:c,c;k:Z,cs;t:aMOpIQ"),
            Some(vec![
                Op::At(0.25, 1.0),
                Op::Down,
                Op::At(0.5, 0.5),
                Op::Up,
                Op::Key(36, Mods::default()),
                Op::Key(8, cmd),
                Op::Key(6, Mods { shift: true, ..cmd }),
                Op::Text("hé!".into()),
            ])
        );
        assert_eq!(parse_ops("k:nope"), None);
        assert_eq!(parse_ops("k:;"), None);
        assert_eq!(parse_ops("k:a,x"), None);
        assert_eq!(parse_ops("t:"), None);
        assert_eq!(parse_ops("t:@@"), None);
        assert_eq!(cmd.flags(), 0x10_0000);
    }

    #[test]
    fn letters_and_digits_are_on_a_us_layout() {
        let codes: Vec<_> = "asqz019m".chars().map(|c| key_code(&c.to_string())).collect();
        assert_eq!(codes, [Some(0), Some(1), Some(12), Some(6), Some(29), Some(18), Some(25), Some(46)]);
        assert_eq!(key_code("_"), None);
        assert_eq!(key_code("."), None);
    }

    #[test]
    fn a_spot_stays_inside_the_view() {
        let r = [100.0, 50.0, 800.0, 600.0];
        assert_eq!(spot(r, 0.5, 0.5), (500.0, 350.0));
        assert_eq!(spot(r, 1.0, 1.0), (899.0, 649.0));
        assert_eq!(spot(r, 0.0, 0.0), (100.0, 50.0));
        let n = set_view(r);
        assert_eq!(view(), Some(r));
        clear_view(n + 1);
        assert_eq!(view(), Some(r));
        clear_view(n);
        assert_eq!(view(), None);
    }

    #[test]
    fn counts_a_double_click_as_macos_does() {
        let t = Instant::now();
        assert_eq!(click_count(None, Button::Left, t), 1);
        assert_eq!(click_count(Some((t, Button::Left, 1)), Button::Left, t + Duration::from_millis(200)), 2);
        assert_eq!(click_count(Some((t, Button::Left, 2)), Button::Left, t + Duration::from_millis(200)), 3);
        assert_eq!(click_count(Some((t, Button::Left, 3)), Button::Left, t + Duration::from_millis(200)), 1);
        assert_eq!(click_count(Some((t, Button::Right, 1)), Button::Left, t + Duration::from_millis(200)), 1);
        assert_eq!(click_count(Some((t, Button::Left, 1)), Button::Left, t + Duration::from_millis(900)), 1);
    }
}
