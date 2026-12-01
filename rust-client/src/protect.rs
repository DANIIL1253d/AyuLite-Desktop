use std::io;

pub const MAX_BLOB: usize = 16 * 1024 * 1024;

pub fn seal(plain: &[u8]) -> io::Result<Vec<u8>> {
    transform(plain, true)
}

pub fn open(cipher: &[u8]) -> io::Result<Vec<u8>> {
    transform(cipher, false)
}

pub fn store(path: &std::path::Path, plain: &[u8]) -> io::Result<()> {
    use std::{
        fs,
        io::Write,
        time::{SystemTime, UNIX_EPOCH},
    };
    let cipher = seal(plain)?;
    let suffix = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(io::Error::other)?
        .as_nanos();
    let temporary = path.with_extension(format!("tmp-{}-{suffix}", std::process::id()));
    let result = (|| {
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        file.write_all(&cipher)?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temporary, path)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    result
}

#[cfg(windows)]
fn transform(bytes: &[u8], encrypt: bool) -> io::Result<Vec<u8>> {
    use std::{ptr, slice};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };
    use zeroize::Zeroize;

    if bytes.len() > MAX_BLOB || (encrypt && bytes.len() > MAX_BLOB - 65536) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Protected record is too large",
        ));
    }
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len() as u32,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB {
        cbData: 0,
        pbData: ptr::null_mut(),
    };
    // Both APIs borrow the input and allocate the output with LocalAlloc.
    let ok = unsafe {
        if encrypt {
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
        }
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    if output.pbData.is_null() {
        return Ok(Vec::new());
    }
    // The successful API call owns exactly cbData writable bytes until LocalFree.
    let result = unsafe {
        let buffer = slice::from_raw_parts_mut(output.pbData, output.cbData as usize);
        let result = buffer.to_vec();
        buffer.zeroize();
        LocalFree(output.pbData.cast());
        result
    };
    Ok(result)
}

#[cfg(not(windows))]
fn transform(_bytes: &[u8], _encrypt: bool) -> io::Result<Vec<u8>> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "This build requires Windows DPAPI",
    ))
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn dpapi_roundtrip_and_tamper_rejection() {
        let plain = b"public dummy fixture, never an account secret";
        let mut cipher = seal(plain).unwrap();
        assert!(!cipher.windows(plain.len()).any(|w| w == plain));
        assert_eq!(open(&cipher).unwrap(), plain);
        let index = cipher.len() / 2;
        cipher[index] ^= 0x80;
        assert!(open(&cipher).is_err());
    }
}
