//! File changes rooted at an open directory, with no symlink traversal.

use std::{
    ffi::OsStr,
    fs::File,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    sync::atomic::{AtomicU64, Ordering},
};

use cap_primitives::{
    ambient_authority,
    fs::{self, DirOptions, FollowSymlinks, OpenOptions},
};

pub(crate) struct Destination(File);

impl Destination {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let mut components = path.components().peekable();
        let mut root = PathBuf::new();
        if matches!(components.peek(), Some(Component::Prefix(_)))
            && let Some(prefix) = components.next()
        {
            root.push(prefix);
        }
        if matches!(components.peek(), Some(Component::RootDir))
            && let Some(component) = components.next()
        {
            root.push(component);
        }
        if root.as_os_str().is_empty() {
            root.push(".");
        }
        let mut directory = fs::open_ambient_dir(&root, ambient_authority())?;
        for component in components {
            directory = match component {
                Component::Normal(name) => open_dir(&directory, name, true)?,
                Component::ParentDir => fs::open_parent_dir(&directory, ambient_authority())?,
                Component::CurDir => continue,
                _ => return Err(invalid_path()),
            };
        }
        Ok(Self(directory))
    }

    fn parent<'p>(&self, path: &'p Path, create: bool) -> io::Result<(File, &'p Path)> {
        let name = path.file_name().ok_or_else(invalid_path)?;
        let mut directory = self.0.try_clone()?;
        for component in path.parent().ok_or_else(invalid_path)?.components() {
            let Component::Normal(component) = component else {
                return Err(invalid_path());
            };
            directory = open_dir(&directory, component, create)?;
        }
        Ok((directory, Path::new(name)))
    }

    pub(crate) fn read(&self, path: &Path) -> io::Result<Option<Vec<u8>>> {
        optional((|| {
            let (directory, name) = self.parent(path, false)?;
            let mut file = open_file(&directory, name)?;
            let mut contents = Vec::new();
            file.read_to_end(&mut contents)?;
            Ok(contents)
        })())
    }

    pub(crate) fn write(&self, path: &Path, contents: &[u8], replace: bool) -> io::Result<()> {
        let (directory, name) = self.parent(path, true)?;
        let current = optional(regular(&directory, name))?;
        if current.is_some() {
            if !replace {
                return Ok(());
            }
            let mut file = open_file(&directory, name)?;
            let mut matching = Vec::new();
            (&mut file)
                .take(contents.len().saturating_add(1) as u64)
                .read_to_end(&mut matching)?;
            if matching == contents {
                return Ok(());
            }
        }

        let (temporary, mut file) = temporary_file(&directory)?;
        let result = (|| {
            file.write_all(contents)?;
            if let Some(current) = current {
                file.set_permissions(current.permissions().into_std(&file)?)?;
            }
            drop(file);
            if replace {
                optional(regular(&directory, name))?;
                fs::rename(&directory, &temporary, &directory, name)?;
            } else if let Err(error) = fs::hard_link(&directory, &temporary, &directory, name) {
                if error.kind() != io::ErrorKind::AlreadyExists {
                    return Err(error);
                }
                regular(&directory, name)?;
            }
            Ok(())
        })();
        let cleanup = optional(fs::remove_file(&directory, &temporary));
        result.and(cleanup.map(|_| ()))
    }

    pub(crate) fn remove(&self, path: &Path) -> io::Result<()> {
        optional((|| {
            let (directory, name) = self.parent(path, false)?;
            regular(&directory, name)?;
            fs::remove_file(&directory, name)
        })())?;
        Ok(())
    }
}

fn open_dir(directory: &File, name: &OsStr, create: bool) -> io::Result<File> {
    let path = Path::new(name);
    let result = fs::open_dir_nofollow(directory, path);
    if create
        && result
            .as_ref()
            .is_err_and(|error| error.kind() == io::ErrorKind::NotFound)
    {
        match fs::create_dir(directory, path, &DirOptions::new()) {
            Ok(()) => {}
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        return fs::open_dir_nofollow(directory, path);
    }
    result
}

fn regular(directory: &File, name: &Path) -> io::Result<fs::Metadata> {
    let metadata = fs::stat(directory, name, FollowSymlinks::No)?;
    if metadata.is_file() {
        Ok(metadata)
    } else {
        Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "output is not a regular file",
        ))
    }
}

fn open_file(directory: &File, name: &Path) -> io::Result<File> {
    regular(directory, name)?;
    let mut options = OpenOptions::new();
    options.read(true)._cap_fs_ext_follow(FollowSymlinks::No);
    let file = fs::open(directory, name, &options)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "output is not a regular file",
        ));
    }
    Ok(file)
}

fn temporary_file(directory: &File) -> io::Result<(PathBuf, File)> {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        ._cap_fs_ext_follow(FollowSymlinks::No);
    #[cfg(unix)]
    {
        use cap_primitives::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    loop {
        let sequence = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = PathBuf::from(format!(".oxblade-{}-{sequence}.tmp", std::process::id()));
        match fs::open(directory, &name, &options) {
            Ok(file) => return Ok((name, file)),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
    }
}

fn optional<T>(result: io::Result<T>) -> io::Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn invalid_path() -> io::Error {
    io::Error::new(
        io::ErrorKind::InvalidInput,
        "invalid destination path component",
    )
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{fs, os::unix::fs::symlink};

    #[test]
    fn replacement_and_removal_stay_at_the_selected_directory_entries() -> io::Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path().join("out");
        let output = Destination::open(&root)?;
        let outside = temp.path().join("original");
        fs::write(&outside, "preserve")?;
        let local = Path::new("view.blade.html");

        fs::hard_link(&outside, root.join(local))?;
        output.write(local, b"skip", false)?;
        assert_eq!(output.read(local)?.as_deref(), Some("preserve".as_bytes()));
        output.write(local, b"replace", true)?;
        assert_eq!(output.read(local)?.as_deref(), Some("replace".as_bytes()));
        assert_eq!(fs::read_to_string(&outside)?, "preserve");
        output.remove(local)?;
        assert!(output.read(local)?.is_none());

        symlink(&outside, root.join(local))?;
        assert!(output.write(local, b"skip", false).is_err());
        assert!(output.remove(local).is_err());
        assert_eq!(fs::read_to_string(&outside)?, "preserve");

        let redirected = temp.path().join("redirected");
        symlink(&root, &redirected)?;
        assert!(Destination::open(&redirected).is_err());
        assert!(Destination::open(&redirected.join("new")).is_err());
        Ok(())
    }
}
