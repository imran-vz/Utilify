//! Draws the menu-bar strip in several states onto menu-bar-like
//! backgrounds, enlarged, for checking the design by eye.
//!
//!   cargo run -p utilify-core --example render_strip -- out.png
use utilify_core::dither::Canvas;
use utilify_core::history::RatePoint;
use utilify_core::strip::{StripContent, StripRenderer};

struct Sheet {
    w: usize,
    h: usize,
    rgb: Vec<u8>,
}

impl Sheet {
    fn rect(&mut self, x: usize, y: usize, w: usize, h: usize, c: [u8; 3]) {
        for row in y..(y + h).min(self.h) {
            for col in x..(x + w).min(self.w) {
                self.rgb[(row * self.w + col) * 3..][..3].copy_from_slice(&c);
            }
        }
    }

    /// Composite `c` at (x, y), each of its pixels `zoom` sheet pixels.
    fn strip(&mut self, c: &Canvas, x: usize, y: usize, zoom: usize, ink: [u8; 3], opacity: f32) {
        for cy in 0..c.height as usize {
            for cx in 0..c.width as usize {
                let a = c.a[cy * c.width as usize + cx] as f32 / 255.0 * opacity;
                if a == 0.0 {
                    continue;
                }
                for dy in 0..zoom {
                    for dx in 0..zoom {
                        let (px, py) = (x + cx * zoom + dx, y + cy * zoom + dy);
                        if px >= self.w || py >= self.h {
                            continue;
                        }
                        let at = &mut self.rgb[(py * self.w + px) * 3..][..3];
                        for k in 0..3 {
                            at[k] = (at[k] as f32 * (1.0 - a) + ink[k] as f32 * a).round() as u8;
                        }
                    }
                }
            }
        }
    }
}

fn traffic(seed: u64, scale: f64, n: usize) -> Vec<RatePoint> {
    let mut s = seed;
    let mut rnd = || {
        s = s.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
        ((s >> 33) as f64) / (1u64 << 31) as f64
    };
    let mut v: f64 = 0.3;
    (0..n)
        .map(|i| {
            v = (v + (rnd() - 0.5) * 0.35).clamp(0.02, 1.0);
            let burst = if (i / 9) % 3 == 1 { 1.0 } else { 0.35 };
            RatePoint {
                down: v * burst * scale,
                up: (0.15 + 0.5 * rnd() * (1.0 - v)) * scale * 0.5,
            }
        })
        .collect()
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args().nth(1).unwrap_or_else(|| "strip.png".into());
    let mut r = StripRenderer::new();

    let busy = traffic(7, 9.0e6, 60);
    let states = vec![
        StripContent {
            points: busy.clone(),
            rates: Some((7.6e6, 21e3)),
            disk_used: Some(0.62),
            awake: false,
            celsius: Some(Some(49.0)),
            rpm: Some(Some(1454.0)),
            rpm_range: Some((1200.0, 5800.0)),
        },
        StripContent {
            points: traffic(3, 120.0e6, 60),
            rates: Some((112.0e6, 4.2e6)),
            disk_used: Some(0.91),
            awake: true,
            celsius: Some(Some(93.0)),
            rpm: Some(Some(5120.0)),
            rpm_range: Some((1200.0, 5800.0)),
        },
        StripContent {
            points: traffic(11, 9.0e3, 60),
            rates: Some((3.0e3, 1.0e3)),
            disk_used: Some(0.3),
            awake: false,
            celsius: Some(Some(37.0)),
            rpm: Some(Some(0.0)),
            rpm_range: Some((1200.0, 5800.0)),
        },
        StripContent {
            points: busy[..14].to_vec(),
            rates: Some((0.0, 0.0)),
            disk_used: Some(0.62),
            awake: false,
            celsius: Some(None),
            rpm: None,
            rpm_range: None,
        },
        StripContent {
            points: busy.clone(),
            rates: None,
            disk_used: Some(0.62),
            awake: true,
            celsius: None,
            rpm: None,
            rpm_range: None,
        },
    ];

    // Each state at 1x, enlarged, on a dark and a light bar; the first also
    // at 2x (the same physical size); then all at actual 2x size.
    let zoom = 6;
    let row_h = 22 * zoom + 12;
    let col_w = 112 * zoom;
    let rows = states.len() + 1;
    let (w, h) = (col_w * 2 + 16, rows * row_h + 96 + 16);
    let mut sheet = Sheet {
        w,
        h,
        rgb: vec![40; w * h * 3],
    };
    let (dark, light) = ([28u8, 28, 32], [226u8, 226, 230]);
    for row in 0..rows {
        let state = &states[row.saturating_sub(1)];
        let scale = if row == 0 { 2 } else { 1 };
        let mut c = Canvas::default();
        r.render(state, scale, &mut c);
        for (col, bg, ink, opacity) in [(0, dark, [255u8; 3], 1.0), (1, light, [0u8; 3], 0.85)] {
            let x = 8 + col * col_w;
            let y = 8 + row * row_h;
            sheet.rect(x, y, col_w - 8, row_h - 8, bg);
            sheet.strip(&c, x + 12, y + 2, zoom / scale as usize, ink, opacity);
        }
    }
    let y = 8 + rows * row_h;
    for (bg, ink, opacity, dy) in [(dark, [255u8; 3], 1.0, 0), (light, [0u8; 3], 0.85, 48)] {
        sheet.rect(8, y + dy, w - 16, 48, bg);
        let mut x = 20;
        for state in &states {
            let mut two = Canvas::default();
            r.render(state, 2, &mut two);
            sheet.strip(&two, x, y + dy + 2, 1, ink, opacity);
            x += two.width as usize + 40;
        }
    }

    let file = std::io::BufWriter::new(std::fs::File::create(&out)?);
    let mut enc = png::Encoder::new(file, w as u32, h as u32);
    enc.set_color(png::ColorType::Rgb);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()?.write_image_data(&sheet.rgb)?;
    println!("wrote {out} ({w}x{h})");
    Ok(())
}
