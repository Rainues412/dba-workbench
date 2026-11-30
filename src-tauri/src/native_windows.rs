//! Windows user-scoped secret storage, compatible with the existing Python host.
use crate::{
    desktop_db::{CommandError, Result},
    native_crypto as crypto,
};
use std::{path::Path, ptr};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::{Credentials::*, Cryptography::*},
};
use zeroize::{Zeroize, Zeroizing};
fn wide(value: &str) -> Vec<u16> {
    value.encode_utf16().chain([0]).collect()
}
fn failed() -> CommandError {
    CommandError::new(503, "无法访问 Windows 凭据存储。")
}
fn target(db: &Path, user: i64) -> Vec<u16> {
    let path = std::fs::canonicalize(db)
        .unwrap_or_else(|_| db.to_path_buf())
        .to_string_lossy()
        .trim_start_matches("\\\\?\\")
        .to_lowercase();
    wide(&format!(
        "DBA Workbench vault/{}",
        crypto::digest(format!("{path}:{user}"))
    ))
}
pub fn credential(db: &Path, user: i64, envelope: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
    let mut pointer = ptr::null_mut();
    unsafe {
        if CredReadW(
            target(db, user).as_ptr(),
            CRED_TYPE_GENERIC,
            0,
            &mut pointer,
        ) == 0
        {
            if std::io::Error::last_os_error().raw_os_error() == Some(1168) {
                return Ok(None);
            }
            return Err(failed());
        }
        let data = if (*pointer).CredentialBlobSize == 64 {
            Some(std::slice::from_raw_parts((*pointer).CredentialBlob, 64).to_vec())
        } else {
            None
        };
        CredFree(pointer.cast());
        Ok(data.and_then(|mut bytes| {
            let valid = bytes[..32] == sha256(envelope.as_bytes());
            let value = valid.then(|| Zeroizing::new(bytes[32..].to_vec()));
            bytes.zeroize();
            value
        }))
    }
}
fn sha256(bytes: &[u8]) -> Vec<u8> {
    use sha2::{Digest, Sha256};
    Sha256::digest(bytes).to_vec()
}
pub fn save_credential(db: &Path, user: i64, envelope: &str, key: &[u8]) -> Result<()> {
    if key.len() != 32 {
        return Err(crypto::error("Invalid key"));
    }
    let mut data = Zeroizing::new(sha256(envelope.as_bytes()));
    data.extend_from_slice(key);
    let mut name = target(db, user);
    let mut owner = wide("DBA Workbench");
    let credential = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: name.as_mut_ptr(),
        UserName: owner.as_mut_ptr(),
        CredentialBlobSize: data.len() as u32,
        CredentialBlob: data.as_mut_ptr(),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        ..Default::default()
    };
    if unsafe { CredWriteW(&credential, 0) } == 0 {
        return Err(failed());
    }
    Ok(())
}
pub fn delete_credential(db: &Path, user: i64) -> Result<()> {
    if unsafe { CredDeleteW(target(db, user).as_ptr(), CRED_TYPE_GENERIC, 0) } == 0
        && std::io::Error::last_os_error().raw_os_error() != Some(1168)
    {
        return Err(failed());
    }
    Ok(())
}
pub fn dpapi(bytes: &[u8], protect: bool) -> Result<Zeroizing<Vec<u8>>> {
    let mut source = Zeroizing::new(bytes.to_vec());
    let input = CRYPT_INTEGER_BLOB {
        cbData: source.len() as u32,
        pbData: source.as_mut_ptr(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let success = if protect {
            CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        } else {
            CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            )
        };
        if success == 0 {
            return Err(failed());
        }
        let result = Zeroizing::new(
            std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec(),
        );
        std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize).zeroize();
        LocalFree(output.pbData.cast());
        Ok(result)
    }
}
pub fn open(path: &str) -> Result<()> {
    use windows_sys::Win32::UI::Shell::ShellExecuteW;
    let path = wide(path);
    if unsafe {
        ShellExecuteW(
            ptr::null_mut(),
            ptr::null(),
            path.as_ptr(),
            ptr::null(),
            ptr::null(),
            1,
        )
    } as isize
        <= 32
    {
        return Err(CommandError::new(503, "无法打开所选文件或浏览器。"));
    }
    Ok(())
}
pub fn private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    use std::os::windows::io::FromRawHandle;
    use windows_sys::Win32::{
        Foundation::{CloseHandle, INVALID_HANDLE_VALUE},
        Security::{
            Authorization::ConvertStringSecurityDescriptorToSecurityDescriptorW,
            SECURITY_ATTRIBUTES,
        },
        Storage::FileSystem::*,
    };
    let mut descriptor = ptr::null_mut();
    unsafe {
        if ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide("D:P(A;;FA;;;OW)(A;;FA;;;SY)(A;;FA;;;BA)").as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        ) == 0
        {
            return Err(failed());
        }
        let attributes = SECURITY_ATTRIBUTES {
            nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
            lpSecurityDescriptor: descriptor,
            bInheritHandle: 0,
        };
        let handle = CreateFileW(
            wide(&path.to_string_lossy()).as_ptr(),
            0x40000000,
            0,
            &attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_NORMAL,
            ptr::null_mut(),
        );
        LocalFree(descriptor);
        if handle == INVALID_HANDLE_VALUE {
            return Err(CommandError::storage());
        }
        let mut file = std::fs::File::from_raw_handle(handle.cast());
        let result = file
            .write_all(bytes)
            .and_then(|_| file.sync_all())
            .map_err(|_| CommandError::storage());
        // File owns and closes the handle.
        let _ = CloseHandle;
        result
    }
}
pub fn file_id(path: &Path) -> Result<String> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{
        FileIdInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        BY_HANDLE_FILE_INFORMATION, FILE_ID_INFO,
    };
    let file = std::fs::File::open(path).map_err(|_| CommandError::storage())?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    if unsafe { GetFileInformationByHandle(file.as_raw_handle().cast(), &mut info) } == 0 {
        return Err(CommandError::storage());
    }
    let mut extended = FILE_ID_INFO::default();
    let extended_ok = unsafe {
        GetFileInformationByHandleEx(
            file.as_raw_handle().cast(),
            FileIdInfo,
            (&mut extended as *mut FILE_ID_INFO).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    } != 0;
    let (volume, index) = if extended_ok {
        (
            extended.VolumeSerialNumber,
            u128::from_le_bytes(extended.FileId.Identifier),
        )
    } else {
        (
            u64::from(info.dwVolumeSerialNumber),
            u128::from((u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow)),
        )
    };
    let birth = (u64::from(info.ftCreationTime.dwHighDateTime) << 32)
        | u64::from(info.ftCreationTime.dwLowDateTime);
    let unix_nanos = (i128::from(birth) - 116444736000000000i128) * 100;
    Ok(format!("{volume}:{index}:{unix_nanos}"))
}
pub struct Process {
    pub child: std::process::Child,
    job: Option<std::os::windows::io::OwnedHandle>,
}
impl Process {
    pub fn spawn(command: &mut std::process::Command) -> Result<Self> {
        use std::os::windows::{
            io::{AsRawHandle, FromRawHandle},
            process::CommandExt,
        };
        use windows_sys::Win32::System::JobObjects::*;
        let mut child = command
            .creation_flags(0x08000000)
            .spawn()
            .map_err(|_| CommandError::new(503, "无法启动本机组件。"))?;
        unsafe {
            let handle = CreateJobObjectW(ptr::null(), ptr::null());
            if handle.is_null() {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CommandError::storage());
            }
            let job = std::os::windows::io::OwnedHandle::from_raw_handle(handle.cast());
            let mut information = JOBOBJECT_EXTENDED_LIMIT_INFORMATION::default();
            information.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
            if SetInformationJobObject(
                handle,
                JobObjectExtendedLimitInformation,
                (&information as *const JOBOBJECT_EXTENDED_LIMIT_INFORMATION).cast(),
                std::mem::size_of_val(&information) as u32,
            ) == 0
                || AssignProcessToJobObject(handle, child.as_raw_handle().cast()) == 0
            {
                let _ = child.kill();
                let _ = child.wait();
                return Err(CommandError::storage());
            }
            Ok(Self {
                child,
                job: Some(job),
            })
        }
    }
}
impl Drop for Process {
    fn drop(&mut self) {
        drop(self.job.take());
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}
