//! Draws the menu-bar strip in several states onto menu-bar-like
//! backgrounds, enlarged, for checking the design by eye.
//!
//!   cargo run -p utilify-core --example render_strip -- out.png
use utilify_core::strip::{Picture, StripContent, StripRenderer};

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

    /// Composite `p` at (x, y), each of its pixels `zoom` sheet pixels.
    fn strip(&mut self, p: &Picture, x: usize, y: usize, zoom: usize, dark: bool) {
        let mut rgba = Vec::new();
        p.to_rgba(dark, 240, &mut rgba);
        for (i, px) in rgba.as_chunks::<4>().0.iter().enumerate() {
            if px[3] == 0 {
                continue;
            }
            let (cx, cy) = (i % p.canvas.width as usize, i / p.canvas.width as usize);
            for dy in 0..zoom {
                for dx in 0..zoom {
                    let (sx, sy) = (x + cx * zoom + dx, y + cy * zoom + dy);
                    if sx >= self.w || sy >= self.h {
                        continue;
                    }
                    let at = &mut self.rgb[(sy * self.w + sx) * 3..][..3];
                    for k in 0..3 {
                        // Premultiplied.
                        at[k] = (at[k] as u32 * (255 - px[3] as u32) / 255) as u8 + px[k];
                    }
                }
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let out = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "strip.png".into());
    let mut r = StripRenderer::new();

    let range = Some((1200.0, 5800.0));
    let states = [
        StripContent {
            rates: Some((7.6e6, 21e3)),
            disk_used: Some(0.62),
            celsius: Some(Some(49.0)),
            rpm: Some(Some(1454.0)),
            rpm_range: range,
            ..Default::default()
        },
        StripContent {
            rates: Some((4.2e6, 112.0e6)),
            disk_used: Some(1.0),
            awake: true,
            celsius: Some(Some(100.0)),
            rpm: Some(Some(5120.0)),
            rpm_range: range,
        },
        // Idle.
        StripContent {
            rates: Some((0.0, 0.0)),
            disk_used: Some(0.45),
            celsius: Some(Some(37.0)),
            rpm: Some(Some(0.0)),
            rpm_range: range,
            ..Default::default()
        },
        // The default settings.
        StripContent {
            rates: Some((1.0e3, 3.0e3)),
            disk_used: Some(0.53),
            ..Default::default()
        },
        StripContent {
            disk_used: Some(0.08),
            awake: true,
            ..Default::default()
        },
        // Nothing read yet.
        StripContent {
            rates: Some((0.0, 0.0)),
            celsius: Some(None),
            ..Default::default()
        },
    ];

    // Each state at 1x, enlarged, on a dark and a light bar; the first also
    // at 2x (the same physical size); then all at actual 2x size.
    let zoom = 6;
    let row_h = 22 * zoom + 12;
    let col_w = 78 * zoom;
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
        let mut p = Picture::default();
        r.render(state, scale, &mut p);
        for (col, bg, is_dark) in [(0, dark, true), (1, light, false)] {
            let x = 8 + col * col_w;
            let y = 8 + row * row_h;
            sheet.rect(x, y, col_w - 8, row_h - 8, bg);
            sheet.strip(&p, x + 12, y + 2, zoom / scale as usize, is_dark);
        }
    }
    let y = 8 + rows * row_h;
    for (bg, is_dark, dy) in [(dark, true, 0), (light, false, 48)] {
        sheet.rect(8, y + dy, w - 16, 48, bg);
        let mut x = 20;
        for state in &states {
            let mut two = Picture::default();
            r.render(state, 2, &mut two);
            sheet.strip(&two, x, y + dy + 2, 1, is_dark);
            x += two.canvas.width as usize + 40;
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
