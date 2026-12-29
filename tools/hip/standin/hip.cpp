// A stand-in for AMD's HIP runtime and compiler that runs the kernels on the CPU
// (threads.h). It shows two cards, a processor's small unit first, as a desktop
// Ryzen with a Radeon may. It says nothing about a real card's hardware or
// driver: it checks GTOpen's side of the calls. See README.md.
//
//   STANDIN_FAIL=<call>:<code>[:<n>]   that call (* is every one) fails, always
//                                or once n kernels have run. Code 0: it says
//                                it succeeded and does nothing
//   STANDIN_WAVE=64              waves of 64
//   STANDIN_O1=1                 a compiler that fails without -O1
//   STANDIN_MB=<n>               memory of the card
//   STANDIN_SHARED=<n>           KB of shared memory a block can have (64)
//   STANDIN_LOG=<file>           every call, one a line
#include "engine.h"
#include <sys/mman.h>

#include <memory>
using namespace standin;

static thread_local int current = 0;
static bool started = false;
static int launches = 0;

enum { WORKS = -1 };
static int fail(const char* call)
{
    char name[64];
    int code, after = 0;
    if (sscanf(env("STANDIN_FAIL").c_str(), "%63[^:]:%d:%d", name, &code, &after) < 2) return WORKS;
    bool this_one = !strcmp(name, "*") || !strcmp(name, call);
    return this_one && launches >= after ? code : WORKS;
}
#define CALL(name)                                         \
    GUARD;                                                 \
    if (int code = fail(name); code != WORKS) return code; \
    if (!started && strcmp(name, "hipInit")) return 3;
#define ON_CARD if (current != 1) return 101; /* the wrong card */

API int hipInit(unsigned) { CALL("hipInit") started = true; return 0; }
API int hipRuntimeGetVersion(int* v) { *v = 70253211; return 0; }
API int hipDriverGetVersion(int* v) { *v = 70253211; return 0; }
API const char* hipGetErrorName(int code) { return code == 2 ? "hipErrorOutOfMemory" : "hipErrorStandIn"; }
API const char* hipGetErrorString(int) { return "the stand-in was told to fail"; }
API int hipGetDeviceCount(int* n) { CALL("hipGetDeviceCount") *n = 2; return 0; }
API int hipSetDevice(int d) { CALL("hipSetDevice") current = d; return 0; }
API int hipDeviceGetName(char* name, int len, int d)
{
    snprintf(name, len, "%s", d ? "Stand-in RX 9070 XT" : "Stand-in small unit");
    return 0;
}
API int hipDeviceGetAttribute(int* v, int which, int d)
{
    switch (which) {
    case 16: *v = d == 0; return 0;
    case 56: *v = 1024; return 0;
    case 74: *v = (int)shared_memory("64"); return 0;
    case 87: *v = atoi(env("STANDIN_WAVE", "32").c_str()); return 0;
    case 10015: *v = d ? 64 : 2; return 0;
    }
    return 1;
}
API int hipDeviceTotalMem(size_t* n, int d) { *n = d ? capacity() : 2 * capacity(); return 0; }
API int hipGetDevicePropertiesR0600(void* p, int d)
{
    memset(p, 0, 1472);
    strcpy((char*)p + 1160, d ? "gfx1201" : "gfx1036");
    return 0;
}
API int hipMemGetInfo(size_t* f, size_t* t)
{
    CALL("hipMemGetInfo") ON_CARD
    *t = capacity();
    *f = *t > used ? *t - used : 0;
    return 0;
}
API int hipMalloc(void** p, size_t n)
{
    CALL("hipMalloc") ON_CARD
    *p = take(n);
    log("malloc " + std::to_string(n) + " = " + where((uint64_t)*p));
    return *p ? 0 : 2;
}
API int hipFree(void* p) { CALL("hipFree") log("free " + where((uint64_t)p)); return give((uint64_t)p) ? 0 : 1; }
// Memory by the piece: addresses without memory, and pieces of it put behind
// them. All of a range that may be used is one buffer.
struct Place { int kind, card; };
struct Kind { int kind, handles; Place place; void* metadata; unsigned char flags[4]; };
struct Access { Place place; int flags; };
enum { LEAST = 65536 };
static std::map<uint64_t, size_t> reserved, mapped;
static std::map<void*, size_t> pieces;
API int hipMemAddressReserve(void** p, size_t n, size_t, void*, unsigned long long flags)
{
    CALL("hipMemAddressReserve") ON_CARD
    if (!n || n % LEAST || flags) return 1;
    *p = mmap(nullptr, n, PROT_NONE, MAP_PRIVATE | MAP_ANON, -1, 0);
    if (*p == MAP_FAILED) return 2;
    reserved[(uint64_t)*p] = n;
    return 0;
}
API int hipMemAddressFree(void* p, size_t n)
{
    CALL("hipMemAddressFree")
    auto it = reserved.find((uint64_t)p);
    auto inside = mapped.lower_bound((uint64_t)p);
    if (it == reserved.end() || it->second != n || (inside != mapped.end() && inside->first < it->first + n)) return 1;
    reserved.erase(it);
    munmap(p, n);
    return 0;
}
API int hipMemCreate(void** handle, size_t n, const Kind* kind, unsigned long long flags)
{
    CALL("hipMemCreate") ON_CARD
    if (!n || n % LEAST || flags || kind->kind != 1 || kind->handles || kind->place.kind != 1 || kind->place.card != 1) return 1;
    if (used + n > capacity()) return 2;
    *handle = malloc(1);
    pieces[*handle] = n;
    used += n;
    return 0;
}
API int hipMemRelease(void* handle)
{
    CALL("hipMemRelease")
    auto it = pieces.find(handle);
    if (it == pieces.end()) return 1;
    used -= it->second;
    pieces.erase(it);
    free(handle);
    return 0;
}
API int hipMemMap(void* p, size_t n, size_t offset, void* handle, unsigned long long flags)
{
    CALL("hipMemMap") ON_CARD
    auto range = reserved.upper_bound((uint64_t)p);
    auto piece = pieces.find(handle);
    if (offset || flags || range == reserved.begin() || piece == pieces.end() || piece->second != n) return 1;
    --range;
    if ((uint64_t)p + n > range->first + range->second || mapped.count((uint64_t)p)) return 1;
    mapped[(uint64_t)p] = n;
    return mprotect(p, n, PROT_READ | PROT_WRITE) ? 2 : 0;
}
API int hipMemSetAccess(void* p, size_t n, const Access* access, size_t count)
{
    CALL("hipMemSetAccess") ON_CARD
    if (count != 1 || access->flags != 3 || access->place.kind != 1 || access->place.card != 1) return 1;
    size_t whole = 0;
    for (auto it = mapped.find((uint64_t)p); it != mapped.end() && whole < n && it->first == (uint64_t)p + whole; ++it) whole += it->second;
    if (whole != n) return 1;
    memory[(uint64_t)p] = {n, ++made};
    log("pieces " + std::to_string(n) + " = " + where((uint64_t)p));
    return 0;
}
API int hipMemUnmap(void* p, size_t n)
{
    CALL("hipMemUnmap")
    auto it = mapped.find((uint64_t)p);
    if (it == mapped.end() || it->second != n) return 1;
    mapped.erase(it);
    memory.erase((uint64_t)p);
    mmap(p, n, PROT_NONE, MAP_PRIVATE | MAP_ANON | MAP_FIXED, -1, 0);
    return 0;
}
API int hipHostMalloc(void** p, size_t n, unsigned) { CALL("hipHostMalloc") return posix_memalign(p, 4096, n) ? 2 : 0; }
API int hipHostFree(void* p) { free(p); return 0; }
API int hipMemcpy(void* to, const void* from, size_t n, int kind)
{
    CALL("hipMemcpy") ON_CARD
    std::string line = "copy " + std::to_string(kind) + " " + std::to_string(n);
    if (kind == 1 || kind == 3) line += " to " + where((uint64_t)to, n);
    if (kind == 2 || kind == 3) line += " from " + where((uint64_t)from, n);
    log(line);
    memmove(to, from, n);
    return 0;
}
API int hipMemset(void* p, int v, size_t n)
{
    CALL("hipMemset") ON_CARD
    log("set " + where((uint64_t)p, n) + " " + std::to_string(n));
    memset(p, v, n);
    return 0;
}
API int hipMemsetD32(void* p, int v, size_t n)
{
    CALL("hipMemsetD32") ON_CARD
    log("set " + where((uint64_t)p, n * 4) + " " + std::to_string(n) + " x 4");
    for (size_t i = 0; i < n; i++) ((int*)p)[i] = v;
    return 0;
}
API int hipDeviceSynchronize() { CALL("hipDeviceSynchronize") return 0; }
API int hipModuleLoadData(void** m, const void* image)
{
    CALL("hipModuleLoadData") ON_CARD
    *m = dlopen((const char*)image, RTLD_NOW | RTLD_LOCAL);
    return *m ? 0 : 200;
}
// (a kernel started after this takes the program down)
API int hipModuleUnload(void* m)
{
    CALL("hipModuleUnload")
    log("unload");
    return dlclose(m) ? 400 : 0;
}
API int hipModuleGetFunction(void** f, void* m, const char* name)
{
    CALL("hipModuleGetFunction")
    *f = kernel(m, name);
    return *f ? 0 : 500;
}
API int hipFuncGetAttribute(int* v, int which, void*)
{
    CALL("hipFuncGetAttribute")
    if (which != 1) return 1;
    *v = FIXED_SHARED;
    return 0;
}
API int hipModuleLaunchKernel(void* f, unsigned gx, unsigned gy, unsigned gz, unsigned bx,
                              unsigned by, unsigned bz, unsigned shared, void* stream,
                              void** arguments, void** extra)
{
    CALL("hipModuleLaunchKernel") ON_CARD
    if (stream || extra || !gx || !gy || (uint64_t)gx * bx > 0xffffffffull) return 1;
    // HIP looks at what the launch asks for alone. What a card does when that
    // does not fit beside the kernel's fixed arrays, nobody knows.
    if (shared + FIXED_SHARED > shared_memory("64")) {
        fprintf(stderr, "stand-in: %u bytes of shared memory at launch\n", shared);
        abort();
    }
    unsigned grid[] = {gx, gy, gz}, block[] = {bx, by, bz};
    Launch l((Kernel*)f, grid, block, shared, arguments);
    log(l.line());
    l.run();
    launches++;
    return 0;
}

// ---- the compiler (amd_comgr), version 3 or the one before it. NUMBERS: whose
// numbers its steps and languages have. One that says 2.9 has those of 3
#ifndef COMGR
#define COMGR 3
#endif
#ifndef NUMBERS
#define NUMBERS COMGR
#endif
struct Handle { uint64_t at; };
struct Data { int kind; std::string bytes; };
using Shared = std::shared_ptr<Data>;
using Set = std::vector<Shared>;
struct Info { std::string card; std::vector<std::string> options; int language = 0; };
template <class T> static int make(Handle* h, T* it) { h->at = (uint64_t)it; return 0; }
template <class T> static T& at(Handle h) { return *(T*)h.at; }
template <class T> static int drop(Handle h) { delete (T*)h.at; return 0; }
enum { LOG = 5, OBJECT = 7, PROGRAM = 8 };
enum { LINK = NUMBERS == 2 ? 0x9 : 0x7, COMPILE = NUMBERS == 2 ? 0x10 : 0xD, HIP = NUMBERS == 2 ? 4 : 3 };

API void amd_comgr_get_version(size_t* a, size_t* b) { *a = COMGR; *b = NUMBERS == COMGR ? 0 : 9; }
API int amd_comgr_status_string(int, const char** s) { *s = "ERROR"; return 0; }
API int amd_comgr_create_data(int kind, Handle* h) { return make(h, new Shared(new Data{kind, ""})); }
API int amd_comgr_release_data(Handle h) { return drop<Shared>(h); }
API int amd_comgr_set_data(Handle h, size_t n, const char* from) { at<Shared>(h)->bytes.assign(from, n); return 0; }
API int amd_comgr_set_data_name(Handle, const char*) { return 0; }
API int amd_comgr_get_data(Handle h, size_t* n, char* to)
{
    const std::string& bytes = at<Shared>(h)->bytes;
    if (to) memcpy(to, bytes.data(), *n);
    *n = bytes.size();
    return 0;
}
API int amd_comgr_create_data_set(Handle* h) { return make(h, new Set); }
API int amd_comgr_destroy_data_set(Handle h) { return drop<Set>(h); }
API int amd_comgr_data_set_add(Handle set, Handle data) { at<Set>(set).push_back(at<Shared>(data)); return 0; }
API int amd_comgr_action_data_get_data(Handle set, int kind, size_t which, Handle* h)
{
    for (auto& data : at<Set>(set))
        if (data->kind == kind && which-- == 0) return make(h, new Shared(data));
    return 2;
}
API int amd_comgr_create_action_info(Handle* h) { return make(h, new Info); }
API int amd_comgr_destroy_action_info(Handle h) { return drop<Info>(h); }
API int amd_comgr_action_info_set_isa_name(Handle h, const char* name) { at<Info>(h).card = name; return 0; }
API int amd_comgr_action_info_set_language(Handle h, int language)
{
    if (language > HIP + 1) return 2; // (the last one is LLVM_IR)
    at<Info>(h).language = language;
    return 0;
}
API int amd_comgr_action_info_set_option_list(Handle h, const char** options, size_t n)
{
    at<Info>(h).options.assign(options, options + n);
    return 0;
}
API int amd_comgr_action_info_set_logging(Handle, bool) { return 0; }
API int amd_comgr_do_action(int what, Handle h, Handle from, Handle to)
{
    GUARD;
    if (int code = fail("amd_comgr_do_action"); code != WORKS) return code;
    const Info& info = at<Info>(h);
    const Set& given = at<Set>(from);
    // the real one jumps to nowhere
    if (COMGR != NUMBERS && what == 0x10) abort();
    if (info.card != "amdgcn-amd-amdhsa--gfx1201" || info.language != HIP || given.size() != 1) return 2;
    std::string said, made;
    if (what == LINK && given[0]->kind == OBJECT) made = given[0]->bytes;
    if (what == COMPILE) {
        std::vector<std::string> usual = {"-O3", "-nogpuinc", "--offload-arch=gfx1201"}, less = usual;
        less.push_back("-O1");
        if (info.options != usual && info.options != less) return 2;
        std::string source = given[0]->bytes;
        log("compile " + digest(source));
        // threads.h stands in for prelude.h, which is for AMD's compiler alone
        source.erase(0, source.find("#line 1 \"kernels.cu\""));
        if (info.options == usual && env("STANDIN_O1") == "1") said = "stand-in: only with -O1";
        else made = compile(source, said);
        made.push_back(0);
    }
    at<Set>(to) = {Shared(new Data{LOG, said}), Shared(new Data{what == LINK ? PROGRAM : OBJECT, made})};
    return made.size() < 2;
}
