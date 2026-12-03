//! Seekable linear congruential generator used for per-sample noise.
//!
//! Signal generation runs in parallel over chunks of the frame, so each chunk
//! needs to start its noise generator at the state it would have reached had
//! the whole frame been generated sequentially.  `seek` computes
//! `a^dist * x + c * (a^(dist-1) + ... + 1)` in O(log dist).

/// Multiplier of the generator (the classic ANSI C `rand`).
pub const FASTRND_A: u32 = 1_103_515_245;
/// Increment of the generator.
pub const FASTRND_C: u32 = 12345;

fn combine(a0: &mut u32, c0: &mut u32, a1: u32, c1: u32) {
    *a0 = a0.wrapping_mul(a1);
    *c0 = c1.wrapping_add(a1.wrapping_mul(*c0));
}

fn seek_ac(a: &mut u32, c: &mut u32, mut dist: u32) {
    let (mut a1, mut c1) = (*a, *c);
    *a = 1;
    *c = 0;
    while dist != 0 {
        if dist & 1 == 1 {
            combine(a, c, a1, c1);
        }
        dist >>= 1;
        let (a2, c2) = (a1, c1);
        combine(&mut a1, &mut c1, a2, c2);
    }
}

/// State of the generator `x_{n+1} = a*x_n + c` after `dist` steps from `x`.
pub fn seek(mut a: u32, mut c: u32, x: u32, dist: u32) -> u32 {
    seek_ac(&mut a, &mut c, dist);
    a.wrapping_mul(x).wrapping_add(c)
}

/// One step of the generator.
#[inline]
pub fn step(x: u32) -> u32 {
    x.wrapping_mul(FASTRND_A).wrapping_add(FASTRND_C)
}

/// Map the generator output to a signed value centred on zero, exactly as the
/// C code's `fastrnd - 0x7fffffff` reinterpreted as `int`.
#[inline]
pub fn centred(x: u32) -> i32 {
    x.wrapping_sub(0x7fff_ffff) as i32
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn seek_matches_iteration() {
        let seed = 0xdead_beef;
        let mut x = seed;
        for dist in 0..300u32 {
            assert_eq!(seek(FASTRND_A, FASTRND_C, seed, dist), x, "dist {dist}");
            x = step(x);
        }
    }

    #[test]
    fn seek_large_distance() {
        let seed = 42;
        let mut x = seed;
        for _ in 0..100_000 {
            x = step(x);
        }
        assert_eq!(seek(FASTRND_A, FASTRND_C, seed, 100_000), x);
    }
}
