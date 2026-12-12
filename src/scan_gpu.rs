//! CUDA backend for the portal scan: one block checks the 65,536 upper-bit values of one
//! stronghold layout.
//!
//! The check runs in two stages. Stage 1 computes 30 bits of the first requirement's jumped
//! state for every value, enough to bound its first eye roll, and keeps about 10% of them.
//! Stage 2 runs the exact check on the survivors, which each warp first packs into a list so
//! that its lanes all have work.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;

use cudarc::driver::{
    CudaContext, CudaFunction, CudaSlice, CudaStream, DriverError, LaunchConfig, PinnedHostSlice,
    PushKernelArg,
};
use cudarc::nvrtc::CompileError;
use snafu::{ResultExt, Snafu};

use crate::eye_scan::{Jump, jump_requirements};
use crate::portal_scan::{Candidate, scan_targets};
use crate::stronghold_gen::{
    generate_stronghold, generate_stronghold_prefix, portal_eye_requirements,
    portal_frame_positions,
};

const MAX_REQS_PER_JOB: usize = 4;
const HIGH_VALUES: u32 = 1 << 16;
const THREADS_PER_BLOCK: u32 = 512;
const MAX_HITS: u32 = 1 << 16;
const MAX_JOBS_PER_LAUNCH: usize = 65_535;
/// Low-48-bit seeds per launch; each needs a 1 MiB `m`/`n` table on the device.
pub const MAX_SEEDS_PER_LAUNCH: usize = 2048;
const SEED_THREADS: u32 = 256;
/// The kernel multiplies a chunk coordinate as a 16-bit magnitude.
const MAX_CHUNK_COORDINATE: u32 = 1 << 16;

/// Shared memory in `u32` words: 26 filter tables of 32 entries, then a 64-entry `u16`
/// survivor list per warp, then the jump tables.
const FILTER_WORDS: u32 = 26 * 32;
const TABLES_AT: u32 = FILTER_WORDS + (THREADS_PER_BLOCK / 32) * 32;
const SHARED_BYTES: u32 = TABLES_AT * 4 + (MAX_REQS_PER_JOB * 32 * 16 * 2 * 8) as u32;

// Every warp must be full and every lane must run the same number of stage 1 iterations
const _: () =
    assert!(THREADS_PER_BLOCK.is_multiple_of(32) && HIGH_VALUES.is_multiple_of(THREADS_PER_BLOCK));

const SCAN_KERNEL: &str = r#"
typedef unsigned long long u64;
typedef unsigned int u32;
typedef unsigned short u16;

__device__ __forceinline__ u64 rotl(u64 x, int k) { return (x << k) | (x >> (64 - k)); }

// Stafford mix13 without its last step, z ^ (z >> 31)
__device__ __forceinline__ u64 mix13_open(u64 z) {
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    return (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
}

__device__ __forceinline__ u64 mix13(u64 z) {
    z = mix13_open(z);
    return z ^ (z >> 31);
}

// RandomSupport.upgradeSeedTo128bit
__device__ __forceinline__ void seeded(u64 seed, u64& s0, u64& s1) {
    u64 lo = seed ^ 0x6A09E667F3BCC909ULL;
    u64 hi = lo + 0x9E3779B97F4A7C15ULL;
    s0 = mix13(lo);
    s1 = mix13(hi);
    if ((s0 | s1) == 0ULL) {
        s0 = 0x9E3779B97F4A7C15ULL;
        s1 = 0x6A09E667F3BCC909ULL;
    }
}

// Xoroshiro128++ step; returns the output
__device__ __forceinline__ u64 step(u64& s0, u64& s1) {
    u64 out = rotl(s0 + s1, 17) + s0;
    u64 t = s1 ^ s0;
    s0 = rotl(s0, 49) ^ t ^ (t << 21);
    s1 = rotl(t, 28);
    return out;
}

// WorldgenRandom.nextLong: two next(32) words, the low one sign-extended
__device__ __forceinline__ long long worldgen_long(u64& s0, u64& s1) {
    long long hi = (long long)(int)(u32)(step(s0, s1) >> 32);
    long long lo = (long long)(int)(u32)(step(s0, s1) >> 32);
    return (long long)((u64)hi << 32) + lo;
}

// The decoration multipliers m and n of every world seed (high << 48) | low48, shared by
// all strongholds of that low48: setDecorationSeed's two nextLongs, forced odd.
extern "C" __global__ void seed_kernel(const u64* low48s, long long* seed_m, long long* seed_n)
{
    const u32 slot = blockIdx.y;
    const u32 h = blockIdx.x * blockDim.x + threadIdx.x;
    const long long seed = (long long)(((u64)h << 48) | low48s[slot]);
    u64 s0, s1;
    seeded((u64)seed, s0, s1);
    const u64 at = (u64)slot * 65536 + h;
    seed_m[at] = worldgen_long(s0, s1) | 1LL;
    seed_n[at] = worldgen_long(s0, s1) | 1LL;
}

// The stage 1 bits of one jump column: bits 37..46 of both state words and bits 54..63 of s0
__device__ __forceinline__ u32 filter_bits(const u64* cols, int bit) {
    const u64 c0 = cols[bit * 2];
    const u64 c1 = cols[bit * 2 + 1];
    return (u32)((c0 >> 37) & 0x3FFULL) | ((u32)((c1 >> 37) & 0x3FFULL) << 10)
        | ((u32)(c0 >> 54) << 20);
}

// Low 64 bits of a * m for a < 65536; the mask lets each product compile to one 16-bit multiply
__device__ __forceinline__ u64 mul16(u32 a, u64 m) {
    a &= 0xFFFFu;
    const u32 lo = (u32)m, hi = (u32)(m >> 32);
    const u32 p0 = a * (lo & 0xFFFFu);
    const u32 p1 = a * (lo >> 16);
    const u32 p2 = a * (hi & 0xFFFFu);
    const u32 p3 = a * (hi >> 16);
    return (u64)p0 + ((u64)p1 << 16) + ((u64)p2 << 32) + ((u64)p3 << 48);
}

// Every requirement of one layout, checked exactly for the world seed with upper bits h
__device__ __forceinline__ bool all_eyes(
    u32 h, u64 low48, const long long* seed_m, const long long* seed_n, u64 slot_base,
    u32 first_req, u32 nreq, const int* block_x, const int* block_z, const u32* masks,
    const u64* tables)
{
    const long long seed = (long long)(((u64)h << 48) | low48);
    const long long m = seed_m[slot_base + h];
    const long long n = seed_n[slot_base + h];

    for (u32 r = 0; r < nreq; r++) {
        const long long decoration =
            ((long long)block_x[first_req + r] * m + (long long)block_z[first_req + r] * n) ^ seed;
        const long long feature = decoration + 19LL + 40000LL;
        u64 a, b;
        seeded((u64)feature, a, b);

        const u64* table = tables + (u64)r * 32 * 32;
        u64 v0 = 0, v1 = 0;
        #pragma unroll
        for (int nib = 0; nib < 16; nib++) {
            const u32 idx = (u32)((a >> (nib * 4)) & 15ULL);
            v0 ^= table[nib * 32 + idx];
            v1 ^= table[nib * 32 + 16 + idx];
        }
        #pragma unroll
        for (int nib = 0; nib < 16; nib++) {
            const u32 idx = (u32)((b >> (nib * 4)) & 15ULL);
            v0 ^= table[(16 + nib) * 32 + idx];
            v1 ^= table[(16 + nib) * 32 + 16 + idx];
        }
        a = v0; b = v1;

        const u32 mask = masks[first_req + r];
        const int last = 31 - __clz(mask);
        for (int l = 0; l <= last; l++) {
            const u64 out = step(a, b);
            if (((mask >> l) & 1u) && ((float)(out >> 40) * 5.9604645E-8f) <= 0.9f) {
                return false;
            }
        }
    }
    return true;
}

extern "C" __global__ void scan_kernel(
    const u64* job_low48,
    const u32* job_slot,
    const long long* seed_m,
    const long long* seed_n,
    const u32* job_req_start,
    const int* req_block_x,
    const int* req_block_z,
    const u32* req_mask,
    const u32* req_jump,
    const u64* jump_cols,
    u32* hit_count,
    u32* hit_job,
    u32* hit_high,
    u32 max_hits)
{
    // Filter tables [group 26][entry 32] u32, survivor lists [warp][64] u16, then jump tables
    // [req][nibble 32][word 2][entry 16] u64. A table's entries each sit in their own banks.
    extern __shared__ u32 shmem[];
    u16* lists = (u16*)(shmem + FILTER_WORDS);
    u64* tables = (u64*)(shmem + TABLES_AT);

    const u32 job = blockIdx.x;
    const u64 low48 = job_low48[job];
    const u32 first_req = job_req_start[job];
    const u32 nreq = job_req_start[job + 1] - first_req;
    // Arrays are indexed from the kernel arguments: offset pointer copies slow the stage 1 loop
    const u64 slot_base = (u64)job_slot[job] * 65536;

    for (u32 i = threadIdx.x; i < nreq * 32; i += blockDim.x) {
        const u32 r = i >> 5;
        const u32 nib = i & 31;
        const u64* cols = jump_cols + (u64)req_jump[first_req + r] * 256;
        u64* table = tables + (u64)i * 32;
        table[0] = 0; table[16] = 0;
        for (int v = 1; v < 16; v++) {
            const int prev = v & (v - 1);
            const int bit = nib * 4 + (__ffs(v) - 1);
            table[v] = table[prev] ^ cols[bit * 2];
            table[16 + v] = table[16 + prev] ^ cols[bit * 2 + 1];
        }
    }
    // Stage 1 tables of requirement 0: group g covers bits 5g..5g+4 of the state (s1 << 64) | s0
    for (u32 i = threadIdx.x; i < FILTER_WORDS; i += blockDim.x) {
        const u32 g = i >> 5;
        const u64* cols = jump_cols + (u64)req_jump[first_req] * 256;
        u32 entry = 0;
        for (int k = 0; k < 5; k++) {
            const int bit = g * 5 + k;
            if (((i >> k) & 1u) && bit < 128) {
                entry ^= filter_bits(cols, bit);
                // The tables take mix13's open form: its last step also feeds bit j to bit j - 31
                if ((bit & 63) >= 31) entry ^= filter_bits(cols, bit - 31);
            }
        }
        shmem[i] = entry;
    }
    __syncthreads();

    const u32 lane = threadIdx.x & 31;
    u16* list = lists + (threadIdx.x >> 5) * 64;
    const int cx = req_block_x[first_req] >> 4;
    const int cz = req_block_z[first_req] >> 4;
    const u32 ax = (u32)(cx < 0 ? -cx : cx);
    const u32 az = (u32)(cz < 0 ? -cz : cz);
    // Survivors waiting in the list. Built from ballots only, so every lane holds the same value
    u32 count = 0;
    for (u32 h = threadIdx.x; h < 65536u; h += blockDim.x) {
        const u64 seed = ((u64)h << 48) | low48;
        u64 px = mul16(ax, (u64)seed_m[slot_base + h]);
        u64 pz = mul16(az, (u64)seed_n[slot_base + h]);
        if (cx < 0) px = 0ULL - px;
        if (cz < 0) pz = 0ULL - pz;
        const u64 feature = (((px + pz) << 4) ^ seed) + 19ULL + 40000ULL;
        // mix13 is a bijection fixing 0 and its two inputs differ, so the state is never all zero
        const u64 lo = feature ^ 0x6A09E667F3BCC909ULL;
        const u64 a = mix13_open(lo);
        const u64 b = mix13_open(lo + 0x9E3779B97F4A7C15ULL);

        u32 acc = 0;
        #pragma unroll
        for (int g = 0; g < 12; g++)
            acc ^= shmem[g * 32 + ((u32)(a >> (g * 5)) & 31u)];
        acc ^= shmem[12 * 32 + ((u32)(a >> 60) | (((u32)b & 1u) << 4))];
        #pragma unroll
        for (int g = 0; g < 12; g++)
            acc ^= shmem[(13 + g) * 32 + ((u32)(b >> (1 + g * 5)) & 31u)];
        acc ^= shmem[25 * 32 + (u32)(b >> 61)];
        // The first roll's top 10 bits are x plus up to 2 dropped carries; an eye needs 921
        const u32 x = ((acc & 0x3FFu) + ((acc >> 10) & 0x3FFu) + (acc >> 20)) & 0x3FFu;
        const bool pass = x >= 919u;

        const u32 ballot = __ballot_sync(0xFFFFFFFFu, pass);
        // At most 31 wait and 32 arrive, so the 64 slots hold them; each lane gets its own slot
        if (pass) list[count + __popc(ballot & ((1u << lane) - 1u))] = (u16)h;
        // Lanes read slots that other lanes of the warp wrote
        __syncwarp();
        count += __popc(ballot);
        if (count >= 32) {
            count -= 32;
            const u32 survivor = list[count + lane];
            if (all_eyes(survivor, low48, seed_m, seed_n, slot_base, first_req, nreq,
                         req_block_x, req_block_z, req_mask, tables)) {
                const u32 idx = atomicAdd(hit_count, 1u);
                if (idx < max_hits) { hit_job[idx] = job; hit_high[idx] = survivor; }
            }
        }
    }
    if (lane < count) {
        const u32 survivor = list[lane];
        if (all_eyes(survivor, low48, seed_m, seed_n, slot_base, first_req, nreq,
                     req_block_x, req_block_z, req_mask, tables)) {
            const u32 idx = atomicAdd(hit_count, 1u);
            if (idx < max_hits) { hit_job[idx] = job; hit_high[idx] = survivor; }
        }
    }
}
"#;

/// One stronghold layout's eye requirements, plus what is needed to report a hit.
pub struct JobMeta {
    pub low48: u64,
    pub stronghold_index: usize,
    pub chunk_x: i32,
    pub chunk_z: i32,
    pub eyes: u32,
}

impl JobMeta {
    /// Block position of each required frame, in eye roll order.
    ///
    /// The batch only holds the layout up to the portal room, whose frame heights are not final
    /// until the whole stronghold is generated, so a hit regenerates it.
    pub fn frames(&self) -> Vec<(i32, i32, i32)> {
        let stronghold = generate_stronghold(self.low48 as i64, self.chunk_x, self.chunk_z);
        let all = portal_frame_positions(&stronghold.pieces[stronghold.portal_room]);
        all[..self.eyes as usize].to_vec()
    }
}

/// Layouts for a run of low-48-bit seeds, flattened for upload.
#[derive(Default)]
pub struct JobBatch {
    pub meta: Vec<JobMeta>,
    low48: Vec<u64>,
    req_start: Vec<u32>,
    req_block_x: Vec<i32>,
    req_block_z: Vec<i32>,
    req_mask: Vec<u32>,
    req_offset: Vec<u32>,
}

impl JobBatch {
    pub fn len(&self) -> usize {
        self.meta.len()
    }

    pub fn is_empty(&self) -> bool {
        self.meta.is_empty()
    }

    /// Layouts of one low-48-bit seed's strongholds with a pick of at most `max_pick`, each at
    /// its predicted start chunk and requiring the first `eyes` frames.
    pub fn push_low48(&mut self, low48: u64, eyes: u32, max_pick: u32) {
        let required = ((1u32 << eyes) - 1) as u16;
        let seed = low48 as i64;
        for (index, pos) in scan_targets(low48, max_pick) {
            let stronghold = generate_stronghold_prefix(seed, pos.x, pos.z);
            let mut reqs = portal_eye_requirements(&stronghold);
            for req in &mut reqs {
                req.eye_mask &= required;
            }
            let jumps = jump_requirements(&reqs);
            if jumps.is_empty() {
                continue;
            }
            assert!(
                jumps.len() <= MAX_REQS_PER_JOB,
                "portal room spans more than 4 chunks"
            );
            if self.req_start.is_empty() {
                self.req_start.push(0);
            }
            for r in &jumps {
                assert!(
                    r.block_x.unsigned_abs() >> 4 < MAX_CHUNK_COORDINATE
                        && r.block_z.unsigned_abs() >> 4 < MAX_CHUNK_COORDINATE,
                    "portal chunk ({}, {}) is outside the kernel's 16-bit range",
                    r.block_x >> 4,
                    r.block_z >> 4
                );
                self.req_block_x.push(r.block_x);
                self.req_block_z.push(r.block_z);
                self.req_mask.push(u32::from(r.eye_mask));
                self.req_offset.push(r.draw_offset);
            }
            self.req_start.push(self.req_mask.len() as u32);
            self.low48.push(low48);
            self.meta.push(JobMeta {
                low48,
                stronghold_index: index,
                chunk_x: pos.x,
                chunk_z: pos.z,
                eyes,
            });
        }
    }

    pub fn merge(&mut self, other: Self) {
        if other.is_empty() {
            return;
        }
        if self.req_start.is_empty() {
            self.req_start.push(0);
        }
        let base = self.req_mask.len() as u32;
        self.req_start
            .extend(other.req_start.iter().skip(1).map(|s| s + base));
        self.low48.extend(other.low48);
        self.req_block_x.extend(other.req_block_x);
        self.req_block_z.extend(other.req_block_z);
        self.req_mask.extend(other.req_mask);
        self.req_offset.extend(other.req_offset);
        self.meta.extend(other.meta);
    }
}

#[derive(Debug, Snafu)]
#[snafu(module, context(suffix(false)), visibility(pub(crate)))]
pub enum GpuError {
    #[snafu(display("cannot initialize CUDA device 0"))]
    Init { source: DriverError },
    #[snafu(display("cannot compile the scan kernel"))]
    Compile { source: CompileError },
    #[snafu(display("cannot load the scan kernel"))]
    Load { source: DriverError },
    #[snafu(display("CUDA failed while {doing}"))]
    Device {
        doing: &'static str,
        source: DriverError,
    },
}

/// Launches enqueued at once: one runs while the next waits behind it.
const IN_FLIGHT: usize = 2;

/// The buffers a launch writes, reused by later launches: allocating them takes longer than a
/// launch.
struct Slot {
    /// `m` and `n` of every world seed of a launch, indexed `slot * 65,536 + high`.
    seed_m: CudaSlice<i64>,
    seed_n: CudaSlice<i64>,
    hit_count: CudaSlice<u32>,
    hit_job: CudaSlice<u32>,
    hit_high: CudaSlice<u32>,
    host_count: PinnedHostSlice<u32>,
    host_job: PinnedHostSlice<u32>,
    host_high: PinnedHostSlice<u32>,
}

/// A launch's uploaded inputs, kept alive until it finishes.
struct Inputs {
    seeds: CudaSlice<u64>,
    low48: CudaSlice<u64>,
    job_slot: CudaSlice<u32>,
    req_start: CudaSlice<u32>,
    block_x: CudaSlice<i32>,
    block_z: CudaSlice<i32>,
    mask: CudaSlice<u32>,
    req_jump: CudaSlice<u32>,
    jump_cols: CudaSlice<u64>,
}

/// Jobs `start..end` of a batch, enqueued on the device.
struct Launch {
    start: usize,
    end: usize,
    slot: Slot,
    _inputs: Inputs,
}

/// A submitted batch and the candidates of its finished launches.
struct Queued {
    batch: JobBatch,
    /// The first job not yet launched.
    next: usize,
    in_flight: usize,
    found: Vec<Candidate>,
}

/// Uploads, kernels and downloads each run on their own stream, so a launch's uploads and the
/// previous launch's hit download overlap the kernels.
struct Device {
    ctx: Arc<CudaContext>,
    seed_kernel: CudaFunction,
    scan_kernel: CudaFunction,
    upload: Arc<CudaStream>,
    compute: Arc<CudaStream>,
    download: Arc<CudaStream>,
}

pub struct GpuScanner {
    device: Device,
    idle: Vec<Slot>,
    in_flight: VecDeque<Launch>,
    queued: VecDeque<Queued>,
}

impl GpuScanner {
    pub fn new() -> Result<Self, GpuError> {
        let ctx = CudaContext::new(0).context(gpu_error::Init)?;
        let source = format!(
            "#define FILTER_WORDS {FILTER_WORDS}\n#define TABLES_AT {TABLES_AT}\n{SCAN_KERNEL}"
        );
        let ptx = cudarc::nvrtc::compile_ptx(source).context(gpu_error::Compile)?;
        let module = ctx.load_module(ptx).context(gpu_error::Load)?;
        let stream = |ctx: &Arc<CudaContext>| {
            ctx.new_stream().context(gpu_error::Device {
                doing: "creating streams",
            })
        };
        let device = Device {
            seed_kernel: module
                .load_function("seed_kernel")
                .context(gpu_error::Load)?,
            scan_kernel: module
                .load_function("scan_kernel")
                .context(gpu_error::Load)?,
            upload: stream(&ctx)?,
            compute: stream(&ctx)?,
            download: stream(&ctx)?,
            ctx,
        };
        Ok(Self {
            device,
            idle: Vec::new(),
            in_flight: VecDeque::new(),
            queued: VecDeque::new(),
        })
    }

    pub fn is_available() -> bool {
        CudaContext::new(0).is_ok()
    }

    /// Candidates for every layout in the batch, with no other batch submitted.
    pub fn scan(&mut self, batch: JobBatch) -> Result<Vec<Candidate>, GpuError> {
        assert!(self.queued.is_empty(), "scan waits for its own batch only");
        self.submit(batch)?;
        Ok(self.finish()?.map(|(_, found)| found).unwrap_or_default())
    }

    /// Queues a batch for scanning and starts its first launches if the device has room.
    pub fn submit(&mut self, batch: JobBatch) -> Result<(), GpuError> {
        self.queued.push_back(Queued {
            batch,
            next: 0,
            in_flight: 0,
            found: Vec::new(),
        });
        self.fill()
    }

    /// The oldest submitted batch and its candidates, once all its launches are done.
    pub fn finish(&mut self) -> Result<Option<(JobBatch, Vec<Candidate>)>, GpuError> {
        loop {
            let Some(oldest) = self.queued.front_mut() else {
                return Ok(None);
            };
            if oldest.in_flight == 0 && oldest.next == oldest.batch.len() {
                let done = self.queued.pop_front().map(|q| (q.batch, q.found));
                return Ok(done);
            }
            // Launches start in submission order, so the oldest in flight is the oldest batch's
            #[expect(clippy::expect_used, reason = "queue invariant")]
            let launch = self
                .in_flight
                .pop_front()
                .expect("a batch with jobs left has a launch in flight");
            let slot = self
                .device
                .complete(&oldest.batch, launch, &mut oldest.found)?;
            oldest.in_flight -= 1;
            self.idle.push(slot);
            self.fill()?;
        }
    }

    /// Enqueues launches of the queued batches until `IN_FLIGHT` are on the device.
    fn fill(&mut self) -> Result<(), GpuError> {
        while self.in_flight.len() < IN_FLIGHT {
            let Some(queued) = self.queued.iter_mut().find(|q| q.next < q.batch.len()) else {
                break;
            };
            let start = queued.next;
            let end = launch_end(&queued.batch.low48, start);
            let slot = match self.idle.pop() {
                Some(slot) => slot,
                None => self.device.new_slot()?,
            };
            let launch = self.device.enqueue(&queued.batch, start, end, slot)?;
            queued.next = end;
            queued.in_flight += 1;
            self.in_flight.push_back(launch);
        }
        Ok(())
    }
}

impl Device {
    fn new_slot(&self) -> Result<Slot, GpuError> {
        let allocating = gpu_error::Device {
            doing: "allocating launch buffers",
        };
        let hits = MAX_HITS as usize;
        let pinned = |len| {
            // SAFETY: a download fills the buffer before it is read
            unsafe { self.ctx.alloc_pinned_with_flags::<u32>(len, 0) }.context(allocating)
        };
        Ok(Slot {
            seed_m: self.compute.null().context(allocating)?,
            seed_n: self.compute.null().context(allocating)?,
            hit_count: self.compute.alloc_zeros(1).context(allocating)?,
            hit_job: self.compute.alloc_zeros(hits).context(allocating)?,
            hit_high: self.compute.alloc_zeros(hits).context(allocating)?,
            host_count: pinned(1)?,
            host_job: pinned(hits)?,
            host_high: pinned(hits)?,
        })
    }

    /// Uploads jobs `start..end` and the seeds they belong to.
    fn upload_inputs(
        &self,
        batch: &JobBatch,
        start: usize,
        end: usize,
    ) -> Result<Inputs, GpuError> {
        let req_lo = batch.req_start[start] as usize;
        let req_hi = batch.req_start[end] as usize;
        let starts: Vec<u32> = batch.req_start[start..=end]
            .iter()
            .map(|s| s - req_lo as u32)
            .collect();
        let (seeds, slots) = seed_slots(&batch.low48[start..end]);
        let (offsets, jump_index) = jump_slots(&batch.req_offset[req_lo..req_hi]);
        let jump_words: Vec<u64> = offsets
            .iter()
            .flat_map(|&draws| Jump::cached(draws).words().collect::<Vec<_>>())
            .collect();

        let upload = gpu_error::Device {
            doing: "uploading layouts",
        };
        let inputs = Inputs {
            seeds: self.upload.clone_htod(&seeds).context(upload)?,
            low48: self
                .upload
                .clone_htod(&batch.low48[start..end])
                .context(upload)?,
            job_slot: self.upload.clone_htod(&slots).context(upload)?,
            req_start: self.upload.clone_htod(&starts).context(upload)?,
            block_x: self
                .upload
                .clone_htod(&batch.req_block_x[req_lo..req_hi])
                .context(upload)?,
            block_z: self
                .upload
                .clone_htod(&batch.req_block_z[req_lo..req_hi])
                .context(upload)?,
            mask: self
                .upload
                .clone_htod(&batch.req_mask[req_lo..req_hi])
                .context(upload)?,
            req_jump: self.upload.clone_htod(&jump_index).context(upload)?,
            jump_cols: self.upload.clone_htod(&jump_words).context(upload)?,
        };
        Ok(inputs)
    }

    /// Uploads jobs `start..end`, then enqueues their seed tables, scan and hit download.
    fn enqueue(
        &self,
        batch: &JobBatch,
        start: usize,
        end: usize,
        mut slot: Slot,
    ) -> Result<Launch, GpuError> {
        let inputs = self.upload_inputs(batch, start, end)?;
        let seeds = inputs.seeds.len();
        let table_len = seeds * HIGH_VALUES as usize;
        if slot.seed_m.len() < table_len {
            let capacity = seeds.next_power_of_two() * HIGH_VALUES as usize;
            let allocating = gpu_error::Device {
                doing: "allocating seed tables",
            };
            // SAFETY: the seed kernel below writes every entry a scan of `seeds` reads
            unsafe {
                slot.seed_m = self.compute.alloc(capacity).context(allocating)?;
                slot.seed_n = self.compute.alloc(capacity).context(allocating)?;
            }
        }
        let launching = |doing| gpu_error::Device { doing };
        self.compute
            .memset_zeros(&mut slot.hit_count)
            .context(launching("clearing the hit count"))?;
        let seed_config = LaunchConfig {
            grid_dim: (HIGH_VALUES / SEED_THREADS, seeds as u32, 1),
            block_dim: (SEED_THREADS, 1, 1),
            shared_mem_bytes: 0,
        };
        // SAFETY: the tables hold at least seeds * 65,536 entries, one per (block.y, thread) pair
        unsafe {
            self.compute
                .launch_builder(&self.seed_kernel)
                .arg(&inputs.seeds)
                .arg(&mut slot.seed_m)
                .arg(&mut slot.seed_n)
                .launch(seed_config)
                .context(launching("launching the seed kernel"))?;
        }
        let config = LaunchConfig {
            grid_dim: ((end - start) as u32, 1, 1),
            block_dim: (THREADS_PER_BLOCK, 1, 1),
            shared_mem_bytes: SHARED_BYTES,
        };
        let max_hits = MAX_HITS;
        unsafe {
            self.compute
                .launch_builder(&self.scan_kernel)
                .arg(&inputs.low48)
                .arg(&inputs.job_slot)
                .arg(&slot.seed_m)
                .arg(&slot.seed_n)
                .arg(&inputs.req_start)
                .arg(&inputs.block_x)
                .arg(&inputs.block_z)
                .arg(&inputs.mask)
                .arg(&inputs.req_jump)
                .arg(&inputs.jump_cols)
                .arg(&mut slot.hit_count)
                .arg(&mut slot.hit_job)
                .arg(&mut slot.hit_high)
                .arg(&max_hits)
                .launch(config)
                .context(launching("launching the scan kernel"))?;
        }
        let download = launching("downloading hits");
        self.download
            .memcpy_dtoh(&slot.hit_count, &mut slot.host_count)
            .context(download)?;
        self.download
            .memcpy_dtoh(&slot.hit_job, &mut slot.host_job)
            .context(download)?;
        self.download
            .memcpy_dtoh(&slot.hit_high, &mut slot.host_high)
            .context(download)?;
        Ok(Launch {
            start,
            end,
            slot,
            _inputs: inputs,
        })
    }

    /// Waits for a launch and adds its candidates to `out`; a launch whose hits overflow is
    /// rescanned in halves. Returns the launch's buffers for reuse.
    fn complete(
        &self,
        batch: &JobBatch,
        launch: Launch,
        out: &mut Vec<Candidate>,
    ) -> Result<Slot, GpuError> {
        let Launch {
            start, end, slot, ..
        } = launch;
        let download = gpu_error::Device {
            doing: "downloading hits",
        };
        // The pinned buffers' events block the thread instead of spinning
        let count = slot.host_count.as_slice().context(download)?[0];
        if count > MAX_HITS {
            // One layout hits at most 65,536 times, so halving always ends
            let mid = start + (end - start) / 2;
            let slot = self.complete(batch, self.enqueue(batch, start, mid, slot)?, out)?;
            return self.complete(batch, self.enqueue(batch, mid, end, slot)?, out);
        }
        let count = count as usize;
        if count > 0 {
            let jobs = slot.host_job.as_slice().context(download)?;
            let highs = slot.host_high.as_slice().context(download)?;
            out.extend(hit_candidates(
                &batch.meta[start..end],
                &jobs[..count],
                &highs[..count],
            ));
        }
        Ok(slot)
    }
}

/// Candidates for hits, given each hit's job index within `meta` and its upper 16 seed bits.
///
/// A job often hits many times, so its frames are generated once.
fn hit_candidates(meta: &[JobMeta], jobs: &[u32], highs: &[u32]) -> Vec<Candidate> {
    let mut frames: HashMap<u32, Vec<(i32, i32, i32)>> = HashMap::new();
    jobs.iter()
        .zip(highs)
        .map(|(&job, &high)| {
            let meta = &meta[job as usize];
            Candidate {
                world_seed: ((u64::from(high) << 48) | meta.low48) as i64,
                stronghold_index: meta.stronghold_index,
                chunk_x: meta.chunk_x,
                chunk_z: meta.chunk_z,
                frames: frames.entry(job).or_insert_with(|| meta.frames()).clone(),
            }
        })
        .collect()
}

/// The end of the launch starting at job `start`, within both per-launch limits.
fn launch_end(job_low48: &[u64], start: usize) -> usize {
    let mut seeds = 0;
    let limit = (start + MAX_JOBS_PER_LAUNCH).min(job_low48.len());
    for end in start..limit {
        if end == start || job_low48[end] != job_low48[end - 1] {
            if seeds == MAX_SEEDS_PER_LAUNCH {
                return end;
            }
            seeds += 1;
        }
    }
    limit
}

/// Distinct draw offsets of a launch's requirements, and each requirement's index into them.
///
/// A launch of 32,768 layouts holds about 50,000 requirements but only about 1,400 distinct
/// offsets, so each jump matrix is uploaded once and requirements refer to it by index.
fn jump_slots(req_offset: &[u32]) -> (Vec<u32>, Vec<u32>) {
    let mut offsets = Vec::new();
    let mut seen = HashMap::new();
    let slots = req_offset
        .iter()
        .map(|&draws| {
            *seen.entry(draws).or_insert_with(|| {
                offsets.push(draws);
                (offsets.len() - 1) as u32
            })
        })
        .collect();
    (offsets, slots)
}

/// Distinct low-48-bit seeds of consecutive jobs, and each job's index into them.
fn seed_slots(job_low48: &[u64]) -> (Vec<u64>, Vec<u32>) {
    let mut seeds: Vec<u64> = Vec::new();
    let slots = job_low48
        .iter()
        .map(|&low48| {
            if seeds.last() != Some(&low48) {
                seeds.push(low48);
            }
            (seeds.len() - 1) as u32
        })
        .collect();
    (seeds, slots)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::biome::MAX_PICK;
    use crate::portal_scan::{LOW_BITS, scan_low48_eyes};
    use assert2::assert;

    fn sorted(mut v: Vec<Candidate>) -> Vec<(i64, usize)> {
        v.sort_by_key(|c| (c.world_seed, c.stronghold_index));
        v.into_iter()
            .map(|c| (c.world_seed, c.stronghold_index))
            .collect()
    }

    #[test]
    fn launches_split_at_the_seed_limit_and_keep_a_seed_whole() {
        let seeds = MAX_SEEDS_PER_LAUNCH as u64 + 44;
        let jobs: Vec<u64> = (0..seeds).flat_map(|low48| [low48; 3]).collect();
        assert!(launch_end(&jobs, 0) == MAX_SEEDS_PER_LAUNCH * 3);
        assert!(launch_end(&jobs, MAX_SEEDS_PER_LAUNCH * 3) == jobs.len());
        let (seeds, slots) = seed_slots(&jobs[3..9]);
        assert!(seeds == vec![1, 2]);
        assert!(slots == vec![0, 0, 0, 1, 1, 1]);
    }

    #[test]
    fn a_launch_uploads_each_draw_offset_once() {
        let (offsets, slots) = jump_slots(&[760, 802, 760, 1500, 802]);
        assert!(offsets == vec![760, 802, 1500]);
        assert!(slots == vec![0, 1, 0, 2, 1]);
    }

    fn assert_gpu_matches_cpu(eyes: u32) -> usize {
        let mut scanner = GpuScanner::new().expect("CUDA device");
        let mut batch = JobBatch::default();
        let mut cpu = Vec::new();
        for low48 in 0..6 {
            batch.push_low48(low48, eyes, MAX_PICK);
            cpu.extend(scan_low48_eyes(low48, eyes, MAX_PICK).0);
        }
        let gpu = scanner.scan(batch).unwrap();
        let hits = cpu.len();
        assert!(hits > 0);
        assert!(sorted(gpu) == sorted(cpu));
        hits
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_matches_cpu_on_relaxed_scan() {
        assert_gpu_matches_cpu(5);
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_recovers_the_known_twelve_eye_seed() {
        const KNOWN_SEED: i64 = -4009611042014201934;
        let mut scanner = GpuScanner::new().expect("CUDA device");
        let mut batch = JobBatch::default();
        batch.push_low48(KNOWN_SEED as u64 & ((1 << LOW_BITS) - 1), 12, MAX_PICK);
        assert!(sorted(scanner.scan(batch).unwrap()) == vec![(KNOWN_SEED, 0)]);
    }

    #[test]
    #[ignore = "needs a CUDA device"]
    fn gpu_keeps_every_hit_when_a_launch_overflows() {
        let hits = assert_gpu_matches_cpu(2);
        assert!(
            hits > MAX_HITS as usize,
            "only {hits} hits; the launch never overflowed"
        );
    }
}
