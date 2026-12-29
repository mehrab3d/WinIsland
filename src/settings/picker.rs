//! Inline HSV picker. The draft never touches preferences until Apply.
use super::*;
use windows::Win32::UI::Controls::{EM_SETLIMITTEXT, EM_SETSEL};

#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Draft {
    pub h: f32,
    pub s: f32,
    pub v: f32,
    pub valid: bool,
    pub eyes: bool,
    pub original: u32,
}

impl Draft {
    pub fn new(rgb: u32) -> Self {
        let channel = |shift: u32| ((rgb >> shift) & 255) as f32 / 255.;
        let (r, g, b) = (channel(16), channel(8), channel(0));
        let v = r.max(g).max(b);
        let delta = v - r.min(g).min(b);
        let h = if delta == 0. {
            0.
        } else if v == r {
            ((g - b) / delta).rem_euclid(6.)
        } else if v == g {
            (b - r) / delta + 2.
        } else {
            (r - g) / delta + 4.
        };
        Self {
            h: h / 6.,
            s: if v == 0. { 0. } else { delta / v },
            v,
            valid: true,
            eyes: false,
            original: rgb,
        }
    }
    pub fn rgb(self) -> u32 {
        let f = |n: f32| {
            let k = (n + self.h * 6.) % 6.;
            (255. * self.v * (1. - self.s * k.min(4. - k).clamp(0., 1.))).round() as u32
        };
        (f(5.) << 16) | (f(3.) << 8) | f(1.)
    }
    pub fn pure(self) -> u32 {
        Self {
            s: 1.,
            v: 1.,
            ..self
        }
        .rgb()
    }
    fn from_text(input: &str) -> Option<Self> {
        let digits = input.strip_prefix('#').unwrap_or(input);
        if digits.len() != 6 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        Some(Self::new(u32::from_str_radix(digits, 16).ok()?))
    }
}

thread_local! {
    static WRITING: Cell<bool> = const { Cell::new(false) };
    static FONT: Cell<HFONT> = Cell::new(HFONT::default());
}

pub(super) fn release_font() {
    let font = FONT.replace(HFONT::default());
    if !font.is_invalid() {
        unsafe {
            let _ = DeleteObject(font.into());
        }
    }
}
pub(super) fn edit(parent: HWND, rect: RECT, rgb: u32) -> Result<HWND> {
    unsafe {
        let h = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("EDIT"),
            &HSTRING::from(format!("#{rgb:06X}")),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            Some(parent),
            Some(HMENU(HEX as _)),
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?;
        let font = CreateFontW(
            -px(16),
            0,
            0,
            0,
            500,
            0,
            0,
            0,
            DEFAULT_CHARSET,
            OUT_DEFAULT_PRECIS,
            CLIP_DEFAULT_PRECIS,
            CLEARTYPE_QUALITY,
            0,
            w!("Consolas"),
        );
        FONT.set(font);
        SendMessageW(
            h,
            WM_SETFONT,
            Some(WPARAM(font.0 as usize)),
            Some(LPARAM(1)),
        );
        SendMessageW(h, EM_SETLIMITTEXT, Some(WPARAM(7)), None);
        SendMessageW(h, EM_SETSEL, Some(WPARAM(0)), Some(LPARAM(-1)));
        let _ = SetWindowSubclass(h, Some(edit_proc), HEX, 0);
        Ok(h)
    }
}
unsafe extern "system" fn edit_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    _: usize,
    _: usize,
) -> LRESULT {
    unsafe {
        let result = DefSubclassProc(hwnd, msg, wp, lp);
        if matches!(msg, WM_SETFOCUS | WM_KILLFOCUS)
            && let Ok(parent) = GetParent(hwnd)
        {
            let _ = InvalidateRect(Some(parent), None, false);
        }
        result
    }
}
fn update(parent: HWND, draft: Draft, write_text: bool) {
    DRAFT.set(Some(draft));
    unsafe {
        if write_text && let Ok(edit) = GetDlgItem(Some(parent), HEX as i32) {
            WRITING.set(true);
            let _ = SetWindowTextW(edit, &HSTRING::from(format!("#{:06X}", draft.rgb())));
            WRITING.set(false);
        }
        if let Ok(apply) = GetDlgItem(Some(parent), APPLY as i32) {
            let _ = EnableWindow(apply, draft.valid);
        }
        for id in [FIELD, HUE, APPLY] {
            if let Ok(h) = GetDlgItem(Some(parent), id as i32) {
                let _ = InvalidateRect(Some(h), None, false);
            }
        }
        let _ = InvalidateRect(Some(parent), Some(&bound(X, 86, CONTENT, 450)), false);
    }
}
pub(super) fn typed(parent: HWND, edit: HWND) {
    if WRITING.get() {
        return;
    }
    let Some(mut draft) = DRAFT.get() else {
        return;
    };
    let mut chars = [0u16; 16];
    let n = unsafe { GetWindowTextW(edit, &mut chars) } as usize;
    if let Some(d) = Draft::from_text(&String::from_utf16_lossy(&chars[..n])) {
        draft = Draft {
            eyes: draft.eyes,
            original: draft.original,
            ..d
        };
    } else {
        draft.valid = false;
    }
    update(parent, draft, false);
}
pub(super) fn drag(hwnd: HWND, id: usize, lp: LPARAM) {
    let Some(mut draft) = DRAFT.get() else {
        return;
    };
    unsafe {
        let Ok(parent) = GetParent(hwnd) else {
            return;
        };
        let mut r = RECT::default();
        if GetClientRect(hwnd, &mut r).is_err() {
            return;
        }
        let axis = |pos: i16, size: i32| {
            ((pos as f32 - px(10) as f32) / (size - px(20)).max(1) as f32).clamp(0., 1.)
        };
        let x = axis(lp.0 as i16, r.right);
        if id == HUE {
            draft.h = x;
        } else {
            draft.s = x;
            draft.v = 1. - axis((lp.0 >> 16) as i16, r.bottom);
        }
        draft.valid = true;
        update(parent, draft, true);
    }
}
pub(super) fn arrow(parent: HWND, id: usize, key: VIRTUAL_KEY) {
    let Some(mut draft) = DRAFT.get() else {
        return;
    };
    let delta = if matches!(key, VK_RIGHT | VK_UP) {
        0.01
    } else {
        -0.01
    };
    if id == HUE {
        draft.h = (draft.h + delta).rem_euclid(1.);
    } else if matches!(key, VK_UP | VK_DOWN) {
        draft.v = (draft.v + delta).clamp(0., 1.);
    } else {
        draft.s = (draft.s + delta).clamp(0., 1.);
    }
    draft.valid = true;
    update(parent, draft, true)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn hex_validation_and_hsv_round_trip() {
        for bad in ["#123", "fff", "+12345", "fffffg", "1234567", ""] {
            assert!(Draft::from_text(bad).is_none());
        }
        for rgb in [
            0, 0xffffff, 0x363636, 0xe3117a, 0x12a4f1, 0xff0000, 0x00ff00, 0x0000ff, 0xffff00,
        ] {
            for text in [format!("#{rgb:06X}"), format!("{rgb:06x}")] {
                assert_eq!(Draft::from_text(&text).unwrap().rgb(), rgb);
            }
        }
    }
}
