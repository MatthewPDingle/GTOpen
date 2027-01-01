// Count all deals of three two-card hands with one five-card board.
// Build with a C++20 compiler and keep assertions enabled.
#ifdef NDEBUG
#error Please build with assertions enabled.
#endif

#include <algorithm>
#include <array>
#include <bit>
#include <cassert>
#include <chrono>
#include <cstdint>
#include <filesystem>
#include <fstream>
#include <iostream>
#include <numeric>
#include <stdexcept>
#include <string>
#include <utility>
#include <vector>

namespace {
using namespace std;
namespace fs = std::filesystem;
using U = uint32_t;
using I = int64_t;
using Row = array<U, 13>;
using Triple = array<int, 3>;
constexpr int M = 6188;           // Rank multisets of size five, including impossible boards.
constexpr int BOARDS = 1370754;    // C(46, 5)
constexpr int ROWS = 818805;       // C(171, 3)
constexpr char MAGIC[] = "GTO3ORD1";

int choose(int n, int k) {
    int r = 1;
    for (int i = 1; i <= k; ++i) r = r * (n - i + 1) / i;
    return r;
}

// Physical card id = 4 * rank + suit. Rank 0 is a deuce.
// Class 0 is AA. Above the diagonal is suited, below is offsuit.
int hand(int x, int y) {
    int a = 12 - x / 4, b = 12 - y / 4;
    if (a > b) swap(a, b);
    return x % 4 == y % 4 ? a * 13 + b : b * 13 + a;
}

int straight(int bits) {
    for (int i = 12; i >= 4; --i) if (((bits >> (i - 4)) & 31) == 31) return i;
    return (bits & 0x100f) == 0x100f ? 3 : -1;
}

U score(int category, int a = 0, int b = 0, int c = 0, int d = 0, int e = 0) {
    return (category << 20) | (a << 16) | (b << 12) | (c << 8) | (d << 4) | e;
}

U rank_only(const array<int, 7>& cards) {
    int n[13] = {}, mask = 0;
    for (int r : cards) {
        if (++n[r] > 4) return 0;
        mask |= 1 << r;
    }
    int quads = -1, trips = -1, pair1 = -1, pair2 = -1;
    for (int r = 12; r >= 0; --r) {
        if (n[r] == 4) quads = r;
        if (n[r] == 3 && trips == -1) trips = r;
        if (n[r] >= 2) {
            if (pair1 == -1) pair1 = r;
            else if (pair2 == -1) pair2 = r;
        }
    }
    auto exclude = [&](int a, int b = -1) {
        array<int, 5> kickers{};
        int k = 0;
        for (int r = 12; r >= 0 && k < 5; --r)
            if (n[r] && r != a && r != b) kickers[k++] = r;
        return kickers;
    };
    if (quads >= 0) return score(7, quads, exclude(quads)[0]);
    if (trips >= 0 && pair2 >= 0) return score(6, trips, pair1 == trips ? pair2 : pair1);
    if (int s = straight(mask); s >= 0) return score(4, s);
    auto rest = exclude(pair1, pair2);
    if (trips >= 0) return score(3, trips, rest[0], rest[1]);
    if (pair2 >= 0) return score(2, pair1, pair2, rest[0]);
    if (pair1 >= 0) return score(1, pair1, rest[0], rest[1], rest[2]);
    return score(0, rest[0], rest[1], rest[2], rest[3], rest[4]);
}

struct Dry {
    int id, len;
    int r[5], n[5];
};

struct Wet {
    struct Extra { int id, x, y; };
    int mask;
    vector<Extra> extra;
};

vector<Dry> dry;
vector<Wet> wet;
array<pair<int, int>, 91> classes;
int column[27], binom[5][6];
Triple order[13];
U flush_score[8192], ranks[91][M];

// A base-3 key for the three pairwise comparisons.
inline int ranking(U a, U b, U c) {
    return 13 + (int(a > b) - int(a < b)) +
           3 * (int(a > c) - int(a < c)) + 9 * (int(b > c) - int(b < c));
}

void initialize() {
    assert(choose(46, 5) == BOARDS && choose(171, 3) == ROWS);
    for (int i = 0; i < 5; ++i) for (int k = 0; k < 6; ++k)
        binom[i][k] = k > i ? 0 : choose(i, k);
    fill_n(column, 27, -1);
    int ix = 0;
    for (int a = 0; a < 3; ++a) for (int b = 0; b < 3; ++b) for (int c = 0; c < 3; ++c) {
        int flag = (1 << a) | (1 << b) | (1 << c);
        if (flag != 1 && flag != 3 && flag != 7) continue;
        int j = ranking(2 - a, 2 - b, 2 - c);
        assert(column[j] < 0);
        order[ix] = {a, b, c};
        column[j] = ix++;
    }
    assert(ix == 13);
    for (int b = 0; b < 13; ++b) for (int a = 0; a <= b; ++a)
        classes[b * (b + 1) / 2 + a] = {a, b};

    // Every rank multiset has a unique index under colexicographic order.
    int index = 0;
    for (int e = 0; e < 13; ++e) for (int d = 0; d <= e; ++d)
    for (int c = 0; c <= d; ++c) for (int b = 0; b <= c; ++b) for (int a = 0; a <= b; ++a) {
        Dry t{};
        t.id = index++;
        for (int q : {a, b, c, d, e}) {
            if (t.len == 0 || q != t.r[t.len - 1]) t.r[t.len++] = q;
            ++t.n[t.len - 1];
        }
        if (t.len == 1) continue;
        dry.push_back(t);
        for (int i = 0; i < 91; ++i) {
            auto [x, y] = classes[i];
            ranks[i][t.id] = rank_only({a, b, c, d, e, x, y});
        }
    }
    assert(index == M && dry.size() == 6175);
    for (int mask = 0; mask < 8192; ++mask) {
        int k = popcount(unsigned(mask));
        if (k >= 5) {
            int s = straight(mask), j = 0, p[5] = {};
            for (int r = 12; r >= 0 && j < 5; --r) if ((mask >> r) & 1) p[j++] = r;
            flush_score[mask] = s >= 0 ? score(8, s) : score(5, p[0], p[1], p[2], p[3], p[4]);
        }
        if (k < 3 || k > 5) continue;
        Wet t{mask, {}};
        auto append = [&](int a, int b) {
            array<int, 5> r{};
            int i = 0;
            for (int j = 0; j < 13; ++j) if ((mask >> j) & 1) r[i++] = j;
            if (a < 13) r[i++] = a;
            if (b < 13) r[i++] = b;
            assert(i == 5);
            sort(r.begin(), r.end());
            int id = 0;
            for (int j = 0; j < 5; ++j) id += choose(r[j] + j, j + 1);
            t.extra.push_back({id, a, b});
        };
        // 13 and 14 each supply one empty slot.
        if (k == 3) for (int a = 0; a < 13; ++a) for (int b = a; b < 13; ++b) append(a, b);
        if (k == 4) for (int a = 0; a < 13; ++a) append(a, 13);
        if (k == 5) append(13, 14);
        wet.push_back(std::move(t));
    }
    assert(wet.size() == 2288);
    assert(rank_only({0, 1, 2, 3, 7, 9, 12}) == score(4, 3));
    assert(rank_only({0, 3, 3, 3, 8, 8, 8}) == score(6, 8, 3));
    assert(rank_only({9, 9, 9, 9, 12, 11, 11}) == score(7, 9, 12));
    assert(flush_score[0x1f00] == score(8, 12));
}

// Group suit assignments by the cards of one distinguished suit.
struct Mark {
    int mask = 0, bits[3] = {};
    int left[15][15] = {};
    int ways[8] = {};
    I diff[27] = {};
};

struct Family {
    int r[6] = {}, used[13] = {};
    Triple holes;
    I basic[27] = {};
    int suits[8] = {};
    vector<Mark> marks;

    explicit Family(Triple t) : holes(t) {
        for (int h = 0; h < 3; ++h) {
            auto [a, b] = classes[holes[h]];
            r[2 * h] = a;
            r[2 * h + 1] = b;
            ++used[a];
            ++used[b];
        }
        for (int q : used) if (q > 4) return;

        // Enumerate all assignments, enforcing card order within pairs.
        // Bit i of m picks out card i in suit 0. Bit j of h means hand j is suited.
        int variants[64][8] = {};
        for (int code = 0; code < 4096; ++code) {
            int m = 0, h = 0, prev = -1;
            uint64_t taken = 0;
            bool ok = true;
            for (int i = 0; i < 6; ++i) {
                int s = (code >> (2 * i)) & 3;
                int card = 4 * r[i] + s;
                if (((taken >> card) & 1) || ((i & 1) && card <= prev)) {
                    ok = false;
                    break;
                }
                taken |= uint64_t(1) << card;
                if ((i & 1) && (prev & 3) == s) h |= 1 << (i / 2);
                if (!s) m |= 1 << i;
                prev = card;
            }
            if (ok) {
                ++variants[m][h];
                ++suits[h];
            }
        }
        marks.reserve(64);
        for (int m = 0; m < 64; ++m) {
            if (!accumulate(variants[m], variants[m] + 8, 0)) continue;
            Mark& a = marks.emplace_back();
            copy_n(variants[m], 8, a.ways);
            for (int i = 0; i < 6; ++i) if ((m >> i) & 1) {
                a.mask |= 1 << r[i];
                a.bits[i / 2] |= 1 << r[i];
            }
            int cnt[15] = {};
            for (int i = 0; i < 13; ++i) {
                cnt[i] = 3 - used[i] + ((a.mask >> i) & 1);
                assert(cnt[i] >= 0 && cnt[i] <= 3);
            }
            cnt[13] = cnt[14] = 1;
            for (int i = 0; i < 15; ++i) for (int j = i; j < 15; ++j)
                a.left[i][j] = i == j ? cnt[i] * (cnt[i] - 1) / 2 : cnt[i] * cnt[j];
        }
    }

    void evaluate() {
        auto [x, y, z] = holes;
        const U *p = ranks[x], *q = ranks[y], *s = ranks[z];
        int fast[M] = {};
        for (const auto& t : dry) {
            int v = 1;
            for (int j = 0; j < t.len; ++j) v *= binom[4 - used[t.r[j]]][t.n[j]];
            int h = t.id;
            fast[h] = ranking(p[h], q[h], s[h]);
            basic[fast[h]] += v;
        }
        assert(accumulate(basic, basic + 27, I(0)) == BOARDS);
        // The rank-only tally includes every board. Correct boards with 3-5
        // cards of one suit. Only one suit on a five-card board can qualify.
        for (const Wet& t : wet) {
            for (Mark& a : marks) {
                if (a.mask & t.mask) continue;
                U u = flush_score[t.mask | a.bits[0]];
                U v = flush_score[t.mask | a.bits[1]];
                U w = flush_score[t.mask | a.bits[2]];
                if (!(u | v | w)) continue;
                for (const auto& d : t.extra) {
                    int f = a.left[d.x][d.y];
                    if (!f) continue;
                    int i = d.id;
                    int before = fast[i], after = ranking(max(p[i], u), max(q[i], v), max(s[i], w));
                    if (before != after) {
                        a.diff[before] -= f;
                        a.diff[after] += f;
                    }
                }
            }
        }
    }

    template <class Emit>
    void solve(Emit emit) {
        if (marks.empty()) return;
        evaluate();
        for (int s = 0; s < 8; ++s) {
            if (!suits[s]) continue;
            int h[3];
            for (int i = 0; i < 3; ++i)
                h[i] = hand(4 * r[2 * i], 4 * r[2 * i + 1] + !((s >> i) & 1));
            if ((holes[0] == holes[1] && h[0] > h[1]) || (holes[1] == holes[2] && h[1] > h[2]))
                continue;
            Triple perm{0, 1, 2};
            sort(perm.begin(), perm.end(), [&](int a, int b) { return h[a] < h[b]; });
            auto [i, j, k] = perm;
            int id = h[i] + choose(h[j] + 1, 2) + choose(h[k] + 2, 3);
            assert(id >= 0 && id < ROWS);
            Row row{};
            I total = 0;
            for (int c = 0; c < 27; ++c) {
                I count = basic[c] * suits[s];
                // Each suit is equally likely to be the potential flush suit.
                for (const auto& a : marks) count += 4 * a.diff[c] * a.ways[s];
                assert(count >= 0 && count <= I(BOARDS) * suits[s] && count <= UINT32_MAX);
                if (!count) continue;
                int f = column[c];
                assert(f >= 0);
                const auto& g = order[f];
                int target = column[ranking(2 - g[i], 2 - g[j], 2 - g[k])];
                assert(target >= 0 && row[target] == 0);
                row[target] = U(count);
                total += count;
            }
            assert(total == I(BOARDS) * suits[s]);
            emit(id, row);
        }
    }
};

U read_le(const unsigned char* p) {
    return U(p[0]) | (U(p[1]) << 8) | (U(p[2]) << 16) | (U(p[3]) << 24);
}

vector<Row> read_table(const fs::path& path) {
    ifstream in(path, ios::binary | ios::ate);
    if (!in || in.tellg() != 8 + 52 * ROWS) throw runtime_error("Wrong file size or missing file");
    in.seekg(0);
    vector<unsigned char> bytes(8 + 52 * ROWS);
    in.read(reinterpret_cast<char*>(bytes.data()), bytes.size());
    if (!in || !equal(bytes.begin(), bytes.begin() + 8, MAGIC))
        throw runtime_error("Bad header or read failure");
    vector<Row> table(ROWS);
    size_t i = 8;
    for (auto& row : table) for (U& c : row) {
        c = read_le(bytes.data() + i);
        i += 4;
    }
    return table;
}

void write_table(const fs::path& path, const vector<Row>& table) {
    if (path.has_parent_path()) fs::create_directories(path.parent_path());
    if (fs::exists(path)) throw runtime_error("Output already exists");
    ofstream out(path, ios::binary);
    out.write(MAGIC, 8);
    for (const auto& row : table) {
        unsigned char bytes[52];
        int i = 0;
        for (U c : row) for (int part = 0; part < 4; ++part) {
            bytes[i++] = static_cast<unsigned char>(c & 255);
            c >>= 8;
        }
        out.write(reinterpret_cast<const char*>(bytes), 52);
    }
    out.close();
    if (!out) throw runtime_error("Failed to write output");
}

// Independent count of valid deals per row. Given cards a,b,c,d, subtract
// each third hand using any of them and add back the doubly removed pairs.
void validate(const vector<Row>& table) {
    constexpr int N = 169;
    vector<pair<int, int>> group[N];
    int ways[N][52] = {};
    for (int a = 0; a < 52; ++a) for (int b = a + 1; b < 52; ++b) {
        int h = hand(a, b);
        group[h].push_back({a, b});
        ++ways[h][a];
        ++ways[h][b];
    }
    I full = 0, zeros = 0;
    for (int i = 0; i < N; ++i) for (int j = i; j < N; ++j) {
        int ab = 0, taken[52] = {}, both[N] = {};
        for (auto [a, b] : group[i]) for (auto [c, d] : group[j]) {
            if (a == c || a == d || b == c || b == d) continue;
            ++ab;
            int cards[] = {a, b, c, d};
            for (int x : cards) {
                ++taken[x];
                for (int y : cards) if (x < y) ++both[hand(x, y)];
            }
        }
        for (int k = j; k < N; ++k) {
            int m = ab * int(group[k].size()) + both[k];
            for (int x = 0; x < 52; ++x) m -= taken[x] * ways[k][x];
            const Row& row = table[i + choose(j + 1, 2) + choose(k + 2, 3)];
            I count = accumulate(row.begin(), row.end(), I(0));
            if (count != I(m) * BOARDS) throw runtime_error("Wrong row mass");
            zeros += !count;
            full += count * (i == k ? 1 : (i == j || j == k ? 3 : 6));
        }
    }
    if (full != I(1326) * 1225 * 1128 * BOARDS || zeros != 325)
        throw runtime_error("Wrong sum over ordered hands");
    cout << "All " << ROWS << " row masses verified, " << full << " ordered deals.\n";
}

void run(bool build, const fs::path& path) {
    if (build && fs::exists(path)) throw runtime_error("Output already exists");
    initialize();
    vector<Triple> jobs;
    for (int a = 0; a < 91; ++a) for (int b = a; b < 91; ++b) for (int c = b; c < 91; ++c)
        jobs.push_back({a, b, c});
    assert(jobs.size() == 129766 && gcd(size_t(10007), jobs.size()) == 1);
    auto table = build ? vector<Row>(ROWS) : read_table(path);
    vector<bool> seen(ROWS);
    auto start = chrono::steady_clock::now();
    const int goal = build ? int(jobs.size()) : 256;
    int rows = 0;
    auto visit = [&](Triple key) {
        Family(key).solve([&](int id, const Row& row) {
            if (build) {
                assert(!seen[id]);
                table[id] = row;
            } else if (table[id] != row) {
                throw runtime_error("Mismatch at row " + to_string(id));
            }
            if (!seen[id]) ++rows;
            seen[id] = true;
        });
    };
    for (int n = 0; n < goal; ++n) {
        visit(jobs[size_t(n) * 10007 % jobs.size()]);
        if ((n + 1) % 4096 == 0) {
            double dt = chrono::duration<double>(chrono::steady_clock::now() - start).count();
            cerr << (n + 1) << "/" << goal << " families in " << dt << " s\n";
        }
    }
    if (build) {
        if (rows != 818480) throw runtime_error("Missing nonempty rows");
    } else {
        visit({65, 77, 90}); // QQ, KK, AA
        visit({77, 90, 90}); // KK, AA, AA
        visit({88, 88, 88}); // AQ, AQ, AQ
        visit({20, 43, 89}); // 77, T9, AK
        visit({13, 52, 86}); // 65, J9, AT
    }
    cout << (build ? "Generated " : "Recomputed and verified ") << rows << " nonempty rows.\n";
    validate(table);
    if (build) write_table(path, table);
}
} // namespace

int main(int argc, char** argv) {
    if (argc != 3 || (string(argv[1]) != "--build" && string(argv[1]) != "--check")) {
        cerr << "Usage: make_order3 --build FILE | --check FILE\n";
        return 2;
    }
    try {
        run(string(argv[1]) == "--build", argv[2]);
    } catch (const exception& e) {
        cerr << e.what() << '\n';
        return 1;
    }
}
