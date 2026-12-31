use crate::icons::Tint;
use easy_tui_core::config::{Rgb, Theme};
use ratatui::style::Color;

#[derive(Clone)]
pub struct Palette {
    pub bg: Color,
    pub panel: Color,
    pub panel_alt: Color,
    pub cursor: Color,
    pub fg: Color,
    pub muted: Color,
    pub border: Color,
    pub yellow: Color,
    pub orange: Color,
    pub green: Color,
    pub blue: Color,
    pub aqua: Color,
    pub purple: Color,
    pub red: Color,
    pub border_grad: Option<[Rgb; 2]>,
    pub progress_grad: [Rgb; 2],
}

fn c(r: Rgb) -> Color {
    Color::Rgb(r.0, r.1, r.2)
}

impl Palette {
    pub fn new(t: &Theme) -> Self {
        Palette {
            bg: c(t.bg),
            panel: c(t.panel),
            panel_alt: c(t.panel_alt),
            cursor: c(t.cursor),
            fg: c(t.fg),
            muted: c(t.muted),
            border: c(t.border),
            yellow: c(t.yellow),
            orange: c(t.orange),
            green: c(t.green),
            blue: c(t.blue),
            aqua: c(t.aqua),
            purple: c(t.purple),
            red: c(t.red),
            border_grad: t.gradient_border.then_some(t.border_gradient),
            progress_grad: t.progress_gradient,
        }
    }

    /// Свой цвет для каждого имени: окна разных компьютеров видно с первого взгляда.
    pub fn by_name(&self, s: &str) -> Color {
        let v = [self.aqua, self.yellow, self.purple, self.green, self.orange, self.blue];
        let h = s.bytes().fold(0xcbf2_9ce4_8422_2325u64, |h, b| (h ^ b as u64).wrapping_mul(0x100_0000_01b3));
        v[(h >> 32) as usize % v.len()]
    }

    pub fn tint(&self, t: Tint) -> Color {
        match t {
            Tint::Fg => self.fg,
            Tint::Red => self.red,
            Tint::Green => self.green,
            Tint::Blue => self.blue,
            Tint::Yellow => self.yellow,
            Tint::Orange => self.orange,
            Tint::Aqua => self.aqua,
            Tint::Purple => self.purple,
        }
    }
}

pub fn lerp(g: [Rgb; 2], t: f32) -> Color {
    let m = |a: u8, b: u8| (a as f32 + (b as f32 - a as f32) * t.clamp(0.0, 1.0)).round() as u8;
    Color::Rgb(m(g[0].0, g[1].0), m(g[0].1, g[1].1), m(g[0].2, g[1].2))
}

/// Terminal.app до macOS 26 (Darwin 25) не понимает 24-битный цвет и показывает случайные цвета.
#[cfg(target_os = "macos")]
pub fn only_256() -> bool {
    if std::env::var("TERM_PROGRAM").as_deref() != Ok("Apple_Terminal") {
        return false;
    }
    // SAFETY: uname заполняет переданную структуру, release — строка с нулём на конце
    let release = unsafe {
        let mut u: libc::utsname = std::mem::zeroed();
        if libc::uname(&mut u) != 0 {
            return false;
        }
        std::ffi::CStr::from_ptr(u.release.as_ptr()).to_string_lossy().into_owned()
    };
    release.split('.').next().and_then(|v| v.parse::<u32>().ok()).is_some_and(|v| v < 25)
}

/// Заменяет цвета кадра ближайшими из палитры 256.
#[cfg(any(target_os = "macos", test))]
pub fn to_256(buf: &mut ratatui::buffer::Buffer) {
    for c in &mut buf.content {
        c.fg = near(c.fg);
        c.bg = near(c.bg);
    }
}

#[cfg(any(target_os = "macos", test))]
fn near(c: Color) -> Color {
    let Color::Rgb(r, g, b) = c else { return c };
    let dist = |x: [i32; 3]| [r, g, b].iter().zip(x).map(|(a, b)| (*a as i32 - b).pow(2)).sum::<i32>();
    const STEP: [i32; 6] = [0, 95, 135, 175, 215, 255];
    let idx = |v: u8| (0..6).min_by_key(|&i| (STEP[i] - v as i32).abs()).unwrap_or(0);
    let (ri, gi, bi) = (idx(r), idx(g), idx(b));
    let gray = ((r as i32 + g as i32 + b as i32) / 3 - 3).clamp(0, 230) / 10;
    let gv = 8 + gray * 10;
    if dist([gv; 3]) < dist([STEP[ri], STEP[gi], STEP[bi]]) {
        Color::Indexed(232 + gray as u8)
    } else {
        Color::Indexed((16 + 36 * ri + 6 * gi + bi) as u8)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nearest_256() {
        assert_eq!(near(Color::Rgb(0, 0, 0)), Color::Indexed(16));
        assert_eq!(near(Color::Rgb(255, 255, 255)), Color::Indexed(231));
        assert_eq!(near(Color::Rgb(255, 0, 0)), Color::Indexed(196));
        assert_eq!(near(Color::Rgb(40, 40, 40)), Color::Indexed(235));
        assert_eq!(near(Color::Reset), Color::Reset);
        let mut b = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 1, 1));
        b[(0, 0)].set_fg(Color::Rgb(255, 0, 0));
        to_256(&mut b);
        assert_eq!((b[(0, 0)].fg, b[(0, 0)].bg), (Color::Indexed(196), Color::Reset));
    }
}
