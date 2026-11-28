use super::ConnectionProfile;
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProtectedPassword(String);

impl ProtectedPassword {
    pub fn seal(profile: &ConnectionProfile, password: &str) -> Result<Option<Self>> {
        if password.is_empty() {
            return Ok(None);
        }
        #[cfg(windows)]
        {
            use anyhow::Context;
            use base64::{Engine, engine::general_purpose::STANDARD};
            let encrypted = windows::transform(profile, password.as_bytes(), true)
                .context("Windows 无法加密连接密码")?;
            Ok(Some(Self(STANDARD.encode(encrypted))))
        }
        #[cfg(not(windows))]
        {
            let _ = profile;
            Ok(None)
        }
    }

    pub fn open(&self, profile: &ConnectionProfile) -> Result<String> {
        #[cfg(windows)]
        {
            use anyhow::Context;
            use base64::{Engine, engine::general_purpose::STANDARD};
            let encrypted = STANDARD.decode(&self.0).context("保存的密码格式无效")?;
            let plaintext = windows::transform(profile, &encrypted, false)
                .context("当前 Windows 账户无法读取此连接的密码")?;
            String::from_utf8(plaintext).context("保存的密码编码无效")
        }
        #[cfg(not(windows))]
        {
            let _ = profile;
            anyhow::bail!("此密码由 Windows 账户保护")
        }
    }
}

#[cfg(windows)]
mod windows {
    use super::*;
    use crate::database::ConnectionConfig;
    use std::ptr::{null, null_mut};
    use windows_sys::Win32::{
        Foundation::LocalFree,
        Security::Cryptography::{
            CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
        },
    };

    fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: bytes.len().try_into()?,
            pbData: bytes.as_ptr().cast_mut(),
        })
    }

    pub(super) fn transform(
        profile: &ConnectionProfile,
        bytes: &[u8],
        protect: bool,
    ) -> Result<Vec<u8>> {
        // Bind the secret to its destination. Renaming or moving the connection
        // leaves this binding intact. Editing its endpoint seals a fresh blob.
        let auth_database = match &profile.config {
            ConnectionConfig::Mongodb(config) => config.auth_database.as_str(),
            _ => "",
        };
        let mut binding = serde_json::to_vec(&(
            "DevKit/database-password/v1",
            &profile.id,
            profile.config.kind(),
            profile.config.endpoint(),
            profile.config.database(),
            auth_database,
        ))?;
        if let ConnectionConfig::Redis(redis) = &profile.config
            && !matches!(redis.topology, crate::database::RedisTopology::Standalone)
        {
            binding.extend(serde_json::to_vec(&redis.topology)?);
        }
        let entropy = blob(&binding)?;
        let input = blob(bytes)?;
        let mut output = CRYPT_INTEGER_BLOB::default();
        // DPAPI borrows the two input buffers for this call and allocates the
        // successful result with LocalAlloc. Flags deliberately use user scope.
        let ok = unsafe {
            if protect {
                CryptProtectData(
                    &input,
                    null(),
                    &entropy,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            } else {
                CryptUnprotectData(
                    &input,
                    null_mut(),
                    &entropy,
                    null(),
                    null(),
                    CRYPTPROTECT_UI_FORBIDDEN,
                    &mut output,
                )
            }
        };
        if ok == 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let result = unsafe {
            let result = if output.cbData == 0 {
                Vec::new()
            } else {
                std::slice::from_raw_parts(output.pbData, output.cbData as usize).to_vec()
            };
            LocalFree(output.pbData.cast());
            result
        };
        Ok(result)
    }
}
