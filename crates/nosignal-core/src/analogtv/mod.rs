//! Simulation of an analog NTSC television set.
//!
//! Derived from `analogtv.c` in xscreensaver, by Trevor Blackwell.  It models the set as a signal chain rather than as a pixel
//! filter: stations generate a composite video signal in IRE units
//! ([`Input`]), reception adds noise, ghosting and drift ([`Reception`]), and
//! the set ([`Tv`]) locks its oscillators onto the sync pulses, demodulates
//! the colour subcarrier and paints the result with bloom, overscan and
//! right-side compression.
//!
//! ```
//! use nosignal_core::analogtv::{Fit, Input, Received, Reception, RgbImage, Tv};
//!
//! let mut rng = fastrand::Rng::with_seed(1);
//! let mut station = Input::new();
//! station.setup_sync(true, false);
//! let pixels = vec![200u8; 320 * 240 * 3];
//! station.load_image(RgbImage::new(320, 240, &pixels).unwrap(), Fit::Letterbox);
//!
//! let mut reception = Reception::default();
//! reception.update(&mut rng);
//!
//! let mut tv = Tv::new(rng);
//! tv.resize(800, 600);
//! tv.draw(0.06, &[Received { reception: &reception, input: &station }]);
//! let picture = tv.image(); // 0x00RRGGBB pixels, placement() tells where
//! assert!(!picture.is_empty());
//! ```

pub mod consts;
pub mod font;
mod font_data;
pub mod input;
pub mod reception;
pub mod rng;
pub mod tv;

pub use font::Font;
pub use input::{Fit, Input, Ntsc, RgbImage, lcp_to_ntsc};
pub use reception::Reception;
pub use tv::{Aspect, Controls, Placement, Received, Tv};
