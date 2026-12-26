use std::fs::File;
use std::io;
use std::path::Path;

/// Zero-dependency cross-platform read-only memory-mapped file.
/// Backed by `CreateFileMappingW + MapViewOfFile` on Windows and `mmap` on Unix.
/// Pages are demand-loaded by the OS into shared page cache and do not inflate Private Working Set RAM.
pub struct MmapFile {
    ptr: *const u8,
    len: usize,
    #[cfg(windows)]
    mapping: *mut std::ffi::c_void,
    _file: File,
}

// Read-only memory mapping is immutable and safe to share across threads.
unsafe impl Send for MmapFile {}
unsafe impl Sync for MmapFile {}

impl std::fmt::Debug for MmapFile {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MmapFile")
            .field("len", &self.len)
            .finish()
    }
}

impl MmapFile {
    pub fn open(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let len = file.metadata()?.len() as usize;
        if len == 0 {
            return Ok(Self {
                ptr: std::ptr::NonNull::dangling().as_ptr(),
                len: 0,
                #[cfg(windows)]
                mapping: std::ptr::null_mut(),
                _file: file,
            });
        }

        #[cfg(windows)]
        {
            use std::ffi::c_void;
            use std::os::windows::io::AsRawHandle;

            const PAGE_READONLY: u32 = 0x02;
            const FILE_MAP_READ: u32 = 0x0004;

            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn CreateFileMappingW(
                    h_file: *mut c_void,
                    lp_attributes: *const c_void,
                    fl_protect: u32,
                    dw_max_size_high: u32,
                    dw_max_size_low: u32,
                    lp_name: *const u16,
                ) -> *mut c_void;
                fn MapViewOfFile(
                    h_file_mapping_object: *mut c_void,
                    dw_desired_access: u32,
                    dw_file_offset_high: u32,
                    dw_file_offset_low: u32,
                    dw_number_of_bytes_to_map: usize,
                ) -> *mut c_void;
                fn CloseHandle(h_object: *mut c_void) -> i32;
            }

            let raw_handle = file.as_raw_handle();
            let mapping = unsafe {
                CreateFileMappingW(
                    raw_handle,
                    std::ptr::null(),
                    PAGE_READONLY,
                    0,
                    0,
                    std::ptr::null(),
                )
            };
            if mapping.is_null() {
                return Err(io::Error::last_os_error());
            }

            let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
            if view.is_null() {
                let err = io::Error::last_os_error();
                unsafe {
                    CloseHandle(mapping);
                }
                return Err(err);
            }

            Ok(Self {
                ptr: view as *const u8,
                len,
                mapping,
                _file: file,
            })
        }

        #[cfg(unix)]
        {
            use std::ffi::c_void;
            use std::os::unix::io::AsRawFd;

            const PROT_READ: i32 = 1;
            const MAP_PRIVATE: i32 = 2;
            const MAP_FAILED: *mut c_void = !0usize as *mut c_void;

            unsafe extern "C" {
                fn mmap(
                    addr: *mut c_void,
                    length: usize,
                    prot: i32,
                    flags: i32,
                    fd: i32,
                    offset: i64,
                ) -> *mut c_void;
            }

            let view = unsafe {
                mmap(
                    std::ptr::null_mut(),
                    len,
                    PROT_READ,
                    MAP_PRIVATE,
                    file.as_raw_fd(),
                    0,
                )
            };
            if view == MAP_FAILED {
                return Err(io::Error::last_os_error());
            }

            Ok(Self {
                ptr: view as *const u8,
                len,
                _file: file,
            })
        }
    }

    #[inline]
    pub fn as_bytes(&self) -> &[u8] {
        if self.len == 0 {
            &[]
        } else {
            unsafe { std::slice::from_raw_parts(self.ptr, self.len) }
        }
    }

    #[inline]
    pub fn len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

impl Drop for MmapFile {
    fn drop(&mut self) {
        if self.len == 0 {
            return;
        }
        #[cfg(windows)]
        {
            use std::ffi::c_void;
            #[link(name = "kernel32")]
            unsafe extern "system" {
                fn UnmapViewOfFile(lp_base_address: *const c_void) -> i32;
                fn CloseHandle(h_object: *mut c_void) -> i32;
            }
            unsafe {
                if !self.ptr.is_null() {
                    UnmapViewOfFile(self.ptr as *const c_void);
                }
                if !self.mapping.is_null() {
                    CloseHandle(self.mapping);
                }
            }
        }
        #[cfg(unix)]
        {
            use std::ffi::c_void;
            unsafe extern "C" {
                fn munmap(addr: *mut c_void, length: usize) -> i32;
            }
            unsafe {
                if !self.ptr.is_null() {
                    munmap(self.ptr as *mut c_void, self.len);
                }
            }
        }
    }
}
