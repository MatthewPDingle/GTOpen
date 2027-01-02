// The part both stand-ins share (hip.cpp, cuda.cpp): "compiling" a kernel file
// for the CPU, starting its kernels, memory and a log of the calls.
#pragma once
#include <dlfcn.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

#include <fstream>
#include <map>
#include <mutex>
#include <regex>
#include <sstream>
#include <string>
#include <vector>

#define API extern "C" __attribute__((visibility("default")))

namespace standin {

inline std::recursive_mutex lock;
#define GUARD std::lock_guard<std::recursive_mutex> guard(standin::lock)

inline std::string env(const char* name, const char* otherwise = "")
{
    const char* v = getenv(name);
    return v ? v : otherwise;
}

// ---- memory: ordinary memory, counted, with a name in the log
struct Range { size_t bytes; int id; };
inline std::map<uint64_t, Range> memory;
inline size_t used = 0;
inline int made = 0;
inline size_t capacity() { return (size_t)atoll(env("STANDIN_MB", "16000").c_str()) * 1000000; }
/// Shared memory a block can have, and what a kernel is said to take of it for
/// its fixed arrays (more than any has that gets some at launch too).
inline size_t shared_memory(const char* kb) { return (size_t)atoll(env("STANDIN_SHARED", kb).c_str()) * 1024; }
enum { FIXED_SHARED = 2048 };

inline void* take(size_t bytes)
{
    void* p = nullptr;
    if (bytes == 0 || posix_memalign(&p, 256, bytes)) return nullptr;
    // new memory is not zero on a card
    memset(p, 0x7f, bytes < (1u << 20) ? bytes : (1u << 20));
    memory[(uint64_t)p] = {bytes, ++made};
    used += bytes;
    return p;
}
inline bool give(uint64_t p)
{
    auto it = memory.find(p);
    if (it == memory.end()) return false;
    used -= it->second.bytes;
    memory.erase(it);
    free((void*)p);
    return true;
}
/// The buffer an address lies in; aborts when `bytes` from it are not all in one.
inline std::string where(uint64_t p, size_t bytes = 0)
{
    auto it = memory.upper_bound(p);
    if (it != memory.begin()) {
        --it;
        size_t offset = p - it->first;
        if (offset <= it->second.bytes) {
            if (offset + bytes > it->second.bytes) {
                fprintf(stderr, "stand-in: %zu bytes from %zu of a buffer of %zu\n", bytes, offset,
                        it->second.bytes);
                abort();
            }
            return "m" + std::to_string(it->second.id) + "+" + std::to_string(offset);
        }
    }
    if (bytes) {
        fprintf(stderr, "stand-in: a copy outside every buffer\n");
        abort();
    }
    return "";
}

inline void log(const std::string& line)
{
    static FILE* f = [] {
        std::string path = env("STANDIN_LOG");
        return path.empty() ? nullptr : fopen(path.c_str(), "w");
    }();
    if (f) {
        fprintf(f, "%s\n", line.c_str());
        fflush(f);
    }
}

inline std::string digest(const std::string& s)
{
    uint64_t h = 1469598103934665603ull;
    for (unsigned char c : s) h = (h ^ c) * 1099511628211ull;
    char b[40];
    snprintf(b, sizeof b, "%zu:%016llx", s.size(), (unsigned long long)h);
    return b;
}

// ---- programs
struct Kernel {
    std::string name;
    void (*launch)(void**, const unsigned int*, const unsigned int*, size_t);
    std::vector<size_t> sizes;
};

/// Compile `source`; the path of the library, or "" with `said` set.
inline std::string compile(std::string source, std::string& said)
{
    // (`__launch_bounds__` may stand on either side of the `void`)
    source = std::regex_replace(source,
        std::regex("__global__\\s+(__launch_bounds__\\([^)]*\\))\\s+void"), "__global__ void $1");
    std::string base = env("TMPDIR", "/tmp") + "/gtopen-standin-XXXXXX";
    if (!mkdtemp(base.data())) {
        said = "no temporary folder";
        return "";
    }
    // Parts of a program can be switched off (#ifdef): clang says what is left.
    std::ofstream(base + "/text.cpp") << source;
    if (system(("clang++ -E -w " + base + "/text.cpp > " + base + "/left.cpp 2> " + base + "/log").c_str()) == 0) {
        std::ifstream left(base + "/left.cpp");
        std::stringstream text;
        text << left.rdbuf();
        source = text.str();
    }
    std::vector<std::string> kernels;
    std::regex head("extern\\s+\"C\"\\s+__global__\\s+void\\s+(?:__launch_bounds__\\([^)]*\\)\\s+)?(\\w+)");
    for (std::sregex_iterator i(source.begin(), source.end(), head), end; i != end; ++i)
        kernels.push_back((*i)[1]);
    source = std::regex_replace(source,
        std::regex("extern\\s+__shared__\\s+([\\w:]+)\\s+(\\w+)\\s*\\[\\s*\\]\\s*;"),
        "$1* $2 = ($1*)gto_dynamic;");
    {
        std::ofstream f(base + "/k.cpp");
        f << "#include \"" << env("STANDIN_HEADERS") << "/threads.h\"\n" << source << "\n";
        for (auto& k : kernels) f << "GTO_KERNEL(" << k << ")\n";
    }
    std::string wave = env("STANDIN_WAVE", "32");
    std::string command = "clang++ -std=c++17 -O2 -ffp-contract=fast -fblocks -w -dynamiclib "
        "-fvisibility=hidden -DGTO_WAVE=" + wave + " -o " + base +
        "/k.dylib " + base + "/k.cpp > " + base + "/log 2>&1";
    int code = system(command.c_str());
    std::ifstream l(base + "/log");
    std::stringstream text;
    text << l.rdbuf();
    said = text.str();
    return code == 0 ? base + "/k.dylib" : "";
}

inline Kernel* kernel(void* library, const std::string& name)
{
    auto* launch = dlsym(library, (name + "__launch").c_str());
    auto* sizes = (const size_t* (*)())dlsym(library, (name + "__sizes").c_str());
    if (!launch || !sizes) return nullptr;
    auto* k = new Kernel{name, (decltype(Kernel::launch))launch, {}};
    for (const size_t* s = sizes(); *s; s++) k->sizes.push_back(*s);
    return k;
}

/// A launch with its own copy of the arguments, as a line of the log too.
struct Launch {
    Kernel* kernel;
    unsigned int grid[3], block[3];
    size_t shared;
    std::vector<std::vector<uint64_t>> cells;  // one for each argument, however large

    Launch(Kernel* k, const unsigned int* g, const unsigned int* b, size_t s, void** arguments)
        : kernel(k), shared(s)
    {
        memcpy(grid, g, sizeof grid);
        memcpy(block, b, sizeof block);
        for (size_t i = 0; i < k->sizes.size(); i++) {
            cells.emplace_back((k->sizes[i] + 7) / 8);
            memcpy(cells.back().data(), arguments[i], k->sizes[i]);
        }
    }
    void run()
    {
        if (env("STANDIN_DRY") == "1") return;
        std::vector<void*> p;
        for (auto& c : cells) p.push_back(c.data());
        kernel->launch(p.data(), grid, block, shared);
    }
    /// "300", or "300,8" in two dimensions.
    static std::string size(const unsigned int* n)
    {
        return std::to_string(n[0]) + (n[1] > 1 ? "," + std::to_string(n[1]) : "");
    }
    std::string line() const
    {
        std::string s = kernel->name + " " + size(grid) + "x" + size(block) + " shared " +
            std::to_string(shared);
        for (size_t i = 0; i < cells.size(); i++) {
            std::string m = kernel->sizes[i] == 8 ? where(cells[i][0]) : "";
            if (kernel->sizes[i] > 8) m = digest({(const char*)cells[i].data(), kernel->sizes[i]});
            s += " " + (m.empty() ? std::to_string(cells[i][0]) : m);
        }
        return s;
    }
};

}  // namespace standin
