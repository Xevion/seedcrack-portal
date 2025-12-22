//! Unified backend selection for both portal search and reverse lookup

use crate::cli::OutputMode;
use crate::cpu::CpuSearcher;
use crate::gpu::CudaSearcher;
use crate::reverse_cpu::CpuReverseSearcher;
use crate::reverse_gpu::CudaReverseSearcher;
use crate::reverse_searcher::ReverseSearcher;
use crate::searcher::SeedSearcher;

/// Generic backend selector for searchers
pub struct BackendSelector {
    force_cpu: bool,
    force_gpu: bool,
    threads: Option<usize>,
    output_mode: OutputMode,
}

impl BackendSelector {
    pub fn new(
        force_cpu: bool,
        force_gpu: bool,
        threads: Option<usize>,
        output_mode: OutputMode,
    ) -> Self {
        Self {
            force_cpu,
            force_gpu,
            threads,
            output_mode,
        }
    }

    /// Select portal seed searcher (forward search)
    pub fn select_portal_searcher(&self) -> Result<Box<dyn SeedSearcher>, String> {
        if self.force_gpu {
            if !CudaSearcher::is_available() {
                return Err(Self::cuda_not_available_error());
            }
            return Ok(Box::new(CudaSearcher::new()?));
        }

        if self.force_cpu {
            return Ok(Box::new(CpuSearcher::with_threads(self.threads)?));
        }

        // Auto-detect: prefer GPU if available
        if CudaSearcher::is_available() {
            self.print_auto_detect_message("GPU");
            Ok(Box::new(CudaSearcher::new()?))
        } else {
            self.print_auto_detect_message("CPU");
            Ok(Box::new(CpuSearcher::with_threads(self.threads)?))
        }
    }

    /// Select reverse lookup searcher
    pub fn select_reverse_searcher(&self) -> Result<Box<dyn ReverseSearcher>, String> {
        if self.force_gpu {
            if !CudaReverseSearcher::is_available() {
                return Err(Self::cuda_not_available_error());
            }
            return Ok(Box::new(CudaReverseSearcher::new()?));
        }

        if self.force_cpu {
            return Ok(Box::new(CpuReverseSearcher::with_threads(self.threads)?));
        }

        // Auto-detect: prefer GPU if available
        if CudaReverseSearcher::is_available() {
            self.print_auto_detect_message("GPU");
            Ok(Box::new(CudaReverseSearcher::new()?))
        } else {
            self.print_auto_detect_message("CPU");
            Ok(Box::new(CpuReverseSearcher::with_threads(self.threads)?))
        }
    }

    fn print_auto_detect_message(&self, backend: &str) {
        if self.output_mode != OutputMode::Quiet && self.output_mode != OutputMode::Json {
            match backend {
                "GPU" => {
                    eprintln!("Auto-detected CUDA GPU, using GPU mode");
                    eprintln!("  (use --cpu to force CPU mode)\n");
                }
                "CPU" => {
                    if self.threads.is_none() {
                        eprintln!("No CUDA GPU detected, using CPU mode\n");
                    }
                }
                _ => {}
            }
        }
    }

    fn cuda_not_available_error() -> String {
        "GPU mode requested but CUDA is not available\n\n\
        Troubleshooting:\n  \
        • Install NVIDIA GPU drivers: https://www.nvidia.com/drivers\n  \
        • Verify CUDA installation: nvidia-smi\n  \
        • Use CPU mode instead: --cpu"
            .to_string()
    }
}
