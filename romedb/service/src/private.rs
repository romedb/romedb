//! Files and folders that only the user who runs the service may use, and the other
//! things the service asks of the operating system: one lock for a folder, a flush of a
//! folder, random bytes.
//!
//! On Unix a private file has mode 0600 and a private folder 0700, and a path is opened
//! with `O_NOFOLLOW`, so a symbolic link in the last place of a path is refused.
//!
//! On Windows a private file or folder has a protected access list with one entry: full
//! control for the user of the process. A folder's entry is inherited by what is made in
//! it. A path is opened with `FILE_FLAG_OPEN_REPARSE_POINT` and refused when it names a
//! reparse point (a symbolic link or a junction). Administrators and the system can still
//! take a file, as root can on Unix.
use std::{fs::File, io, path::Path};

/// A new private folder. With `recursive`, missing parents are made private too and an
/// existing folder is accepted; without it, an existing folder is `AlreadyExists`.
pub(crate) fn create_folder(path: &Path, recursive: bool) -> io::Result<()> {
    platform::create_folder(path, recursive)
}

/// A new private file, open for writing (and reading with `read`). Fails with
/// `AlreadyExists` when the path exists, also as a link.
pub(crate) fn create_new(path: &Path, read: bool) -> io::Result<File> {
    platform::create(path, read, Create::New)
}

/// A private file open for reading and writing; made when it is missing, kept as it is
/// when it exists.
pub(crate) fn open_or_create(path: &Path) -> io::Result<File> {
    platform::create(path, true, Create::Keep)
}

/// A private file open for writing with no content; made when it is missing.
pub(crate) fn create_truncated(path: &Path) -> io::Result<File> {
    platform::create(path, false, Create::Truncate)
}

/// An existing file open for reading. A link in the last place of the path is refused.
/// Never waits: a FIFO in the place of the file does not block the open.
pub(crate) fn open_read(path: &Path) -> io::Result<File> {
    platform::open_read(path)
}

/// True when the open file is a regular file with one name, owned by the user of the
/// process, that no other user may read or write.
pub(crate) fn is_private_file(file: &File) -> io::Result<bool> {
    platform::is_private_file(file)
}

/// True when the file has one name: no hard link gives it a second path.
#[cfg(not(unix))]
pub(crate) fn has_one_name(path: &Path) -> io::Result<bool> {
    platform::has_one_name(path)
}

/// Takes the one lock of a file without waiting. False when another process holds it.
/// The lock ends when the file is closed.
pub(crate) fn lock_exclusive(file: &File) -> bool {
    platform::lock_exclusive(file)
}

/// Makes a change of the folder's names durable (a new file, a rename, a removal).
/// Windows has no such call: its file system journals these changes itself.
pub(crate) fn sync_folder(path: &Path) -> io::Result<()> {
    platform::sync_folder(path)
}

/// Bytes from the operating system's random generator.
pub(crate) fn random_bytes<const N: usize>() -> io::Result<[u8; N]> {
    let mut bytes = [0u8; N];
    platform::fill_random(&mut bytes)?;
    Ok(bytes)
}

#[derive(Clone, Copy, PartialEq)]
enum Create {
    New,
    Keep,
    Truncate,
}

#[cfg(unix)]
mod platform {
    use super::Create;
    use std::{
        fs::{DirBuilder, File, OpenOptions},
        io::{self, Read},
        os::unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt},
            io::AsRawFd,
        },
        path::Path,
    };

    pub(super) fn create_folder(path: &Path, recursive: bool) -> io::Result<()> {
        DirBuilder::new()
            .recursive(recursive)
            .mode(0o700)
            .create(path)
    }

    pub(super) fn create(path: &Path, read: bool, create: Create) -> io::Result<File> {
        let mut options = OpenOptions::new();
        options
            .read(read)
            .write(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW);
        match create {
            Create::New => options.create_new(true),
            Create::Keep => options.create(true).truncate(false),
            Create::Truncate => options.create(true).truncate(true),
        };
        options.open(path)
    }

    pub(super) fn open_read(path: &Path) -> io::Result<File> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
    }

    pub(super) fn is_private_file(file: &File) -> io::Result<bool> {
        let metadata = file.metadata()?;
        Ok(metadata.is_file()
            && metadata.nlink() == 1
            && metadata.uid() == unsafe { libc::geteuid() }
            && metadata.mode() & 0o777 == 0o600)
    }

    pub(super) fn lock_exclusive(file: &File) -> bool {
        unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
    }

    pub(super) fn sync_folder(path: &Path) -> io::Result<()> {
        File::open(path)?.sync_all()
    }

    pub(super) fn fill_random(bytes: &mut [u8]) -> io::Result<()> {
        File::open("/dev/urandom")?.read_exact(bytes)
    }
}

#[cfg(windows)]
mod platform {
    use super::Create;
    use std::{
        ffi::c_void,
        fs::{File, OpenOptions},
        io,
        mem::{size_of, zeroed},
        os::windows::{
            ffi::OsStrExt,
            fs::{MetadataExt, OpenOptionsExt},
            io::{AsRawHandle, FromRawHandle},
        },
        path::Path,
        ptr::null_mut,
    };
    use windows_sys::Win32::{
        Foundation::{
            CloseHandle, LocalFree, ERROR_ALREADY_EXISTS, GENERIC_READ, GENERIC_WRITE, HANDLE,
            INVALID_HANDLE_VALUE,
        },
        Security::{
            Authorization::{
                ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW,
                GetSecurityInfo, SDDL_REVISION_1, SE_FILE_OBJECT,
            },
            CreateWellKnownSid,
            Cryptography::{BCryptGenRandom, BCRYPT_USE_SYSTEM_PREFERRED_RNG},
            EqualSid, GetAce, GetTokenInformation, TokenUser, WinBuiltinAdministratorsSid,
            WinLocalSystemSid, ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, DACL_SECURITY_INFORMATION,
            OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, SECURITY_ATTRIBUTES,
            TOKEN_QUERY, TOKEN_USER, WELL_KNOWN_SID_TYPE,
        },
        Storage::FileSystem::{
            CreateDirectoryW, CreateFileW, GetFileInformationByHandle, BY_HANDLE_FILE_INFORMATION,
            CREATE_ALWAYS, CREATE_NEW, FILE_ATTRIBUTE_DIRECTORY, FILE_ATTRIBUTE_NORMAL,
            FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_ALWAYS,
        },
        System::Threading::{GetCurrentProcess, OpenProcessToken},
    };

    const ACCESS_ALLOWED_ACE_TYPE: u8 = 0;
    const ACCESS_DENIED_ACE_TYPE: u8 = 1;
    const INHERIT_ONLY_ACE: u8 = 0x08;
    const MAX_SID_BYTES: usize = 68;

    fn wide(path: &Path) -> io::Result<Vec<u16>> {
        let mut text: Vec<u16> = path.as_os_str().encode_wide().collect();
        if text.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path holds a NUL character",
            ));
        }
        text.push(0);
        Ok(text)
    }

    fn refused_link() -> io::Error {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is a link, not a file or a folder",
        )
    }

    /// The user of the process, as the bytes of a `TOKEN_USER` whose SID follows it.
    struct CurrentUser(Vec<u8>);

    impl CurrentUser {
        fn read() -> io::Result<Self> {
            unsafe {
                let mut token: HANDLE = null_mut();
                if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let mut buffer = vec![0u8; size_of::<TOKEN_USER>() + MAX_SID_BYTES];
                let mut used = 0u32;
                let read = GetTokenInformation(
                    token,
                    TokenUser,
                    buffer.as_mut_ptr().cast(),
                    buffer.len() as u32,
                    &mut used,
                );
                let error = io::Error::last_os_error();
                CloseHandle(token);
                if read == 0 {
                    return Err(error);
                }
                Ok(Self(buffer))
            }
        }

        fn sid(&self) -> PSID {
            // The buffer is not aligned for a TOKEN_USER: read its first field unaligned.
            unsafe {
                std::ptr::read_unaligned(self.0.as_ptr().cast::<TOKEN_USER>())
                    .User
                    .Sid
            }
        }
    }

    /// A security descriptor that gives full control to the user of the process and to
    /// no one else, and takes nothing from the folder above. `inherit`: what is made in
    /// the folder gets the same entry.
    struct PrivateDescriptor(PSECURITY_DESCRIPTOR);

    impl PrivateDescriptor {
        fn new(inherit: bool) -> io::Result<Self> {
            let user = CurrentUser::read()?;
            unsafe {
                let mut text: *mut u16 = null_mut();
                if ConvertSidToStringSidW(user.sid(), &mut text) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let mut length = 0;
                while *text.add(length) != 0 {
                    length += 1;
                }
                let sid = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
                LocalFree(text.cast());
                // D:P = a protected access list; A = allow; FA = full access to a file.
                let flags = if inherit { "OICI" } else { "" };
                let sddl: Vec<u16> = format!("D:P(A;{flags};FA;;;{sid})")
                    .encode_utf16()
                    .chain([0])
                    .collect();
                let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
                if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                    sddl.as_ptr(),
                    SDDL_REVISION_1,
                    &mut descriptor,
                    null_mut(),
                ) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                Ok(Self(descriptor))
            }
        }

        fn attributes(&self) -> SECURITY_ATTRIBUTES {
            SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: self.0,
                bInheritHandle: 0,
            }
        }
    }

    impl Drop for PrivateDescriptor {
        fn drop(&mut self) {
            unsafe { LocalFree(self.0) };
        }
    }

    fn information(file: &File) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        unsafe {
            let mut information: BY_HANDLE_FILE_INFORMATION = zeroed();
            if GetFileInformationByHandle(file.as_raw_handle() as HANDLE, &mut information) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(information)
        }
    }

    pub(super) fn create_folder(path: &Path, recursive: bool) -> io::Result<()> {
        if recursive {
            if path.is_dir() {
                return Ok(());
            }
            if let Some(parent) = path
                .parent()
                .filter(|parent| !parent.as_os_str().is_empty())
            {
                create_folder(parent, true)?;
            }
        }
        let descriptor = PrivateDescriptor::new(true)?;
        let attributes = descriptor.attributes();
        if unsafe { CreateDirectoryW(wide(path)?.as_ptr(), &attributes) } != 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        // Another request made the same folder in between.
        if recursive && error.raw_os_error() == Some(ERROR_ALREADY_EXISTS as i32) && path.is_dir() {
            return Ok(());
        }
        Err(error)
    }

    pub(super) fn create(path: &Path, read: bool, create: Create) -> io::Result<File> {
        let descriptor = PrivateDescriptor::new(false)?;
        let attributes = descriptor.attributes();
        let access = GENERIC_WRITE | if read { GENERIC_READ } else { 0 };
        let disposition = match create {
            Create::New => CREATE_NEW,
            Create::Keep => OPEN_ALWAYS,
            Create::Truncate => CREATE_ALWAYS,
        };
        // The share mode of the standard library, so that the file can be renamed and
        // removed while it is open, as on Unix.
        let handle = unsafe {
            CreateFileW(
                wide(path)?.as_ptr(),
                access,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                &attributes,
                disposition,
                FILE_ATTRIBUTE_NORMAL | FILE_FLAG_OPEN_REPARSE_POINT,
                null_mut(),
            )
        };
        if handle == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        let file = unsafe { File::from_raw_handle(handle.cast()) };
        // An existing link was opened itself, not what it names: refuse it.
        if information(&file)?.dwFileAttributes
            & (FILE_ATTRIBUTE_REPARSE_POINT | FILE_ATTRIBUTE_DIRECTORY)
            != 0
        {
            return Err(refused_link());
        }
        Ok(file)
    }

    pub(super) fn open_read(path: &Path) -> io::Result<File> {
        let file = OpenOptions::new()
            .read(true)
            .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
            .open(path)?;
        if file.metadata()?.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(refused_link());
        }
        Ok(file)
    }

    fn well_known(kind: WELL_KNOWN_SID_TYPE) -> io::Result<[u8; MAX_SID_BYTES]> {
        let mut sid = [0u8; MAX_SID_BYTES];
        let mut size = sid.len() as u32;
        if unsafe { CreateWellKnownSid(kind, null_mut(), sid.as_mut_ptr().cast(), &mut size) } == 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(sid)
    }

    pub(super) fn is_private_file(file: &File) -> io::Result<bool> {
        let information = information(file)?;
        if information.dwFileAttributes & (FILE_ATTRIBUTE_DIRECTORY | FILE_ATTRIBUTE_REPARSE_POINT)
            != 0
            || information.nNumberOfLinks != 1
        {
            return Ok(false);
        }
        let user = CurrentUser::read()?;
        let system = well_known(WinLocalSystemSid)?;
        let administrators = well_known(WinBuiltinAdministratorsSid)?;
        // The user, and the two that can take any file anyway.
        let trusted = |sid: PSID| unsafe {
            EqualSid(sid, user.sid()) != 0
                || EqualSid(sid, system.as_ptr() as PSID) != 0
                || EqualSid(sid, administrators.as_ptr() as PSID) != 0
        };
        unsafe {
            let mut owner: PSID = null_mut();
            let mut list: *mut ACL = null_mut();
            let mut descriptor: PSECURITY_DESCRIPTOR = null_mut();
            let status = GetSecurityInfo(
                file.as_raw_handle() as HANDLE,
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                null_mut(),
                &mut list,
                null_mut(),
                &mut descriptor,
            );
            if status != 0 {
                return Err(io::Error::from_raw_os_error(status as i32));
            }
            // No access list means access for everyone. A file system without access
            // lists (FAT, some network shares) has none, and cannot hold a private file.
            let mut private = !owner.is_null() && trusted(owner) && !list.is_null();
            let mut index = 0;
            while private && index < u32::from((*list).AceCount) {
                let mut entry: *mut c_void = null_mut();
                if GetAce(list, index, &mut entry) == 0 {
                    private = false;
                    break;
                }
                let header = std::ptr::read_unaligned(entry.cast::<ACE_HEADER>());
                let applies = header.AceFlags & INHERIT_ONLY_ACE == 0;
                private = match header.AceType {
                    ACCESS_ALLOWED_ACE_TYPE => {
                        let allowed = entry.cast::<ACCESS_ALLOWED_ACE>();
                        let mask = std::ptr::read_unaligned(std::ptr::addr_of!((*allowed).Mask));
                        let sid: PSID = std::ptr::addr_of_mut!((*allowed).SidStart).cast();
                        !applies || mask == 0 || trusted(sid)
                    }
                    ACCESS_DENIED_ACE_TYPE => true,
                    // An entry of a kind this check does not read.
                    _ => false,
                };
                index += 1;
            }
            LocalFree(descriptor);
            Ok(private)
        }
    }

    pub(super) fn has_one_name(path: &Path) -> io::Result<bool> {
        Ok(information(&open_read(path)?)?.nNumberOfLinks == 1)
    }

    pub(super) fn lock_exclusive(file: &File) -> bool {
        file.try_lock().is_ok()
    }

    pub(super) fn sync_folder(_path: &Path) -> io::Result<()> {
        Ok(())
    }

    pub(super) fn fill_random(bytes: &mut [u8]) -> io::Result<()> {
        let status = unsafe {
            BCryptGenRandom(
                null_mut(),
                bytes.as_mut_ptr(),
                bytes.len() as u32,
                BCRYPT_USE_SYSTEM_PREFERRED_RNG,
            )
        };
        if status != 0 {
            return Err(io::Error::other(
                "the system random generator is unavailable",
            ));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{ErrorKind, Read, Write};

    #[test]
    fn a_new_file_is_private_and_a_second_name_or_a_wider_list_is_not() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("secret");
        let mut file = create_new(&path, true).unwrap();
        file.write_all(b"value").unwrap();
        assert!(is_private_file(&file).unwrap());
        assert_eq!(
            create_new(&path, false).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        let mut text = String::new();
        open_read(&path).unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "value");
        // A second name of the same file.
        std::fs::hard_link(&path, folder.path().join("alias")).unwrap();
        assert!(!is_private_file(&open_read(&path).unwrap()).unwrap());
        std::fs::remove_file(folder.path().join("alias")).unwrap();
        assert!(is_private_file(&open_read(&path).unwrap()).unwrap());
        // A folder is not a private file.
        assert!(open_read(folder.path())
            .and_then(|folder| is_private_file(&folder))
            .map_or(true, |private| !private));
    }

    #[test]
    fn open_or_create_keeps_content_and_create_truncated_removes_it() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("state");
        open_or_create(&path).unwrap().write_all(b"kept").unwrap();
        let mut text = String::new();
        open_or_create(&path)
            .unwrap()
            .read_to_string(&mut text)
            .unwrap();
        assert_eq!(text, "kept");
        create_truncated(&path).unwrap().write_all(b"new").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert!(is_private_file(&open_read(&path).unwrap()).unwrap());
    }

    #[test]
    fn one_holder_has_the_lock_until_its_file_is_closed() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("lock");
        let first = open_or_create(&path).unwrap();
        assert!(lock_exclusive(&first));
        let second = open_or_create(&path).unwrap();
        assert!(!lock_exclusive(&second));
        drop(first);
        assert!(lock_exclusive(&second));
    }

    #[test]
    fn folders_are_made_with_their_parents_and_random_bytes_differ() {
        let folder = tempfile::tempdir().unwrap();
        let deep = folder.path().join("a").join("b").join("c");
        create_folder(&deep, true).unwrap();
        create_folder(&deep, true).unwrap();
        assert!(deep.is_dir());
        assert_eq!(
            create_folder(&deep, false).unwrap_err().kind(),
            ErrorKind::AlreadyExists
        );
        // What is made in a private folder is private.
        let inside = deep.join("file");
        std::fs::write(&inside, b"x").unwrap();
        #[cfg(windows)]
        assert!(is_private_file(&open_read(&inside).unwrap()).unwrap());
        sync_folder(&deep).unwrap();
        let (one, two) = (random_bytes::<32>().unwrap(), random_bytes::<32>().unwrap());
        assert_ne!(one, two);
        assert_ne!(one, [0u8; 32]);
    }

    #[cfg(unix)]
    #[test]
    fn a_symbolic_link_in_the_place_of_a_file_is_refused() {
        let folder = tempfile::tempdir().unwrap();
        let target = folder.path().join("target");
        std::fs::write(&target, b"data").unwrap();
        let link = folder.path().join("link");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert!(open_read(&link).is_err());
        assert!(open_or_create(&link).is_err());
        assert!(create_truncated(&link).is_err());
        assert_eq!(std::fs::read(&target).unwrap(), b"data");
    }
}
