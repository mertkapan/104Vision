/// En-boy oranını koruyarak hedef kutuya sığdırır.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Fit {
    pub width: u32,
    pub height: u32,
}

/// Kaynağı (`w` x `h`) `max_w` x `max_h` kutusuna, oranı bozmadan sığdırır.
///
/// Sonuç en az 1x1'dir. `allow_upscale` yanlışsa kaynak büyütülmez.
pub fn fit_within(w: u32, h: u32, max_w: u32, max_h: u32, allow_upscale: bool) -> Fit {
    if w == 0 || h == 0 || max_w == 0 || max_h == 0 {
        return Fit {
            width: w.max(1),
            height: h.max(1),
        };
    }
    if !allow_upscale && w <= max_w && h <= max_h {
        return Fit {
            width: w,
            height: h,
        };
    }
    let scale = (max_w as f64 / w as f64).min(max_h as f64 / h as f64);
    if !allow_upscale && scale > 1.0 {
        return Fit {
            width: w,
            height: h,
        };
    }
    Fit {
        width: ((w as f64 * scale).round() as u32).max(1),
        height: ((h as f64 * scale).round() as u32).max(1),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_aspect_ratio() {
        let fit = fit_within(1920, 1080, 3840, 2160, true);
        assert_eq!((fit.width, fit.height), (3840, 2160));

        let fit = fit_within(1000, 500, 2000, 2000, true);
        assert_eq!((fit.width, fit.height), (2000, 1000));
    }

    #[test]
    fn does_not_upscale_when_disallowed() {
        let fit = fit_within(800, 600, 3840, 2160, false);
        assert_eq!((fit.width, fit.height), (800, 600));
    }

    #[test]
    fn handles_degenerate_input() {
        let fit = fit_within(0, 0, 100, 100, true);
        assert_eq!((fit.width, fit.height), (1, 1));
    }
}
