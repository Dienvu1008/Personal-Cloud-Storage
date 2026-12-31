//! Directory-handle-relative file access for one storage root (M3.7, H-1).
//!
//! The root directory is opened **once**. Every later operation names a path *relative to that
//! handle* and walks it one component at a time without following links, so a directory inside the
//! root that is replaced by a symbolic link, a junction or another reparse point is refused, and a
//! root that is moved or replaced after opening cannot redirect an operation to another place. No
//! operation resolves a full path string, so there is no check-then-use gap on the path.
//!
//! This is the only module of the crate that touches the file system under a root. Paths passed in
//! are relative, made of normal components only (no `..`, no root, no prefix), and are validated
//! here again whatever the caller already checked.
//!
//! Residual limits, stated here and in the evidence file: a file that is replaced by a different
//! regular file between two operations is a different file (identity is not tracked across
//! operations), and an attacker who can modify the *contents* of the root directory itself can of
//! course change what is stored there. The module guarantees that nothing outside the root is read,
//! written, moved or removed, and that no link is followed.
use cap_fs_ext::{DirExt, FollowSymlinks, OpenOptionsFollowExt};
use cap_std::ambient_authority;
use cap_std::fs::{Dir, MetadataExt, OpenOptions};
use std::ffi::{OsStr, OsString};
use std::io::{self, Read, Write};
use std::path::{Component, Path};

#[derive(Debug)]
pub(crate) struct Sandbox {
    root: Dir,
}

/// What `symlink_metadata` reports about one name. Never describes the target of a link.
#[derive(Clone, Debug)]
pub(crate) struct Stat {
    pub(crate) len: u64,
    is_dir: bool,
    is_file: bool,
    is_link: bool,
    pub(crate) modified_ns: Option<i64>,
    pub(crate) identity: Option<Vec<u8>>,
}

impl Stat {
    fn unreadable() -> Self {
        Self {
            len: 0,
            is_dir: false,
            is_file: false,
            is_link: false,
            modified_ns: None,
            identity: None,
        }
    }
    pub(crate) fn is_dir(&self) -> bool {
        self.is_dir && !self.is_link
    }
    pub(crate) fn is_file(&self) -> bool {
        self.is_file && !self.is_link
    }
    /// A symbolic link, a junction or, on Windows, any other reparse point.
    pub(crate) fn is_link(&self) -> bool {
        self.is_link
    }
}

fn invalid(msg: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg)
}

fn stat_of(md: &cap_std::fs::Metadata) -> Stat {
    let modified_ns = md
        .modified()
        .ok()
        .map(cap_std::time::SystemTime::into_std)
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok());
    #[cfg(unix)]
    let identity = {
        let mut v = b"unix".to_vec();
        v.extend_from_slice(&md.dev().to_le_bytes());
        v.extend_from_slice(&md.ino().to_le_bytes());
        Some(v)
    };
    #[cfg(windows)]
    let identity = {
        // Kept as in the first import format so that recorded fingerprints still compare equal.
        let mut v = b"wct".to_vec();
        v.extend_from_slice(&md.creation_time().to_le_bytes());
        Some(v)
    };
    #[cfg(not(any(unix, windows)))]
    let identity = None;
    #[allow(unused_mut)]
    let mut is_link = md.is_symlink();
    #[cfg(windows)]
    {
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        if md.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            is_link = true;
        }
    }
    Stat {
        len: md.len(),
        is_dir: md.is_dir(),
        is_file: md.is_file(),
        is_link,
        modified_ns,
        identity,
    }
}

/// Identity of one file object, taken from an open handle (volume and file index on Windows,
/// device and inode on Unix). Two identities are equal only for the same file object. The value
/// keeps a duplicate of the handle open, which does not prevent anyone from renaming or deleting
/// the file (the handles std opens share delete access).
#[derive(Clone, Debug)]
pub(crate) struct FileId(std::sync::Arc<same_file::Handle>);

impl PartialEq for FileId {
    fn eq(&self, other: &Self) -> bool {
        self.0 == other.0
    }
}
impl Eq for FileId {}

fn id_of_handle(f: &std::fs::File) -> io::Result<FileId> {
    // No identity means no proof of ownership: the error makes callers refuse to delete.
    Ok(FileId(std::sync::Arc::new(same_file::Handle::from_file(
        f.try_clone()?,
    )?)))
}
/// A directory entry: its name and what it is, without following anything.
#[derive(Clone, Debug)]
pub(crate) struct Entry {
    pub(crate) name: OsString,
    pub(crate) stat: Stat,
}

impl Sandbox {
    /// Opens the root directory. This is the only place that uses an ambient path.
    pub(crate) fn open(root: &Path) -> io::Result<Self> {
        Ok(Self {
            root: Dir::open_ambient_dir(root, ambient_authority())?,
        })
    }

    /// The directory that contains `rel`, reached without following any link, and the last name.
    fn parent(&self, rel: &Path) -> io::Result<(Dir, OsString)> {
        let mut names: Vec<&OsStr> = Vec::new();
        for c in rel.components() {
            match c {
                Component::Normal(n) => names.push(n),
                _ => return Err(invalid("path must be relative and without `..`")),
            }
        }
        let (last, dirs) = names
            .split_last()
            .ok_or_else(|| invalid("empty relative path"))?;
        let mut cur = self.root.try_clone()?;
        for d in dirs {
            cur = cur.open_dir_nofollow(d)?;
        }
        Ok((cur, (*last).to_os_string()))
    }

    /// The directory `rel` (the root itself for an empty path), without following links.
    fn dir(&self, rel: &Path) -> io::Result<Dir> {
        if rel.as_os_str().is_empty() {
            return self.root.try_clone();
        }
        let (parent, name) = self.parent(rel)?;
        parent.open_dir_nofollow(name)
    }

    pub(crate) fn stat(&self, rel: &Path) -> io::Result<Stat> {
        if rel.as_os_str().is_empty() {
            return Ok(stat_of(&self.root.dir_metadata()?));
        }
        let (parent, name) = self.parent(rel)?;
        Ok(stat_of(&parent.symlink_metadata(name)?))
    }

    /// True when the name exists as anything, including a broken link. Never follows a link.
    pub(crate) fn exists(&self, rel: &Path) -> bool {
        self.stat(rel).is_ok()
    }

    /// True for an existing regular file (not a link).
    pub(crate) fn is_file(&self, rel: &Path) -> bool {
        self.stat(rel).is_ok_and(|s| s.is_file())
    }

    pub(crate) fn open_read(&self, rel: &Path) -> io::Result<std::fs::File> {
        let (parent, name) = self.parent(rel)?;
        let mut o = OpenOptions::new();
        o.read(true);
        o.follow(FollowSymlinks::No);
        let f = parent.open_with(name, &o)?.into_std();
        // A name that became a directory or a device between the walk and the open is not a file.
        if !f.metadata()?.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "not a regular file",
            ));
        }
        Ok(f)
    }

    /// Creates a new file for writing. Fails if the name exists, whatever it is.
    pub(crate) fn create_new(&self, rel: &Path) -> io::Result<std::fs::File> {
        let (parent, name) = self.parent(rel)?;
        let mut o = OpenOptions::new();
        o.write(true).create_new(true);
        o.follow(FollowSymlinks::No);
        Ok(parent.open_with(name, &o)?.into_std())
    }

    /// Creates a new file and returns its identity, taken from the open handle. The identity lets
    /// a later step prove that a name still refers to *this* file and not to a replacement.
    pub(crate) fn create_new_owned(&self, rel: &Path) -> io::Result<(std::fs::File, FileId)> {
        let f = self.create_new(rel)?;
        let id = id_of_handle(&f)?;
        Ok((f, id))
    }

    /// `write_new` that returns the identity of the file it created.
    pub(crate) fn write_new_owned(&self, rel: &Path, text: &str) -> io::Result<FileId> {
        let (mut f, id) = self.create_new_owned(rel)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
        Ok(id)
    }

    /// The identity of the regular file `rel`, from a handle opened without following links.
    pub(crate) fn file_id(&self, rel: &Path) -> io::Result<FileId> {
        id_of_handle(&self.open_read(rel)?)
    }

    /// Removes `rel` only if it is still the file with identity `id`. `Ok(true)`: removed.
    /// `Ok(false)`: the name is absent or refers to some other file, which is left untouched.
    ///
    /// The identity is read from a handle, and the removal then goes through the same verified
    /// directory handle. A very short interval between the two remains, because neither Windows nor
    /// Unix can remove a file through a handle with the standard library: this narrows the exposure
    /// from "any replacement ever" to "a replacement within microseconds", it does not remove it.
    pub(crate) fn remove_if_same(&self, rel: &Path, id: &FileId) -> io::Result<bool> {
        match self.file_id(rel) {
            Ok(cur) if &cur == id => {}
            Ok(_) => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e),
        }
        match self.remove_file(rel) {
            Ok(()) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// `hard_link` to a name in another sandbox, after checking that `from` is still the file
    /// `expected` (when given). Never replaces anything.
    pub(crate) fn link_to(
        &self,
        from: &Path,
        expected: Option<&FileId>,
        to_fs: &Sandbox,
        to: &Path,
    ) -> io::Result<FileId> {
        let cur = self.file_id(from)?;
        if expected.is_some_and(|e| e != &cur) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "the file was replaced by another process",
            ));
        }
        let (fp, fname) = self.parent(from)?;
        let (tp, tname) = to_fs.parent(to)?;
        fp.hard_link(fname, &tp, tname)?;
        Ok(cur)
    }
    /// Creates a new file with `text`, flushed to disk. Fails if the name exists.
    pub(crate) fn write_new(&self, rel: &Path, text: &str) -> io::Result<()> {
        let mut f = self.create_new(rel)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()
    }

    pub(crate) fn read_to_string(&self, rel: &Path) -> io::Result<String> {
        let mut s = String::new();
        self.open_read(rel)?.read_to_string(&mut s)?;
        Ok(s)
    }

    pub(crate) fn create_dir(&self, rel: &Path) -> io::Result<()> {
        let (parent, name) = self.parent(rel)?;
        parent.create_dir(name)
    }

    /// Creates `rel` and its missing parents. An existing component must be a real directory:
    /// a link in its place is an error, not something to follow.
    pub(crate) fn create_dir_all(&self, rel: &Path) -> io::Result<()> {
        let mut cur = std::path::PathBuf::new();
        for c in rel.components() {
            let Component::Normal(n) = c else {
                return Err(invalid("path must be relative and without `..`"));
            };
            cur.push(n);
            match self.create_dir(&cur) {
                Ok(()) => {}
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    if !self.stat(&cur)?.is_dir() {
                        return Err(io::Error::new(
                            io::ErrorKind::AlreadyExists,
                            "exists and is not a directory",
                        ));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        Ok(())
    }

    pub(crate) fn remove_file(&self, rel: &Path) -> io::Result<()> {
        let (parent, name) = self.parent(rel)?;
        parent.remove_file(name)
    }

    pub(crate) fn remove_dir(&self, rel: &Path) -> io::Result<()> {
        let (parent, name) = self.parent(rel)?;
        parent.remove_dir(name)
    }

    /// The entries of a directory, each classified without following links.
    pub(crate) fn read_dir(&self, rel: &Path) -> io::Result<Vec<Entry>> {
        let dir = self.dir(rel)?;
        let mut out = Vec::new();
        for e in dir.entries()? {
            let e = e?;
            let name = e.file_name();
            // The metadata of the directory entry itself: it never follows a link, and it needs no
            // read access to the file (a file that is unreadable is still classified as a file).
            let stat = match e.metadata() {
                Ok(md) => stat_of(&md),
                // Gone since the listing began: it is not there any more.
                Err(err) if err.kind() == io::ErrorKind::NotFound => continue,
                // Unreadable: reported as something that is neither a file nor a directory, so it
                // is never followed or opened.
                Err(_) => Stat::unreadable(),
            };
            out.push(Entry { name, stat });
        }
        Ok(out)
    }

    /// Renames `from` to `to`, which replaces an existing file at `to` on some systems. Only for
    /// names that PCS itself created and owns (journal files). Never for user content.
    pub(crate) fn rename_owned(&self, from: &Path, to: &Path) -> io::Result<()> {
        let (fp, fname) = self.parent(from)?;
        let (tp, tname) = self.parent(to)?;
        fp.rename(fname, &tp, tname)
    }
}
