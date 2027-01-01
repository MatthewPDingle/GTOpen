// A stand-in for NVIDIA's driver and NVRTC, the twin of hip.cpp: the same
// kernels on the CPU, behind the calls cudarc makes. With STANDIN_LOG it writes
// down every one, which shows whether a change of the shared host code changed
// what an NVIDIA card is asked. See README.md.
#include "engine.h"
#include <chrono>
#include <deque>
#include <functional>
#include <map>
#include <memory>
using namespace standin;

// What a stream was asked to do, in order. It does nothing until somebody waits
// for it, and then no more than was waited for: what the caller forgot to wait
// for has not happened yet, so it shows. With STANDIN_ORDER=early the streams
// that only copy run ahead instead, as far as the events they wait for allow:
// what overwrites something too soon shows as well.
struct Track;
using Tracks = std::vector<std::unique_ptr<Track>>;
struct Op {
    std::function<void()> run;
    Track* on = nullptr;  // instead of running: wait for this track,
    size_t upto = 0;      // up to here
};
static void run_ahead(Tracks& all);
struct Track {
    Tracks& all;        // the streams of the card, or those of one graph
    bool again;         // a graph runs its track again and again
    bool kernels = false;
    std::deque<Op> ops;
    size_t asked = 0, done = 0, gone = 0;
    bool busy = false;  // in the middle of a step, which nobody may take a second time
    Track(Tracks& a, bool g) : all(a), again(g) {}
    void push(Op op) { ops.push_back(std::move(op)); asked++; }
    Op& next() { return ops[done - gone]; }
    void step()
    {
        busy = true;
        Op op = next();
        if (op.on) op.on->finish(op.upto);
        else op.run();
        done++;
        busy = false;
        if (!again) ops.pop_front(), gone++;
        run_ahead(all);
    }
    void finish(size_t upto) { while (done < upto) step(); }
};
static void run_ahead(Tracks& all)
{
    static bool early = env("STANDIN_ORDER") == "early";
    for (size_t i = 0; early && i < all.size(); i++) {
        Track& t = *all[i];
        while (!t.kernels && !t.busy && t.done < t.asked
               && !(t.next().on && t.next().on->done < t.next().upto))
            t.step();
    }
}
struct Graph {
    Tracks tracks;  // the first is the stream the capture began on
    std::vector<struct Stream*> streams;
    size_t recorded = 0;
};
static Tracks card;
struct Stream {
    Track* own;
    Graph* graph = nullptr;   // the capture it takes part in,
    Track* track = nullptr;   // as this track
    void join(Graph* g)
    {
        g->tracks.push_back(std::make_unique<Track>(g->tracks, true));
        g->streams.push_back(this);
        graph = g;
        track = g->tracks.back().get();
        track->kernels = own->kernels;
    }
    Track& now() { return graph ? *track : *own; }
    std::string recording() { return graph ? "record " : ""; }
    void push(std::function<void()> work)
    {
        if (graph) graph->recorded++;
        now().push({std::move(work)});
        if (!graph) run_ahead(card);
    }
};
struct Event {
    Graph* graph = nullptr;
    Track* track = nullptr;
    size_t upto = 0;
    std::chrono::steady_clock::time_point passed;  // when its stream got there
};
static std::map<void*, size_t> pinned;
static void finish_all() { for (size_t i = 0; i < card.size(); i++) card[i]->finish(card[i]->asked); }
static bool is_pinned(const void* p)
{
    auto it = pinned.upper_bound((void*)p);
    if (it == pinned.begin()) return false;
    --it;
    return (const char*)p < (const char*)it->first + it->second;
}
static thread_local void* current = nullptr;
static char context;

API int cuGetErrorName(int, const char** s) { *s = "STANDIN_ERROR"; return 0; }
API int cuGetErrorString(int, const char** s) { *s = "a call of the stand-in failed"; return 0; }
API int cuInit(unsigned) { return 0; }
API int cuDeviceGetCount(int* n) { *n = 1; return 0; }
API int cuDeviceGet(int* d, int) { *d = 0; return 0; }
API int cuDeviceGetName(char* name, int len, int) { snprintf(name, len, "Stand-in RTX"); return 0; }
API int cuDeviceGetAttribute(int* v, int which, int)
{
    // compute capability 12.0, memory pools
    *v = which == 75 ? 12 : which == 76 ? 0 : 1;
    return 0;
}
API int cuDevicePrimaryCtxRetain(void** c, int) { GUARD; log("context"); *c = &context; return 0; }
API int cuDevicePrimaryCtxRelease_v2(int) { return 0; }
API int cuCtxGetCurrent(void** c) { *c = current; return 0; }
API int cuCtxSetCurrent(void* c) { current = c; return 0; }
API int cuMemGetInfo_v2(size_t* f, size_t* t) { GUARD; *t = capacity(); *f = *t - used; return 0; }

API int cuStreamCreate(void** s, unsigned flags)
{
    GUARD;
    card.push_back(std::make_unique<Track>(card, false));
    *s = new Stream{card.back().get()};
    log("stream " + std::to_string(flags));
    return 0;
}
API int cuStreamDestroy_v2(void* s) { GUARD; Track& t = *((Stream*)s)->own; t.finish(t.asked); return 0; }
API int cuStreamSynchronize(void* s)
{
    GUARD;
    log("synchronize");
    auto* stream = (Stream*)s;
    if (stream->graph) return 900;  // not while it is captured
    stream->own->finish(stream->own->asked);
    return 0;
}
API int cuCtxSynchronize() { GUARD; finish_all(); return 0; }
API int cuEventCreate(void** e, unsigned) { GUARD; *e = new Event; return 0; }
API int cuEventRecord(void* e, void* s)
{
    GUARD;
    auto* stream = (Stream*)s;
    auto* event = (Event*)e;
    stream->now().push({[event] { event->passed = std::chrono::steady_clock::now(); }});
    *event = {stream->graph, &stream->now(), stream->now().asked};
    if (!stream->graph) run_ahead(card);
    return 0;
}
API int cuStreamWaitEvent(void* s, void* e, unsigned)
{
    GUARD;
    auto* stream = (Stream*)s;
    auto* event = (Event*)e;
    if (!event->track) return 0;
    if (event->graph && !stream->graph) stream->join(event->graph);
    if (event->graph != stream->graph) return 905;  // an event from outside the capture
    stream->now().push({nullptr, event->track, event->upto});
    if (!stream->graph) run_ahead(card);
    return 0;
}
API int cuEventSynchronize(void* e)
{
    GUARD;
    auto* event = (Event*)e;
    if (event->graph) return 907;
    if (event->track) event->track->finish(event->upto);
    return 0;
}
API int cuEventQuery(void* e)
{
    GUARD;
    auto* event = (Event*)e;
    if (event->graph) return 907;
    return event->track && event->track->done < event->upto ? 600 : 0;
}
API int cuEventElapsedTime_v2(float* ms, void* from, void* to)
{
    GUARD;
    if (int state = cuEventQuery(from)) return state;
    if (int state = cuEventQuery(to)) return state;
    std::chrono::duration<float, std::milli> took = ((Event*)to)->passed - ((Event*)from)->passed;
    *ms = took.count();
    return 0;
}
API int cuEventElapsedTime(float* ms, void* from, void* to) { return cuEventElapsedTime_v2(ms, from, to); }
API int cuEventDestroy_v2(void*) { return 0; }

static int allocate(uint64_t* p, size_t n)
{
    *p = (uint64_t)take(n);
    log("malloc " + std::to_string(n) + " = " + where(*p));
    return *p || !n ? 0 : 2;  // (cudarc asks for empty buffers)
}
API int cuMemAlloc_v2(uint64_t* p, size_t n) { GUARD; return allocate(p, n); }
API int cuMemAllocAsync(uint64_t* p, size_t n, void*) { GUARD; return allocate(p, n); }
API int cuMemFree_v2(uint64_t p) { GUARD; finish_all(); log("free " + where(p)); return !p || give(p) ? 0 : 1; }
API int cuMemFreeAsync(uint64_t p, void*) { return cuMemFree_v2(p); }
API int cuMemHostAlloc(void** p, size_t n, unsigned flags)
{
    GUARD;
    log("host " + std::to_string(n) + " " + std::to_string(flags));
    if (posix_memalign(p, 4096, n)) return 2;
    pinned[*p] = n;
    return 0;
}
API int cuMemFreeHost(void* p) { GUARD; log("host free"); finish_all(); pinned.erase(p); free(p); return 0; }

static uint64_t bytes_digest(const void* p, size_t n)
{
    uint64_t h = 1469598103934665603ull;
    for (size_t i = 0; i < n; i++) h = (h ^ ((const unsigned char*)p)[i]) * 1099511628211ull;
    return h;
}
API int cuMemcpyHtoDAsync_v2(uint64_t to, const void* from, size_t n, void* s)
{
    GUARD;
    log("up " + where(to, n) + " " + std::to_string(n) + " " + std::to_string(bytes_digest(from, n)));
    if (is_pinned(from)) {
        ((Stream*)s)->push([=] { memcpy((void*)to, from, n); });
    } else {
        // ordinary memory is read before the call returns
        auto held = std::make_shared<std::vector<char>>((const char*)from, (const char*)from + n);
        ((Stream*)s)->push([=] { memcpy((void*)to, held->data(), n); });
    }
    return 0;
}
API int cuMemcpyDtoHAsync_v2(void* to, uint64_t from, size_t n, void* s)
{
    GUARD;
    auto* stream = (Stream*)s;
    stream->push([=] { memcpy(to, (void*)from, n); });
    if (is_pinned(to) || stream->graph) return 0;
    stream->own->finish(stream->own->asked);  // ordinary memory: when the call returns it is there
    log("down " + where(from, n) + " " + std::to_string(n) + " " +
        std::to_string(bytes_digest((void*)from, n)));
    return 0;
}
API int cuMemcpyDtoDAsync_v2(uint64_t to, uint64_t from, size_t n, void* s)
{
    GUARD;
    auto* stream = (Stream*)s;
    log(stream->recording() + "copy " + where(to, n) + " " + where(from, n) + " " + std::to_string(n));
    stream->push([=] { memmove((void*)to, (void*)from, n); });
    return 0;
}
API int cuMemsetD8Async(uint64_t p, unsigned char v, size_t n, void* s)
{
    GUARD;
    auto* stream = (Stream*)s;
    log(stream->recording() + "set " + where(p, n) + " " + std::to_string(n));
    stream->push([=] { memset((void*)p, v, n); });
    return 0;
}
API int cuModuleLoadData(void** m, const void* image)
{
    GUARD;
    log("module");
    *m = dlopen((const char*)image, RTLD_NOW | RTLD_LOCAL);
    return *m ? 0 : 200;
}
API int cuModuleUnload(void*) { return 0; }
API int cuModuleGetFunction(void** f, void* m, const char* name)
{
    GUARD;
    log(std::string("function ") + name);
    *f = kernel(m, name);
    return *f ? 0 : 500;
}
API int cuFuncGetAttribute(int* v, int, void*) { *v = 0; return 0; }
// The most shared memory a launch may ask for, where the host raised it.
static std::map<void*, size_t> raised;
API int cuFuncSetAttribute(void* f, int which, int value)
{
    GUARD;
    log("attribute " + ((Kernel*)f)->name + " " + std::to_string(which) + " " + std::to_string(value));
    if (which != 8 || value + FIXED_SHARED > shared_memory("96")) return 1;
    raised[f] = value;
    return 0;
}
API int cuLaunchKernel(void* f, unsigned gx, unsigned gy, unsigned gz, unsigned bx, unsigned by,
                       unsigned bz, unsigned shared, void* s, void** arguments, void** extra)
{
    GUARD;
    size_t most = raised.count(f) ? raised[f] : 48 * 1024 - FIXED_SHARED;
    if (extra || shared > most || !gx || !gy) return 1;
    unsigned grid[] = {gx, gy, gz}, block[] = {bx, by, bz};
    Launch l((Kernel*)f, grid, block, shared, arguments);
    auto* stream = (Stream*)s;
    log(stream->recording() + l.line());
    stream->own->kernels = stream->now().kernels = true;
    stream->push([l]() mutable { l.run(); });
    return 0;
}

API int cuStreamBeginCapture_v2(void* s, int mode)
{
    GUARD;
    log("capture " + std::to_string(mode));
    if (((Stream*)s)->graph) return 1;
    ((Stream*)s)->join(new Graph);
    return 0;
}
API int cuStreamEndCapture(void* s, void** g)
{
    GUARD;
    Graph* graph = ((Stream*)s)->graph;
    if (!graph || graph->streams[0] != s) return 903;
    for (Stream* stream : graph->streams) stream->graph = nullptr, stream->track = nullptr;
    *g = graph;
    log("captured " + std::to_string(graph->recorded));
    // every stream it forked has to be waited for, up to its last work
    for (size_t i = 1; i < graph->tracks.size(); i++) {
        bool joined = false;
        for (Op& op : graph->tracks[0]->ops)
            joined |= op.on == graph->tracks[i].get() && op.upto == op.on->asked;
        if (!joined) return 904;
    }
    return 0;
}
API int cuGraphInstantiateWithFlags(void** e, void* g, unsigned flags)
{
    GUARD;
    log("graph " + std::to_string(flags));
    *e = g;
    return 0;
}
API int cuGraphInstantiate_v2(void** e, void* g, void*, void*, void*) { *e = g; return 0; }
API int cuGraphInstantiate(void** e, void* g, unsigned flags) { return cuGraphInstantiateWithFlags(e, g, flags); }
API int cuGraphLaunch(void* e, void* s)
{
    GUARD;
    auto* graph = (Graph*)e;
    log("graph launch " + std::to_string(graph->recorded));
    ((Stream*)s)->own->kernels = true;
    ((Stream*)s)->push([graph] {
        for (auto& t : graph->tracks) t->done = 0;
        run_ahead(graph->tracks);
        for (auto& t : graph->tracks) t->finish(t->asked);
    });
    return 0;
}
API int cuGraphDestroy(void*) { return 0; }
API int cuGraphExecDestroy(void*) { return 0; }

// ---- NVRTC (a copy of the library of its own: its log goes to stderr)
struct Program { std::string source, log, path; };
API int nvrtcCreateProgram(void** p, const char* source, const char*, int, const char* const*, const char* const*)
{
    *p = new Program{source, "", ""};
    return 0;
}
API int nvrtcCompileProgram(void* p, int n, const char* const* options)
{
    auto* program = (Program*)p;
    std::string with;
    for (int i = 0; i < n; i++) with += std::string(" ") + options[i];
    fprintf(stderr, "nvrtc %s%s\n", digest(program->source).c_str(), with.c_str());
    program->path = compile(program->source, program->log);
    return program->path.empty() ? 6 : 0;
}
API int nvrtcGetProgramLogSize(void* p, size_t* n) { *n = ((Program*)p)->log.size() + 1; return 0; }
API int nvrtcGetProgramLog(void* p, char* to) { strcpy(to, ((Program*)p)->log.c_str()); return 0; }
API int nvrtcGetPTXSize(void* p, size_t* n) { *n = ((Program*)p)->path.size() + 1; return 0; }
API int nvrtcGetPTX(void* p, char* to) { strcpy(to, ((Program*)p)->path.c_str()); return 0; }
API int nvrtcDestroyProgram(void** p) { delete (Program*)*p; *p = nullptr; return 0; }
