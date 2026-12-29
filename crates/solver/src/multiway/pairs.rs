//! The weight of the two opponents' pairs of hands, kept while hands are added
//! one at a time.
//!
//! For a hand h = (a, b) every terminal asks how much weight the pairs (x, y),
//! x from one opponent's set X and y from the other's set Y, have when no two
//! of the three hands share a card. By inclusion-exclusion over shared cards,
//! with T a set's weight, S[c] its weight through card c, W[c][d] the weight
//! of the combo cd and primes for what is left beside h:
//!
//!   M(h) = T'x T'y - sum_{c not in h} S'x[c] S'y[c] + K'
//!   S'x[c] = Sx[c] - Wx[a][c] - Wx[b][c]
//!
//! where K' is the weight of the combos in both sets. Multiplied out, every
//! sum over c that is left depends on one card of h or on the pair ab:
//!
//!   D       = sum_c Sx[c] Sy[c]
//!   v[a]    = sum_c Sx[c] Wy[a][c] + Sy[c] Wx[a][c] - 2 Wx[a][c] Wy[a][c]
//!   G(a, b) = sum_c Wx[a][c] Wy[b][c] + Wx[b][c] Wy[a][c]
//!
//! One more hand in X or Y changes these by three rows of 52 numbers, and a
//! hand h is then read in constant time. So a showdown is one walk over the
//! hands in strength order: add what is weaker, read, add what is tied, read.
//!
//! Where tournament prizes are played for, pairs also count by which of the
//! two hands is the better one. Then the hands of X wait, each with the weight
//! its pairs have at the moment (`weigh`), and a hand y = (c, d) of weight w
//! counts with those that wait when it comes (`pair_up`):
//!
//!   m    = Tx - Sx[c] - Sx[d] + Wx[c][d]   what waits beside y
//!   n[j] = Wx[c][j] + Wx[d][j] - Sx[j]     less what of it goes through j
//!
//! A hand h that shares no card with y gets w (m + n[a] + n[b]) from it. Over
//! all the y that came this is again one number, one by card and one by pair of
//! cards (`paired`).

/// What the running sums are kept in: f32 while solving, f64 for the numbers
/// that are shown.
pub trait Real: Copy {
    const ZERO: Self;
    fn new(x: f64) -> Self;
    fn wide(self) -> f64;
    fn plus(self, x: Self) -> Self;
    /// self * a + b
    fn times_plus(self, a: Self, b: Self) -> Self;
}

macro_rules! real {
    ($t:ty) => {
        impl Real for $t {
            const ZERO: $t = 0.0;
            #[inline(always)]
            fn new(x: f64) -> $t {
                x as $t
            }
            #[inline(always)]
            fn wide(self) -> f64 {
                self as f64
            }
            #[inline(always)]
            fn plus(self, x: $t) -> $t {
                self + x
            }
            #[inline(always)]
            fn times_plus(self, a: $t, b: $t) -> $t {
                if cfg!(any(target_arch = "aarch64", target_feature = "fma")) {
                    self.mul_add(a, b)
                } else {
                    self * a + b
                }
            }
        }
    };
}
real!(f32);
real!(f64);

const CARDS: usize = 52;
/// Rows are 64 wide so a card masked with 63 needs no bounds check; only the
/// first 52 are used.
const ROW: usize = 64;

#[repr(align(64))]
#[derive(Clone)]
struct Grid<R>([[R; ROW]; ROW]);

impl<R: Real> Grid<R> {
    // The rows are padded, so the last vector can run to the end.
    const VECTORIZED: bool = cfg!(target_feature = "avx2") && size_of::<R>() == 4;
    const COLUMNS: usize = if Self::VECTORIZED {
        CARDS.next_multiple_of(8)
    } else {
        CARDS
    };
    const EMPTY: Grid<R> = Grid([[R::ZERO; ROW]; ROW]);

    fn clear(&mut self, mut rows: u64) {
        while rows != 0 {
            let i = rows.trailing_zeros() as usize;
            self.0[i][..Grid::<R>::COLUMNS].fill(R::ZERO);
            rows &= rows - 1;
        }
    }
}

/// Two sets of weighted hands, X (side 0) and Y (side 1).
pub struct Pairs<R> {
    /// W of each side, both ways round.
    w: [Grid<R>; 2],
    s: [[f64; ROW]; 2],
    t: [f64; 2],
    v: [R; ROW],
    /// G(a, b) = g[a][b] + g[b][a].
    g: Grid<R>,
    /// K - D.
    rest: f64,
    /// -Sx, for `pair_up`.
    less: [R; ROW],
    /// Cards written to each side's `w` and rows written to `g` since `clear`.
    dirty: [u64; 2],
    dirty_g: u64,
}

#[inline(always)]
fn both(cards: [u8; 2]) -> (usize, usize) {
    ((cards[0] & 63) as usize, (cards[1] & 63) as usize)
}

impl<R: Real> Pairs<R> {
    pub fn boxed() -> Box<Pairs<R>> {
        Box::new(Pairs {
            w: [Grid::EMPTY; 2],
            s: [[0.0; ROW]; 2],
            t: [0.0; 2],
            v: [R::ZERO; ROW],
            g: Grid::EMPTY,
            rest: 0.0,
            less: [R::ZERO; ROW],
            dirty: [0; 2],
            dirty_g: 0,
        })
    }

    pub fn clear(&mut self) {
        let [a, b] = self.dirty;
        self.w[0].clear(a);
        self.w[1].clear(b);
        self.g.clear(self.dirty_g);
        self.clear_sums();
    }

    fn clear_sums(&mut self) {
        self.s = [[0.0; ROW]; 2];
        self.t = [0.0; 2];
        self.v = [R::ZERO; ROW];
        self.rest = 0.0;
        self.less = [R::ZERO; ROW];
        self.dirty = [0; 2];
        self.dirty_g = 0;
    }

    /// `clear` when `hands` are all there is.
    pub fn take_out(&mut self, hands: impl Iterator<Item = [u8; 2]>) {
        for cards in hands {
            let (c, d) = both(cards);
            for w in &mut self.w {
                w.0[c][d] = R::ZERO;
                w.0[d][c] = R::ZERO;
            }
            self.g.0[c][..Grid::<R>::COLUMNS].fill(R::ZERO);
            self.g.0[d][..Grid::<R>::COLUMNS].fill(R::ZERO);
        }
        self.clear_sums();
    }

    /// Add a hand to `side` while the other side is still empty.
    #[inline(always)]
    pub fn load(&mut self, side: usize, cards: [u8; 2], w: f32) {
        let (c, d) = both(cards);
        let w = w as f64;
        self.dirty[side] |= (1u64 << c) | (1u64 << d);
        self.w[side].0[c][d] = R::new(w);
        self.w[side].0[d][c] = R::new(w);
        self.s[side][c] += w;
        self.s[side][d] += w;
        self.t[side] += w;
    }

    /// Add a hand to `side`.
    #[inline(always)]
    pub fn add(&mut self, side: usize, cards: [u8; 2], w: f32) {
        let (c, d) = both(cards);
        let other = &self.w[1 - side].0;
        let so = &self.s[1 - side];
        // With neither card in the other set, all cross terms are zero.
        let rows = (1u64 << c) | (1u64 << d);
        if self.dirty[1 - side] & rows == 0 {
            self.load(side, cards, w);
            return;
        }
        self.dirty_g |= rows;
        let (oc, od) = (&other[c], &other[d]);
        let w = w as f64;
        let wr = R::new(w);
        if let Ok([gc, gd]) = self.g.0.get_disjoint_mut([c, d]) {
            for j in 0..Grid::<R>::COLUMNS {
                let (x, y) = (oc[j], od[j]);
                self.v[j] = wr.times_plus(x.plus(y), self.v[j]);
                gc[j] = wr.times_plus(y, gc[j]);
                gd[j] = wr.times_plus(x, gd[j]);
            }
        }
        let same = oc[d].wide();
        self.v[c] = self.v[c].plus(R::new(w * (so[d] - 2.0 * same)));
        self.v[d] = self.v[d].plus(R::new(w * (so[c] - 2.0 * same)));
        self.rest += w * (same - so[c] - so[d]);
        self.load(side, cards, w as f32);
    }

    /// The weight of the pairs beside a hand.
    #[inline(always)]
    pub fn beside(&self, cards: [u8; 2]) -> f64 {
        let (a, b) = both(cards);
        let [x, y] = [0, 1].map(|k| {
            let ab = self.w[k].0[a][b].wide();
            let (sa, sb) = (self.s[k][a] - ab, self.s[k][b] - ab);
            (self.t[k] - sa - sb - ab, sa, sb, ab)
        });
        let v = self.v[a].wide() + self.v[b].wide();
        let g = self.g.0[a][b].wide() + self.g.0[b][a].wide();
        x.0 * y.0 + x.1 * y.1 + x.2 * y.2 + x.3 * y.3 + (v - g) + self.rest
    }

    /// From here on the pairs of a hand that waits (side 0) have the weight
    /// `now`, and no longer `was`.
    #[inline(always)]
    pub fn weigh(&mut self, cards: [u8; 2], was: f64, now: f64) {
        let (c, d) = both(cards);
        self.dirty[0] |= (1u64 << c) | (1u64 << d);
        self.w[0].0[c][d] = R::new(now);
        self.w[0].0[d][c] = R::new(now);
        for j in [c, d] {
            self.s[0][j] += now - was;
            self.less[j] = R::new(-self.s[0][j]);
        }
        self.t[0] += now - was;
    }

    /// Count the pairs of a hand with those that wait.
    #[inline(always)]
    pub fn pair_up(&mut self, cards: [u8; 2], w: f32) {
        let (c, d) = both(cards);
        self.dirty_g |= (1u64 << c) | (1u64 << d);
        let (wc, wd) = (&self.w[0].0[c], &self.w[0].0[d]);
        let w = w as f64;
        let wr = R::new(w);
        if let Ok([gc, gd]) = self.g.0.get_disjoint_mut([c, d]) {
            for j in 0..Grid::<R>::COLUMNS {
                let n = wc[j].plus(wd[j]).plus(self.less[j]);
                self.v[j] = wr.times_plus(n, self.v[j]);
                gc[j] = wr.times_plus(n, gc[j]);
                gd[j] = wr.times_plus(n, gd[j]);
            }
        }
        // a hand that holds one of its cards, or both, gets nothing from it
        let same = wc[d].wide();
        let [nc, nd] = [c, d].map(|j| w * (same - self.s[0][j]));
        let beside = w * (self.t[0] - self.s[0][c] - self.s[0][d] + same);
        self.v[c] = self.v[c].plus(R::new(-(nc + beside)));
        self.v[d] = self.v[d].plus(R::new(-(nd + beside)));
        self.only(cards, nc + nd + beside);
        self.rest += beside;
    }

    /// Weight for one hand alone.
    #[inline(always)]
    pub fn only(&mut self, cards: [u8; 2], more: f64) {
        let (c, d) = both(cards);
        self.dirty_g |= 1u64 << c;
        self.g.0[c][d] = self.g.0[c][d].plus(R::new(-more));
    }

    /// The weight of the pairs counted so far beside a hand.
    #[inline(always)]
    pub fn paired(&self, cards: [u8; 2]) -> f64 {
        let (a, b) = both(cards);
        let v = self.v[a].wide() + self.v[b].wide();
        self.rest + v - self.g.0[a][b].wide() - self.g.0[b][a].wide()
    }

    /// The weight of side 1's hands beside a hand.
    #[inline(always)]
    pub fn others(&self, cards: [u8; 2]) -> f64 {
        let (a, b) = both(cards);
        self.t[1] - self.s[1][a] - self.s[1][b] + self.w[1].0[a][b].wide()
    }
}
