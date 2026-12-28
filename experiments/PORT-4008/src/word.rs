//! 256-bit lane arithmetic. A `Slot` holds one EVM word for each of `W` lanes in
//! limb-major order, so the simple operations compile to straight vector loops.

use revm::primitives::U256;

/// Lanes per batch. Lane sets are `u64` masks, so this must stay 64.
pub const W: usize = 64;
/// At or below this many live lanes, visit lanes one by one instead of all 64.
const SPARSE: u32 = 6;

pub type Limbs = [u64; 4];

#[repr(C, align(64))]
#[derive(Clone)]
pub struct Slot(pub [[u64; W]; 4]);

impl Slot {
    pub const ZERO: Slot = Slot([[0; W]; 4]);
    #[inline(always)]
    pub fn get(&self, i: usize) -> Limbs {
        [self.0[0][i], self.0[1][i], self.0[2][i], self.0[3][i]]
    }
    #[inline(always)]
    pub fn set(&mut self, i: usize, v: Limbs) {
        self.0[0][i] = v[0];
        self.0[1][i] = v[1];
        self.0[2][i] = v[2];
        self.0[3][i] = v[3];
    }
}

/// Iterate over the set bits of a lane mask.
#[inline(always)]
pub fn lanes(mut mask: u64) -> impl Iterator<Item = usize> {
    std::iter::from_fn(move || {
        if mask == 0 {
            return None;
        }
        let i = mask.trailing_zeros() as usize;
        mask &= mask - 1;
        Some(i)
    })
}

#[derive(Clone, Copy)]
pub enum View<'a> {
    Lanes(&'a Slot),
    Const(Limbs),
}

impl View<'_> {
    #[inline(always)]
    pub fn get(&self, i: usize) -> Limbs {
        match self {
            View::Lanes(s) => s.get(i),
            View::Const(k) => *k,
        }
    }
}

/// Vectorizable unary map. Lanes outside `mask` may receive garbage: `d` is a temporary.
#[inline(always)]
pub fn map1(d: &mut Slot, a: View, mask: u64, f: impl Fn(Limbs) -> Limbs) {
    match a {
        View::Lanes(a) if mask.count_ones() > SPARSE => {
            for i in 0..W {
                d.set(i, f(a.get(i)));
            }
        }
        _ => lanes(mask).for_each(|i| d.set(i, f(a.get(i)))),
    }
}

/// Vectorizable binary map, specialised for a constant on either side.
#[inline(always)]
pub fn map2(d: &mut Slot, a: View, b: View, mask: u64, f: impl Fn(Limbs, Limbs) -> Limbs) {
    if mask.count_ones() <= SPARSE {
        lanes(mask).for_each(|i| d.set(i, f(a.get(i), b.get(i))));
        return;
    }
    match (a, b) {
        (View::Lanes(a), View::Lanes(b)) => {
            for i in 0..W {
                d.set(i, f(a.get(i), b.get(i)));
            }
        }
        (View::Lanes(a), View::Const(k)) => {
            for i in 0..W {
                d.set(i, f(a.get(i), k));
            }
        }
        (View::Const(k), View::Lanes(b)) => {
            for i in 0..W {
                d.set(i, f(k, b.get(i)));
            }
        }
        (View::Const(j), View::Const(k)) => {
            let v = f(j, k);
            for i in 0..W {
                d.set(i, v);
            }
        }
    }
}

#[inline(always)]
pub fn add(a: Limbs, b: Limbs) -> Limbs {
    let mut r = [0; 4];
    let mut c = 0;
    for l in 0..4 {
        let s = a[l].wrapping_add(b[l]);
        let t = s.wrapping_add(c);
        c = (s < a[l]) as u64 | (t < s) as u64;
        r[l] = t;
    }
    r
}

#[inline(always)]
fn sub_borrow(a: Limbs, b: Limbs) -> (Limbs, u64) {
    let mut r = [0; 4];
    let mut c = 0;
    for l in 0..4 {
        let s = a[l].wrapping_sub(b[l]);
        let t = s.wrapping_sub(c);
        c = (a[l] < b[l]) as u64 | (s < c) as u64;
        r[l] = t;
    }
    (r, c)
}

#[inline(always)]
pub fn sub(a: Limbs, b: Limbs) -> Limbs {
    sub_borrow(a, b).0
}
#[inline(always)]
pub fn lt(a: Limbs, b: Limbs) -> Limbs {
    [sub_borrow(a, b).1, 0, 0, 0]
}
#[inline(always)]
pub fn slt(mut a: Limbs, mut b: Limbs) -> Limbs {
    a[3] ^= 1 << 63;
    b[3] ^= 1 << 63;
    lt(a, b)
}
#[inline(always)]
pub fn eq(a: Limbs, b: Limbs) -> Limbs {
    let x = (a[0] ^ b[0]) | (a[1] ^ b[1]) | (a[2] ^ b[2]) | (a[3] ^ b[3]);
    [(x == 0) as u64, 0, 0, 0]
}

/// Low 256 bits of the product.
#[inline(always)]
pub fn mul(a: Limbs, b: Limbs) -> Limbs {
    let mut r = [0u64; 4];
    for i in 0..4 {
        let mut c = 0u128;
        for j in 0..4 - i {
            let t = a[i] as u128 * b[j] as u128 + r[i + j] as u128 + c;
            r[i + j] = t as u64;
            c = t >> 64;
        }
    }
    r
}

#[inline(always)]
pub fn div(a: Limbs, b: Limbs) -> Limbs {
    let small = |x: &Limbs| x[2] | x[3] == 0;
    if small(&a) && small(&b) {
        if a[1] | b[1] == 0 {
            return [a[0].checked_div(b[0]).unwrap_or(0), 0, 0, 0];
        }
        let wide = |x: &Limbs| x[0] as u128 | (x[1] as u128) << 64;
        let q = wide(&a).checked_div(wide(&b)).unwrap_or(0);
        return [q as u64, (q >> 64) as u64, 0, 0];
    }
    let (a, b) = (U256::from_limbs(a), U256::from_limbs(b));
    a.checked_div(b).unwrap_or_default().into_limbs()
}

/// Shift every lane by the same amount, one limb row at a time.
#[inline(always)]
pub fn shift_const(d: &mut Slot, a: &Slot, by: usize, left: bool) {
    let (words, bits) = (by / 64, by % 64);
    for (l, row) in d.0.iter_mut().enumerate() {
        let pick = |k: usize| {
            if left {
                l.checked_sub(words + k)
            } else {
                Some(l + words + k).filter(|&x| x < 4)
            }
        };
        match (pick(0), pick(1)) {
            (Some(x), Some(y)) if bits != 0 => {
                let (hi, lo) = (&a.0[x], &a.0[y]);
                if left {
                    for i in 0..W {
                        row[i] = hi[i] << bits | lo[i] >> (64 - bits);
                    }
                } else {
                    for i in 0..W {
                        row[i] = hi[i] >> bits | lo[i] << (64 - bits);
                    }
                }
            }
            (Some(x), _) => {
                let hi = &a.0[x];
                if left {
                    for i in 0..W {
                        row[i] = hi[i] << bits;
                    }
                } else {
                    for i in 0..W {
                        row[i] = hi[i] >> bits;
                    }
                }
            }
            _ => *row = [0; W],
        }
    }
}

/// `true` when the word is non-zero.
#[inline(always)]
pub fn truthy(a: Limbs) -> bool {
    a[0] | a[1] | a[2] | a[3] != 0
}

/// The word as a `usize` when it fits in 32 bits; larger offsets can never be paid for.
#[inline(always)]
pub fn small(a: Limbs) -> Option<usize> {
    (a[1] | a[2] | a[3] | a[0] >> 32 == 0).then_some(a[0] as usize)
}
