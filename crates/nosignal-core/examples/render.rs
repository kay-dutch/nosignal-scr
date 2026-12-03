//! Render a few frames of a station to a PNG, for eyeballing the simulation.
//!
//! ```sh
//! cargo run --release -p nosignal-core --example render -- out.png [image.png] [width height] [frames] [powerup]
//! ```
//! Without an image, SMPTE colour bars are shown.  With `powerup` (seconds),
//! the last frame is that long after switch-on, so the warm-up can be seen.

use nosignal_core::analogtv::consts::*;
use nosignal_core::analogtv::{Fit, Font, Input, Received, Reception, RgbImage, Tv, lcp_to_ntsc};

fn colorbars(input: &mut Input) {
    // SMPTE colour bars: luma, chroma, phase for each of the 7 bars.
    let top = [
        (75.0, 0.0, 0.0),
        (69.0, 31.0, 167.0),
        (56.0, 44.0, 283.5),
        (48.0, 41.0, 240.5),
        (36.0, 41.0, 60.5),
        (28.0, 44.0, 103.5),
        (15.0, 31.0, 347.0),
    ];
    let mid = [
        (15.0, 31.0, 347.0),
        (7.0, 0.0, 0.0),
        (36.0, 41.0, 60.5),
        (7.0, 0.0, 0.0),
        (56.0, 44.0, 283.5),
        (7.0, 0.0, 0.0),
        (75.0, 0.0, 0.0),
    ];
    input.setup_sync(true, false);
    for (col, ((l, c, p), (ml, mc, mp))) in top.iter().zip(&mid).enumerate() {
        let (x0, x1) = (col as f64 / 7.0, (col + 1) as f64 / 7.0);
        input.draw_solid_rel_lcp(x0, x1, 0.00, 0.68, *l, *c, *p);
        input.draw_solid_rel_lcp(x0, x1, 0.68, 0.75, *ml, *mc, *mp);
    }
    input.draw_solid_rel_lcp(0.0, 1.0 / 6.0, 0.75, 1.0, 7.0, 40.0, 303.0);
    input.draw_solid_rel_lcp(1.0 / 6.0, 2.0 / 6.0, 0.75, 1.0, 100.0, 0.0, 0.0);
    input.draw_solid_rel_lcp(2.0 / 6.0, 3.0 / 6.0, 0.75, 1.0, 7.0, 40.0, 33.0);
    input.draw_solid_rel_lcp(3.0 / 6.0, 4.0 / 6.0, 0.75, 1.0, 7.0, 0.0, 0.0);
    input.draw_solid_rel_lcp(12.0 / 18.0, 13.0 / 18.0, 0.75, 1.0, 3.0, 0.0, 0.0);
    input.draw_solid_rel_lcp(13.0 / 18.0, 14.0 / 18.0, 0.75, 1.0, 7.0, 0.0, 0.0);
    input.draw_solid_rel_lcp(14.0 / 18.0, 15.0 / 18.0, 0.75, 1.0, 11.0, 0.0, 0.0);
    input.draw_solid_rel_lcp(5.0 / 6.0, 1.0, 0.75, 1.0, 7.0, 0.0, 0.0);
    let black = lcp_to_ntsc(0.0, 0.0, 0.0);
    let font = Font::ugly();
    let x = (VIS_START + VIS_LEN / 2) as i64;
    input.draw_string_centered(&font, b"NOSIGNAL", x, (V / 5) as i64, black);
    input.draw_string_centered(
        &font,
        b"26.11.30 12:00:00",
        x,
        (V / 5 + 25 + 58) as i64,
        black,
    );
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let out = args.get(1).map(String::as_str).unwrap_or("frame.png");
    let image = args.get(2).filter(|s| !s.is_empty());
    let width: usize = args.get(3).and_then(|s| s.parse().ok()).unwrap_or(960);
    let height: usize = args.get(4).and_then(|s| s.parse().ok()).unwrap_or(720);
    let frames: usize = args.get(5).and_then(|s| s.parse().ok()).unwrap_or(30);
    let powerup: Option<f32> = args.get(6).and_then(|s| s.parse().ok());

    let mut rng = fastrand::Rng::with_seed(12345);
    let mut input = Input::new();
    match image {
        Some(path) => {
            let img = image::open(path).expect("open image").into_rgb8();
            input.setup_sync(true, false);
            let (w, h) = (img.width() as usize, img.height() as usize);
            input.load_image(RgbImage::new(w, h, img.as_raw()).unwrap(), Fit::Letterbox);
            input.setup_teletext(&mut rng);
        }
        None => colorbars(&mut input),
    }

    let mut rec = Reception {
        level: 1.0,
        ..Reception::default()
    };
    let mut tv = Tv::new(rng.clone());
    tv.resize(width, height);
    let t0 = std::time::Instant::now();
    for i in 0..frames {
        if let Some(t) = powerup {
            tv.powerup = (t - (frames - 1 - i) as f32 / 30.0).max(0.0);
        }
        rec.update(&mut rng);
        tv.draw(
            0.06,
            &[Received {
                reception: &rec,
                input: &input,
            }],
        );
    }
    let per = t0.elapsed().as_secs_f64() * 1000.0 / frames as f64;
    eprintln!("{per:.2} ms/frame at {width}x{height}");

    let mut buf = vec![0u32; width * height];
    tv.blit(&mut buf, width, height);
    let rgb: Vec<u8> = buf
        .iter()
        .flat_map(|p| [(p >> 16) as u8, (p >> 8) as u8, *p as u8])
        .collect();
    image::save_buffer(
        out,
        &rgb,
        width as u32,
        height as u32,
        image::ColorType::Rgb8,
    )
    .expect("write png");
}
