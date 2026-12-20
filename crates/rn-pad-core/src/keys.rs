use crate::config::ButtonSpec;
use evdev::KeyCode;

/// Synthetic codes for controller inputs that are not keyboard codes.
pub const BTN_LT: u16 = 0x300;
pub const BTN_RT: u16 = 0x301;
pub const BTN_DPAD_UP: u16 = 0x302;
pub const BTN_DPAD_DOWN: u16 = 0x303;
pub const BTN_DPAD_LEFT: u16 = 0x304;
pub const BTN_DPAD_RIGHT: u16 = 0x305;
pub const STICK_LEFT_UP: u16 = 0x306;
pub const STICK_LEFT_DOWN: u16 = 0x307;
pub const STICK_LEFT_LEFT: u16 = 0x308;
pub const STICK_LEFT_RIGHT: u16 = 0x309;

/// Maps a logical controller button name to an internal code. Standard Xbox
/// buttons use their real evdev key code so a chord can mix names and raw
/// evdev codes transparently.
pub fn logical_button_code(name: &str) -> Option<u16> {
    match name.trim().to_ascii_lowercase().as_str() {
        "a" | "btn_a" | "south" => Some(KeyCode::BTN_SOUTH.code()),
        "b" | "btn_b" | "east" => Some(KeyCode::BTN_EAST.code()),
        "x" | "btn_x" | "north" => Some(KeyCode::BTN_NORTH.code()),
        "y" | "btn_y" | "west" => Some(KeyCode::BTN_WEST.code()),
        "c" | "btn_c" => Some(KeyCode::BTN_C.code()),
        "z" | "btn_z" => Some(KeyCode::BTN_Z.code()),
        "m1" => Some(319),
        "m2" => Some(704),
        "m3" => Some(705),
        "m4" => Some(706),
        "lb" | "left_bumper" => Some(KeyCode::BTN_TL.code()),
        "rb" | "right_bumper" => Some(KeyCode::BTN_TR.code()),
        "back" | "view" | "select" | "button_back" => Some(KeyCode::BTN_SELECT.code()),
        "start" | "menu" => Some(KeyCode::BTN_START.code()),
        "home" | "casinha" | "btn_home" => Some(398),
        "guide" | "mode" => Some(KeyCode::BTN_MODE.code()),
        "l3" | "left_stick_click" | "left_click" => Some(KeyCode::BTN_THUMBL.code()),
        "r3" | "right_stick_click" | "right_click" => Some(KeyCode::BTN_THUMBR.code()),
        "lt" | "left_trigger" => Some(BTN_LT),
        "rt" | "right_trigger" => Some(BTN_RT),
        "dpad_up" | "up_dpad" => Some(BTN_DPAD_UP),
        "dpad_down" | "down_dpad" => Some(BTN_DPAD_DOWN),
        "dpad_left" | "left_dpad" => Some(BTN_DPAD_LEFT),
        "dpad_right" | "right_dpad" => Some(BTN_DPAD_RIGHT),
        _ => None,
    }
}

pub fn button_spec_code(spec: &ButtonSpec) -> Option<u16> {
    match spec {
        ButtonSpec::Name(name) => logical_button_code(name),
        ButtonSpec::Code(code) => Some(*code),
    }
}

pub fn key_code_from_name(name: &str) -> Option<KeyCode> {
    let n = name.trim().to_ascii_lowercase();
    let code = match n.as_str() {
        // Letters
        "a" => KeyCode::KEY_A,
        "b" => KeyCode::KEY_B,
        "c" => KeyCode::KEY_C,
        "d" => KeyCode::KEY_D,
        "e" => KeyCode::KEY_E,
        "f" => KeyCode::KEY_F,
        "g" => KeyCode::KEY_G,
        "h" => KeyCode::KEY_H,
        "i" => KeyCode::KEY_I,
        "j" => KeyCode::KEY_J,
        "k" => KeyCode::KEY_K,
        "l" => KeyCode::KEY_L,
        "m" => KeyCode::KEY_M,
        "n" => KeyCode::KEY_N,
        "o" => KeyCode::KEY_O,
        "p" => KeyCode::KEY_P,
        "q" => KeyCode::KEY_Q,
        "r" => KeyCode::KEY_R,
        "s" => KeyCode::KEY_S,
        "t" => KeyCode::KEY_T,
        "u" => KeyCode::KEY_U,
        "v" => KeyCode::KEY_V,
        "w" => KeyCode::KEY_W,
        "x" => KeyCode::KEY_X,
        "y" => KeyCode::KEY_Y,
        "z" => KeyCode::KEY_Z,
        // Digits
        "0" => KeyCode::KEY_0,
        "1" => KeyCode::KEY_1,
        "2" => KeyCode::KEY_2,
        "3" => KeyCode::KEY_3,
        "4" => KeyCode::KEY_4,
        "5" => KeyCode::KEY_5,
        "6" => KeyCode::KEY_6,
        "7" => KeyCode::KEY_7,
        "8" => KeyCode::KEY_8,
        "9" => KeyCode::KEY_9,
        // Modifiers
        "leftctrl" | "ctrl" | "control" | "left_control" => KeyCode::KEY_LEFTCTRL,
        "rightctrl" => KeyCode::KEY_RIGHTCTRL,
        "leftshift" | "shift" => KeyCode::KEY_LEFTSHIFT,
        "rightshift" => KeyCode::KEY_RIGHTSHIFT,
        "leftalt" | "alt" => KeyCode::KEY_LEFTALT,
        "rightalt" | "altgr" => KeyCode::KEY_RIGHTALT,
        "leftmeta" | "super" | "meta" | "left_windows" | "win" => KeyCode::KEY_LEFTMETA,
        "rightmeta" | "right_windows" => KeyCode::KEY_RIGHTMETA,
        // Navigation / editing
        "space" => KeyCode::KEY_SPACE,
        "tab" => KeyCode::KEY_TAB,
        "enter" | "return" => KeyCode::KEY_ENTER,
        "esc" | "escape" => KeyCode::KEY_ESC,
        "backspace" => KeyCode::KEY_BACKSPACE,
        "delete" | "del" => KeyCode::KEY_DELETE,
        "insert" | "ins" => KeyCode::KEY_INSERT,
        "home" => KeyCode::KEY_HOME,
        "end" => KeyCode::KEY_END,
        "pageup" | "page_up" => KeyCode::KEY_PAGEUP,
        "pagedown" | "page_down" => KeyCode::KEY_PAGEDOWN,
        "left" | "arrow_left" => KeyCode::KEY_LEFT,
        "right" | "arrow_right" => KeyCode::KEY_RIGHT,
        "up" | "arrow_up" => KeyCode::KEY_UP,
        "down" | "arrow_down" => KeyCode::KEY_DOWN,
        "capslock" => KeyCode::KEY_CAPSLOCK,
        "print" | "printscreen" => KeyCode::KEY_SYSRQ,
        "-" | "minus" => KeyCode::KEY_MINUS,
        "=" | "equal" => KeyCode::KEY_EQUAL,
        "[" | "leftbrace" => KeyCode::KEY_LEFTBRACE,
        "]" | "rightbrace" => KeyCode::KEY_RIGHTBRACE,
        "\\" | "backslash" => KeyCode::KEY_BACKSLASH,
        ";" | "semicolon" => KeyCode::KEY_SEMICOLON,
        "'" | "apostrophe" => KeyCode::KEY_APOSTROPHE,
        "`" | "grave" => KeyCode::KEY_GRAVE,
        "," | "comma" => KeyCode::KEY_COMMA,
        "." | "dot" => KeyCode::KEY_DOT,
        "/" | "slash" => KeyCode::KEY_SLASH,
        _ => return None,
    };
    Some(code)
}

pub fn mouse_button_code(button: crate::config::MouseButton) -> KeyCode {
    use crate::config::MouseButton::*;
    match button {
        Left => KeyCode::BTN_LEFT,
        Right => KeyCode::BTN_RIGHT,
        Middle => KeyCode::BTN_MIDDLE,
        Back => KeyCode::BTN_SIDE,
        Forward => KeyCode::BTN_EXTRA,
    }
}
