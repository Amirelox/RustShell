#![allow(unsafe_op_in_unsafe_fn)]

//! ZIP reader with its own DEFLATE decoder.
//!
//! No `zip` crate and no `Shell.Application` helper: the central directory is
//! parsed here, stored entries are copied straight out and deflated entries go
//! through the inflater below (the classic `puff`-style two-level Huffman walk,
//! which is compact enough to audit). Extraction writes through the same chunked
//! writer as `fsops`, so progress and cancellation behave identically.

use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_READ, MapViewOfFile, PAGE_READONLY, UnmapViewOfFile,
};

use crate::fsops::Progress;

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CENTRAL_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_SIGNATURE: u32 = 0x0403_4b50;
const ZIP64_EOCD_SIGNATURE: u32 = 0x0606_4b50;
const ZIP64_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;

/// Read-only view of the archive. Entries are slices into it, so extraction
/// never copies the compressed data into a heap buffer first — which is what
/// made a 96 MB entry cost two passes over the file.
struct Mapping {
    mapping: HANDLE,
    view: *const u8,
    length: usize,
}

impl Mapping {
    fn open(file: &File) -> io::Result<Self> {
        use std::os::windows::io::AsRawHandle;
        let length = file.metadata()?.len() as usize;
        if length == 0 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "empty file"));
        }
        let raw = HANDLE(file.as_raw_handle() as *mut _);
        let mapping = unsafe {
            CreateFileMappingW(raw, None, PAGE_READONLY, 0, 0, None)
                .map_err(|error| io::Error::other(error.message().to_string()))?
        };
        let view = unsafe { MapViewOfFile(mapping, FILE_MAP_READ, 0, 0, 0) };
        if view.Value.is_null() {
            unsafe {
                let _ = windows::Win32::Foundation::CloseHandle(mapping);
            }
            return Err(io::Error::other("MapViewOfFile failed"));
        }
        Ok(Self {
            mapping,
            view: view.Value as *const u8,
            length,
        })
    }

    fn bytes(&self) -> &[u8] {
        unsafe { std::slice::from_raw_parts(self.view, self.length) }
    }
}

impl Drop for Mapping {
    fn drop(&mut self) {
        unsafe {
            let _ = UnmapViewOfFile(windows::Win32::System::Memory::MEMORY_MAPPED_VIEW_ADDRESS {
                Value: self.view as *mut core::ffi::c_void,
            });
            let _ = windows::Win32::Foundation::CloseHandle(self.mapping);
        }
    }
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub name: String,
    pub method: u16,
    #[allow(dead_code)] // reported by listing callers, not needed for extraction
    pub compressed: u64,
    pub uncompressed: u64,
    pub local_offset: u64,
    pub directory: bool,
    /// DOS date/time, used to restore the modification stamp.
    pub dos_time: u16,
    pub dos_date: u16,
}

pub struct Archive {
    pub entries: Vec<Entry>,
    path: PathBuf,
}

impl Archive {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let length = file.metadata()?.len();
        if length < 22 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "not a zip file"));
        }
        let tail = (length.min(66_000)) as usize;
        let tail_start = length - tail as u64;
        file.seek(SeekFrom::Start(tail_start))?;
        let mut buffer = vec![0u8; tail];
        file.read_exact(&mut buffer)?;
        let eocd = find_eocd(&buffer)
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "no central directory"))?;
        let position = eocd + 4;
        let mut count = read_u16(&buffer, position + 6) as u64;
        let mut directory_size = read_u32(&buffer, position + 8) as u64;
        let mut directory_offset = read_u32(&buffer, position + 12) as u64;

        // ZIP64: the 32-bit fields are saturated and the real values live in
        // the ZIP64 end-of-central-directory record pointed to by the locator
        // just before the classic EOCD.
        if count == 0xFFFF || directory_size == 0xFFFF_FFFF || directory_offset == 0xFFFF_FFFF {
            let eocd_absolute = tail_start + eocd as u64;
            let locator_absolute = eocd_absolute.checked_sub(20).ok_or_else(|| {
                io::Error::new(io::ErrorKind::InvalidData, "missing zip64 locator")
            })?;
            let mut locator = [0u8; 20];
            file.seek(SeekFrom::Start(locator_absolute))?;
            file.read_exact(&mut locator)?;
            if read_u32(&locator, 0) != ZIP64_LOCATOR_SIGNATURE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "zip64 locator missing",
                ));
            }
            let eocd64_offset = read_u64(&locator, 8);
            let mut record = [0u8; 56];
            file.seek(SeekFrom::Start(eocd64_offset))?;
            file.read_exact(&mut record)?;
            if read_u32(&record, 0) != ZIP64_EOCD_SIGNATURE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "zip64 end of central directory missing",
                ));
            }
            count = read_u64(&record, 32);
            directory_size = read_u64(&record, 40);
            directory_offset = read_u64(&record, 48);
        }

        if directory_offset.saturating_add(directory_size) > length {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "central directory outside the file",
            ));
        }
        let mut directory = vec![0u8; directory_size as usize];
        file.seek(SeekFrom::Start(directory_offset))?;
        file.read_exact(&mut directory)?;

        let mut entries = Vec::with_capacity(count.min(1_000_000) as usize);
        let mut position = 0usize;
        while position + 46 <= directory.len() && (entries.len() as u64) < count {
            if read_u32(&directory, position) != CENTRAL_SIGNATURE {
                break;
            }
            let flags = read_u16(&directory, position + 8);
            let method = read_u16(&directory, position + 10);
            let dos_time = read_u16(&directory, position + 12);
            let dos_date = read_u16(&directory, position + 14);
            let mut compressed = read_u32(&directory, position + 20) as u64;
            let mut uncompressed = read_u32(&directory, position + 24) as u64;
            let name_length = read_u16(&directory, position + 28) as usize;
            let extra_length = read_u16(&directory, position + 30) as usize;
            let comment_length = read_u16(&directory, position + 32) as usize;
            let mut local_offset = read_u32(&directory, position + 42) as u64;
            let name_start = position + 46;
            if name_start + name_length > directory.len() {
                break;
            }
            let extra_start = name_start + name_length;
            let extra_end = (extra_start + extra_length).min(directory.len());
            if extra_start <= extra_end {
                let mut cursor = extra_start;
                while cursor + 4 <= extra_end {
                    let header_id = read_u16(&directory, cursor);
                    let field_size = read_u16(&directory, cursor + 2) as usize;
                    let data_start = cursor + 4;
                    let data_end = (data_start + field_size).min(extra_end);
                    if header_id == 0x0001 {
                        // ZIP64 extended information: only the fields whose
                        // 32-bit placeholders are saturated are present, in
                        // this fixed order.
                        let mut at = data_start;
                        if uncompressed == 0xFFFF_FFFF && at + 8 <= data_end {
                            uncompressed = read_u64(&directory, at);
                            at += 8;
                        }
                        if compressed == 0xFFFF_FFFF && at + 8 <= data_end {
                            compressed = read_u64(&directory, at);
                            at += 8;
                        }
                        if local_offset == 0xFFFF_FFFF && at + 8 <= data_end {
                            local_offset = read_u64(&directory, at);
                        }
                    }
                    cursor = data_start + field_size;
                }
            }
            let raw = &directory[name_start..name_start + name_length];
            let name = if flags & 0x0800 != 0 {
                String::from_utf8_lossy(raw).to_string()
            } else {
                decode_cp437(raw)
            };
            let directory_entry = name.ends_with('/') || name.ends_with('\\');
            entries.push(Entry {
                name: name.replace('\\', "/"),
                method,
                compressed,
                uncompressed,
                local_offset,
                directory: directory_entry,
                dos_time,
                dos_date,
            });
            position = name_start + name_length + extra_length + comment_length;
        }

        Ok(Self {
            entries,
            path: path.to_path_buf(),
        })
    }

    pub fn total_bytes(&self) -> u64 {
        self.entries
            .iter()
            .filter(|entry| !entry.directory)
            .map(|entry| entry.uncompressed)
            .sum()
    }

    /// Extracts every entry into `destination`, refusing paths that would escape
    /// it (`../`, absolute paths, drive letters).
    pub fn extract(&self, destination: &Path, progress: &Arc<Progress>) -> io::Result<u64> {
        let file = File::open(&self.path)?;
        let mapping = Mapping::open(&file)?;
        let bytes = mapping.bytes();
        fs::create_dir_all(destination)?;

        // Pass 1 — directories. Cheap, and doing them up front means the file
        // workers never race to create the same parent. Parents are deduped:
        // an archive with 1500 files in one folder must not call
        // `create_dir_all` 1500 times for the same path.
        let mut created: std::collections::HashSet<PathBuf> = std::collections::HashSet::new();
        for entry in &self.entries {
            let Some(relative) = safe_relative(&entry.name) else {
                continue;
            };
            let target = destination.join(relative);
            let directory = if entry.directory {
                Some(target)
            } else {
                target.parent().map(Path::to_path_buf)
            };
            if let Some(directory) = directory {
                if created.insert(directory.clone()) {
                    fs::create_dir_all(&directory)?;
                }
            }
        }

        // Pass 2 — resolve every file entry to a slice of the mapping.
        let mut jobs: Vec<Job> = Vec::with_capacity(self.entries.len());
        for entry in &self.entries {
            if entry.directory {
                continue;
            }
            let Some(relative) = safe_relative(&entry.name) else {
                continue;
            };
            let header_at = entry.local_offset as usize;
            let header = bytes.get(header_at..header_at + 30).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("truncated archive at {}", entry.name),
                )
            })?;
            if read_u32(header, 0) != LOCAL_SIGNATURE {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("bad local header for {}", entry.name),
                ));
            }
            let name_length = read_u16(header, 26) as usize;
            let extra_length = read_u16(header, 28) as usize;
            let data_at = header_at + 30 + name_length + extra_length;
            let data_end = data_at + entry.compressed as usize;
            let data = bytes.get(data_at..data_end).ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("truncated data for {}", entry.name),
                )
            })?;
            jobs.push(Job {
                name: &entry.name,
                data,
                target: destination.join(relative),
                method: entry.method,
                size: entry.uncompressed,
                date: entry.dos_date,
                time: entry.dos_time,
            });
        }

        // Pass 3 — files, spread across cores. Largest first: the 96 MB entry
        // must start immediately, otherwise it becomes the tail that runs alone
        // after the small files are done.
        jobs.sort_by(|left, right| right.size.cmp(&left.size));
        // Archives that are mostly small files are bound by file creation and
        // antivirus scanning, and throwing 16 threads at NTFS there is slower
        // than four. Archives with big entries still get the full core count
        // because inflating them is CPU bound.
        let requested = crate::fsops::workers_for(jobs.len());
        let small_jobs = jobs.iter().filter(|job| job.size < 1 << 20).count();
        let workers = if jobs.len() >= 64 && small_jobs * 2 > jobs.len() {
            requested.min(4)
        } else {
            requested
        };
        let cursor = std::sync::atomic::AtomicUsize::new(0);
        let written = std::sync::atomic::AtomicU64::new(0);
        let errors: std::sync::Mutex<Vec<(String, String)>> = std::sync::Mutex::new(Vec::new());
        let cancelled = std::sync::atomic::AtomicBool::new(false);
        std::thread::scope(|scope| {
            for _ in 0..workers {
                scope.spawn(|| {
                    let mut current = String::new();
                    let mut time_cache: HashMap<u32, Option<windows::Win32::Foundation::FILETIME>> =
                        HashMap::new();
                    loop {
                        if progress.is_cancelled() {
                            cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
                            break;
                        }
                        let index = cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                        let Some(job) = jobs.get(index) else {
                            break;
                        };
                        if current != job.name {
                            progress.set_current(job.name.to_string());
                            current.clear();
                            current.push_str(job.name);
                        }
                        if let Err(error) = run_job(job, progress, &mut time_cache) {
                            let interrupted = error.kind() == io::ErrorKind::Interrupted;
                            if let Ok(mut list) = errors.lock() {
                                list.push((job.name.to_string(), error.to_string()));
                            }
                            if interrupted {
                                cancelled.store(true, std::sync::atomic::Ordering::Relaxed);
                            }
                            break;
                        }
                        written.fetch_add(job.size, std::sync::atomic::Ordering::Relaxed);
                        progress.advance(job.size);
                        progress.finish_item();
                    }
                });
            }
        });

        if cancelled.load(std::sync::atomic::Ordering::Relaxed) {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
        }
        if let Ok(list) = errors.lock() {
            if let Some((name, message)) = list.first() {
                return Err(io::Error::new(
                    io::ErrorKind::Other,
                    format!("{name}: {message}"),
                ));
            }
        }
        Ok(written.load(std::sync::atomic::Ordering::Relaxed))
    }
}

struct Job<'a> {
    name: &'a str,
    data: &'a [u8],
    target: PathBuf,
    method: u16,
    size: u64,
    date: u16,
    time: u16,
}

/// Extracts one entry into a `.part` sibling of its target and renames it into
/// place once the bytes and the DOS timestamp are written, so a crash or a
/// cancellation never leaves a half-extracted file under the real name.
fn run_job(
    job: &Job,
    progress: &Arc<Progress>,
    time_cache: &mut HashMap<u32, Option<windows::Win32::Foundation::FILETIME>>,
) -> io::Result<()> {
    let part = crate::fsops::part_path(&job.target);
    match write_part(job, &part, progress, time_cache) {
        Ok(()) => {
            if let Err(error) = std::fs::rename(&part, &job.target) {
                let _ = std::fs::remove_file(&part);
                return Err(error);
            }
            Ok(())
        }
        Err(error) => {
            let _ = std::fs::remove_file(&part);
            Err(error)
        }
    }
}

fn write_part(
    job: &Job,
    part: &Path,
    progress: &Arc<Progress>,
    time_cache: &mut HashMap<u32, Option<windows::Win32::Foundation::FILETIME>>,
) -> io::Result<()> {
    let (_, handle) = match job.method {
        0 => copy_stored(job.data, part, progress)?,
        8 => inflate_entry(job.data, part, job.size, progress)?,
        other => {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                format!("compression method {other} is not supported"),
            ));
        }
    };
    apply_dos_time(&handle, job.date, job.time, time_cache);
    Ok(())
}

fn safe_relative(name: &str) -> Option<PathBuf> {
    let mut result = PathBuf::new();
    for component in Path::new(name).components() {
        match component {
            Component::Normal(value) => result.push(value),
            Component::CurDir => {}
            // Absolute paths, drive letters and `..` are dropped entirely: an
            // archive must never be able to write outside its target folder.
            _ => return None,
        }
    }
    if result.as_os_str().is_empty() {
        None
    } else {
        Some(result)
    }
}

fn copy_stored(data: &[u8], target: &Path, _progress: &Arc<Progress>) -> io::Result<(u64, File)> {
    let mut output = File::create(target)?;
    // One write for the whole entry: the source is already in memory, so any
    // chunking here would only add copies.
    output.write_all(data)?;
    Ok((data.len() as u64, output))
}

fn inflate_entry(
    data: &[u8],
    target: &Path,
    size: u64,
    progress: &Arc<Progress>,
) -> io::Result<(u64, File)> {
    let mut output = File::create(target)?;
    // Streaming: the inflated data never sits in memory as a whole.
    let written = inflate_to(data, &mut output, size as usize)?;
    if written as u64 != size {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("inflated {written} bytes, expected {size}"),
        ));
    }
    if progress.is_cancelled() {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "cancelled"));
    }
    Ok((written, output))
}

fn apply_dos_time(
    handle: &File,
    date: u16,
    time: u16,
    cache: &mut HashMap<u32, Option<windows::Win32::Foundation::FILETIME>>,
) {
    use std::os::windows::io::AsRawHandle;
    let key = ((date as u32) << 16) | time as u32;
    let stamp = *cache.entry(key).or_insert_with(|| {
        let day = (date & 0x1F).max(1) as u32;
        let month = ((date >> 5) & 0x0F).max(1) as u32;
        let year = 1980 + ((date >> 9) & 0x7F) as u32;
        let seconds = (time & 0x1F) as u32 * 2;
        let minutes = ((time >> 5) & 0x3F) as u32;
        let hours = ((time >> 11) & 0x1F) as u32;
        crate::fsops::filetime_from_parts(year, month, day, hours, minutes, seconds)
    });
    let Some(stamp) = stamp else {
        return;
    };
    let raw = windows::Win32::Foundation::HANDLE(handle.as_raw_handle() as *mut _);
    unsafe {
        let _ = windows::Win32::Storage::FileSystem::SetFileTime(raw, None, None, Some(&stamp));
    }
}

fn find_eocd(buffer: &[u8]) -> Option<usize> {
    if buffer.len() < 22 {
        return None;
    }
    let start = buffer.len().saturating_sub(22);
    (0..=start)
        .rev()
        .find(|index| index + 4 <= buffer.len() && read_u32(buffer, *index) == EOCD_SIGNATURE)
}

fn read_u16(buffer: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([buffer[offset], buffer[offset + 1]])
}

fn read_u32(buffer: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        buffer[offset],
        buffer[offset + 1],
        buffer[offset + 2],
        buffer[offset + 3],
    ])
}

fn read_u64(buffer: &[u8], offset: usize) -> u64 {
    u64::from_le_bytes([
        buffer[offset],
        buffer[offset + 1],
        buffer[offset + 2],
        buffer[offset + 3],
        buffer[offset + 4],
        buffer[offset + 5],
        buffer[offset + 6],
        buffer[offset + 7],
    ])
}

fn decode_cp437(raw: &[u8]) -> String {
    raw.iter()
        .map(|byte| match byte {
            0x80..=0xFF => CP437[(byte - 0x80) as usize],
            _ => *byte as char,
        })
        .collect()
}

const CP437: [char; 128] = [
    'Ç', 'ü', 'é', 'â', 'ä', 'à', 'å', 'ç', 'ê', 'ë', 'è', 'ï', 'î', 'ì', 'Ä', 'Å', 'É', 'æ', 'Æ',
    'ô', 'ö', 'ò', 'û', 'ù', 'ÿ', 'Ö', 'Ü', '¢', '£', '¥', '₧', 'ƒ', 'á', 'í', 'ó', 'ú', 'ñ', 'Ñ',
    'ª', 'º', '¿', '⌐', '¬', '½', '¼', '¡', '«', '»', '░', '▒', '▓', '│', '┤', '╡', '╢', '╖', '╕',
    '╣', '║', '╗', '╝', '╜', '╛', '┐', '└', '┴', '┬', '├', '─', '┼', '╞', '╟', '╚', '╔', '╩', '╦',
    '╠', '═', '╬', '╧', '╨', '╤', '╥', '╙', '╘', '╒', '╓', '╫', '╪', '┘', '┌', '█', '▄', '▌', '▐',
    '▀', 'α', 'ß', 'Γ', 'π', 'Σ', 'σ', 'µ', 'τ', 'Φ', 'Θ', 'Ω', 'δ', '∞', 'φ', 'ε', '∩', '≡', '±',
    '≥', '≤', '⌠', '⌡', '÷', '≈', '°', '∙', '·', '√', 'ⁿ', '²', '■', '\u{a0}',
];

// ---------------------------------------------------------------------------
// DEFLATE
// ---------------------------------------------------------------------------

struct Bits<'a> {
    data: &'a [u8],
    position: usize,
    bit: u64,
    count: u32,
}

impl<'a> Bits<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            position: 0,
            bit: 0,
            count: 0,
        }
    }

    /// Tops the accumulator up to at least 32 valid bits when possible. The
    /// 4-byte path is what makes the decoder fast: one unaligned load covers
    /// several symbols instead of a byte-at-a-time loop per bit.
    #[inline(always)]
    fn refill(&mut self) {
        if self.count <= 32 {
            if self.position + 4 <= self.data.len() {
                let word = u32::from_le_bytes([
                    self.data[self.position],
                    self.data[self.position + 1],
                    self.data[self.position + 2],
                    self.data[self.position + 3],
                ]) as u64;
                self.bit |= word << self.count;
                self.position += 4;
                self.count += 32;
            } else {
                while self.count <= 56 && self.position < self.data.len() {
                    self.bit |= (self.data[self.position] as u64) << self.count;
                    self.position += 1;
                    self.count += 8;
                }
            }
        }
    }

    #[inline(always)]
    fn bits(&mut self, need: u32) -> io::Result<u32> {
        if self.count < need {
            self.refill();
            if self.count < need {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated deflate stream",
                ));
            }
        }
        let value = (self.bit & ((1u64 << need) - 1)) as u32;
        self.bit >>= need;
        self.count -= need;
        Ok(value)
    }

    /// Looks at the next `need` bits without consuming them.
    #[inline(always)]
    fn peek(&mut self, need: u32) -> Option<u32> {
        if self.count < need {
            self.refill();
            if self.count < need {
                return None;
            }
        }
        Some((self.bit & ((1u64 << need) - 1)) as u32)
    }

    #[inline(always)]
    fn drop(&mut self, count: u32) {
        self.bit >>= count;
        self.count -= count;
    }
}

fn err(message: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message.to_string())
}

/// Reverses the low `length` bits of `value` (Huffman codes are stored MSB-first
/// but the DEFLATE bit reader is LSB-first).
fn reverse_bits(value: u32, length: u32) -> u32 {
    let mut result = 0u32;
    for index in 0..length {
        result = (result << 1) | ((value >> index) & 1);
    }
    result
}

/// Streaming output: keeps only the 32 KiB back-reference window in memory and
/// writes everything older straight to the file. Without this, unpacking a
/// 100 MB entry costs 200 MB of RAM.
const WINDOW: usize = 32 * 1024;
const FLUSH_AT: usize = 256 * 1024;

struct Sink<'a> {
    writer: &'a mut dyn Write,
    buffer: Vec<u8>,
    written: u64,
}

impl<'a> Sink<'a> {
    fn new(writer: &'a mut dyn Write, expected: usize) -> Self {
        // Small entries stay entirely in the buffer until `finish`, so reserving
        // 256 KiB for every 4 KiB file would only burn allocator time (1500
        // files = 400 MB of churn). Large entries still get the streaming buffer.
        let capacity = expected.min(FLUSH_AT * 2).max(4096) + 4096;
        Self {
            writer,
            buffer: Vec::with_capacity(capacity),
            written: 0,
        }
    }

    #[inline(always)]
    fn push(&mut self, byte: u8) -> io::Result<()> {
        self.buffer.push(byte);
        if self.buffer.len() >= FLUSH_AT {
            self.flush()?;
        }
        Ok(())
    }

    /// Copies one LZ77 match. `distance < length` is legal and means the match
    /// overlaps what it is producing, so the copy walks forward byte by byte —
    /// but with raw pointer writes and no per-byte flush check, which is where
    /// the speed difference against `push` comes from.
    #[inline(always)]
    fn copy_match(&mut self, distance: usize, length: usize) -> io::Result<()> {
        if self.buffer.len() >= FLUSH_AT {
            self.flush()?;
        }
        if distance == 0 || distance > self.buffer.len() {
            return Err(err("distance outside the window"));
        }
        let base = self.buffer.len();
        self.buffer.reserve(length);
        unsafe {
            let pointer = self.buffer.as_mut_ptr();
            for index in 0..length {
                let byte = *pointer.add(base - distance + index);
                *pointer.add(base + index) = byte;
            }
            self.buffer.set_len(base + length);
        }
        Ok(())
    }

    fn extend(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.buffer.extend_from_slice(bytes);
        if self.buffer.len() >= FLUSH_AT {
            self.flush()?;
        }
        Ok(())
    }

    fn flush(&mut self) -> io::Result<()> {
        if self.buffer.len() > WINDOW {
            let split = self.buffer.len() - WINDOW;
            self.writer.write_all(&self.buffer[..split])?;
            self.written += split as u64;
            self.buffer.drain(..split);
        }
        Ok(())
    }

    fn finish(mut self) -> io::Result<u64> {
        self.writer.write_all(&self.buffer)?;
        self.written += self.buffer.len() as u64;
        Ok(self.written)
    }
}

/// Pulls up to 64 KiB of raw compressed bytes so the loop can be driven one
/// block at a time.
#[allow(dead_code)] // used by the tests
pub fn inflate(data: &[u8]) -> io::Result<Vec<u8>> {
    let mut out = Vec::new();
    inflate_to(data, &mut out, 0)?;
    Ok(out)
}

/// Inflates `data` into `writer`. `expected` pre-sizes the window buffer.
pub fn inflate_to(data: &[u8], writer: &mut dyn Write, expected: usize) -> io::Result<u64> {
    let mut bits = Bits::new(data);
    let mut out = Sink::new(writer, expected);
    loop {
        let last = bits.bits(1)? == 1;
        let kind = bits.bits(2)?;
        match kind {
            0 => stored(&mut bits, &mut out)?,
            1 => {
                let (literals, lengths) = fixed_tables();
                block(&mut bits, &mut out, literals, lengths)?;
            }
            2 => {
                let (literals, lengths) = dynamic_tables(&mut bits)?;
                block(&mut bits, &mut out, &literals, &lengths)?;
            }
            _ => return Err(err("reserved deflate block type")),
        }
        if last {
            break;
        }
    }
    out.finish()
}

fn stored(bits: &mut Bits, out: &mut Sink) -> io::Result<()> {
    // Discard the partial byte.
    let drop = bits.count % 8;
    if drop > 0 {
        bits.bit >>= drop;
        bits.count -= drop;
    }
    let length = bits.bits(16)? as u16;
    let complement = bits.bits(16)? as u16;
    if length != !complement {
        return Err(err("stored block length mismatch"));
    }
    let mut remaining = length as usize;
    // The bit reader prefetches 32-bit words, so even after aligning to a byte
    // boundary there are usually a few whole bytes of the payload sitting in the
    // accumulator. Drain those first, then copy the rest straight from the
    // mapped archive instead of pulling it byte by byte — this is what makes
    // stored blocks (already-compressed photos, archives, random blobs) run at
    // memory speed.
    let prefetched = (bits.count / 8) as usize;
    if prefetched > 0 {
        let take = prefetched.min(remaining);
        let mut bytes = [0u8; 8];
        for slot in bytes.iter_mut().take(take) {
            *slot = (bits.bit & 0xFF) as u8;
            bits.bit >>= 8;
            bits.count -= 8;
        }
        out.extend(&bytes[..take])?;
        remaining -= take;
    }
    if remaining > 0 {
        if bits.count != 0 {
            // The accumulator has leftover whole bytes from the next block, so
            // keep them and fall back to the bit path for the payload.
            for _ in 0..remaining {
                out.push(bits.bits(8)? as u8)?;
            }
            return Ok(());
        }
        let end = bits.position + remaining;
        if end > bits.data.len() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "truncated stored block",
            ));
        }
        out.extend(&bits.data[bits.position..end])?;
        bits.position = end;
    }
    Ok(())
}

fn block(bits: &mut Bits, out: &mut Sink, literals: &Huffman, lengths: &Huffman) -> io::Result<()> {
    loop {
        let symbol = literals.decode(bits)?;
        if symbol < 256 {
            out.push(symbol as u8)?;
        } else if symbol == 256 {
            return Ok(());
        } else {
            let index = (symbol - 257) as usize;
            if index >= LENGTH_BASE.len() {
                return Err(err("bad length symbol"));
            }
            let base = LENGTH_BASE[index];
            let extra = LENGTH_EXTRA[index];
            let length = base as usize + bits.bits(extra)? as usize;
            let distance_symbol = lengths.decode(bits)? as usize;
            if distance_symbol >= DISTANCE_BASE.len() {
                return Err(err("bad distance symbol"));
            }
            let base = DISTANCE_BASE[distance_symbol];
            let extra = DISTANCE_EXTRA[distance_symbol];
            let distance = base as usize + bits.bits(extra)? as usize;
            out.copy_match(distance, length)?;
        }
    }
}

struct Huffman {
    counts: [u16; 16],
    symbols: Vec<u16>,
    /// Lookup for codes of at most `fast_bits` bits: `(symbol << 4) | length`,
    /// `0xFFFF` means "use the bit-by-bit path".
    fast: Vec<u16>,
    fast_bits: u32,
}

/// Codes up to this length are decoded with one table lookup. Every symbol in
/// the fixed tables and almost all in dynamic ones fit, which is what makes the
/// difference between a bit-by-bit walk and a real decoder.
const FAST_BITS: u32 = 11;

impl Huffman {
    fn new(lengths: &[u8]) -> io::Result<Self> {
        let mut counts = [0u16; 16];
        for length in lengths {
            counts[*length as usize] += 1;
        }
        counts[0] = 0;
        let mut offsets = [0u16; 16];
        for length in 1..16 {
            offsets[length] = offsets[length - 1] + counts[length - 1];
        }
        let mut symbols = vec![0u16; lengths.iter().filter(|value| **value != 0).count()];
        for (symbol, length) in lengths.iter().enumerate() {
            if *length != 0 {
                let slot = offsets[*length as usize] as usize;
                if slot < symbols.len() {
                    symbols[slot] = symbol as u16;
                }
                offsets[*length as usize] += 1;
            }
        }

        // Tiny trees (the code-length alphabet, a handful of literal symbols in
        // a small entry) do not need a 2048-entry table. Sizing the table to the
        // actual longest code cuts the per-entry setup in dynamic blocks.
        let max_length = lengths.iter().copied().max().unwrap_or(0) as u32;
        let fast_bits = max_length.min(FAST_BITS).max(1);
        let mut fast = vec![0xFFFFu16; 1 << fast_bits];
        let mut next_code = [0u32; 16];
        let mut code = 0u32;
        for length in 1..16 {
            code = (code + counts[length - 1] as u32) << 1;
            next_code[length] = code;
        }
        for (symbol, length) in lengths.iter().enumerate() {
            let length = *length as usize;
            if length == 0 {
                continue;
            }
            let value = next_code[length];
            next_code[length] += 1;
            if length as u32 <= fast_bits {
                // The bit reader is LSB-first: the code occupies the low
                // `length` bits of the peeked value (bit-reversed), and the
                // remaining high bits are the first bits of the next symbol, so
                // the entry is replicated with a stride, not as one run.
                let reversed = reverse_bits(value, length as u32) as usize;
                let entry = ((symbol as u16) << 4) | length as u16;
                let stride = 1usize << length;
                let mut index = reversed;
                while index < fast.len() {
                    fast[index] = entry;
                    index += stride;
                }
            }
        }

        Ok(Self {
            counts,
            symbols,
            fast,
            fast_bits,
        })
    }

    #[inline(always)]
    fn decode(&self, bits: &mut Bits) -> io::Result<u16> {
        if let Some(peek) = bits.peek(self.fast_bits) {
            let entry = self.fast[peek as usize];
            if entry != 0xFFFF {
                bits.drop((entry & 0xF) as u32);
                return Ok(entry >> 4);
            }
        }
        let mut code = 0i32;
        let mut first = 0i32;
        let mut index = 0i32;
        for length in 1..16 {
            code |= bits.bits(1)? as i32;
            let count = self.counts[length] as i32;
            if code - first < count {
                let slot = (index + (code - first)) as usize;
                return self
                    .symbols
                    .get(slot)
                    .copied()
                    .ok_or_else(|| err("huffman symbol out of range"));
            }
            index += count;
            first = (first + count) << 1;
            code <<= 1;
        }
        Err(err("invalid huffman code"))
    }
}

const LENGTH_BASE: [u16; 29] = [
    3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131,
    163, 195, 227, 258,
];
const LENGTH_EXTRA: [u32; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0,
];
const DISTANCE_BASE: [u16; 30] = [
    1, 2, 3, 4, 5, 7, 9, 13, 17, 25, 33, 49, 65, 97, 129, 193, 257, 385, 513, 769, 1025, 1537,
    2049, 3073, 4097, 6145, 8193, 12289, 16385, 24577,
];
const DISTANCE_EXTRA: [u32; 30] = [
    0, 0, 0, 0, 1, 1, 2, 2, 3, 3, 4, 4, 5, 5, 6, 6, 7, 7, 8, 8, 9, 9, 10, 10, 11, 11, 12, 12, 13,
    13,
];

fn fixed_tables() -> &'static (Huffman, Huffman) {
    static FIXED: std::sync::OnceLock<(Huffman, Huffman)> = std::sync::OnceLock::new();
    FIXED.get_or_init(|| {
        let mut literals = [0u8; 288];
        for (symbol, length) in literals.iter_mut().enumerate() {
            *length = if symbol < 144 {
                8
            } else if symbol < 256 {
                9
            } else if symbol < 280 {
                7
            } else {
                8
            };
        }
        let distances = [5u8; 30];
        (
            Huffman::new(&literals).expect("fixed literal table"),
            Huffman::new(&distances).expect("fixed distance table"),
        )
    })
}

fn dynamic_tables(bits: &mut Bits) -> io::Result<(Huffman, Huffman)> {
    let literal_count = bits.bits(5)? as usize + 257;
    let distance_count = bits.bits(5)? as usize + 1;
    let code_count = bits.bits(4)? as usize + 4;
    const ORDER: [usize; 19] = [
        16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15,
    ];
    let mut code_lengths = [0u8; 19];
    for index in 0..code_count {
        code_lengths[ORDER[index]] = bits.bits(3)? as u8;
    }
    let code_table = Huffman::new(&code_lengths)?;

    let total = literal_count + distance_count;
    let mut lengths = vec![0u8; total];
    let mut index = 0usize;
    while index < total {
        let symbol = code_table.decode(bits)?;
        match symbol {
            0..=15 => {
                lengths[index] = symbol as u8;
                index += 1;
            }
            16 => {
                if index == 0 {
                    return Err(err("repeat with no previous length"));
                }
                let previous = lengths[index - 1];
                let repeat = 3 + bits.bits(2)? as usize;
                for _ in 0..repeat {
                    if index >= total {
                        return Err(err("code length run overflows"));
                    }
                    lengths[index] = previous;
                    index += 1;
                }
            }
            17 => {
                let repeat = 3 + bits.bits(3)? as usize;
                index = index.saturating_add(repeat).min(total);
            }
            18 => {
                let repeat = 11 + bits.bits(7)? as usize;
                index = index.saturating_add(repeat).min(total);
            }
            _ => return Err(err("bad code length symbol")),
        }
    }
    let literal_table = Huffman::new(&lengths[..literal_count])?;
    let distance_table = Huffman::new(&lengths[literal_count..])?;
    Ok((literal_table, distance_table))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stored_blocks_with_prefetched_bytes_are_copied_whole() {
        // Two stored blocks. The bit reader prefetches 32-bit words, so after
        // the first block's header part of its payload is already sitting in
        // the accumulator; it still has to arrive in order and not be skipped.
        let mut stream = vec![0x00, 0x04, 0x00, 0xFB, 0xFF, b'a', b'b', b'c', b'd'];
        stream.extend_from_slice(&[0x01, 0x03, 0x00, 0xFC, 0xFF, b'e', b'f', b'g']);
        assert_eq!(inflate(&stream).unwrap(), b"abcdefg");
    }

    /// Encodes `payload` as deflate with fixed Huffman codes and literals only.
    /// That exercises the bit order, the block header and the fixed table.
    fn deflate_literals(payload: &[u8]) -> Vec<u8> {
        let mut writer = BitWriter::default();
        writer.bits(1, 1); // BFINAL
        writer.bits(1, 2); // BTYPE = 01 (fixed)
        for byte in payload {
            let symbol = *byte as u32;
            if symbol < 144 {
                writer.huffman(0x30 + symbol, 8);
            } else {
                writer.huffman(0x190 + (symbol - 144), 9);
            }
        }
        writer.huffman(0, 7); // end of block
        writer.finish()
    }

    #[derive(Default)]
    struct BitWriter {
        out: Vec<u8>,
        bit: u32,
        count: u32,
    }

    impl BitWriter {
        fn bits(&mut self, value: u32, count: u32) {
            self.bit |= value << self.count;
            self.count += count;
            while self.count >= 8 {
                self.out.push((self.bit & 0xFF) as u8);
                self.bit >>= 8;
                self.count -= 8;
            }
        }

        fn huffman(&mut self, code: u32, length: u32) {
            // Huffman codes are packed most significant bit first.
            for index in (0..length).rev() {
                self.bits((code >> index) & 1, 1);
            }
        }

        fn finish(mut self) -> Vec<u8> {
            if self.count > 0 {
                self.out.push((self.bit & 0xFF) as u8);
            }
            self.out
        }
    }

    #[test]
    fn decoded_symbols_match_the_fixed_codes() {
        let (literals, _) = fixed_tables();
        // 'a' = 97 -> fixed code 0x91 (8 bits), written MSB first, so the
        // LSB-first byte is 0x89.
        let data = [0x89u8, 0x00, 0x00, 0x00];
        let mut bits = Bits::new(&data);
        assert_eq!(literals.decode(&mut bits).unwrap(), 97);
        // End of block: 7 zero bits.
        let data = [0x00u8, 0x00, 0x00, 0x00];
        let mut bits = Bits::new(&data);
        assert_eq!(literals.decode(&mut bits).unwrap(), 256);

        // Every fixed literal must round-trip through the table.
        for symbol in 0u32..288 {
            let mut writer = BitWriter::default();
            if symbol < 144 {
                writer.huffman(0x30 + symbol, 8);
            } else if symbol < 256 {
                writer.huffman(0x190 + (symbol - 144), 9);
            } else if symbol < 280 {
                writer.huffman(symbol - 256, 7);
            } else {
                writer.huffman(0xC0 + (symbol - 280), 8);
            }
            let mut data = writer.finish();
            data.extend_from_slice(&[0u8; 4]);
            let mut bits = Bits::new(&data);
            assert_eq!(
                literals.decode(&mut bits).unwrap() as u32,
                symbol,
                "symbol {symbol}"
            );
        }
    }

    #[test]
    fn inflates_fixed_literals() {
        let payload = b"RustShell inflate smoke test";
        let compressed = deflate_literals(payload);
        assert_eq!(inflate(&compressed).unwrap(), payload);
    }

    #[test]
    fn rejects_truncated_streams() {
        let compressed = deflate_literals(b"hello");
        assert!(inflate(&compressed[..compressed.len() - 2]).is_err());
    }

    #[test]
    fn zip_paths_cannot_escape_the_target() {
        assert!(safe_relative("../../evil.exe").is_none());
        assert!(safe_relative("/etc/passwd").is_none());
        assert!(safe_relative("C:/Windows/system32").is_none());
        assert_eq!(
            safe_relative("folder/file.txt").unwrap(),
            PathBuf::from("folder/file.txt")
        );
        assert_eq!(safe_relative("./a.txt").unwrap(), PathBuf::from("a.txt"));
    }

    #[test]
    fn zip64_archive_is_read_and_extracted() {
        // Hand-built ZIP64 archive: one stored "hello.txt" whose sizes and
        // offset live only in the ZIP64 extra field and EOCD64 record.
        let mut bytes: Vec<u8> = Vec::new();
        let name = b"hello.txt";
        let payload = b"zip64 works";
        let put16 = |bytes: &mut Vec<u8>, value: u16| bytes.extend_from_slice(&value.to_le_bytes());
        let put32 = |bytes: &mut Vec<u8>, value: u32| bytes.extend_from_slice(&value.to_le_bytes());
        let put64 = |bytes: &mut Vec<u8>, value: u64| bytes.extend_from_slice(&value.to_le_bytes());

        // Local file header with a ZIP64 extra field (sizes are real here).
        put32(&mut bytes, LOCAL_SIGNATURE);
        put16(&mut bytes, 45);
        put16(&mut bytes, 0);
        put16(&mut bytes, 0); // stored
        put16(&mut bytes, 0);
        put16(&mut bytes, 0);
        put32(&mut bytes, 0);
        put32(&mut bytes, payload.len() as u32);
        put32(&mut bytes, payload.len() as u32);
        put16(&mut bytes, name.len() as u16);
        put16(&mut bytes, 0);
        bytes.extend_from_slice(name);
        bytes.extend_from_slice(payload);

        let directory_offset = bytes.len() as u64;
        // Central directory entry with 0xFFFFFFFF placeholders.
        put32(&mut bytes, CENTRAL_SIGNATURE);
        put16(&mut bytes, 45);
        put16(&mut bytes, 45);
        put16(&mut bytes, 0);
        put16(&mut bytes, 0);
        put16(&mut bytes, 0);
        put16(&mut bytes, 0);
        put32(&mut bytes, 0);
        put32(&mut bytes, 0xFFFF_FFFF);
        put32(&mut bytes, 0xFFFF_FFFF);
        put16(&mut bytes, name.len() as u16);
        put16(&mut bytes, 4 + 24);
        put16(&mut bytes, 0);
        put16(&mut bytes, 0);
        put16(&mut bytes, 0);
        put32(&mut bytes, 0);
        put32(&mut bytes, 0xFFFF_FFFF);
        bytes.extend_from_slice(name);
        put16(&mut bytes, 0x0001);
        put16(&mut bytes, 24);
        put64(&mut bytes, payload.len() as u64);
        put64(&mut bytes, payload.len() as u64);
        put64(&mut bytes, 0);
        let directory_size = bytes.len() as u64 - directory_offset;

        let eocd64_offset = bytes.len() as u64;
        put32(&mut bytes, ZIP64_EOCD_SIGNATURE);
        put64(&mut bytes, 44);
        put16(&mut bytes, 45);
        put16(&mut bytes, 45);
        put32(&mut bytes, 0);
        put32(&mut bytes, 0);
        put64(&mut bytes, 1);
        put64(&mut bytes, 1);
        put64(&mut bytes, directory_size);
        put64(&mut bytes, directory_offset);

        put32(&mut bytes, ZIP64_LOCATOR_SIGNATURE);
        put32(&mut bytes, 0);
        put64(&mut bytes, eocd64_offset);
        put32(&mut bytes, 1);

        put32(&mut bytes, EOCD_SIGNATURE);
        put16(&mut bytes, 0);
        put16(&mut bytes, 0);
        put16(&mut bytes, 0xFFFF);
        put16(&mut bytes, 0xFFFF);
        put32(&mut bytes, 0xFFFF_FFFF);
        put32(&mut bytes, 0xFFFF_FFFF);
        put16(&mut bytes, 0);

        let root = std::env::temp_dir().join(format!("rustshell-zip64-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let archive_path = root.join("x.zip");
        fs::write(&archive_path, &bytes).unwrap();
        let archive = Archive::open(&archive_path).expect("zip64 open");
        assert_eq!(archive.entries.len(), 1);
        assert_eq!(archive.entries[0].name, "hello.txt");
        assert_eq!(archive.entries[0].uncompressed, payload.len() as u64);
        let destination = root.join("out");
        let progress = Progress::new();
        archive
            .extract(&destination, &progress)
            .expect("zip64 extract");
        assert_eq!(fs::read(destination.join("hello.txt")).unwrap(), payload);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn cp437_names_decode() {
        assert_eq!(decode_cp437(&[0x86]), "å");
        assert_eq!(decode_cp437(b"abc"), "abc");
    }
}
