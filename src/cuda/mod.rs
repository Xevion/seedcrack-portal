//! CUDA utilities for managing GPU resources and buffers

use cudarc::driver::{CudaContext, CudaSlice};
use std::sync::{Arc, Mutex};

// CudaDevice is not exported by cudarc - use CudaContext directly

/// Manages CUDA result buffers with automatic capacity handling
pub struct CudaResultBuffer<T: cudarc::driver::DeviceRepr> {
    pub buffer: Mutex<CudaSlice<T>>,
    pub count: Mutex<CudaSlice<u32>>,
    pub capacity: usize,
    context: Arc<CudaContext>,
}

impl<T: cudarc::driver::DeviceRepr> CudaResultBuffer<T> {
    /// Create a new result buffer with the given capacity
    pub fn new(context: Arc<CudaContext>, capacity: usize) -> Result<Self, String> {
        // Using CudaContext methods requires the DeviceCopy trait
        // For now, we'll mark this as unimplemented - actual implementation
        // would need to use the correct cudarc API
        let _ = (context, capacity);
        Err("CudaBuffers::new not yet implemented with correct cudarc API".to_string())
    }

    /// Reset the result count to zero
    pub fn reset(&self) -> Result<(), String> {
        let _count = self.count.lock().unwrap();
        // Placeholder - requires correct cudarc API
        Err("CudaBuffers::reset not yet implemented".to_string())
    }

    /// Read results from GPU memory
    pub fn read_results(&self) -> Result<Vec<T>, String> {
        let _count = self.count.lock().unwrap();
        let _buffer = self.buffer.lock().unwrap();
        // Placeholder - requires correct cudarc API
        Err("CudaBuffers::read_results not yet implemented".to_string())
    }

    /// Get the capacity of this buffer
    pub fn capacity(&self) -> usize {
        self.capacity
    }
}

/// CUDA device manager with auto-selection
pub struct CudaDeviceManager;

impl CudaDeviceManager {
    /// Check if CUDA is available on the system
    pub fn is_available() -> bool {
        CudaContext::new(0).is_ok()
    }

    /// Get the number of available CUDA devices
    pub fn device_count() -> usize {
        let mut count = 0;
        while CudaContext::new(count).is_ok() {
            count += 1;
        }
        count
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cuda_availability() {
        let available = CudaDeviceManager::is_available();
        println!("CUDA available: {}", available);
    }

    #[test]
    #[ignore] // Only run when GPU is available
    fn test_result_buffer() {
        if !CudaDeviceManager::is_available() {
            println!("Skipping GPU test - no CUDA device available");
            return;
        }

        let ctx = CudaContext::new(0).unwrap();
        let buffer = CudaResultBuffer::<i64>::new(Arc::new(ctx), 100);
        
        // Currently returns error as implementation is placeholder
        assert!(buffer.is_err());
    }
}
