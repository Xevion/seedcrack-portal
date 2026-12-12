//! CUDA backend for the portal scan: one block checks a slice of the 65,536 upper-bit values
//! of one stronghold layout.

use std::collections::HashMap;
use std::sync::Arc;

use cudarc::driver::{
    CudaContext, CudaModule, CudaSlice, CudaStream, DriverError, LaunchConfig, PushKernelArg,
};
use cudarc::nvrtc::CompileError;
use snafu::{ResultExt, Snafu};

use crate::eye_scan::jump_requirements;
use crate::portal_scan::Candidate;
use crate::stronghold::generate_stronghold_positions;
use crate::stronghold_gen::{
    generate_stronghold, generate_stronghold_prefix, portal_eye_requirements,
    portal_frame_positions,
};

const MAX_REQS_PER_JOB: usize = 4;
const HIGH_VALUES: u32 = 1 << 16;
const VALUES_PER_BLOCK: u32 = 8192;
const THREADS_PER_BLOCK: u32 = 512;
const MAX_HITS: u32 = 1 << 16;
const MAX_JOBS_PER_LAUNCH: usize = 65_535;
/// Low-48-bit seeds per launch; each needs a 1 MiB `m`/`n` table on the device.
const MAX_SEEDS_PER_LAUNCH: usize = 256;
const SEED_THREADS: u32 = 256;

const SCAN_KERNEL: &str = r#"
typedef unsigned long long u64;
typedef unsigned int u32;

__device__ __forceinline__ u64 rotl(u64 x, int k) { return (x << k) | (x >> (64 - k)); }

__device__ __forceinline__ u64 mix13(u64 z) {
    z = (z ^ (z >> 30)) * 0xBF58476D1CE4E5B9ULL;
    z = (z ^ (z >> 27)) * 0x94D049BB133111EBULL;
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

extern "C" __global__ void scan_kernel(
    const u64* job_low48,
    const u32* job_slot,
    const long long* seed_m,
    const long long* seed_n,
    const u32* job_req_start,
    const int* req_block_x,
    const int* req_block_z,
    const u32* req_mask,
    const u64* req_cols,
    u32* hit_count,
    u32* hit_job,
    u32* hit_high,
    u32 max_hits,
    u32 values_per_block)
{
    // [req][nibble 32][word 2][entry 16]: one word of a nibble's 16 entries spans the 32 banks
    extern __shared__ u64 tables[];

    const u32 job = blockIdx.y;
    const u64 low48 = job_low48[job];
    const u64 slot_base = (u64)job_slot[job] * 65536;
    const u32 first_req = job_req_start[job];
    const u32 nreq = job_req_start[job + 1] - first_req;

    for (u32 i = threadIdx.x; i < nreq * 32; i += blockDim.x) {
        const u32 r = i >> 5;
        const u32 nib = i & 31;
        const u64* cols = req_cols + (u64)(first_req + r) * 256;
        u64* table = tables + (u64)i * 32;
        table[0] = 0; table[16] = 0;
        for (int v = 1; v < 16; v++) {
            const int prev = v & (v - 1);
            const int bit = nib * 4 + (__ffs(v) - 1);
            table[v] = table[prev] ^ cols[bit * 2];
            table[16 + v] = table[16 + prev] ^ cols[bit * 2 + 1];
        }
    }
    __syncthreads();

    const u32 begin = blockIdx.x * values_per_block;
    for (u32 h = begin + threadIdx.x; h < begin + values_per_block; h += blockDim.x) {
        const long long seed = (long long)(((u64)h << 48) | low48);
        const long long m = seed_m[slot_base + h];
        const long long n = seed_n[slot_base + h];

        bool ok = true;
        for (u32 r = 0; r < nreq && ok; r++) {
            const long long decoration =
                ((long long)req_block_x[first_req + r] * m + (long long)req_block_z[first_req + r] * n) ^ seed;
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

            const u32 mask = req_mask[first_req + r];
            const int last = 31 - __clz(mask);
            for (int l = 0; l <= last; l++) {
                const u64 out = step(a, b);
                if (((mask >> l) & 1u) && ((float)(out >> 40) * 5.9604645E-8f) <= 0.9f) {
                    ok = false;
                    break;
                }
            }
        }

        if (ok) {
            const u32 idx = atomicAdd(hit_count, 1u);
            if (idx < max_hits) {
                hit_job[idx] = job;
                hit_high[idx] = h;
            }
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
    req_cols: Vec<u64>,
}

impl JobBatch {
    pub fn len(&self) -> usize {
        self.meta.len()
    }

    pub fn is_empty(&self) -> bool {
        self.meta.is_empty()
    }

    /// Layouts of every stronghold of one low-48-bit seed, requiring the first `eyes` frames.
    pub fn push_low48(&mut self, low48: u64, eyes: u32) {
        let required = ((1u32 << eyes) - 1) as u16;
        let seed = low48 as i64;
        for (index, pos) in generate_stronghold_positions(seed).into_iter().enumerate() {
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
                self.req_block_x.push(r.block_x);
                self.req_block_z.push(r.block_z);
                self.req_mask.push(u32::from(r.eye_mask));
                self.req_cols.extend(r.jump.words());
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
        self.req_cols.extend(other.req_cols);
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

pub struct GpuScanner {
    ctx: Arc<CudaContext>,
    module: Arc<CudaModule>,
}

impl GpuScanner {
    pub fn new() -> Result<Self, GpuError> {
        let ctx = CudaContext::new(0).context(gpu_error::Init)?;
        let ptx = cudarc::nvrtc::compile_ptx(SCAN_KERNEL).context(gpu_error::Compile)?;
        let module = ctx.load_module(ptx).context(gpu_error::Load)?;
        Ok(Self { ctx, module })
    }

    pub fn is_available() -> bool {
        CudaContext::new(0).is_ok()
    }

    /// Candidates for every layout in the batch; a launch whose hits overflow is rescanned in halves.
    pub fn scan(&self, batch: &JobBatch) -> Result<Vec<Candidate>, GpuError> {
        let mut out = Vec::new();
        let mut start = 0;
        while start < batch.len() {
            let end = launch_end(&batch.low48, start);
            self.scan_range(batch, start, end, &mut out)?;
            start = end;
        }
        Ok(out)
    }

    /// `m` and `n` of every world seed over `seeds`, indexed `slot * 65,536 + high`.
    fn seed_tables(
        &self,
        stream: &Arc<CudaStream>,
        seeds: &[u64],
    ) -> Result<(CudaSlice<i64>, CudaSlice<i64>), GpuError> {
        let device = |doing| gpu_error::Device { doing };
        let seed_low48 = stream
            .clone_htod(seeds)
            .context(device("uploading seeds"))?;
        let table_len = seeds.len() * HIGH_VALUES as usize;
        let mut seed_m = stream
            .alloc_zeros::<i64>(table_len)
            .context(device("allocating seed tables"))?;
        let mut seed_n = stream
            .alloc_zeros::<i64>(table_len)
            .context(device("allocating seed tables"))?;
        let seed_kernel = self
            .module
            .load_function("seed_kernel")
            .context(gpu_error::Load)?;
        let seed_config = LaunchConfig {
            grid_dim: (HIGH_VALUES / SEED_THREADS, seeds.len() as u32, 1),
            block_dim: (SEED_THREADS, 1, 1),
            shared_mem_bytes: 0,
        };
        // SAFETY: the tables hold seeds.len() * 65,536 entries, one per (block.y, thread) pair
        unsafe {
            stream
                .launch_builder(&seed_kernel)
                .arg(&seed_low48)
                .arg(&mut seed_m)
                .arg(&mut seed_n)
                .launch(seed_config)
                .context(gpu_error::Device {
                    doing: "launching the seed kernel",
                })?;
        }

        Ok((seed_m, seed_n))
    }

    fn scan_range(
        &self,
        batch: &JobBatch,
        start: usize,
        end: usize,
        out: &mut Vec<Candidate>,
    ) -> Result<(), GpuError> {
        let stream = self.ctx.default_stream();
        let req_lo = batch.req_start[start] as usize;
        let req_hi = batch.req_start[end] as usize;
        let starts: Vec<u32> = batch.req_start[start..=end]
            .iter()
            .map(|s| s - req_lo as u32)
            .collect();

        let upload = gpu_error::Device {
            doing: "uploading layouts",
        };
        let (seeds, slots) = seed_slots(&batch.low48[start..end]);
        let low48 = stream
            .clone_htod(&batch.low48[start..end])
            .context(upload)?;
        let job_slot = stream.clone_htod(&slots).context(upload)?;
        let req_start = stream.clone_htod(&starts).context(upload)?;
        let block_x = stream
            .clone_htod(&batch.req_block_x[req_lo..req_hi])
            .context(upload)?;
        let block_z = stream
            .clone_htod(&batch.req_block_z[req_lo..req_hi])
            .context(upload)?;
        let mask = stream
            .clone_htod(&batch.req_mask[req_lo..req_hi])
            .context(upload)?;
        let cols = stream
            .clone_htod(&batch.req_cols[req_lo * 256..req_hi * 256])
            .context(upload)?;
        let alloc = gpu_error::Device {
            doing: "allocating hit buffers",
        };
        let mut hit_count = stream.alloc_zeros::<u32>(1).context(alloc)?;
        let mut hit_job = stream
            .alloc_zeros::<u32>(MAX_HITS as usize)
            .context(alloc)?;
        let mut hit_high = stream
            .alloc_zeros::<u32>(MAX_HITS as usize)
            .context(alloc)?;
        let (seed_m, seed_n) = self.seed_tables(&stream, &seeds)?;

        let kernel = self
            .module
            .load_function("scan_kernel")
            .context(gpu_error::Load)?;
        let config = LaunchConfig {
            grid_dim: (HIGH_VALUES / VALUES_PER_BLOCK, (end - start) as u32, 1),
            block_dim: (THREADS_PER_BLOCK, 1, 1),
            shared_mem_bytes: (MAX_REQS_PER_JOB * 32 * 16 * 2 * 8) as u32,
        };
        let (max_hits, per_block) = (MAX_HITS, VALUES_PER_BLOCK);
        unsafe {
            stream
                .launch_builder(&kernel)
                .arg(&low48)
                .arg(&job_slot)
                .arg(&seed_m)
                .arg(&seed_n)
                .arg(&req_start)
                .arg(&block_x)
                .arg(&block_z)
                .arg(&mask)
                .arg(&cols)
                .arg(&mut hit_count)
                .arg(&mut hit_job)
                .arg(&mut hit_high)
                .arg(&max_hits)
                .arg(&per_block)
                .launch(config)
                .context(gpu_error::Device {
                    doing: "launching the scan kernel",
                })?;
        }

        let download = gpu_error::Device {
            doing: "downloading hits",
        };
        let count = stream.clone_dtoh(&hit_count).context(download)?[0];
        if count > MAX_HITS {
            // One layout hits at most 65,536 times, so halving always ends
            let mid = start + (end - start) / 2;
            self.scan_range(batch, start, mid, out)?;
            return self.scan_range(batch, mid, end, out);
        }
        let count = count as usize;
        if count == 0 {
            return Ok(());
        }
        let jobs = stream.clone_dtoh(&hit_job).context(download)?;
        let highs = stream.clone_dtoh(&hit_high).context(download)?;
        out.extend(hit_candidates(
            &batch.meta[start..end],
            &jobs[..count],
            &highs[..count],
        ));
        Ok(())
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
    use crate::portal_scan::scan_low48_eyes;
    use assert2::assert;

    fn sorted(mut v: Vec<Candidate>) -> Vec<(i64, usize)> {
        v.sort_by_key(|c| (c.world_seed, c.stronghold_index));
        v.into_iter()
            .map(|c| (c.world_seed, c.stronghold_index))
            .collect()
    }

    #[test]
    fn launches_split_at_the_seed_limit_and_keep_a_seed_whole() {
        let jobs: Vec<u64> = (0..300u64).flat_map(|low48| [low48; 3]).collect();
        assert!(launch_end(&jobs, 0) == MAX_SEEDS_PER_LAUNCH * 3);
        assert!(launch_end(&jobs, MAX_SEEDS_PER_LAUNCH * 3) == jobs.len());
        let (seeds, slots) = seed_slots(&jobs[3..9]);
        assert!(seeds == vec![1, 2]);
        assert!(slots == vec![0, 0, 0, 1, 1, 1]);
    }

    fn assert_gpu_matches_cpu(eyes: u32) -> usize {
        let scanner = GpuScanner::new().expect("CUDA device");
        let mut batch = JobBatch::default();
        let mut cpu = Vec::new();
        for low48 in 0..6 {
            batch.push_low48(low48, eyes);
            cpu.extend(scan_low48_eyes(low48, eyes));
        }
        let gpu = scanner.scan(&batch).unwrap();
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
    fn gpu_keeps_every_hit_when_a_launch_overflows() {
        let hits = assert_gpu_matches_cpu(2);
        assert!(
            hits > MAX_HITS as usize,
            "only {hits} hits; the launch never overflowed"
        );
    }
}
