//! Functions that enable extracting or streaming a Conda package for objects that implement the
//! [`std::io::Read`] trait.

use super::{ExtractError, ExtractResult};
use crate::conda::{CondaMemberSelector, CondaZipArchive, CondaZipSection};
use crate::mtime::{PAX_MTIME_KEY, entry_mtime};
use std::io::copy;
use std::mem::ManuallyDrop;
use std::{
    collections::HashSet,
    io::Read,
    path::{Component, Path, PathBuf},
    sync::{
        Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::SystemTime,
};
use tempfile::SpooledTempFile;
use zip::read::{ZipFile, read_zipfile_from_stream};

/// Returns the `.tar.bz2` as a decompressed `tar::Archive`. The `tar::Archive` can be used to
/// extract the files from it, or perform introspection.
pub fn stream_tar_bz2(reader: impl Read) -> tar::Archive<impl Read + Sized> {
    tar::Archive::new(bzip2::read::BzDecoder::new(reader))
}

/// Returns the `.tar.zst` as a decompressed `tar` archive. The `tar::Archive` can be used to
/// extract the files from it, or perform introspection.
pub(crate) fn stream_tar_zst(
    reader: impl Read,
) -> Result<tar::Archive<impl Read + Sized>, ExtractError> {
    Ok(tar::Archive::new(zstd::stream::read::Decoder::new(reader)?))
}

/// Extracts the contents a `.tar.bz2` package archive.
pub fn extract_tar_bz2(
    reader: impl Read,
    destination: &Path,
) -> Result<ExtractResult, ExtractError> {
    process_with_hashing(reader, |reader| {
        extract_tar_bz2_without_hashing(reader, destination)
    })
}

/// Extracts a `.tar.bz2` package without computing its package hashes.
pub(crate) fn extract_tar_bz2_without_hashing(
    mut reader: impl Read,
    destination: &Path,
) -> Result<(), ExtractError> {
    std::fs::create_dir_all(destination).map_err(ExtractError::CouldNotCreateDestination)?;
    let mut archive = stream_tar_bz2(&mut reader);
    unpack_tar_archive_sync(&mut archive, destination)?;
    drain_decoder(archive.into_inner())?;
    copy(&mut reader, &mut std::io::sink())?;
    Ok(())
}

/// Reads a decompressor to its end after the tar reader stopped at the
/// end-of-archive marker, so a stream cut short in its trailer is reported
/// instead of accepted.
fn drain_decoder(mut decoder: impl Read) -> Result<(), ExtractError> {
    copy(&mut decoder, &mut std::io::sink())?;
    Ok(())
}

/// Extracts the contents of a `.conda` package archive.
pub fn extract_conda_via_streaming(
    reader: impl Read,
    destination: &Path,
) -> Result<ExtractResult, ExtractError> {
    process_with_hashing(reader, |reader| {
        extract_conda_via_streaming_without_hashing(reader, destination)
    })
}

/// Extracts a `.conda` package without computing its package hashes.
pub(crate) fn extract_conda_via_streaming_without_hashing(
    mut reader: impl Read,
    destination: &Path,
) -> Result<(), ExtractError> {
    std::fs::create_dir_all(destination).map_err(ExtractError::CouldNotCreateDestination)?;
    let mut selector = CondaMemberSelector::default();
    while let Some(file) = read_zipfile_from_stream(&mut reader)? {
        extract_zipfile(file, destination, &mut selector)?;
    }
    selector.finish()?;
    copy(&mut reader, &mut std::io::sink())?;
    Ok(())
}

/// Extracts the contents of a .conda package archive by fully reading the stream and then decompressing
pub fn extract_conda_via_buffering(
    reader: impl Read,
    destination: &Path,
) -> Result<ExtractResult, ExtractError> {
    process_with_hashing(reader, |reader| {
        extract_conda_via_buffering_without_hashing(reader, destination)
    })
}

/// Extracts a buffered `.conda` package without computing its package hashes.
pub(crate) fn extract_conda_via_buffering_without_hashing(
    mut reader: impl Read,
    destination: &Path,
) -> Result<(), ExtractError> {
    // delete destination first, as this method is usually used as a fallback from a failed streaming decompression
    if destination.exists() {
        std::fs::remove_dir_all(destination).map_err(ExtractError::CouldNotCreateDestination)?;
    }
    std::fs::create_dir_all(destination).map_err(ExtractError::CouldNotCreateDestination)?;

    // Create a SpooledTempFile with a 5MB limit
    let mut temp_file = SpooledTempFile::new(5 * 1024 * 1024);
    copy(&mut reader, &mut temp_file)?;
    let mut archive = CondaZipArchive::open(temp_file)?;
    for section in [CondaZipSection::Pkg, CondaZipSection::Info] {
        extract_section(archive.section(section)?, destination)?;
    }
    Ok(())
}

/// Unpacks the streamed ZIP member `zip_file` if it is the `info-` or `pkg-`
/// member, and skips over it otherwise.
fn extract_zipfile<R: std::io::Read>(
    zip_file: ZipFile<'_, R>,
    destination: &Path,
    selector: &mut CondaMemberSelector,
) -> Result<(), ExtractError> {
    // Dropping a streamed `ZipFile` reads the rest of the member. Using
    // [`ManuallyDrop`] prevents that when an error is returned, including the
    // error for a member the selector rejects.
    let mut file = ManuallyDrop::new(zip_file);
    if selector.visit(&file.name()?)?.is_some() {
        extract_section(&mut *file, destination)?;
    } else {
        std::io::copy(&mut *file, &mut std::io::sink())?;
    }
    // Take the file out of the [`ManuallyDrop`] to properly drop it.
    let _ = ManuallyDrop::into_inner(file);
    Ok(())
}

/// Unpacks the `info-` or `pkg-` member read from `reader` into `destination`.
fn extract_section(reader: impl Read, destination: &Path) -> Result<(), ExtractError> {
    let mut archive = stream_tar_zst(reader)?;
    unpack_tar_archive_sync(&mut archive, destination)?;
    drain_decoder(archive.into_inner())
}

/// Unpacks a tar archive into `destination`.
///
/// Entry paths are sanitized like [`tar::Entry::unpack_in`] does, but each
/// parent directory is validated against the destination only the first time
/// it is seen. `unpack_in` canonicalizes both the parent and the destination
/// for every entry, which dominates extraction time on Windows.
///
/// With [`PARALLEL_WRITES`], small regular files are written on the rayon thread
/// pool. An entry whose result depends on the files before it is only unpacked
/// once those are written, so the outcome is the same as unpacking in order.
///
/// Mtimes are set manually, see [`entry_mtime`], with error handling, so
/// filesystems like exFAT that cannot represent timestamps before 1980-01-01
/// do not fail the extraction.
fn unpack_tar_archive_sync<R: Read>(
    archive: &mut tar::Archive<R>,
    destination: &Path,
) -> Result<(), ExtractError> {
    archive.set_preserve_mtime(false);

    // Canonicalized so the containment checks, which canonicalize each
    // parent, compare paths of the same form. On Windows this is the `\\?\`
    // verbatim form, which also lifts the MAX_PATH limit.
    let destination = std::fs::canonicalize(destination).map_err(ExtractError::IoError)?;
    let mut validated_parents: HashSet<PathBuf> = HashSet::new();
    let mut entries = archive.entries().map_err(ExtractError::IoError)?;

    loop {
        // Leaving the scope waits for all files that are still being written.
        let writes = PendingWrites::default();
        let next = rayon::in_place_scope(|scope| {
            unpack_independent_files(
                &mut entries,
                &destination,
                &mut validated_parents,
                &writes,
                scope,
            )
        });
        if let Some(err) = writes.error.into_inner().unwrap() {
            return Err(err);
        }
        let Some(TarEntry {
            mut entry,
            path,
            file_dst,
            mtime,
            is_regular_file,
        }) = next?
        else {
            return Ok(());
        };

        // A link can redirect a directory that was validated earlier, so
        // every parent is validated again after one.
        let entry_type = entry.header().entry_type();
        if entry_type.is_symlink() || entry_type.is_hard_link() {
            validated_parents.clear();
        }
        validate_parent(&destination, &file_dst, &mut validated_parents)
            .map_err(|err| unpack_error(&path, err))?;

        if is_regular_file {
            let (size, mode) = (entry.size(), entry.header().mode().ok());
            unpack_file(&mut entry, size, mode, &file_dst, mtime)
                .map_err(|err| unpack_error(&path, err))?;
        } else {
            if entry_type.is_hard_link() {
                unpack_hard_link(&destination, &entry, &file_dst)
            } else {
                entry.unpack(&file_dst).map(|_| ())
            }
            .map_err(|err| unpack_error(&path, err))?;
            set_mtime_safe(&file_dst, mtime);
        }
    }
}

/// An entry that maps to a path inside the destination.
struct TarEntry<'a, R: Read> {
    entry: tar::Entry<'a, R>,
    /// The path in the archive, for error messages.
    path: PathBuf,
    file_dst: PathBuf,
    mtime: SystemTime,
    is_regular_file: bool,
}

/// Creating and closing files is slow on Windows and dominates the extraction of
/// packages with many small files. On Linux it is cheap, and handing the files to
/// other threads costs more than it saves.
const PARALLEL_WRITES: bool = cfg!(windows);

/// Largest file that is read into memory to write it on the thread pool.
const MAX_PARALLEL_FILE_SIZE: u64 = 256 * 1024;

/// Limits the memory held by files of one archive that wait to be written.
const MAX_PENDING_BYTES: usize = 4 * 1024 * 1024;

/// The least a pending file counts towards [`MAX_PENDING_BYTES`], which also
/// limits how many small files can be pending.
const MIN_PENDING_FILE_BYTES: usize = 4 * 1024;

/// The state shared with the tasks that write files.
#[derive(Default)]
struct PendingWrites {
    bytes: AtomicUsize,
    failed: AtomicBool,
    error: Mutex<Option<ExtractError>>,
}

impl PendingWrites {
    fn fail(&self, err: ExtractError) {
        self.error.lock().unwrap().get_or_insert(err);
        self.failed.store(true, Ordering::Relaxed);
    }
}

/// Unpacks regular files until an entry has to wait for the files before it,
/// and returns that entry without unpacking it. Returns `None` at the end of
/// the archive or when writing a file failed.
fn unpack_independent_files<'a, 'scope, R: Read>(
    entries: &mut tar::Entries<'a, R>,
    destination: &Path,
    validated_parents: &mut HashSet<PathBuf>,
    writes: &'scope PendingWrites,
    scope: &rayon::Scope<'scope>,
) -> Result<Option<TarEntry<'a, R>>, ExtractError> {
    // Lowercase, because names that only differ in case are the same file on
    // some filesystems.
    let mut pending_names: HashSet<String> = HashSet::new();

    for entry in entries {
        if writes.failed.load(Ordering::Relaxed) {
            break;
        }
        let mut entry = entry.map_err(ExtractError::IoError)?;
        let entry_type = entry.header().entry_type();
        let mtime = sync_entry_mtime(&mut entry);
        let path = entry.path().map_err(ExtractError::IoError)?.into_owned();
        // Old tar formats mark directories with a trailing slash only.
        let is_old_dir = entry_type.is_file()
            && entry.header().as_ustar().is_none()
            && entry.path_bytes().ends_with(b"/");
        let is_regular_file = entry_type.is_file() && !is_old_dir;

        // Entries with `..` components or that resolve to the destination
        // itself are skipped, like `unpack_in` does.
        let Some(file_dst) = unpacked_destination_path(destination, &path) else {
            continue;
        };

        if cfg!(windows) && entry_type.is_symlink() {
            // Creating symlinks requires elevated privileges or developer
            // mode on Windows. Packages that ship them still extract, minus
            // the links.
            tracing::warn!("Skipping symlink in tar archive: {}", path.display());
            continue;
        }

        // Filesystems disagree on which non-ASCII names are the same file, so
        // those are never written at the same time as other files.
        let is_independent = is_regular_file
            && (!PARALLEL_WRITES
                || (!validated_parents.contains(&file_dst)
                    && file_dst
                        .strip_prefix(destination)
                        .ok()
                        .and_then(Path::to_str)
                        .filter(|name| name.is_ascii())
                        .is_some_and(|name| pending_names.insert(name.to_ascii_lowercase()))));
        if !is_independent {
            return Ok(Some(TarEntry {
                entry,
                path,
                file_dst,
                mtime,
                is_regular_file,
            }));
        }

        validate_parent(destination, &file_dst, validated_parents)
            .map_err(|err| unpack_error(&path, err))?;

        let (size, mode) = (entry.size(), entry.header().mode().ok());
        let cost = usize::try_from(size)
            .unwrap_or(usize::MAX)
            .max(MIN_PENDING_FILE_BYTES);
        // Write the file here if the thread pool can't keep up. Waiting for it
        // instead could deadlock if this already runs on the thread pool.
        if !PARALLEL_WRITES
            || size > MAX_PARALLEL_FILE_SIZE
            || writes.bytes.load(Ordering::Relaxed).saturating_add(cost) > MAX_PENDING_BYTES
        {
            unpack_file(&mut entry, size, mode, &file_dst, mtime)
                .map_err(|err| unpack_error(&path, err))?;
            continue;
        }

        let mut contents = Vec::with_capacity(size as usize);
        entry
            .read_to_end(&mut contents)
            .map_err(|err| unpack_error(&path, err))?;
        writes.bytes.fetch_add(cost, Ordering::Relaxed);
        scope.spawn(move |_| {
            if !writes.failed.load(Ordering::Relaxed)
                && let Err(err) = unpack_file(&mut &contents[..], size, mode, &file_dst, mtime)
            {
                writes.fail(unpack_error(&path, err));
            }
            drop(contents);
            writes.bytes.fetch_sub(cost, Ordering::Relaxed);
        });
    }

    Ok(None)
}

/// Creates the parent directory of `file_dst`, after checking that it is inside
/// `destination`, unless that was already done.
fn validate_parent(
    destination: &Path,
    file_dst: &Path,
    validated_parents: &mut HashSet<PathBuf>,
) -> std::io::Result<()> {
    if let Some(parent) = file_dst.parent()
        && !validated_parents.contains(parent)
    {
        ensure_dir_inside(destination, parent)?;
        validated_parents.insert(parent.to_path_buf());
    }
    Ok(())
}

/// The modification time to give the extracted `entry`.
fn sync_entry_mtime<R: Read>(entry: &mut tar::Entry<'_, R>) -> SystemTime {
    let pax_mtime = entry
        .pax_extensions()
        .ok()
        .flatten()
        .and_then(|mut extensions| {
            extensions
                .find_map(|extension| {
                    extension
                        .ok()
                        .filter(|extension| extension.key_bytes() == PAX_MTIME_KEY)
                })
                .map(|extension| extension.value_bytes().to_vec())
        });
    entry_mtime(pax_mtime.as_deref(), entry.header().mtime().ok())
}

/// Names the archive entry in an error from unpacking it.
fn unpack_error(entry_path: &Path, err: std::io::Error) -> ExtractError {
    ExtractError::IoError(std::io::Error::new(
        err.kind(),
        format!("failed to unpack `{}`: {err}", entry_path.display()),
    ))
}

/// Largest write buffer used when unpacking a regular file.
const UNPACK_WRITE_BUFFER_SIZE: usize = 128 * 1024;

/// Writes the `contents` of a regular file entry to `file_dst`.
///
/// [`tar::Entry::unpack`] copies with 8 KiB writes; buffering up to the file
/// size cuts the number of write calls, which dominates on Windows. The mtime
/// is set through the open handle, saving a reopen per file.
fn unpack_file(
    contents: &mut impl Read,
    size: u64,
    #[cfg_attr(not(unix), allow(unused_variables))] mode: Option<u32>,
    file_dst: &Path,
    mtime: SystemTime,
) -> std::io::Result<()> {
    fn create_new(path: &Path) -> std::io::Result<std::fs::File> {
        std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
    }

    // Always write a new file instead of truncating in place, so an existing
    // hard link or symlink at the destination cannot redirect the write.
    let file = match create_new(file_dst) {
        Ok(file) => file,
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            std::fs::remove_file(file_dst)?;
            create_new(file_dst)?
        }
        Err(err) => return Err(err),
    };

    let capacity = usize::try_from(size)
        .unwrap_or(UNPACK_WRITE_BUFFER_SIZE)
        .min(UNPACK_WRITE_BUFFER_SIZE);
    let mut writer = std::io::BufWriter::with_capacity(capacity, file);
    copy(contents, &mut writer)?;
    let file = writer
        .into_inner()
        .map_err(std::io::IntoInnerError::into_error)?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if let Some(mode) = mode {
            file.set_permissions(std::fs::Permissions::from_mode(mode & 0o777))?;
        }
    }

    if let Err(e) = file.set_times(std::fs::FileTimes::new().set_modified(mtime)) {
        tracing::warn!(
            "Failed to set mtime for '{}': {}. \
             The target filesystem may not support this timestamp. \
             This does not affect package integrity.",
            file_dst.display(),
            e
        );
    }

    Ok(())
}

/// Creates `dir` and any missing ancestors, after checking that the deepest
/// existing ancestor resolves inside `destination`. Checking before creating
/// keeps a symlinked ancestor from leading directory creation outside the
/// destination.
fn ensure_dir_inside(destination: &Path, dir: &Path) -> std::io::Result<()> {
    let mut missing = Vec::new();
    let mut ancestor = dir;
    while ancestor.symlink_metadata().is_err() {
        missing.push(ancestor);
        match ancestor.parent() {
            Some(parent) => ancestor = parent,
            None => break,
        }
    }

    validate_inside(destination, ancestor)?;
    for dir in missing.into_iter().rev() {
        match std::fs::create_dir(dir) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

/// Errors when the canonical form of `path` is not inside `destination`,
/// which must come from [`std::fs::canonicalize`].
fn validate_inside(destination: &Path, path: &Path) -> std::io::Result<()> {
    let canonical = std::fs::canonicalize(path)?;
    if canonical.starts_with(destination) {
        Ok(())
    } else {
        Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "trying to unpack outside of destination path: {}",
                path.display()
            ),
        ))
    }
}

/// Creates the hard link described by `entry` at `file_dst`. The link source
/// is resolved relative to the destination and must already exist inside it.
fn unpack_hard_link<R: Read>(
    destination: &Path,
    entry: &tar::Entry<'_, R>,
    file_dst: &Path,
) -> std::io::Result<()> {
    let link_name = entry.link_name()?.ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "hard link entry without a link name",
        )
    })?;
    let link_src = unpacked_destination_path(destination, &link_name).ok_or_else(|| {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "hard link source escapes the destination: {}",
                link_name.display()
            ),
        )
    })?;
    validate_inside(destination, &link_src)?;
    match std::fs::hard_link(&link_src, file_dst) {
        // A retried extraction into the same destination finds the link from
        // the previous attempt.
        Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
            std::fs::remove_file(file_dst)?;
            std::fs::hard_link(&link_src, file_dst)
        }
        result => result,
    }
}

/// Resolves the on-disk path a tar entry is unpacked to, mirroring the
/// sanitization in [`tar::Entry::unpack_in`]: absolute-path roots and `.`
/// components are stripped and a `..` component makes the entry unsafe.
///
/// Returns `None` when the entry would not map to a distinct path inside
/// `destination`, so callers never set metadata on a path that could resolve
/// outside the extraction directory.
fn unpacked_destination_path(destination: &Path, entry_path: &Path) -> Option<PathBuf> {
    let mut full_path = destination.to_path_buf();
    for component in entry_path.components() {
        match component {
            Component::Prefix(_) | Component::RootDir | Component::CurDir => {}
            Component::ParentDir => return None,
            Component::Normal(part) => full_path.push(part),
        }
    }

    if full_path == destination {
        return None;
    }

    Some(full_path)
}

/// Sets the modification time of `path` itself, without following a symlink,
/// logging a warning on failure instead of propagating the error. Never following keeps a symlink entry from
/// redirecting the write to a location outside the destination.
fn set_mtime_safe(path: &Path, mtime: SystemTime) {
    let times = std::fs::FileTimes::new()
        .set_accessed(mtime)
        .set_modified(mtime);

    if let Err(e) = std::fs::set_times_nofollow(path, times) {
        tracing::warn!(
            "Failed to set mtime for '{}': {}. \
             The target filesystem may not support this timestamp. \
             This does not affect package integrity.",
            path.display(),
            e
        );
    }
}

// Define a custom reader to track file size
pub(crate) struct SizeCountingReader<R> {
    inner: R,
    size: u64,
}

impl<R> SizeCountingReader<R> {
    pub(crate) fn new(inner: R) -> Self {
        Self { inner, size: 0 }
    }

    pub(crate) fn finalize(self) -> (R, u64) {
        (self.inner, self.size)
    }
}

impl<R: Read> Read for SizeCountingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let bytes_read = self.inner.read(buf)?;
        self.size += bytes_read as u64;
        Ok(bytes_read)
    }
}

// AsyncRead implementation for use with tokio
impl<R: tokio::io::AsyncRead + Unpin> tokio::io::AsyncRead for SizeCountingReader<R> {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut tokio::io::ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        let previously_filled = buf.filled().len();

        // Since R: Unpin, we can safely use get_mut
        let this = self.as_mut().get_mut();
        let reader = std::pin::Pin::new(&mut this.inner);

        match reader.poll_read(cx, buf) {
            std::task::Poll::Ready(Ok(())) => {
                let bytes_read = buf.filled().len() - previously_filled;
                this.size += bytes_read as u64;
                std::task::Poll::Ready(Ok(()))
            }
            other => other,
        }
    }
}

/// Helper function to compute hashes and size while processing a tar archive
pub(crate) fn process_with_hashing<E, R, F>(reader: R, processor: F) -> Result<ExtractResult, E>
where
    R: Read,
    E: From<std::io::Error>,
    F: FnOnce(
        &mut SizeCountingReader<
            &mut rattler_digest::HashingReader<
                rattler_digest::HashingReader<R, rattler_digest::Sha256>,
                rattler_digest::Md5,
            >,
        >,
    ) -> Result<(), E>,
{
    // Wrap the reading in additional readers that will compute the hashes of the file while its
    // being read, and count the total size.
    let sha256_reader = rattler_digest::HashingReader::<_, rattler_digest::Sha256>::new(reader);
    let mut md5_reader =
        rattler_digest::HashingReader::<_, rattler_digest::Md5>::new(sha256_reader);
    let mut size_reader = SizeCountingReader::new(&mut md5_reader);

    // Every extractor reads its input to the end, so the hashes cover the
    // whole stream once it returns.
    processor(&mut size_reader)?;

    // Get the size and hashes
    let (_, total_size) = size_reader.finalize();

    // An empty stream decodes as an empty archive without any decoder
    // complaining, so reject it here.
    if total_size == 0 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "no data was read from the package stream - the stream may have been truncated",
        )
        .into());
    }
    let (sha256_reader, md5) = md5_reader.finalize();
    let (_, sha256) = sha256_reader.finalize();

    Ok(ExtractResult {
        sha256,
        md5,
        total_size,
    })
}
