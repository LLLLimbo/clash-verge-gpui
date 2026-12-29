use std::{
    io, ptr,
    sync::{Arc, OnceLock},
};

use base64::{Engine as _, engine::general_purpose::STANDARD};
use serde::{
    Deserialize, Deserializer, Serialize, Serializer,
    de::Error as _,
    ser::{Error as _, SerializeStruct as _},
};
use windows_sys::Win32::{
    Foundation::LocalFree,
    Security::Cryptography::{CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData},
};
use zeroize::Zeroize as _;

#[derive(Clone)]
pub(crate) struct ProtectedText {
    pub(crate) text: Arc<str>,
    encrypted: Arc<OnceLock<String>>,
}

impl From<String> for ProtectedText {
    fn from(text: String) -> Self {
        Self {
            text: text.into(),
            encrypted: Arc::default(),
        }
    }
}

impl From<&str> for ProtectedText {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

enum Operation {
    Protect,
    Unprotect,
}

fn transform(bytes: &[u8], operation: Operation) -> io::Result<Vec<u8>> {
    let input = CRYPT_INTEGER_BLOB {
        cbData: bytes.len().try_into().map_err(|_| io::ErrorKind::InvalidInput)?,
        pbData: bytes.as_ptr().cast_mut(),
    };
    let mut output = CRYPT_INTEGER_BLOB::default();
    // SAFETY: DPAPI borrows the read-only input for this call and returns a LocalAlloc buffer on success.
    let result = unsafe {
        match operation {
            Operation::Protect => CryptProtectData(
                &input,
                ptr::null(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
            Operation::Unprotect => CryptUnprotectData(
                &input,
                ptr::null_mut(),
                ptr::null(),
                ptr::null(),
                ptr::null(),
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut output,
            ),
        }
    };
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: The successful call grants exclusive access to cbData bytes until LocalFree.
    unsafe {
        let buffer = if output.cbData == 0 {
            &mut [][..]
        } else {
            std::slice::from_raw_parts_mut(output.pbData, output.cbData as usize)
        };
        let bytes = buffer.to_vec();
        if matches!(operation, Operation::Unprotect) {
            buffer.zeroize();
        }
        LocalFree(output.pbData.cast());
        Ok(bytes)
    }
}

impl Serialize for ProtectedText {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if self.encrypted.get().is_none() {
            let bytes = transform(self.text.as_bytes(), Operation::Protect).map_err(S::Error::custom)?;
            let _ = self.encrypted.set(STANDARD.encode(bytes));
        }
        let mut field = serializer.serialize_struct("ProtectedText", 1)?;
        field.serialize_field("dpapi", self.encrypted.get().expect("encrypted above"))?;
        field.end()
    }
}

impl<'de> Deserialize<'de> for ProtectedText {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(untagged)]
        enum Field {
            Encrypted { dpapi: String },
            Plain(String),
        }
        match Field::deserialize(deserializer)? {
            Field::Plain(text) => Ok(text.into()),
            Field::Encrypted { dpapi } => {
                let input = STANDARD.decode(&dpapi).map_err(D::Error::custom)?;
                let bytes = transform(&input, Operation::Unprotect).map_err(D::Error::custom)?;
                let text = String::from_utf8(bytes).map_err(D::Error::custom)?;
                Ok(Self {
                    text: text.into(),
                    encrypted: Arc::new(OnceLock::from(dpapi)),
                })
            }
        }
    }
}
