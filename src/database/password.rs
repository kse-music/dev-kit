use super::ConnectionProfile;
use anyhow::Result;
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ProtectedPassword(pub(crate) String);

impl ProtectedPassword {
    pub fn seal(profile: &ConnectionProfile, password: &str) -> Result<Option<Self>> {
        if password.is_empty() {
            return Ok(None);
        }
        #[cfg(windows)]
        {
            use anyhow::Context;
            use base64::{Engine, engine::general_purpose::STANDARD};
            let encrypted = crate::dpapi::transform(password.as_bytes(), &binding(profile)?, true)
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
            let plaintext = crate::dpapi::transform(&encrypted, &binding(profile)?, false)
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
fn binding(profile: &ConnectionProfile) -> Result<Vec<u8>> {
    use crate::database::ConnectionConfig;

    // The binding survives renaming and moving the connection.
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
    Ok(binding)
}
