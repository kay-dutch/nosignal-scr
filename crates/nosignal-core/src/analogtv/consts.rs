//! Timing constants for the simulated NTSC signal.
//!
//! The signal is sampled at 4x the colorburst frequency (about 14.3 MHz),
//! giving 912 samples per 63.5 µs scan line and 262 lines per (non-interlaced)
//! field.  All positions below are sample indices into a line.

/// Scan lines per frame (no interlace).
pub const V: usize = 262;
/// First visible scan line.
pub const TOP: usize = 30;
/// Number of visible scan lines.
pub const VISLINES: usize = 200;
/// One past the last visible scan line.
pub const BOT: usize = TOP + VISLINES;

/// Samples per scan line (4x colorburst).
pub const H: usize = 912;

/// Each line is 63500 ns long.  Sync pulse, back porch, colorburst, picture
/// and front porch positions in samples.
pub const SYNC_START: usize = 0;
/// Back porch: end of the horizontal sync pulse.
pub const BP_START: usize = 4700 * H / 63500;
/// Start of the colourburst.
pub const CB_START: usize = 5800 * H / 63500;
/// `signal[row][PIC_START]` is the first displayed sample.
pub const PIC_START: usize = 9400 * H / 63500;
/// Samples of picture per line.
pub const PIC_LEN: usize = 52600 * H / 63500;
/// Front porch: end of the picture.
pub const FP_START: usize = 62000 * H / 63500;
/// One past the last picture sample.
pub const PIC_END: usize = FP_START;

/// TVs scan past the edges of the picture tube, so only about the middle
/// 3/4 of the nominal scan line is actually visible.
pub const VIS_START: usize = PIC_START + PIC_LEN / 8;
/// One past the last visible sample.
pub const VIS_END: usize = PIC_START + PIC_LEN * 7 / 8;
/// Visible samples per line.
pub const VIS_LEN: usize = VIS_END - VIS_START;

/// Taps in the multipath ghosting filter.
pub const GHOSTFIR_LEN: usize = 4;

/// Signal levels in IRE units.
pub const WHITE_LEVEL: i8 = 100;
/// 50% grey.
pub const GRAY50_LEVEL: i8 = 55;
/// 30% grey.
pub const GRAY30_LEVEL: i8 = 35;
/// Black (the picture's floor, above blanking).
pub const BLACK_LEVEL: i8 = 10;
/// Blanking, between picture and sync.
pub const BLANK_LEVEL: i8 = 0;
/// The sync pulse tip.
pub const SYNC_LEVEL: i8 = -40;
/// Colourburst amplitude.
pub const CB_LEVEL: i8 = 20;

/// Total samples in one frame of signal.
pub const SIGNAL_LEN: usize = V * H;

/// Number of intensity levels used for gamma correction.
pub const CV_MAX: usize = 1024;

/// Beyond this many screen pixels per scan line, extra black lines are
/// interpolated (corresponds to about 2400 vertical pixels).
pub const MAX_LINEHEIGHT: usize = 12;

/// Length of the chunks that the received signal is summed over; used by the
/// CRT load (bloom) computation.  Must be a power of two that divides
/// [`SIGNAL_LEN`].
pub const SUBTOTAL_LEN: usize = 32;

const _: () = assert!(SIGNAL_LEN.is_multiple_of(SUBTOTAL_LEN));
const _: () = assert!(SIGNAL_LEN.is_multiple_of(4));
