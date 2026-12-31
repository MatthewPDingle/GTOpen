// The ends of a hand in a three-player solve: pots that a fold decided, showdowns,
// and under ICM what the order of the two opponents adds. These come after
// kernels.cu (KERNELS in gpu.rs).
//
// p is the player whose values are worked out, q and r are the opponents. As in
// multiway/eval.rs a value is a sum of C[X][Y] * M(X, Y), where X says which of q's
// hands count (L: weaker than p's, Q: weaker or as strong, A: all), Y the same for
// r, and M adds up q's reach times r's over all pairs of such hands that share no
// card with p's hand or each other. Say x is q's reach and y is r's, x_c what q's
// hands with card c come to, x_ac the hand of a and c. For p's hand ab
//
//   M = T T' + A A' + B B' + x_ab y_ab + D - K + V(a) + V(b) - G
//   A = x_a - x_ab, B = x_b - x_ab, T = all of x less A, B and x_ab (T', A', B': of y)
//   K = sum over cards c of x_c y_c, D = sum over hands of x y
//   V(a) = sum over c of x_c y_ac + y_c x_ac - 2 x_ac y_ac
//   G = sum over c of x_ac y_bc + x_bc y_ac
//
// K, D and V are the same for many hands of p: K and D for all of one strength, V for
// all of one strength with card a. Only G is a sum for each hand by itself, and a
// short one: over the cards that q holds with a and r with b, or the other way round.
//
// What a board of five cards makes of the hands is worked out beforehand (Boards in
// gpu.rs). A block takes several ends in a row, those of one board together, and
// keeps the board's tables; from one end to the next it only writes the reaches that
// differ. Shared memory is what holds a block up: threads of a warp wait for each
// other when the words they read lie a multiple of 32 words apart. So the rows of a
// table are an odd number of words long, or every thread reads a column of its own.

typedef unsigned short gto_u16;
typedef unsigned char gto_u8;
struct alignas(8) gto_two { float q, r; };
struct alignas(16) gto_four { float q, r, u, v; };
struct alignas(8) gto_words { u32 x, y; };
struct alignas(16) gto_held { u64 q, r; };

// What lies at this byte of a block's shared memory, `sh`; gto_on: so many bytes
// after a spot. (AMD's compiler would add the start of `sh`, a zero, every time.)
#ifdef __AMDGCN__
typedef u32 gto_spot;
#define gto_clz(x) __builtin_clz(x)
#define gto_at(T, byte) (*(T*)(__attribute__((address_space(3))) T*)(u32)(byte))
#define gto_on(T, spot, byte) gto_at(const T, (spot) + (byte))
#define gto_spot_at(byte) ((u32)(byte))
#define gto_flip(byte, bits) \
    __hip_atomic_fetch_xor(&gto_at(u32, byte), bits, __ATOMIC_RELAXED, __HIP_MEMORY_SCOPE_WORKGROUP)
#else
typedef const char* gto_spot;
#define gto_clz(x) __clz(x)
#define gto_at(T, byte) (*(T*)(sh + (byte)))
#define gto_on(T, spot, byte) (*(const T*)((spot) + (byte)))
#define gto_spot_at(byte) ((const char*)sh + (byte))
#ifdef __CUDA_ARCH__
#define gto_flip(byte, bits) atomicXor(&gto_at(u32, byte), (bits))
#else // (tools/hip/standin, on a processor: a block's threads take turns)
#define gto_flip(byte, bits) (gto_at(u32, byte) ^= (bits))
#endif
#endif

// A block's threads, and the blocks that should find room for their registers on a
// processor at the same time.
#if defined(__CUDA_ARCH__) && __CUDA_ARCH__ >= 700
#define GTO_BLOCKS(threads, blocks) __launch_bounds__(threads, blocks)
#else
#define GTO_BLOCKS(threads, blocks) __launch_bounds__(threads)
#endif

#define GTO_EACH _Pragma("unroll")
#define GTO_LOOP _Pragma("unroll 1")
#define GTO_FOURS _Pragma("unroll 4") // (so that four numbers are on their way at a time)

__device__ __forceinline__ gto_two gto_pair(float q, float r) { gto_two x; x.q = q; x.r = r; return x; }
__device__ __forceinline__ gto_two gto_sub(gto_two a, gto_two b) { return gto_pair(a.q - b.q, a.r - b.r); }
__device__ __forceinline__ gto_two gto_add(gto_two a, gto_two b) { return gto_pair(a.q + b.q, a.r + b.r); }

// The cards of a set, the highest first.
struct gto_cards {
    u32 lo, hi;
    __device__ __forceinline__ gto_cards(u64 set) : lo((u32)set), hi((u32)(set >> 32)) {}
    __device__ __forceinline__ bool any() const { return (lo | hi) != 0u; }
    __device__ __forceinline__ u32 next() {
        const bool up = hi != 0u;
        const u32 x = up ? hi : lo, d = 31 - gto_clz(x), bit = 1u << d;
        hi = up ? hi ^ bit : hi;
        lo = up ? lo : lo ^ bit;
        return up ? d + 32u : d;
    }
};

// Exact support helpers: a hand gets zero iff no positive-reach pair of opponent hands
// avoids both its cards and each other (never by a floating-point magnitude cutoff).
__device__ __forceinline__ u32 gto_popc64(u64 x) {
    return __popc((u32)x) + __popc((u32)(x >> 32));
}

// Per-warp card-degree counts (q>=3, q>=5, r>=3, r>=5; each <= 32) and active card masks
// stored into `sup` (40 bytes, 16-byte aligned: [0..16) witnesses, [16..24) has_q,
// [24..32) has_r, [32..40) dense counts).
__device__ __forceinline__ void gto_sup_part(char* sh, u32 held, u32 sup, int nc, u64 board, int t) {
    u32 dq = 0u, dr = 0u;
    if (t < nc && !(board >> t & 1ull)) {
        const u64 valid = ((1ull << nc) - 1ull) & ~board;
        const gto_held h = gto_at(const gto_held, held + t * 16);
        dq = gto_popc64(h.q & valid);
        dr = gto_popc64(h.r & valid);
    }
    const u32 hq = __ballot_sync(0xffffffffu, dq != 0u);
    const u32 hr = __ballot_sync(0xffffffffu, dr != 0u);
    const u32 q3 = __popc(__ballot_sync(0xffffffffu, dq >= 3u));
    const u32 q5 = __popc(__ballot_sync(0xffffffffu, dq >= 5u));
    const u32 r3 = __popc(__ballot_sync(0xffffffffu, dr >= 3u));
    const u32 r5 = __popc(__ballot_sync(0xffffffffu, dr >= 5u));
    if ((t & 31) == 0) {
        const u32 w = (u32)(t >> 5) * 4u;
        gto_at(u32, sup + 16u + w) = hq;
        gto_at(u32, sup + 24u + w) = hr;
        gto_at(u32, sup + 32u + w) = q3 | (q5 << 8) | (r3 << 16) | (r5 << 24);
    }
}

// Sufficient certificate: if one opponent has >=3 cards of degree >=3 and the other >=5
// cards of degree >=5, every hero hand {a, b} admits at least one compatible pair.
__device__ __forceinline__ bool gto_is_dense(const char* sh, u32 dense_at) {
    const u32 c = gto_at(const u32, dense_at) + gto_at(const u32, dense_at + 4);
    return ((c & 255u) >= 3u && (c >> 24) >= 5u) || ((c >> 16 & 255u) >= 3u && (c >> 8 & 255u) >= 5u);
}

// First active edge (c, d) in side's support graph (0 = q, 1 = r) inside `allow`, scanning only live cards.
__device__ __forceinline__ u32 gto_find_edge(const char* sh, u32 held, u32 sup, int side, u64 allow) {
    gto_cards cs(gto_at(const u64, sup + (side ? 24u : 16u)) & allow);
    GTO_LOOP while (cs.any()) {
        const u32 c = cs.next();
        const gto_held h = gto_at(const gto_held, held + c * 16);
        const u64 mask = (side ? h.r : h.q) & allow;
        if (mask) {
            gto_cards ds(mask);
            return c | (ds.next() << 8);
        }
    }
    return SENT;
}

// One compatible opponent pair (q-edge + disjoint r-edge) inside `allow`, as a 4-card mask (or 0).
__device__ __forceinline__ u64 gto_find_pair(const char* sh, u32 held, u32 sup, u64 allow) {
    const u32 eq = gto_find_edge(sh, held, sup, 0, allow);
    if (eq == SENT) return 0ull;
    const u64 mq = (1ull << (eq & 63u)) | (1ull << (eq >> 8));
    const u32 er = gto_find_edge(sh, held, sup, 1, allow & ~mq);
    if (er == SENT) return 0ull;
    return mq | (1ull << (er & 63u)) | (1ull << (er >> 8));
}

// Builds O(1) compatibility witnesses in `sup` (wit.q = W0, wit.r = W1):
// - wit.q == 0ull certifies EVERY hero hand is compatible (dense OR 3 pairwise-disjoint pairs,
//   since any 2-card hero hand avoids at least one of 3 disjoint 4-card pairs).
// - Otherwise each non-~0ull mask W is a 4-card compatible pair, so (W & ab) == 0ull certifies {a, b}.
__device__ __forceinline__ void gto_make_wit(char* sh, u32 held, u32 sup, int nc, u64 board) {
    if (gto_is_dense(sh, sup + 32u)) {
        gto_at(u64, sup) = 0ull;
        gto_at(u64, sup + 8u) = 0ull;
        return;
    }
    gto_at(u64, sup) = ~0ull;
    gto_at(u64, sup + 8u) = ~0ull;
    u64 allow = ((1ull << nc) - 1ull) & ~board;
    GTO_LOOP for (int k = 0; k < 3; k++) {
        const u64 pair = gto_find_pair(sh, held, sup, allow);
        if (!pair) break;
        if (k < 2) gto_at(u64, sup + (u32)k * 8u) = pair;
        else { gto_at(u64, sup) = 0ull; gto_at(u64, sup + 8u) = 0ull; }
        allow &= ~pair;
    }
}

// Exact sparse check: true iff some positive-reach opponent pair avoids {a, b} and `board`.
// Bounded to <= 8 edge scans: if no r-edge avoids the chosen q-edge {u, v}, every surviving
// r-edge touches u or v, and checking <= 3 partners per center suffices since any q-edge
// avoiding a center hits at most 2 partners.
__device__ __forceinline__ bool gto_compatible(const char* sh, u32 held, u32 sup, int nc, u32 a, u32 b, u64 board) {
    const u64 allow = ((1ull << nc) - 1ull) & ~(board | (1ull << a) | (1ull << b));
    const u32 eq = gto_find_edge(sh, held, sup, 0, allow);
    if (eq == SENT) return false;
    const u32 u = eq & 63u, v = eq >> 8;
    if (gto_find_edge(sh, held, sup, 1, allow & ~((1ull << u) | (1ull << v))) != SENT) return true;
    GTO_LOOP for (int k = 0; k < 2; k++) {
        const u32 c = k == 0 ? u : v;
        gto_cards partners(gto_at(const gto_held, held + c * 16).r & allow);
        GTO_LOOP for (int j = 0; j < 3 && partners.any(); j++) {
            const u32 d = partners.next();
            if (gto_find_edge(sh, held, sup, 0, allow & ~((1ull << c) | (1ull << d))) != SENT) return true;
        }
    }
    return false;
}

// ---- what the kernels have in common: a block's ends, and the opponents' hands

// An end of the hand: slots of its values and of everybody's reach, which coefficients
// it has, and which board (SENT: a fold).
struct end_t { u32 value, reach[3], cls, board; };

#define GTO_ENDS 4 // the most ends a block takes
struct gto_end { u32 rq, rr, out, cls, slot, kind; };

// The ends of a block, put where all its threads find them: one thread reads one.
__device__ __forceinline__ void gto_ends(char* sh, u32 to, const u32* list, int n, const end_t* ends, int p, int t) {
    if (t < n) {
        const u32 x = list[t];
        const end_t of = ends[x & 0x3fffffffu];
        gto_end e;
        e.rq = of.reach[p == 0 ? 1 : 0]; e.rr = of.reach[p == 2 ? 1 : 2]; e.out = of.value;
        e.cls = of.cls; e.slot = of.board; e.kind = x >> 30;
        gto_at(gto_end, to + t * sizeof(gto_end)) = e;
    }
    __syncthreads();
}

// The hands of the opponents that a thread looks after: q's, and r's after those.
// Each has two places among the reaches, in the row of its one card and of its other.
template <int N>
struct gto_hands {
    float now[N], next[N]; // their reach at this end, and at the block's next one
    u32 cards[(N + 1) / 2], places[N], had;

    __device__ __forceinline__ void set(int x, u32 a, u32 b, u32 r, u32 one, u32 other) {
        const u32 c = a | b << 6 | r << 15;
        if (x & 1) cards[x >> 1] |= c << 16; else cards[x >> 1] = c;
        places[x] = (one * 2 + r) | (other * 2 + r) << 16;
    }
    __device__ __forceinline__ void ask(float (&to)[N], const reach_t* q, const reach_t* r, int nh_q, int nh_r, int t) const {
        GTO_EACH for (int x = 0; x < N; x++) {
            const int j = t * N + x;
            to[x] = j < nh_q ? (float)q[j] : j < nh_q + nh_r ? (float)r[j - nh_q] : 0.f;
        }
    }
    __device__ __forceinline__ void go_on() {
        GTO_EACH for (int x = 0; x < N; x++) now[x] = next[x];
    }
    // The reaches that are not zero, or were not at the last end. Beside them, for every
    // card, the sets of cards that q and r hold with it.
    __device__ __forceinline__ void write(char* sh, u32 held) {
        GTO_EACH for (int x = 0; x < N; x++) {
            const bool has = now[x] != 0.f, had_it = had >> x & 1;
            if (has | had_it) {
                gto_at(float, (places[x] & 0xffffu) * 4) = now[x];
                gto_at(float, (places[x] >> 16) * 4) = now[x];
            }
            if (has != had_it) {
                const u32 c = cards[x >> 1] >> 16 * (x & 1), a = c & 63u, b = c >> 6 & 63u, r = c >> 12 & 8u;
                gto_flip(held + a * 16 + r + (b >> 5) * 4, 1u << (b & 31));
                gto_flip(held + b * 16 + r + (a >> 5) * 4, 1u << (a & 31));
                had ^= 1u << x;
            }
        }
    }
};

// ---- pots whose size does not depend on p's hand: only C[A][A] counts. Folds, and
// showdowns that p is no longer in.

struct gto_fold_room {
    u32 cards, row, sums, held, v, total, live, sup, ends;
    // Only the cards that somebody holds have a number here, so narrow ranges take
    // little room. The reaches come first, by a card and the other one.
    __device__ __forceinline__ gto_fold_room(u32 nc) : cards(nc), row((nc | 1u) * 8) {
        const u32 n = (nc + 3u) & ~3u;
        sums = n * row; held = sums + n * 8; v = held + n * 16;
        total = v + n * 4; live = total + 32; sup = live + 16; ends = sup + 40;
    }
};

// Exact double-precision compatible fold mass for a supported hand when FP32 inclusion-
// exclusion suffers severe cancellation (e.g. serial card sum vs warp-reduced total).
__device__ __forceinline__ float gto_fold_exact(const char* sh, const gto_fold_room& at, u32 a, u32 b, u64 board) {
    const u64 allow = ((1ull << at.cards) - 1ull) & ~(board | (1ull << a) | (1ull << b));
    const u64 active = (gto_at(const u64, at.sup + 16u) | gto_at(const u64, at.sup + 24u)) & allow;
    double q_all = 0.0, r_all = 0.0, k_sum = 0.0, d_sum = 0.0;
    gto_cards cs(active);
    GTO_LOOP while (cs.any()) {
        const u32 c = cs.next();
        const gto_held h = gto_at(const gto_held, at.held + c * 16);
        gto_cards e((h.q | h.r) & allow);
        if (!e.any()) continue;
        double qc = 0.0, rc = 0.0, sc = 0.0;
        GTO_LOOP while (e.any()) {
            const u32 d = e.next();
            const gto_two w = gto_at(const gto_two, c * at.row + d * 8);
            qc += (double)w.q;
            rc += (double)w.r;
            sc += (double)w.q * (double)w.r;
        }
        q_all += qc;
        r_all += rc;
        k_sum += qc * rc;
        d_sum += sc;
    }
    const double m = (0.5 * q_all) * (0.5 * r_all) - k_sum + 0.5 * d_sum;
    return m < 0.0 ? 0.f : (float)m;
}

// G for four hands with a card in common
__device__ __forceinline__ void gto_fold_g(const char* sh, const gto_fold_room& at, const u32 c[4], float g[4]) {
    const u32 a = c[0] & 63u;
    const gto_held mine = gto_at(const gto_held, at.held + a * 16);
    const gto_spot own = gto_spot_at(a * at.row);
    gto_spot row[4];
    u64 q = 0, r = 0;
    GTO_EACH for (int k = 0; k < 4; k++) {
        const u32 b = c[k] >> 8;
        const gto_held his = gto_at(const gto_held, at.held + b * 16);
        q |= his.q; r |= his.r;
        row[k] = gto_spot_at(b * at.row);
        g[k] = 0.f;
    }
    gto_cards both((mine.q & r) | (mine.r & q));
    GTO_LOOP while (both.any()) {
        const u32 d = both.next() * 8, e = both.any() ? both.next() * 8 : a * 8; // (a card with itself: always zero)
        const gto_two x = gto_on(gto_two, own, d), z = gto_on(gto_two, own, e);
        gto_two y[4], w[4];
        GTO_EACH for (int k = 0; k < 4; k++) { y[k] = gto_on(gto_two, row[k], d); w[k] = gto_on(gto_two, row[k], e); }
        GTO_EACH for (int k = 0; k < 4; k++) { g[k] += x.q * y[k].r + x.r * y[k].q; g[k] += z.q * w[k].r + z.r * w[k].q; }
    }
}

template <int N>
__device__ __forceinline__ void gto_fold(
    char* sh, const u32* list, int start, int count, int per, int p,
    const end_t* all_ends, const float* coef,
    const reach_t* reach_q, const reach_t* reach_r,
    const gto_u16* hp, const gto_u16* hq, const gto_u16* hr, int nc,
    const u64* dealt, const u32* firsts, int nf, float* cfv, int nh_q, int nh_r, int nh_max)
{
    const gto_fold_room at(nc);
    const int t = threadIdx.x, step = blockDim.x, i = start + blockIdx.x * per, n = min(per, start + count - i);
    if (n <= 0) return;
    gto_ends(sh, at.ends, list + i, n, all_ends, p, t);
    gto_hands<N> his;
    his.had = 0u;
    GTO_EACH for (int x = 0; x < N; x++) {
        const int j = t * N + x;
        const u32 c = j < nh_q ? hq[j] : j < nh_q + nh_r ? hr[j - nh_q] : 0u, a = c & 63u, b = c >> 8;
        his.set(x, a, b, j >= nh_q, a * (at.row / 8) + b, b * (at.row / 8) + a);
    }
    // up to four hands of p with a card in common: the first of them, and how many
    const u32 mine = t < nf ? firsts[t] : 0u;
    u32 my[4];
    GTO_EACH for (int k = 0; k < 4; k++) {
        const int j = (int)(mine & 0xffffu) + max(min(k, (int)(mine >> 16) - 1), 0);
        my[k] = hp[j];
    }
    GTO_FOURS for (int x = t; x < (int)at.v / 8; x += step) gto_at(gto_two, x * 8) = gto_pair(0.f, 0.f);
    gto_end E = gto_at(gto_end, at.ends);
    his.ask(his.now, reach_q + (u64)E.rq * nh_q, reach_r + (u64)E.rr * nh_r, nh_q, nh_r, t);
    float amount = coef[((u64)E.cls * 3 + p) * 9 + 8];
    GTO_LOOP for (int k = 1;; k++) {
        const bool more = k < n;
        gto_end then = E;
        if (more) then = gto_at(gto_end, at.ends + k * sizeof(gto_end));
        __syncthreads();
        his.write(sh, at.held);
        __syncthreads();
        const u64 board = E.slot == SENT ? 0ull : dealt[E.slot];
        if (t < 64) { // a card's hands added up, and all of them: each is there twice
            float q = 0.f, r = 0.f, same = 0.f;
            if (t < nc) {
                GTO_LOOP for (u32 d = t * 8; d < at.sums; d += 4 * at.row) {
                    gto_two x[4];
                    GTO_EACH for (int y = 0; y < 4; y++) x[y] = gto_at(gto_two, d + y * at.row);
                    GTO_EACH for (int y = 0; y < 4; y++) { q += x[y].q; r += x[y].r; same += x[y].q * x[y].r; }
                }
                gto_at(gto_two, at.sums + t * 8) = gto_pair(q, r);
            }
            float dk = q * r; // D - K
            const u32 live = __ballot_sync(0xffffffffu, dk != 0.f);
            gto_sup_part(sh, at.held, at.sup, nc, board, t);
            dk = .5f * same - dk;
            GTO_EACH for (int o = 16; o; o >>= 1) {
                q += __shfl_xor_sync(0xffffffffu, q, o);
                r += __shfl_xor_sync(0xffffffffu, r, o);
                dk += __shfl_xor_sync(0xffffffffu, dk, o);
            }
            if ((t & 31) == 0) {
                gto_four all;
                all.q = .5f * q; all.r = .5f * r; all.u = dk; all.v = 0.f;
                gto_at(gto_four, at.total + (t >> 5) * 16) = all;
                gto_at(u32, at.live + (t >> 5) * 4) = live;
            }
        }
        // (the next end's reaches are on their way while this one is worked out)
        float later = 0.f;
        if (more) {
            his.ask(his.next, reach_q + (u64)then.rq * nh_q, reach_r + (u64)then.rr * nh_r, nh_q, nh_r, t);
            later = coef[((u64)then.cls * 3 + p) * 9 + 8];
        }
        __syncthreads();
        if (t < nc) {
            float v = 0.f;
            gto_cards live(gto_at(u64, at.live));
            GTO_LOOP while (live.any()) {
                const u32 d = live.next(), e = live.any() ? live.next() : t;
                const gto_two x = gto_at(gto_two, d * at.row + t * 8), all = gto_at(gto_two, at.sums + d * 8);
                const gto_two y = gto_at(gto_two, e * at.row + t * 8), too = gto_at(gto_two, at.sums + e * 8);
                v += x.r * all.q + x.q * (all.r - 2.f * x.r);
                v += y.r * too.q + y.q * (too.r - 2.f * y.r);
            }
            gto_at(float, at.v + t * 4) = v;
        }
        if (t == step - 1) gto_make_wit(sh, at.held, at.sup, nc, board);
        float g[4]; // (which does not wait for V)
        gto_fold_g(sh, at, my, g);
        __syncthreads();
        const gto_four one = gto_at(gto_four, at.total), other = gto_at(gto_four, at.total + 16);
        const gto_two all = gto_pair(one.q + other.q, one.r + other.r);
        const bool empty = gto_at(const u64, at.sup + 16u) == 0ull || gto_at(const u64, at.sup + 24u) == 0ull;
        const bool all_ok = gto_at(const u64, at.sup) == 0ull;
        const float dk = one.u + other.u, suspect = 5e-5f * all.q * all.r;
        GTO_LOOP for (int x = t; x < nf; x += step) {
            u32 four = mine, c[4];
            GTO_EACH for (int y = 0; y < 4; y++) c[y] = my[y];
            if (x != t) {
                four = firsts[x];
                GTO_EACH for (int y = 0; y < 4; y++) {
                    const int j = (int)(four & 0xffffu) + min(y, (int)(four >> 16) - 1);
                    c[y] = hp[j];
                }
                gto_fold_g(sh, at, c, g);
            }
            const u32 a = c[0] & 63u;
            const gto_two xa = gto_at(gto_two, at.sums + a * 8);
            const float va = gto_at(float, at.v + a * 4);
            float* out = cfv + (u64)E.out * nh_max + (four & 0xffffu);
            u32 fix = 0u, exact = 0u;
            GTO_EACH for (int y = 0; y < 4; y++) {
                const u32 b = c[y] >> 8;
                const gto_two x = gto_at(gto_two, a * at.row + b * 8);
                const gto_two A = gto_sub(xa, x), B = gto_sub(gto_at(gto_two, at.sums + b * 8), x);
                const float m = (all.q - A.q - B.q - x.q) * (all.r - A.r - B.r - x.r) + A.q * A.r + B.q * B.r
                    + x.q * x.r + dk + (va + gto_at(float, at.v + b * 4)) - g[y];
                if (y < (int)(four >> 16)) {
                    if (empty || ((board >> a | board >> b) & 1ull)) {
                        out[y] = 0.f;
                    } else {
                        out[y] = amount * m;
                        const bool need_ex = !(m > suspect && suspect >= 1e-20f && isfinite(m) && isfinite(suspect));
                        if (need_ex) exact |= 1u << y;
                        if (!all_ok || need_ex) fix |= 1u << y;
                    }
                }
            }
            if (fix) {
                const gto_held wit = gto_at(const gto_held, at.sup);
                GTO_LOOP for (int y = 0; y < 4; y++) {
                    if (!(fix >> y & 1u)) continue;
                    const u32 b = (y == 0 ? c[0] : y == 1 ? c[1] : y == 2 ? c[2] : c[3]) >> 8;
                    const u64 ab = (1ull << a) | (1ull << b);
                    const bool ok = all_ok || (wit.q & ab) == 0ull || (wit.r & ab) == 0ull
                        || gto_compatible(sh, at.held, at.sup, nc, a, b, board);
                    if (!ok)
                        out[y] = 0.f;
                    else if (exact >> y & 1u)
                        out[y] = amount * gto_fold_exact(sh, at, a, b, board);
                }
            }
        }
        if (!more) break;
        E = then;
        amount = later;
        his.go_on();
    }
}

#define FOLD_TAKES \
    const u32* __restrict__ list, int start, int count, int per, int p, \
    const end_t* __restrict__ all_ends, const float* __restrict__ coef, \
    const reach_t* __restrict__ reach_q, const reach_t* __restrict__ reach_r, \
    const gto_u16* __restrict__ hp, const gto_u16* __restrict__ hq, const gto_u16* __restrict__ hr, int nc, \
    const u64* __restrict__ dealt, const u32* __restrict__ firsts, int nf, \
    float* cfv, int nh_q, int nh_r, int nh_max
#define FOLD_GIVES list, start, count, per, p, all_ends, coef, reach_q, reach_r, \
    hp, hq, hr, nc, dealt, firsts, nf, cfv, nh_q, nh_r, nh_max

// Up to 512 hands of both opponents together, and more.
extern "C" __global__ void GTO_BLOCKS(128, 3) mw_quick_fold(FOLD_TAKES) {
    extern __shared__ gto_four sh[];
    gto_fold<4>((char*)sh, FOLD_GIVES);
}
extern "C" __global__ void GTO_BLOCKS(320, 1) mw_quick_fold_wide(FOLD_TAKES) {
    extern __shared__ gto_four sh[];
    gto_fold<8>((char*)sh, FOLD_GIVES);
}

// ---- showdowns

// A board's tables, from the card's memory (Boards in gpu.rs says how they are made).
// Its 47 cards count from 0, and 47 is no card; strengths count from 0, the weakest.
struct gto_row { u32 first, count, lo, hi; }; // a card's hands, weakest first: their
                                              // places, and which end a strength
struct gto_boards {
    const gto_row* rows;
    const u32* tab;          // of two cards: strength << 6 | place in the first one's row
    const u32* below;        // of a strength and a card: 2 * (strengths its hands have
                             // below that one) + (1 if one of them is as strong)
    const gto_words* pairs;  // all hands, weakest first: place | card << 12 | card << 18 |
                             // (last of its strength) << 31, and for each card how many
                             // strengths it has below, << 0 and << 6 | strength << 12
    const gto_u16* cellq;    // the cards of q's hands, a | b << 8
    const gto_u16* cellr;
    const gto_words* lines;  // p's: a card and four of the strengths p has with it
    const gto_words* fours;  // p's hands by fours with a card in common, see gto_show_four
    const u32* firsts;       // the first of each four | how many there are << 16
    int size, strengths, nu, nl, nf, nc; // nc: rows of sums, the most a card needs
};
#define TAB_ROW 100   // bytes from one row to the next
#define BELOW_ROW 52
#define SUMS_ROW 384  // (every card's sums lie one below the other: a thread reads one)

struct gto_show_room { u32 sums, all, held, upto, live, dk, v, total, sup, first, tab, below, coef, ends; };

template <int N>
struct gto_table {
    gto_hands<N> his;
    u32 slot, first, count;
    u64 last;   // bits of this thread's card: places where a strength ends
    bool turned; // r's hands take the place of q's and the other way round

    __device__ __forceinline__ gto_table() : slot(SENT), first(0), count(0), last(0), turned(false) { his.had = 0u; }
    // Puts a board's tables into shared memory, and clears the reaches.
    __device__ __forceinline__ void load(char* sh, const gto_show_room& at, const gto_boards& b, u32 s, bool turn, int nh_q, int nh_r, int t, int step) {
        if (s != slot) {
            if (t < 48) {
                const gto_row row = b.rows[(u64)s * 48 + t];
                first = row.first * 8; count = row.count; last = (u64)row.hi << 32 | row.lo;
                gto_at(gto_u16, at.first + t * 2) = (gto_u16)row.first;
            }
            const u32* tab = b.tab + (u64)s * (48 * TAB_ROW / 4);
            const u32* below = b.below + (u64)s * (b.strengths * 12);
            GTO_FOURS for (int x = t; x < 48 * TAB_ROW / 4; x += step) gto_at(u32, at.tab + x * 4) = tab[x];
            GTO_FOURS for (int x = t; x < b.strengths * 12; x += step) gto_at(u32, at.below + x / 12 * BELOW_ROW + x % 12 * 4) = below[x];
        }
        GTO_FOURS for (int x = t; x < b.size; x += step) gto_at(gto_two, x * 8) = gto_pair(0.f, 0.f);
        GTO_LOOP for (int x = t; x < 96; x += step) gto_at(gto_two, at.held + x * 8) = gto_pair(0.f, 0.f);
        __syncthreads();
        const int nq = turn ? nh_r : nh_q, nr = turn ? nh_q : nh_r;
        const gto_u16* cq = (turn ? b.cellr : b.cellq) + (u64)s * nq;
        const gto_u16* cr = (turn ? b.cellq : b.cellr) + (u64)s * nr;
        GTO_EACH for (int x = 0; x < N; x++) {
            const int j = t * N + x;
            const u32 c = j < nq ? cq[j] : j < nq + nr ? cr[j - nq] : 47u * 257u, a = c & 63u, d = c >> 8;
            const u32 one = gto_at(gto_u16, at.first + a * 2) + (gto_at(gto_u16, at.tab + a * TAB_ROW + d * 2) & 63u);
            const u32 other = gto_at(gto_u16, at.first + d * 2) + (gto_at(gto_u16, at.tab + d * TAB_ROW + a * 2) & 63u);
            his.set(x, a, d, j >= nq, one, other);
        }
        his.had = 0u;
        slot = s;
        turned = turn;
    }
    __device__ __forceinline__ void ask(float (&to)[N], const gto_end& e, const reach_t* q, const reach_t* r, int nh_q, int nh_r, int t) const {
        const reach_t *x = q + (u64)e.rq * nh_q, *y = r + (u64)e.rr * nh_r;
        his.ask(to, turned ? y : x, turned ? x : y, turned ? nh_r : nh_q, turned ? nh_q : nh_r, t);
    }
};

// What the coefficients of an end hold: ONE: only q's strength counts (c2, c5, c8; if
// it is r's, the two change places); TWO: only both together (c0, c1, c3, c4, c8).
enum { ONE = 1, TWO = 2, ALL = 3 };
struct gto_nine {
    float c[9];
    __device__ __forceinline__ gto_nine(const char* sh, u32 at) {
        GTO_EACH for (int k = 0; k < 9; k++) c[k] = gto_at(const float, at + k * 4);
    }
};

// What a card's hands come to below each strength it has, one row for each. With ONE
// already times the coefficients, two rows for each: for p's hands between two of the
// card's strengths, and for those as strong as one.
template <int MODE>
__device__ __forceinline__ gto_two gto_sums(char* sh, const gto_show_room& at, u32 first, int count, u64 last, int t) {
    const float c2 = MODE == ONE ? gto_at(float, at.coef + 8) : 0.f, c5 = MODE == ONE ? gto_at(float, at.coef + 20) : 0.f;
    gto_two all = gto_pair(0.f, 0.f);
    float low = 0.f;
    u32 to = at.sums + t * (MODE == ONE ? 4 : 8);
    if (MODE == ONE) gto_at(float, to) = 0.f;
    else { // (a card that nobody holds has no second row, but the end of `pairs` asks for it)
        gto_at(gto_two, to) = all;
        gto_at(gto_two, to + SUMS_ROW) = all;
    }
    GTO_LOOP for (int x = 0; x < count; x += 4) { // (a row starts at an even place and is filled up to a multiple of 4)
        gto_two h[4];
        GTO_EACH for (int y = 0; y < 4; y += 2) {
            const gto_four f = gto_at(gto_four, first + (x + y) * 8);
            h[y] = gto_pair(f.q, f.r); h[y + 1] = gto_pair(f.u, f.v);
        }
        GTO_EACH for (int y = 0; y < 4; y++) {
            const bool ends = last >> (x + y) & 1;
            all = gto_add(all, h[y]);
            if (MODE == ONE) {
                const float tied = low + c5 * all.q, less = c2 * all.q;
                if (ends) gto_at(float, to + SUMS_ROW / 2) = tied;
                to += ends ? SUMS_ROW : 0u;
                if (ends) gto_at(float, to) = less + c5 * all.q;
                low = ends ? less : low;
            } else {
                to += ends ? SUMS_ROW : 0u;
                if (ends) gto_at(gto_two, to) = all;
            }
        }
    }
    return all;
}

// All hands in order of strength: for every strength what is weaker (q, r), and D - K,
// in two parts: u goes with the hands weaker than p's, v with those not stronger.
template <int MODE>
__device__ __forceinline__ void gto_scan(char* sh, const gto_show_room& at, const gto_words* pairs, int nu, int l) {
    const gto_nine k(sh, at.coef);
    const float* c = k.c;
    const int m = (nu + 31) >> 5, B = MODE == ONE ? 4 : 2, stop = min((l + 1) * m, nu);
    gto_four sum;
    sum.q = sum.r = sum.u = sum.v = 0.f;
    float same = 0.f;
    int from = -1, to = -1; // the strengths that end among this thread's hands
    GTO_LOOP for (int x = l * m; x < (l + 1) * m; x += B) {
        gto_words e[4];
        gto_two h[4], less[4], upto[4], all[4];
        GTO_EACH for (int j = 0; j < B; j++) {
            if (x + j < stop) e[j] = pairs[x + j];
            else { e[j].x = 47u << 12 | 47u << 18; e[j].y = 0u; }
        }
        GTO_EACH for (int j = 0; j < B; j++) {
            const u32 a = e[j].x >> 12 & 63u, d = e[j].x >> 18 & 63u;
            h[j] = gto_at(gto_two, (e[j].x & 0xfffu) * 8);
            if (MODE == ONE) all[j] = gto_pair(gto_at(float, at.all + a * 8 + 4) + gto_at(float, at.all + d * 8 + 4), 0.f);
            if (MODE == ALL) all[j] = gto_add(gto_at(gto_two, at.all + a * 8), gto_at(gto_two, at.all + d * 8));
            if (MODE != ONE) {
                const u32 one = at.sums + (e[j].y & 63u) * SUMS_ROW + a * 8, other = at.sums + (e[j].y >> 6 & 63u) * SUMS_ROW + d * 8;
                less[j] = gto_add(gto_at(gto_two, one), gto_at(gto_two, other));
                upto[j] = gto_add(gto_at(gto_two, one + SUMS_ROW), gto_at(gto_two, other + SUMS_ROW));
            }
        }
        GTO_EACH for (int j = 0; j < B; j++) {
            const gto_two y = h[j];
            const float z = y.q * y.r;
            sum.q += y.q; sum.r += y.r; same += z;
            if (MODE == ONE) {
                const float v = z - y.q * all[j].q;
                sum.u += c[2] * v; sum.v += c[5] * v;
            } else {
                const float both = .5f * (y.r * (less[j].q + upto[j].q) + y.q * (less[j].r + upto[j].r)) - z;
                const float tie = c[1] * y.r * less[j].q + c[3] * y.q * less[j].r;
                sum.u += tie - (c[0] + c[1] + c[3]) * both; sum.v -= tie + c[4] * both;
            }
            if (MODE == ALL) {
                const float v = z - y.q * all[j].r, w = z - y.r * all[j].q;
                sum.u += c[2] * v + c[6] * w; sum.v += c[5] * v + c[7] * w;
            }
            if (e[j].x >> 31) {
                to = (int)(e[j].y >> 12);
                from = from < 0 ? to : from;
                gto_at(gto_four, at.upto + (to + 1) * 16) = sum;
            }
        }
    }
    GTO_EACH for (int o = 1; o < 32; o <<= 1) {
        const float q = __shfl_up_sync(0xffffffffu, sum.q, o), r = __shfl_up_sync(0xffffffffu, sum.r, o);
        const float u = __shfl_up_sync(0xffffffffu, sum.u, o), v = __shfl_up_sync(0xffffffffu, sum.v, o);
        if (l >= o) { sum.q += q; sum.r += r; sum.u += u; sum.v += v; }
        same += __shfl_xor_sync(0xffffffffu, same, o);
    }
    if (l == 31) {
        gto_at(gto_two, at.total) = gto_pair(sum.q, sum.r);
        gto_at(float, at.total + 8) = same;
    }
    sum.q = __shfl_up_sync(0xffffffffu, sum.q, 1); sum.r = __shfl_up_sync(0xffffffffu, sum.r, 1);
    sum.u = __shfl_up_sync(0xffffffffu, sum.u, 1); sum.v = __shfl_up_sync(0xffffffffu, sum.v, 1);
    if (l == 0 || from < 0) return;
    GTO_LOOP for (int x = from + 1; x <= to + 1; x++) {
        gto_four f = gto_at(gto_four, at.upto + x * 16);
        f.q += sum.q; f.r += sum.r; f.u += sum.u; f.v += sum.v;
        gto_at(gto_four, at.upto + x * 16) = f;
    }
}

// V for a card and four of the strengths p's hands have with it, all the hands of
// strength A with it: card | strength << 8 | << 17, strength | << 9.
template <int MODE>
__device__ __forceinline__ void gto_line(char* sh, const gto_show_room& at, const gto_words w, u32 to) {
    const gto_nine k(sh, at.coef);
    const float* c = k.c;
    const u32 a = w.x & 63u;
    const gto_spot own = gto_spot_at(gto_at(gto_u16, at.first + a * 2) * 8u), tab = gto_spot_at(at.tab + a * TAB_ROW);
    const gto_spot sums = gto_spot_at(at.sums), alls = gto_spot_at(at.all);
    gto_spot below[4];
    u32 s[4];
    s[0] = w.x >> 8 & 511u; s[1] = w.x >> 17 & 511u; s[2] = w.y & 511u; s[3] = w.y >> 9 & 511u;
    GTO_EACH for (int i = 0; i < 4; i++) below[i] = gto_spot_at(at.below + s[i] * BELOW_ROW);
    const gto_held his = gto_at(gto_held, at.held + a * 16);
    gto_cards e((his.q | his.r) & gto_at(u64, at.live));
    float v[4], every = 0.f;
    v[0] = v[1] = v[2] = v[3] = 0.f;
    // (what the coefficients come to for a hand as strong as p's, and for a weaker one)
    const float tied = MODE == ONE ? c[5] : c[4] + (MODE == ALL ? c[5] + c[7] : 0.f);
    const float less = tied + (MODE == ONE ? c[2] : c[0] + c[1] + c[3] + (MODE == ALL ? c[2] + c[6] : 0.f));
    GTO_LOOP while (e.any()) {
        const u32 d = e.next(), h = gto_on(gto_u16, tab, d * 2), strength = h >> 6;
        u32 j[4];
        gto_two low[4], upto[4];
        GTO_EACH for (int i = 0; i < 4; i++) j[i] = gto_on(gto_u8, below[i], d);
        const gto_two y = gto_on(gto_two, own, (h & 63u) * 8), all = gto_on(gto_two, alls, d * 8);
        const gto_spot column = sums + d * (MODE == ONE ? 4 : 8);
        GTO_EACH for (int i = 0; i < 4; i++) {
            if (MODE == ONE) low[i].q = gto_on(float, column, j[i] * (SUMS_ROW / 2));
            else {
                low[i] = gto_on(gto_two, column, (j[i] >> 1) * SUMS_ROW);
                upto[i] = gto_on(gto_two, column, ((j[i] + 1) >> 1) * SUMS_ROW);
            }
        }
        every += y.r * all.q + y.q * (all.r - 2.f * y.r);
        if (MODE == ONE) {
            const float x = y.q * (all.r - 2.f * y.r);
            GTO_EACH for (int i = 0; i < 4; i++) {
                const float f = strength < s[i] ? less : strength <= s[i] ? tied : 0.f;
                v[i] += y.r * low[i].q;
                v[i] += f * x;
            }
        } else {
            const float x = -2.f * y.q * y.r;
            GTO_EACH for (int i = 0; i < 4; i++) {
                const bool lt = strength < s[i], le = strength <= s[i];
                const float r = le ? y.r : 0.f, q = le ? y.q : 0.f;
                const float c0 = lt ? c[0] : 0.f, c1 = lt ? c[1] : 0.f, c3 = lt ? c[3] : 0.f;
                v[i] += r * ((c0 + c[1]) * low[i].q + (c3 + c[4]) * upto[i].q)
                    + q * ((c0 + c[3]) * low[i].r + (c1 + c[4]) * upto[i].r) + (lt ? less : le ? tied : 0.f) * x;
                if (MODE == ALL) {
                    const float c2 = lt ? c[2] : 0.f, c6 = lt ? c[6] : 0.f;
                    v[i] += y.r * (c[2] * low[i].q + c[5] * upto[i].q) + y.q * (c[6] * low[i].r + c[7] * upto[i].r)
                        + r * (c6 + c[7]) * all.q + q * (c2 + c[5]) * all.r;
                }
            }
        }
    }
    every *= c[8];
    gto_four f;
    f.q = v[0] + every; f.r = v[1] + every; f.u = v[2] + every; f.v = v[3] + every;
    gto_at(gto_four, to) = f;
}

// Four hands of p with a card in common. Each is strength | its line << 8 | the other
// card's << 19 | dealt << 31 and card a | card b << 6 | how many strengths a has below,
// << 12, and b, << 17 | place in a's row << 22. No hand: all ones and card 47.
struct gto_four_hands {
    gto_words hand[4];
    u32 first; // the first one's number
    __device__ __forceinline__ void load(const gto_boards& b, u32 slot, int x) {
        GTO_EACH for (int y = 0; y < 4; y++) hand[y] = b.fours[((u64)slot * b.nf + x) * 4 + y];
        first = b.firsts[x] & 0xffffu;
    }
};

template <int MODE>
__device__ __forceinline__ void gto_show_four(const char* sh, const gto_show_room& at, const gto_four_hands& mine, float* out) {
    const gto_nine k(sh, at.coef);
    const float* c = k.c;
    // (what the coefficients come to for one hand of strength Q in both, and L in both)
    const float tied = c[8] + (MODE != TWO ? c[5] : 0.f) + (MODE != ONE ? c[4] : 0.f) + (MODE == ALL ? c[7] : 0.f);
    const float less = tied + (MODE != TWO ? c[2] : 0.f) + (MODE != ONE ? c[0] + c[1] + c[3] : 0.f) + (MODE == ALL ? c[6] : 0.f);
    const gto_two all = gto_at(const gto_two, at.total);
    const float dk = c[8] * (gto_at(const float, at.total + 8) - gto_at(const float, at.dk) - gto_at(const float, at.dk + 4));
    const u32 a = mine.hand[0].y & 63u;
    const gto_held na = gto_at(const gto_held, at.held + a * 16);
    const gto_spot own = gto_spot_at(gto_at(const gto_u16, at.first + a * 2) * 8u), taba = gto_spot_at(at.tab + a * TAB_ROW);
    gto_spot row[4], tabb[4];
    u32 s[4], b[4];
    float g[4];
    u64 withq = 0, withr = 0;
    GTO_EACH for (int i = 0; i < 4; i++) {
        s[i] = mine.hand[i].x & 255u; b[i] = mine.hand[i].y >> 6 & 63u;
        const gto_held nb = gto_at(const gto_held, at.held + b[i] * 16);
        withq |= nb.q; withr |= nb.r;
        row[i] = gto_spot_at(gto_at(const gto_u16, at.first + b[i] * 2) * 8u); tabb[i] = gto_spot_at(at.tab + b[i] * TAB_ROW);
        g[i] = 0.f;
    }
    GTO_EACH for (int side = 0; side < 2; side++) { // q's hand with a and r's with b, then the other way round
        gto_cards e(side ? na.r & withq : na.q & withr);
        GTO_LOOP while (e.any()) {
            const u32 d = e.next(), ha = gto_on(gto_u16, taba, d * 2), va = ha >> 6;
            u32 hb[4];
            float y[4];
            GTO_EACH for (int i = 0; i < 4; i++) hb[i] = gto_on(gto_u16, tabb[i], d * 2);
            const float x = gto_on(float, own, side * 4 + (ha & 63u) * 8);
            GTO_EACH for (int i = 0; i < 4; i++) y[i] = gto_on(float, row[i], 4 - side * 4 + (hb[i] & 63u) * 8);
            GTO_EACH for (int i = 0; i < 4; i++) {
                const u32 vb = hb[i] >> 6, vq = side ? vb : va, vr = side ? va : vb;
                float f;
                if (MODE == ONE) f = vq < s[i] ? less : vq <= s[i] ? tied : c[8];
                else {
                    const bool ql = vq < s[i], qe = vq <= s[i], rl = vr < s[i], re = vr <= s[i];
                    const float both = c[4] + (ql ? c[1] : 0.f) + (rl ? c[3] : 0.f) + ((ql & rl) ? c[0] : 0.f);
                    f = c[8] + ((qe & re) ? both : 0.f);
                    if (MODE == ALL) f += (qe ? c[5] : 0.f) + (ql ? c[2] : 0.f) + (re ? c[7] : 0.f) + (rl ? c[6] : 0.f);
                }
                g[i] += f * x * y[i];
            }
        }
    }
    const gto_two xa = gto_at(const gto_two, at.all + a * 8);
    GTO_EACH for (int i = 0; i < 4; i++) {
        const u32 h = mine.hand[i].x, w = mine.hand[i].y, wide = MODE == ONE ? 4u : 8u;
        if (h == SENT) continue;
        if (h >> 31) { out[i] = 0.f; continue; }
        const u32 pa = at.sums + (w >> 12 & 31u) * SUMS_ROW + a * wide, pb = at.sums + (w >> 17 & 31u) * SUMS_ROW + b[i] * wide;
        const gto_four L = gto_at(const gto_four, at.upto + s[i] * 16), Q = gto_at(const gto_four, at.upto + s[i] * 16 + 16);
        const gto_two x = gto_on(gto_two, own, (w >> 22 & 63u) * 8);
        const gto_two A = gto_sub(xa, x), B = gto_sub(gto_at(const gto_two, at.all + b[i] * 8), x);
        const gto_two T = gto_sub(gto_sub(gto_sub(all, A), B), x);
        float v;
        if (MODE == ONE) { // (q's sums are there times c2 and c5)
            const float xx = c[5] * x.q;
            const float Aq = gto_at(const float, pa + SUMS_ROW / 2) - xx + c[8] * A.q, Bq = gto_at(const float, pb + SUMS_ROW / 2) - xx + c[8] * B.q;
            const float Tq = c[2] * L.q + c[5] * Q.q + c[8] * all.q - Aq - Bq - tied * x.q;
            v = Tq * T.r + Aq * A.r + Bq * B.r;
        } else {
            const gto_two aL = gto_at(const gto_two, pa), aQ = gto_sub(gto_at(const gto_two, pa + SUMS_ROW), x);
            const gto_two bL = gto_at(const gto_two, pb), bQ = gto_sub(gto_at(const gto_two, pb + SUMS_ROW), x);
            const gto_two tL = gto_sub(gto_sub(gto_pair(L.q, L.r), aL), bL), tQ = gto_sub(gto_sub(gto_sub(gto_pair(Q.q, Q.r), aQ), bQ), x);
            v = c[0] * (tL.q * tL.r + aL.q * aL.r + bL.q * bL.r) + c[1] * (tL.q * tQ.r + aL.q * aQ.r + bL.q * bQ.r)
                + c[3] * (tQ.q * tL.r + aQ.q * aL.r + bQ.q * bL.r) + c[4] * (tQ.q * tQ.r + aQ.q * aQ.r + bQ.q * bQ.r)
                + c[8] * (T.q * T.r + A.q * A.r + B.q * B.r);
            if (MODE == ALL)
                v += c[2] * (tL.q * T.r + aL.q * A.r + bL.q * B.r) + c[5] * (tQ.q * T.r + aQ.q * A.r + bQ.q * B.r)
                    + c[6] * (T.q * tL.r + A.q * aL.r + B.q * bL.r) + c[7] * (T.q * tQ.r + A.q * aQ.r + B.q * bQ.r);
        }
        v += (L.u + Q.v + dk) + tied * x.q * x.r
            + (gto_at(const float, at.v + (h >> 8 & 2047u) * 4) + gto_at(const float, at.v + (h >> 19 & 2047u) * 4)) - g[i];
        out[i] = v;
    }
}

template <int N>
__device__ __forceinline__ void gto_show(
    char* sh, const u32* list, int start, int count, int per, int p,
    const end_t* all_ends, const float* coef,
    const reach_t* reach_q, const reach_t* reach_r, const gto_boards& b,
    float* cfv, int nh_q, int nh_r, int nh_max)
{
    const int t = threadIdx.x, step = blockDim.x, i = start + blockIdx.x * per, n = min(per, start + count - i);
    if (n <= 0) return;
    gto_show_room at; // (the reaches come first: `size` places of 8 bytes)
    at.sums = b.size * 8; at.all = at.sums + b.nc * SUMS_ROW; at.held = at.all + 48 * 8; at.upto = at.held + 48 * 16;
    at.live = at.upto + (b.strengths + 1) * 16; at.dk = at.live + 8; at.v = at.live + 16; at.total = at.v + b.nl * 16;
    at.sup = at.total + 16; at.first = at.sup + 40; at.tab = at.first + 96; at.below = at.tab + 48 * TAB_ROW; at.coef = at.below + b.strengths * BELOW_ROW;
    at.ends = at.coef + 36;
    gto_ends(sh, at.ends, list + i, n, all_ends, p, t);
    gto_end E = gto_at(gto_end, at.ends);
    gto_table<N> table;
    gto_words line; // this thread's first line and first four hands of p, kept while the board stays
    gto_four_hands four;
    line.x = SENT; line.y = 0u;
    bool asked = false;
    float cf = 0.f, later = 0.f;
    const int l0 = t - 32;
    if (t == 0) { gto_four z; z.q = z.r = z.u = z.v = 0.f; gto_at(gto_four, at.upto) = z; }
    GTO_LOOP for (int k = 1;; k++) {
        const bool turn = E.kind == 1u, more = k < n;
        if (E.slot != table.slot || turn != table.turned) {
            if (E.slot != table.slot) {
                if (l0 >= 0 && l0 < b.nl) line = b.lines[(u64)E.slot * b.nl + l0];
                if (t < b.nf) four.load(b, E.slot, t);
            }
            table.load(sh, at, b, E.slot, turn, nh_q, nh_r, t, step);
            asked = false;
        }
        const int kth = turn ? t % 3 * 3 + t / 3 : t;
        if (!asked) {
            table.ask(table.his.now, E, reach_q, reach_r, nh_q, nh_r, t);
            if (t < 9) cf = coef[((u64)E.cls * 3 + p) * 9 + kth];
        }
        gto_end then = E;
        if (more) then = gto_at(gto_end, at.ends + k * sizeof(gto_end));
        if (t < 9) gto_at(float, at.coef + t * 4) = cf;
        __syncthreads();
        table.his.write(sh, at.held);
        __syncthreads();
        if (t < 64) {
            gto_two all = gto_pair(0.f, 0.f);
            if (t < 48) {
                all = E.kind < 2u ? gto_sums<ONE>(sh, at, table.first, table.count, table.last, t) : gto_sums<TWO>(sh, at, table.first, table.count, table.last, t);
                gto_at(gto_two, at.all + t * 8) = all;
            }
            float k_ = all.q * all.r;
            const u32 live = __ballot_sync(0xffffffffu, k_ != 0.f);
            gto_sup_part(sh, at.held, at.sup, 47, 0ull, t);
            GTO_EACH for (int o = 16; o; o >>= 1) k_ += __shfl_xor_sync(0xffffffffu, k_, o);
            if ((t & 31) == 0) {
                gto_at(u32, at.live + (t >> 5) * 4) = live;
                gto_at(float, at.dk + (t >> 5) * 4) = k_;
            }
        }
        // (the next end's reaches are on their way while this one is worked out)
        asked = more && then.slot == table.slot && (then.kind == 1u) == turn;
        if (asked) {
            table.ask(table.his.next, then, reach_q, reach_r, nh_q, nh_r, t);
            if (t < 9) later = coef[((u64)then.cls * 3 + p) * 9 + kth];
        }
        __syncthreads();
        if (t < 32) {
            const gto_words* pairs = b.pairs + (u64)E.slot * b.nu;
            if (E.kind < 2u) gto_scan<ONE>(sh, at, pairs, b.nu, t);
            else if (E.kind == 2u) gto_scan<TWO>(sh, at, pairs, b.nu, t);
            else gto_scan<ALL>(sh, at, pairs, b.nu, t);
        }
        GTO_LOOP for (int x = l0 < 0 ? l0 + step : l0; x < b.nl; x += step) {
            const gto_words w = x == l0 ? line : b.lines[(u64)E.slot * b.nl + x];
            if (w.x == SENT) break;
            if (E.kind < 2u) gto_line<ONE>(sh, at, w, at.v + x * 16);
            else if (E.kind == 2u) gto_line<TWO>(sh, at, w, at.v + x * 16);
            else gto_line<ALL>(sh, at, w, at.v + x * 16);
        }
        if (t == step - 1) gto_make_wit(sh, at.held, at.sup, 47, 0ull);
        __syncthreads();
        const bool all_ok = gto_at(const u64, at.sup) == 0ull;
        GTO_LOOP for (int x = t; x < b.nf; x += step) {
            gto_four_hands h = four;
            if (x != t) h.load(b, E.slot, x);
            float* out = cfv + (u64)E.out * nh_max + h.first;
            if (E.kind < 2u) gto_show_four<ONE>(sh, at, h, out);
            else if (E.kind == 2u) gto_show_four<TWO>(sh, at, h, out);
            else gto_show_four<ALL>(sh, at, h, out);
            if (!all_ok) {
                const gto_held wit = gto_at(const gto_held, at.sup);
                const u32 a = h.hand[0].y & 63u;
                GTO_LOOP for (int y = 0; y < 4; y++) {
                    const u32 hx = y == 0 ? h.hand[0].x : y == 1 ? h.hand[1].x : y == 2 ? h.hand[2].x : h.hand[3].x;
                    if (hx == SENT || (hx >> 31)) continue;
                    const u32 hy = y == 0 ? h.hand[0].y : y == 1 ? h.hand[1].y : y == 2 ? h.hand[2].y : h.hand[3].y;
                    const u32 bi = hy >> 6 & 63u;
                    const u64 ab = (1ull << a) | (1ull << bi);
                    if ((wit.q & ab) && (wit.r & ab) && !gto_compatible(sh, at.held, at.sup, 47, a, bi, 0ull)) out[y] = 0.f;
                }
            }
        }
        if (!more) break;
        E = then;
        cf = later;
        if (asked) table.his.go_on();
        __syncthreads();
    }
}

#define SHOW_TAKES \
    const u32* __restrict__ list, int start, int count, int per, int p, \
    const end_t* __restrict__ all_ends, const float* __restrict__ coef, \
    const reach_t* __restrict__ reach_q, const reach_t* __restrict__ reach_r, \
    const gto_row* __restrict__ rows, const u32* __restrict__ tab, const u32* __restrict__ below, \
    const gto_words* __restrict__ pairs, const gto_u16* __restrict__ cellq, const gto_u16* __restrict__ cellr, \
    const gto_words* __restrict__ lines, const gto_words* __restrict__ fours, const u32* __restrict__ firsts, \
    int size, int strengths, int nu, int nl, int nf, int nc, \
    float* cfv, int nh_q, int nh_r, int nh_max
#define SHOW_GIVES list, start, count, per, p, all_ends, coef, reach_q, reach_r, \
    gto_boards{rows, tab, below, pairs, cellq, cellr, lines, fours, firsts, size, strengths, nu, nl, nf, nc}, \
    cfv, nh_q, nh_r, nh_max

extern "C" __global__ void GTO_BLOCKS(128, 4) mw_quick_show(SHOW_TAKES) {
    extern __shared__ gto_four sh[];
    gto_show<4>((char*)sh, SHOW_GIVES);
}
extern "C" __global__ void GTO_BLOCKS(320, 1) mw_quick_show_wide(SHOW_TAKES) {
    extern __shared__ gto_four sh[];
    gto_show<8>((char*)sh, SHOW_GIVES);
}

// ---- the order of the opponents, under ICM (multiway/icm.rs)
//
// What comes on top of a showdown: w for every pair of hands with q's the stronger, t
// for every pair of equals. Counted are pairs that both beat p, that p both beats, or
// all when p has folded, with numbers w and t of their own. Of the two hands call the
// one closer to p's strength the near one (n), the other far (f): when both beat p the
// near one is r's, when p beats both it is q's, so then the two change places. For all
// pairs it is r's, as if p held less than anything.
//
// Say F(v) is what f's hands beyond strength v come to, times w, and those as strong,
// times t, and N(v) the same for n's hands before v. Every sum is once more all pairs,
// less those with card a or b of p's hand, and those with both are put back:
//
//   value = all - U(a) - U(b) + G,   U(a) = sum over c of f_ac N(ac) + n_ac F(ac)
//   G = sum over c of f_ac N_b(v_ac) + n_ac F_b(v_ac) - (pairs of ac with bc)
//
// where N(ac) are the hands without a and c, and N_b those with card b. The hands n may
// not hold, up to p's strength, are taken off for a whole strength (gto_order_line).
enum { ABOVE = 1, BELOW = 2, EVERY = 3 };

struct gto_order_room : gto_show_room { u32 lam, parts; };

// What all hands up to each strength come to.
__device__ __forceinline__ void gto_order_upto(char* sh, const gto_order_room& at, const gto_words* pairs, int nu, int l) {
    const int m = (nu + 31) >> 5, stop = min((l + 1) * m, nu);
    gto_two sum = gto_pair(0.f, 0.f);
    int from = -1, to = -1;
    GTO_LOOP for (int x = l * m; x < stop; x++) {
        const gto_words e = pairs[x];
        if ((e.x >> 12 & 63u) == 47u) break;
        sum = gto_add(sum, gto_at(gto_two, (e.x & 0xfffu) * 8));
        if (e.x >> 31) {
            to = (int)(e.y >> 12);
            from = from < 0 ? to : from;
            gto_at(gto_two, at.upto + (to + 1) * 16) = sum;
        }
    }
    GTO_EACH for (int o = 1; o < 32; o <<= 1) {
        const gto_two x = gto_pair(__shfl_up_sync(0xffffffffu, sum.q, o), __shfl_up_sync(0xffffffffu, sum.r, o));
        if (l >= o) sum = gto_add(sum, x);
    }
    if (l == 31) gto_at(gto_two, at.total) = sum;
    sum = gto_pair(__shfl_up_sync(0xffffffffu, sum.q, 1), __shfl_up_sync(0xffffffffu, sum.r, 1));
    if (l == 0 || from < 0) return;
    GTO_LOOP for (int x = from + 1; x <= to + 1; x++) gto_at(gto_two, at.upto + x * 16) = gto_add(gto_at(gto_two, at.upto + x * 16), sum);
}

// f N + n F for every hand of a and b together, kept in both their rows; and, summed
// from the weakest hand on, n F: the pairs whose near hand is no stronger.
template <int MODE>
__device__ __forceinline__ void gto_order_pairs(char* sh, const gto_order_room& at, const gto_words* pairs, int nu, float w, float tied, int t, int step) {
    const int l = t & 31, m = (nu + step - 1) / step, stop = min((t + 1) * m, nu);
    const gto_two all = gto_at(gto_two, at.total);
    float sum = 0.f;
    int from = -1, to = -1;
    GTO_LOOP for (int x = t * m; x < stop; x++) {
        const gto_words e = pairs[x];
        const u32 a = e.x >> 12 & 63u, b = e.x >> 18 & 63u, v = e.y >> 12, place = e.x & 0xfffu;
        if (a == 47u) break;
        const u32 pa = at.sums + (e.y & 63u) * SUMS_ROW + a * 8, pb = at.sums + (e.y >> 6 & 63u) * SUMS_ROW + b * 8;
        const gto_two h = gto_at(gto_two, place * 8);
        // (hands with neither card: weaker, up to this strength, and all)
        const gto_two less = gto_sub(gto_sub(gto_at(gto_two, at.upto + v * 16), gto_at(gto_two, pa)), gto_at(gto_two, pb));
        const gto_two upto = gto_sub(gto_sub(gto_at(gto_two, at.upto + v * 16 + 16), gto_at(gto_two, pa + SUMS_ROW)), gto_at(gto_two, pb + SUMS_ROW));
        const gto_two any = gto_sub(gto_sub(all, gto_at(gto_two, at.all + a * 8)), gto_at(gto_two, at.all + b * 8));
        const gto_two same = gto_add(gto_sub(upto, less), h);
        const float n = w * (MODE == BELOW ? any.r - upto.r : less.r) + tied * same.r;
        const float f = w * (MODE == BELOW ? less.q : any.q - upto.q) + tied * same.q;
        const float near = h.r * f, lam = h.q * n + near;
        const u32 other = gto_at(gto_u16, at.first + b * 2) + (gto_at(gto_u16, at.tab + b * TAB_ROW + a * 2) & 63u);
        gto_at(float, at.lam + place * 4) = lam;
        gto_at(float, at.lam + other * 4) = lam;
        sum += near;
        if (e.x >> 31) {
            to = (int)v;
            from = from < 0 ? to : from;
            gto_at(float, at.upto + (v + 1) * 16 + 8) = sum;
        }
    }
    GTO_EACH for (int o = 1; o < 32; o <<= 1) {
        const float x = __shfl_up_sync(0xffffffffu, sum, o);
        if (l >= o) sum += x;
    }
    if (l == 31) gto_at(float, at.parts + (t >> 5) * 4) = sum;
    sum = __shfl_up_sync(0xffffffffu, sum, 1);
    __syncthreads();
    float before = 0.f; // what the warps before this one have
    GTO_LOOP for (int x = 0; x < t >> 5; x++) before += gto_at(float, at.parts + x * 4);
    if (t == step - 1) gto_at(float, at.total + 8) = before + gto_at(float, at.parts + (t >> 5) * 4);
    if (l) before += sum;
    if (from < 0) return;
    GTO_LOOP for (int x = from + 1; x <= to + 1; x++) gto_at(float, at.upto + x * 16 + 8) += before;
}

// U for a card and four of the strengths p's hands have with it. The near hands before
// p's strength, and at it, do not count: they are taken off here.
template <int MODE>
__device__ __forceinline__ void gto_order_line(char* sh, const gto_order_room& at, const gto_words k, u32 to, float w) {
    const bool under = MODE == BELOW;
    const u32 a = k.x & 63u, own = gto_at(gto_u16, at.first + a * 2);
    const gto_spot tab = gto_spot_at(at.tab + a * TAB_ROW);
    const gto_held his = gto_at(gto_held, at.held + a * 16);
    gto_cards e(his.q | his.r);
    u32 s[4];
    s[0] = k.x >> 8 & 511u; s[1] = k.x >> 17 & 511u; s[2] = k.y & 511u; s[3] = k.y >> 9 & 511u;
    float v[4];
    v[0] = v[1] = v[2] = v[3] = 0.f;
    GTO_LOOP while (e.any()) {
        const u32 d = e.next(), h = gto_on(gto_u16, tab, d * 2), strength = h >> 6, place = own + (h & 63u);
        u32 j[4];
        float n[4];
        GTO_EACH for (int i = 0; i < 4; i++) j[i] = gto_at(gto_u8, at.below + s[i] * BELOW_ROW + d);
        const float f = gto_at(float, place * 8), lam = gto_at(float, at.lam + place * 4);
        const float any = under ? gto_at(float, at.all + d * 8 + 4) : 0.f;
        GTO_EACH for (int i = 0; i < 4; i++) n[i] = gto_at(float, at.sums + (under ? j[i] >> 1 : (j[i] + 1) >> 1) * SUMS_ROW + d * 8 + 4);
        GTO_EACH for (int i = 0; i < 4; i++) {
            const float u = lam + w * f * (under ? any - n[i] : n[i]);
            v[i] += (under ? strength < s[i] : strength > s[i]) ? u : 0.f;
        }
    }
    const gto_two mine = gto_at(gto_two, at.all + a * 8);
    const float all = gto_at(float, at.total + 4);
    GTO_EACH for (int i = 0; i < 4; i++) {
        const u32 j = gto_at(gto_u8, at.below + s[i] * BELOW_ROW + a);
        const gto_two x = gto_at(gto_two, at.sums + (under ? j >> 1 : (j + 1) >> 1) * SUMS_ROW + a * 8);
        const float n = gto_at(float, at.upto + (under ? s[i] : s[i] + 1) * 16 + 4);
        v[i] -= w * (under ? (all - n) - (mine.r - x.r) : n - x.r) * (under ? x.q : mine.q - x.q);
    }
    gto_four f;
    f.q = v[0]; f.r = v[1]; f.u = v[2]; f.v = v[3];
    gto_at(gto_four, to) = f;
}

template <int MODE>
__device__ __forceinline__ void gto_order_four(const char* sh, const gto_order_room& at, const gto_four_hands& mine, float* out, float w, float tied, bool all_ok, float vals[4]) {
    const bool under = MODE == BELOW;
    const u32 a = mine.hand[0].y & 63u;
    const gto_held na = gto_at(const gto_held, at.held + a * 16);
    const gto_spot own = gto_spot_at(gto_at(const gto_u16, at.first + a * 2) * 8u), taba = gto_spot_at(at.tab + a * TAB_ROW);
    gto_spot row[4], tabb[4], sums[4];
    u32 s[4], b[4];
    gto_two all[4];
    float g[4];
    GTO_EACH for (int i = 0; i < 4; i++) {
        s[i] = mine.hand[i].x & 255u; b[i] = mine.hand[i].y >> 6 & 63u;
        row[i] = gto_spot_at(gto_at(const gto_u16, at.first + b[i] * 2) * 8u);
        tabb[i] = gto_spot_at(at.tab + b[i] * TAB_ROW); sums[i] = gto_spot_at(at.sums + b[i] * 8);
        all[i] = gto_at(const gto_two, at.all + b[i] * 8);
        g[i] = 0.f;
    }
    gto_cards e(na.q | na.r);
    GTO_LOOP while (e.any()) {
        const u32 d = e.next(), ha = gto_on(gto_u16, taba, d * 2), va = ha >> 6;
        const gto_spot below = gto_spot_at(at.below + va * BELOW_ROW);
        const gto_two x = gto_on(gto_two, own, (ha & 63u) * 8);
        u32 j[4], hb[4];
        gto_two less[4], upto[4], y[4];
        GTO_EACH for (int i = 0; i < 4; i++) { j[i] = gto_on(gto_u8, below, b[i]); hb[i] = gto_on(gto_u16, tabb[i], d * 2); }
        GTO_EACH for (int i = 0; i < 4; i++) {
            less[i] = gto_on(gto_two, sums[i], (j[i] >> 1) * SUMS_ROW);
            upto[i] = gto_on(gto_two, sums[i], ((j[i] + 1) >> 1) * SUMS_ROW);
            y[i] = gto_on(gto_two, row[i], (hb[i] & 63u) * 8);
        }
        GTO_EACH for (int i = 0; i < 4; i++) {
            const u32 vb = hb[i] >> 6;
            const bool counts = MODE == EVERY || (under ? va < s[i] : va > s[i]), both = MODE == EVERY || (under ? vb < s[i] : vb > s[i]);
            const gto_two same = gto_sub(upto[i], less[i]);
            const float n = under ? all[i].r - upto[i].r : less[i].r, f = under ? less[i].q : all[i].q - upto[i].q;
            // (the hand of b and this card, if it is before the one of a, and if it is beyond)
            const float after = vb > va ? w : vb == va ? tied : 0.f, ahead = vb < va ? w : vb == va ? tied : 0.f;
            const float cn = both ? (under ? after : ahead) : 0.f, cf = both ? (under ? ahead : after) : 0.f;
            const float z = x.q * (w * n + tied * same.r - cn * y[i].r) + x.r * (w * f + tied * same.q - cf * y[i].q);
            g[i] += counts ? z : 0.f;
        }
    }
    const float total = gto_at(const float, at.total + 8);
    const gto_two sa = gto_at(const gto_two, at.all + a * 8);
    GTO_EACH for (int i = 0; i < 4; i++) {
        const u32 h = mine.hand[i].x, k = mine.hand[i].y;
        vals[i] = 0.f;
        if (h >> 31) continue;
        const u32 pa = at.sums + (k >> 12 & 31u) * SUMS_ROW + a * 8, pb = at.sums + (k >> 17 & 31u) * SUMS_ROW + b[i] * 8;
        const gto_two la = gto_at(const gto_two, pa), ua = gto_at(const gto_two, pa + SUMS_ROW);
        const gto_two lb = gto_at(const gto_two, pb), ub = gto_at(const gto_two, pb + SUMS_ROW);
        float v;
        if (MODE == EVERY) { // (p's own hand counts among f's and n's in U and G, so it is put right here)
            const u32 place = gto_at(const gto_u16, at.first + a * 2) + (k >> 22 & 63u);
            const gto_two x = gto_at(const gto_two, place * 8);
            v = total - gto_at(const float, at.v + a * 4) - gto_at(const float, at.v + b[i] * 4) + gto_at(const float, at.lam + place * 4) + g[i]
                - x.q * (w * (la.r + lb.r) + tied * (ua.r - la.r + ub.r - lb.r - x.r))
                - x.r * (w * (sa.q - ua.q + all[i].q - ub.q) + tied * (ua.q - la.q + ub.q - lb.q - x.q));
        } else {
            const float pairs = under ? gto_at(const float, at.upto + s[i] * 16 + 8) : total - gto_at(const float, at.upto + s[i] * 16 + 24);
            v = pairs - gto_at(const float, at.v + (h >> 8 & 2047u) * 4) - gto_at(const float, at.v + (h >> 19 & 2047u) * 4) + g[i]
                - w * (under ? (all[i].r - lb.r) * la.q : ub.r * (sa.q - ua.q));
        }
        if (all_ok) out[i] += v;
        else vals[i] = v;
    }
}

template <int N>
__device__ __forceinline__ void gto_order(
    char* sh, const u32* list, int start, int count, int per, int p,
    const end_t* all_ends, const float* coef,
    const reach_t* reach_q, const reach_t* reach_r, const gto_boards& b,
    float* cfv, int nh_q, int nh_r, int nh_max)
{
    const int t = threadIdx.x, step = blockDim.x, i = start + blockIdx.x * per, n = min(per, start + count - i);
    if (n <= 0) return;
    gto_order_room at;
    at.sums = b.size * 8; at.all = at.sums + b.nc * SUMS_ROW; at.held = at.all + 48 * 8; at.upto = at.held + 48 * 16;
    at.v = at.upto + (b.strengths + 1) * 16; at.total = at.v + max(b.nl, 12) * 16; at.sup = at.total + 16; at.parts = at.sup + 40;
    at.first = at.parts + 48; at.tab = at.first + 96; at.below = at.tab + 48 * TAB_ROW; at.lam = at.below + b.strengths * BELOW_ROW;
    at.ends = at.lam + b.size * 4;
    gto_ends(sh, at.ends, list + i, n, all_ends, p, t);
    gto_end E = gto_at(gto_end, at.ends);
    gto_table<N> table;
    gto_words line;
    gto_four_hands four;
    line.x = SENT; line.y = 0u;
    bool asked = false;
    if (t == 0) { gto_four z; z.q = z.r = z.u = z.v = 0.f; gto_at(gto_four, at.upto) = z; }
    GTO_LOOP for (int k = 1;; k++) {
        const u32 mode = E.kind + 1u;
        const bool turn = E.kind == 1u, more = k < n;
        if (E.slot != table.slot || turn != table.turned) {
            if (E.slot != table.slot) {
                if (t < b.nl) line = b.lines[(u64)E.slot * b.nl + t];
                if (t < b.nf) four.load(b, E.slot, t);
                GTO_FOURS for (int x = t; x < b.size; x += step) gto_at(float, at.lam + x * 4) = 0.f;
            }
            table.load(sh, at, b, E.slot, turn, nh_q, nh_r, t, step);
            asked = false;
        }
        if (!asked) table.ask(table.his.now, E, reach_q, reach_r, nh_q, nh_r, t);
        gto_end then = E;
        if (more) then = gto_at(gto_end, at.ends + k * sizeof(gto_end));
        const float* c = coef + ((u64)E.cls * 3 + p) * 6 + E.kind * 2;
        const float w = c[0], tied = c[1];
        const gto_words* pairs = b.pairs + (u64)E.slot * b.nu;
        __syncthreads();
        table.his.write(sh, at.held);
        __syncthreads();
        if (t < 48) gto_at(gto_two, at.all + t * 8) = gto_sums<TWO>(sh, at, table.first, table.count, table.last, t);
        if (t < 64) gto_sup_part(sh, at.held, at.sup, 47, 0ull, t);
        asked = more && then.slot == table.slot && (then.kind == 1u) == turn;
        if (asked) table.ask(table.his.next, then, reach_q, reach_r, nh_q, nh_r, t);
        if (t >= step - 32) gto_order_upto(sh, at, pairs, b.nu, t & 31);
        __syncthreads();
        if (mode == ABOVE) gto_order_pairs<ABOVE>(sh, at, pairs, b.nu, w, tied, t, step);
        else if (mode == BELOW) gto_order_pairs<BELOW>(sh, at, pairs, b.nu, w, tied, t, step);
        else gto_order_pairs<EVERY>(sh, at, pairs, b.nu, w, tied, t, step);
        if (mode == EVERY) {
            if (t < 48) {
                float v = 0.f;
                GTO_LOOP for (int x = 0; x < (int)table.count; x++) v += gto_at(float, at.lam + table.first / 2 + x * 4);
                gto_at(float, at.v + t * 4) = v;
            }
        } else {
            GTO_LOOP for (int x = t; x < b.nl; x += step) {
                const gto_words l = x == t ? line : b.lines[(u64)E.slot * b.nl + x];
                if (l.x == SENT) break;
                if (mode == ABOVE) gto_order_line<ABOVE>(sh, at, l, at.v + x * 16, w);
                else gto_order_line<BELOW>(sh, at, l, at.v + x * 16, w);
            }
        }
        if (t == step - 1) gto_make_wit(sh, at.held, at.sup, 47, 0ull);
        __syncthreads();
        const bool all_ok = gto_at(const u64, at.sup) == 0ull;
        GTO_LOOP for (int x = t; x < b.nf; x += step) {
            gto_four_hands h = four;
            if (x != t) h.load(b, E.slot, x);
            float* out = cfv + (u64)E.out * nh_max + h.first;
            float vals[4];
            if (mode == ABOVE) gto_order_four<ABOVE>(sh, at, h, out, w, tied, all_ok, vals);
            else if (mode == BELOW) gto_order_four<BELOW>(sh, at, h, out, w, tied, all_ok, vals);
            else gto_order_four<EVERY>(sh, at, h, out, w, tied, all_ok, vals);
            if (!all_ok) {
                const gto_held wit = gto_at(const gto_held, at.sup);
                const u32 a = h.hand[0].y & 63u;
                GTO_LOOP for (int y = 0; y < 4; y++) {
                    const u32 hx = y == 0 ? h.hand[0].x : y == 1 ? h.hand[1].x : y == 2 ? h.hand[2].x : h.hand[3].x;
                    if (hx >> 31) continue;
                    const u32 hy = y == 0 ? h.hand[0].y : y == 1 ? h.hand[1].y : y == 2 ? h.hand[2].y : h.hand[3].y;
                    const u32 bi = hy >> 6 & 63u;
                    const float vy = y == 0 ? vals[0] : y == 1 ? vals[1] : y == 2 ? vals[2] : vals[3];
                    const u64 ab = (1ull << a) | (1ull << bi);
                    if ((wit.q & ab) == 0ull || (wit.r & ab) == 0ull
                        || gto_compatible(sh, at.held, at.sup, 47, a, bi, 0ull)) out[y] += vy;
                }
            }
        }
        if (!more) break;
        E = then;
        if (asked) table.his.go_on();
        __syncthreads();
    }
}

extern "C" __global__ void GTO_BLOCKS(128, 4) mw_quick_order(SHOW_TAKES) {
    extern __shared__ gto_four sh[];
    gto_order<4>((char*)sh, SHOW_GIVES);
}
extern "C" __global__ void GTO_BLOCKS(320, 1) mw_quick_order_wide(SHOW_TAKES) {
    extern __shared__ gto_four sh[];
    gto_order<8>((char*)sh, SHOW_GIVES);
}
