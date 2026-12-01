//! The video window's placement: fullscreen on its monitor, F11 and Escape, and the windowed
//! rectangle to return to.

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    F11,
    Escape,
    Other,
}

/// What a key pressed in the video window asks for: `Some(fullscreen)`, or `None` to ignore it.
pub fn key(key: Key, fullscreen: bool) -> Option<bool> {
    match key {
        Key::F11 => Some(!fullscreen),
        Key::Escape if fullscreen => Some(false),
        _ => None,
    }
}

/// The largest rectangle with the source's aspect ratio centered in `window` (width, height);
/// the rest of the window shows black bars.
pub fn letterbox(source: (u32, u32), window: (u32, u32)) -> Rect {
    let (sw, sh) = (u64::from(source.0.max(1)), u64::from(source.1.max(1)));
    let (ww, wh) = (u64::from(window.0), u64::from(window.1));
    // Compare ww/wh with sw/sh without floats: wider window, bars left and right.
    let (width, height) = if ww * sh > wh * sw {
        ((wh * sw + sh / 2) / sh, wh)
    } else {
        (ww, (ww * sh + sw / 2) / sw)
    };
    Rect {
        x: ((ww - width) / 2) as i32,
        y: ((wh - height) / 2) as i32,
        width: width as u32,
        height: height as u32,
    }
}

/// Remembers the windowed rectangle while the window is fullscreen.
#[derive(Debug, Default)]
pub struct Placement {
    windowed: Option<Rect>,
}

impl Placement {
    pub fn fullscreen(&self) -> bool {
        self.windowed.is_some()
    }

    /// Covers `monitor` (the one showing the window) and keeps `current` to return to. Returns
    /// the rectangle to apply, or `None` when already fullscreen.
    pub fn enter(&mut self, current: Rect, monitor: Rect) -> Option<Rect> {
        if self.fullscreen() {
            return None;
        }
        self.windowed = Some(current);
        Some(monitor)
    }

    /// The windowed rectangle to restore, or `None` when not fullscreen.
    pub fn leave(&mut self) -> Option<Rect> {
        self.windowed.take()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WINDOW: Rect = Rect {
        x: 100,
        y: 80,
        width: 1280,
        height: 720,
    };
    // A second monitor to the right of a 1920 wide one.
    const MONITOR: Rect = Rect {
        x: 1920,
        y: 0,
        width: 2560,
        height: 1440,
    };

    #[test]
    fn fullscreen_covers_the_monitor_and_restores_the_window() {
        let mut p = Placement::default();
        assert_eq!(p.leave(), None);
        assert_eq!(p.enter(WINDOW, MONITOR), Some(MONITOR));
        assert!(p.fullscreen());
        // A second enter keeps the first windowed rectangle.
        assert_eq!(p.enter(MONITOR, MONITOR), None);
        assert_eq!(p.leave(), Some(WINDOW));
        assert!(!p.fullscreen());
        assert_eq!(p.leave(), None);
    }

    #[test]
    fn letterbox_keeps_the_aspect_ratio() {
        let rect = |x, y, width, height| Rect {
            x,
            y,
            width,
            height,
        };
        // 16:9 in 16:10: full width, bars top and bottom.
        assert_eq!(
            letterbox((1920, 1080), (1920, 1200)),
            rect(0, 60, 1920, 1080)
        );
        // 16:9 in 21:9: full height, bars left and right.
        assert_eq!(
            letterbox((3840, 2160), (2560, 1080)),
            rect(320, 0, 1920, 1080)
        );
        assert_eq!(letterbox((1920, 1080), (1280, 720)), rect(0, 0, 1280, 720));
        assert_eq!(letterbox((1920, 1080), (0, 0)), rect(0, 0, 0, 0));
    }

    #[test]
    fn f11_toggles_and_escape_only_leaves() {
        assert_eq!(key(Key::F11, false), Some(true));
        assert_eq!(key(Key::F11, true), Some(false));
        assert_eq!(key(Key::Escape, true), Some(false));
        assert_eq!(key(Key::Escape, false), None);
        assert_eq!(key(Key::Other, true), None);
    }
}
