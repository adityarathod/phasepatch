// macOS process memory reading using mach directly

use std::mem;
use sysinfo::{ProcessesToUpdate, System};

use crate::memory::{MemoryReadError, MemoryReadErrorType};

// Mach kernel types
type MachPort = u32;
type KernReturn = i32;
type MachVmAddress = u64;
type MachVmSize = u64;

type Natural = u32;
const TASK_DYLD_INFO: u32 = 17;
const TASK_DYLD_INFO_COUNT: u32 =
    (mem::size_of::<TaskDyldInfo>() / mem::size_of::<Natural>()) as u32;

#[repr(C)]
struct TaskDyldInfo {
    all_image_info_addr: u64,
    all_image_info_size: u64,
    all_image_info_format: i32,
}

// External mach functions
extern "C" {
    fn mach_task_self() -> MachPort;
    fn mach_port_deallocate(task: MachPort, name: MachPort) -> KernReturn;
    fn task_for_pid(target_tport: MachPort, pid: i32, t: *mut MachPort) -> KernReturn;
    fn task_info(
        target_task: MachPort,
        flavor: u32,
        task_info_out: *mut TaskDyldInfo,
        task_info_count: *mut u32,
    ) -> KernReturn;
    fn mach_vm_read_overwrite(
        target_task: MachPort,
        address: MachVmAddress,
        size: MachVmSize,
        data: MachVmAddress,
        out_size: *mut MachVmSize,
    ) -> KernReturn;
}

// Re-export types for compatibility
pub type Pid = i32;

#[derive(Clone, Copy)]
pub struct ProcessHandle {
    task: MachPort,
}

#[derive(Debug, Clone, PartialEq)]
pub enum MemoryError {
    ProcessNotFound,
    TaskAccessDenied { pid: Pid, mach_error: KernReturn },
    BaseAddressFailed(String),
}

impl std::fmt::Display for MemoryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            MemoryError::ProcessNotFound => write!(f, "Process not found"),
            MemoryError::TaskAccessDenied { pid, mach_error } => write!(
                f,
                "Task access denied for PID {pid} (mach error {mach_error}); re-sign Rekordbox with get-task-allow (./resign_rekordbox.sh) or run with elevated permissions"
            ),
            MemoryError::BaseAddressFailed(msg) => write!(f, "Failed to discover base address: {msg}"),
        }
    }
}

impl From<MemoryError> for MemoryReadError {
    fn from(e: MemoryError) -> Self {
        let error_type = match e {
            MemoryError::ProcessNotFound => MemoryReadErrorType::ProcessNotFound,
            MemoryError::TaskAccessDenied { .. } => MemoryReadErrorType::ReadMemoryFailed,
            MemoryError::BaseAddressFailed(_) => MemoryReadErrorType::SnapshotFailed,
        };
        MemoryReadError {
            pointer: None,
            address: 0,
            detail: Some(e.to_string()),
            error_type,
        }
    }
}

pub struct MacMemory {
    pub process_handle: ProcessHandle,
    pub base_address: usize,
    pub source_build: Option<String>,
}

impl Drop for MacMemory {
    fn drop(&mut self) {
        if self.process_handle.task != 0 {
            unsafe {
                mach_port_deallocate(mach_task_self(), self.process_handle.task);
            }
            self.process_handle.task = 0;
        }
    }
}

impl MacMemory {
    pub fn new() -> Result<MacMemory, MemoryReadError> {
        Ok(MacMemory::from_process_name("rekordbox")?)
    }

    /// Find a process by name and get its handle.
    /// Process name should be something like "rekordbox" or "Rekordbox".
    pub fn from_process_name(name: &str) -> Result<Self, MemoryError> {
        let mut sys = System::new();
        sys.refresh_processes(ProcessesToUpdate::All, true);

        // Find process by name (case insensitive)
        // Prefer exact match to avoid matching helper processes like "rekordboxAgent"
        let name_lower = name.to_lowercase();
        let process = sys
            .processes()
            .values()
            .find(|p| {
                p.name()
                    .to_str()
                    .map(|s| {
                        let pname = s.to_lowercase();
                        // Exact match or ends with the name (to match "/MacOS/rekordbox")
                        pname == name_lower || pname.ends_with(&format!("/{name_lower}"))
                    })
                    .unwrap_or(false)
            })
            .ok_or(MemoryError::ProcessNotFound)?;

        let pid = process.pid().as_u32() as Pid;
        // Read the actual attached process's bundle metadata once, outside the timing loop.
        let source_build = process
            .exe()
            .and_then(|exe| exe.parent()?.parent())
            .and_then(|contents| {
                let plist = contents.join("Info.plist");
                let result = std::process::Command::new("/usr/bin/plutil")
                    .args(["-extract", "CFBundleVersion", "raw", "-o", "-"])
                    .arg(plist)
                    .output()
                    .ok()?;
                if !result.status.success() {
                    return None;
                }
                let version = String::from_utf8(result.stdout).ok()?.trim().to_string();
                if version.is_empty() {
                    None
                } else {
                    Some(version)
                }
            });

        // Get task port for the process using task_for_pid
        let mut task: MachPort = 0;
        let result = unsafe { task_for_pid(mach_task_self(), pid, &mut task as *mut MachPort) };

        if result != 0 {
            return Err(MemoryError::TaskAccessDenied {
                pid,
                mach_error: result,
            });
        }

        // Use TASK_DYLD_INFO to find the main binary's load address
        // without suspending the process (unlike vmmap)
        let base_address = match MacMemory::discover_base_address(task) {
            Ok(addr) => addr,
            Err(e) => {
                if task != 0 {
                    unsafe {
                        mach_port_deallocate(mach_task_self(), task);
                    }
                }
                return Err(e);
            }
        };

        Ok(MacMemory {
            process_handle: ProcessHandle { task },
            base_address,
            source_build,
        })
    }

    /// Discover the base address of the main binary via TASK_DYLD_INFO.
    /// Reads the dyld image list from the target process to find the
    /// first loaded image (the main executable) and returns its load address.
    fn discover_base_address(task: MachPort) -> Result<usize, MemoryError> {
        // 1. Get dyld_all_image_infos address from the task
        let mut dyld_info: TaskDyldInfo = unsafe { mem::zeroed() };
        let mut count = TASK_DYLD_INFO_COUNT;
        let result = unsafe { task_info(task, TASK_DYLD_INFO, &mut dyld_info, &mut count) };
        if result != 0 {
            return Err(MemoryError::BaseAddressFailed(format!(
                "task_info failed (mach error {result})"
            )));
        }

        let info_addr = dyld_info.all_image_info_addr;

        // 2. Read dyld_all_image_infos from the target process
        //    Layout: version (u32), infoArrayCount (u32), infoArray (u64 pointer)
        let mut header = [0u8; 16];
        let mut read_size: MachVmSize = 16;
        let result = unsafe {
            mach_vm_read_overwrite(
                task,
                info_addr,
                16,
                header.as_mut_ptr() as MachVmAddress,
                &mut read_size,
            )
        };
        if result != 0 {
            return Err(MemoryError::BaseAddressFailed(format!(
                "failed to read dyld_all_image_infos (mach error {result})"
            )));
        }

        let info_array_ptr = u64::from_ne_bytes(header[8..16].try_into().unwrap());

        // 3. Read the first dyld_image_info entry
        //    Layout: imageLoadAddress (u64), imageFilePath (u64), imageFileModDate (u64)
        let mut first_entry = [0u8; 8];
        read_size = 8;
        let result = unsafe {
            mach_vm_read_overwrite(
                task,
                info_array_ptr,
                8,
                first_entry.as_mut_ptr() as MachVmAddress,
                &mut read_size,
            )
        };
        if result != 0 {
            return Err(MemoryError::BaseAddressFailed(format!(
                "failed to read dyld image info (mach error {result})"
            )));
        }

        let base = u64::from_ne_bytes(first_entry) as usize;
        Ok(base)
    }
}

impl MacMemory {
    /// Read a value of type T from the process at the given address using mach_vm_read_overwrite
    pub fn read<T>(&self, address: usize) -> Result<T, MemoryReadError> {
        let mut value: T = unsafe { mem::zeroed() };
        let size = mem::size_of::<T>();
        let mut read_size: MachVmSize = size as MachVmSize;

        let result = unsafe {
            mach_vm_read_overwrite(
                self.process_handle.task,
                address as MachVmAddress,
                size as MachVmSize,
                &mut value as *mut T as MachVmAddress,
                &mut read_size,
            )
        };

        if result != 0 {
            return Err(MemoryReadError {
                pointer: None,
                address,
                detail: Some(format!("mach error: {result}")),
                error_type: MemoryReadErrorType::ReadMemoryFailed,
            });
        }

        Ok(value)
    }
}
