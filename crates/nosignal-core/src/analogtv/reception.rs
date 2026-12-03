//! Reception parameters: how a station's signal arrives at the antenna.

use crate::analogtv::consts::GHOSTFIR_LEN;

/// How one transmitted signal reaches the set: level, timing offset,
/// multipath ghosting and frequency error.
#[derive(Debug, Clone, PartialEq)]
pub struct Reception {
    /// Offset into the station's signal, in samples (drifts by `freqerr`).
    pub ofs: f64,
    /// Received signal level (1.0 is nominal).
    pub level: f64,
    /// Multipath strength: 0 for none, otherwise the amount of ghosting.
    pub multipath: f64,
    /// Samples of drift per frame; only matters for ghosting stations.
    pub freqerr: f64,
    /// Multipath ghosting filter taps in use.
    pub ghostfir: [f64; GHOSTFIR_LEN],
    /// Where the ghosting taps are drifting towards.
    pub ghostfir2: [f64; GHOSTFIR_LEN],
    /// High-frequency loss (unused by the original; kept for parity).
    pub hfloss: f64,
    /// Target for `hfloss`.
    pub hfloss2: f64,
}

impl Default for Reception {
    fn default() -> Self {
        Self {
            ofs: 0.0,
            level: 1.0,
            multipath: 0.0,
            freqerr: 0.0,
            ghostfir: [0.0; GHOSTFIR_LEN],
            ghostfir2: [0.0; GHOSTFIR_LEN],
            hfloss: 0.0,
            hfloss2: 0.0,
        }
    }
}

impl Reception {
    /// Advance the multipath ghosting filter by one frame.
    pub fn update(&mut self, rng: &mut fastrand::Rng) {
        if self.multipath > 0.0 {
            for g in &mut self.ghostfir2 {
                *g += -(*g / 16.0) + self.multipath * (rng.f64() * 0.02 - 0.01);
            }
            if rng.u32(0..20) == 0 {
                self.ghostfir2[rng.usize(0..GHOSTFIR_LEN)] =
                    self.multipath * (rng.f64() * 0.08 - 0.04);
            }
            for (g, g2) in self.ghostfir.iter_mut().zip(&self.ghostfir2) {
                *g = 0.8 * *g + 0.2 * g2;
            }
        } else {
            for (i, g) in self.ghostfir.iter_mut().enumerate() {
                *g = if i >= GHOSTFIR_LEN / 2 {
                    (if i & 1 == 1 { 0.04 } else { -0.08 }) / GHOSTFIR_LEN as f64
                } else {
                    0.0
                };
            }
        }
    }

    /// Advance the timing offset by the frequency error (once per frame).
    pub fn drift(&mut self) {
        self.ofs += self.freqerr;
    }
}
