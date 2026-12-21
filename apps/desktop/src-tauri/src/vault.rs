// Generic credentials are read only after an explicit local login request.
use windows::{
    Win32::Security::Credentials::*,
    core::{PCWSTR, PWSTR},
};
use zeroize::Zeroizing;
fn id(user: &str) -> Vec<u16> {
    format!(
        "Flowdive/v3/{}/{}/{}/{}",
        flow_transport::endpoint().unwrap_or_default(),
        flow_transport::DEFAULT_PORT,
        flow_transport::PIN,
        user
    )
    .encode_utf16()
    .chain([0])
    .collect()
}
pub fn save(user: &str, password: &str) -> bool {
    if password.is_empty() || password.len() > 2560 {
        return false;
    }
    let mut target = id(user);
    let mut data = Zeroizing::new(password.as_bytes().to_vec());
    let entry = CREDENTIALW {
        Type: CRED_TYPE_GENERIC,
        TargetName: PWSTR(target.as_mut_ptr()),
        Persist: CRED_PERSIST_LOCAL_MACHINE,
        CredentialBlobSize: data.len() as u32,
        CredentialBlob: data.as_mut_ptr(),
        ..Default::default()
    };
    unsafe { CredWriteW(&entry, 0).is_ok() }
}
pub fn read(user: &str) -> Option<Zeroizing<String>> {
    unsafe {
        let target = id(user);
        let mut ptr = std::ptr::null_mut();
        CredReadW(PCWSTR(target.as_ptr()), CRED_TYPE_GENERIC, None, &mut ptr).ok()?;
        let entry = &*ptr;
        let value = if entry.CredentialBlob.is_null() || entry.CredentialBlobSize > 2560 {
            None
        } else {
            std::str::from_utf8(std::slice::from_raw_parts(
                entry.CredentialBlob,
                entry.CredentialBlobSize as usize,
            ))
            .ok()
            .map(|s| Zeroizing::new(s.to_owned()))
        };
        CredFree(ptr.cast());
        value
    }
}
pub fn forget(user: &str) -> bool {
    unsafe { CredDeleteW(PCWSTR(id(user).as_ptr()), CRED_TYPE_GENERIC, None).is_ok() }
}
