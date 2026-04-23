use std::ffi::c_void;

// Opaque types
#[repr(C)]
struct GhosttyKeyEncoderOpaque {
    _private: [u8; 0],
}
#[repr(C)]
struct GhosttyKeyEventOpaque {
    _private: [u8; 0],
}

type GhosttyKeyEncoder = *mut GhosttyKeyEncoderOpaque;
type GhosttyKeyEvent = *mut GhosttyKeyEventOpaque;
type GhosttyResult = i32;

const GHOSTTY_SUCCESS: GhosttyResult = 0;
const GHOSTTY_OUT_OF_MEMORY: GhosttyResult = -1;

#[repr(u32)]
#[allow(dead_code)]
pub enum KeyEncoderOpt {
    CursorKeyApplication = 0,
    KeypadKeyApplication = 1,
    IgnoreKeypadWithNumlock = 2,
    AltEscPrefix = 3,
    ModifyOtherKeysState2 = 4,
    KittyFlags = 5,
    MacosOptionAsAlt = 6,
}

#[repr(u32)]
#[allow(dead_code)]
pub enum GhosttyKeyCode {
    Unidentified = 0,
    Backquote,
    Backslash,
    BracketLeft,
    BracketRight,
    Comma,
    Digit0,
    Digit1,
    Digit2,
    Digit3,
    Digit4,
    Digit5,
    Digit6,
    Digit7,
    Digit8,
    Digit9,
    Equal,
    IntlBackslash,
    IntlRo,
    IntlYen,
    A,
    B,
    C,
    D,
    E,
    F,
    G,
    H,
    I,
    J,
    K,
    L,
    M,
    N,
    O,
    P,
    Q,
    R,
    S,
    T,
    U,
    V,
    W,
    X,
    Y,
    Z,
    Minus,
    Period,
    Quote,
    Semicolon,
    Slash,
    AltLeft,
    AltRight,
    Backspace,
    CapsLock,
    ContextMenu,
    ControlLeft,
    ControlRight,
    Enter,
    MetaLeft,
    MetaRight,
    ShiftLeft,
    ShiftRight,
    Space,
    Tab,
    Delete,
    End,
    Home,
    Insert,
    PageDown,
    PageUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    ArrowUp,
    Escape = 107,
    F1,
    F2,
    F3,
    F4,
    F5,
    F6,
    F7,
    F8,
    F9,
    F10,
    F11,
    F12,
}

#[repr(u32)]
#[allow(dead_code)]
pub enum KeyAction {
    Release = 0,
    Press = 1,
    Repeat = 2,
}

pub type GhosttyMods = u16;
pub const MODS_SHIFT: GhosttyMods = 1 << 0;
pub const MODS_CTRL: GhosttyMods = 1 << 1;
pub const MODS_ALT: GhosttyMods = 1 << 2;
pub const MODS_SUPER: GhosttyMods = 1 << 3;

extern "C" {
    fn ghostty_key_encoder_new(
        allocator: *const c_void,
        encoder: *mut GhosttyKeyEncoder,
    ) -> GhosttyResult;
    fn ghostty_key_encoder_free(encoder: GhosttyKeyEncoder);
    fn ghostty_key_encoder_setopt(
        encoder: GhosttyKeyEncoder,
        option: u32,
        value: *const c_void,
    );
    fn ghostty_key_encoder_encode(
        encoder: GhosttyKeyEncoder,
        event: GhosttyKeyEvent,
        out_buf: *mut u8,
        out_buf_size: usize,
        out_len: *mut usize,
    ) -> GhosttyResult;

    fn ghostty_key_event_new(
        allocator: *const c_void,
        event: *mut GhosttyKeyEvent,
    ) -> GhosttyResult;
    fn ghostty_key_event_free(event: GhosttyKeyEvent);
    fn ghostty_key_event_set_action(event: GhosttyKeyEvent, action: u32);
    fn ghostty_key_event_set_key(event: GhosttyKeyEvent, key: u32);
    fn ghostty_key_event_set_mods(event: GhosttyKeyEvent, mods: GhosttyMods);
    fn ghostty_key_event_set_utf8(event: GhosttyKeyEvent, utf8: *const u8, len: usize);
}

pub struct KeyEncoder(GhosttyKeyEncoder);

// Safety: each session owns exactly one KeyEncoder and uses it from one task
unsafe impl Send for KeyEncoder {}

impl KeyEncoder {
    pub fn new() -> Option<Self> {
        let mut enc: GhosttyKeyEncoder = std::ptr::null_mut();
        let r = unsafe { ghostty_key_encoder_new(std::ptr::null(), &mut enc) };
        if r != GHOSTTY_SUCCESS || enc.is_null() {
            return None;
        }
        Some(KeyEncoder(enc))
    }

    pub fn set_kitty_flags(&self, flags: u8) {
        unsafe {
            ghostty_key_encoder_setopt(
                self.0,
                KeyEncoderOpt::KittyFlags as u32,
                &flags as *const u8 as *const c_void,
            );
        }
    }

    pub fn encode_key(
        &self,
        key: GhosttyKeyCode,
        action: KeyAction,
        mods: GhosttyMods,
        utf8: Option<&str>,
    ) -> Vec<u8> {
        let mut ev: GhosttyKeyEvent = std::ptr::null_mut();
        let r = unsafe { ghostty_key_event_new(std::ptr::null(), &mut ev) };
        if r != GHOSTTY_SUCCESS || ev.is_null() {
            return Vec::new();
        }
        unsafe {
            ghostty_key_event_set_action(ev, action as u32);
            ghostty_key_event_set_key(ev, key as u32);
            ghostty_key_event_set_mods(ev, mods);
            if let Some(s) = utf8 {
                ghostty_key_event_set_utf8(ev, s.as_ptr(), s.len());
            }
        }

        // probe required size
        let mut required: usize = 0;
        let probe = unsafe {
            ghostty_key_encoder_encode(self.0, ev, std::ptr::null_mut(), 0, &mut required)
        };
        if probe != GHOSTTY_OUT_OF_MEMORY || required == 0 {
            unsafe { ghostty_key_event_free(ev) };
            return Vec::new();
        }

        let mut buf = vec![0u8; required];
        let mut written: usize = 0;
        let r = unsafe {
            ghostty_key_encoder_encode(self.0, ev, buf.as_mut_ptr(), required, &mut written)
        };
        unsafe { ghostty_key_event_free(ev) };

        if r == GHOSTTY_SUCCESS {
            buf.truncate(written);
            buf
        } else {
            Vec::new()
        }
    }
}

impl Drop for KeyEncoder {
    fn drop(&mut self) {
        unsafe { ghostty_key_encoder_free(self.0) };
    }
}
