use super::json;
use crate::engine::{Output, Request};
use anyhow::{Context, Result, ensure};
use rand::RngCore;
use sm3::{Sm3, digest::Digest};
use sm4::cipher::{Block, BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use std::sync::atomic::{AtomicBool, Ordering};

pub fn sm2(r: &Request) -> Result<Output> {
    use sm2::{
        PublicKey, SecretKey,
        elliptic_curve::{Generate, common::getrandom::SysRng},
        pke::{DecryptingKey, EncryptingKey, Mode},
    };
    if r.action == "keypair" {
        let secret = SecretKey::generate();
        let public = secret.public_key();
        return Ok(Output {
            text: "密钥对已生成".into(),
            options: std::collections::BTreeMap::from([
                ("publicKey".into(), hex::encode(public.to_sec1_bytes())),
                ("privateKey".into(), hex::encode(secret.to_bytes())),
            ]),
            ..Default::default()
        });
    }
    let mode = if r.option("mode") == "0" {
        Mode::C1C2C3
    } else {
        Mode::C1C3C2
    };
    if r.action == "encrypt" {
        ensure!(
            !r.option("publicKey").trim().is_empty() && !r.input.is_empty(),
            "请填写公钥与待加密文本"
        );
        let mut bytes = hex::decode(r.option("publicKey").trim()).context("SM2 公钥 Hex 无效")?;
        if bytes.len() == 64 {
            bytes.insert(0, 4);
        }
        let public =
            PublicKey::from_sec1_bytes(&bytes).map_err(|_| anyhow::anyhow!("SM2 公钥无效"))?;
        let cipher = EncryptingKey::new_with_mode(public, mode)
            .encrypt(&mut SysRng, r.input.as_bytes())
            .map_err(|_| anyhow::anyhow!("SM2 加密失败"))?;
        Ok(Output::text(hex::encode(&cipher[1..])))
    } else {
        ensure!(
            !r.option("privateKey").trim().is_empty() && !r.secondary.trim().is_empty(),
            "请填写私钥与待解密密文"
        );
        let key = hex::decode(r.option("privateKey").trim()).context("SM2 私钥 Hex 无效")?;
        let secret = SecretKey::from_slice(&key).map_err(|_| anyhow::anyhow!("SM2 私钥无效"))?;
        let mut cipher = hex::decode(r.secondary.trim()).context("SM2 密文 Hex 无效")?;
        cipher.insert(0, 4);
        let plain = DecryptingKey::new_with_mode(secret.to_nonzero_scalar(), mode)
            .decrypt(&cipher)
            .map_err(|_| anyhow::anyhow!("解密失败，请检查私钥、密文与模式"))?;
        Ok(Output {
            text: String::from_utf8(plain).context("解密结果不是 UTF-8 文本")?,
            replace_input: true,
            ..Default::default()
        })
    }
}
pub fn sm3(r: &Request) -> Result<Output> {
    if r.action != "sign" {
        return Ok(Output::text(if r.input.is_empty() {
            String::new()
        } else {
            hex::encode(Sm3::digest(r.input.as_bytes()))
        }));
    }
    let mut params = serde_json::Map::new();
    for source in [&r.input, &r.secondary] {
        if source.trim().is_empty() {
            continue;
        }
        let v = json::parse(source)?;
        let o = v.as_object().context("Query / Form 参数必须是 JSON 对象")?;
        params.extend(o.clone());
    }
    let mut keys: Vec<_> = params.keys().collect();
    keys.sort_by(|a, b| a.encode_utf16().cmp(b.encode_utf16()));
    let pairs = keys
        .into_iter()
        .map(|k| {
            let v = &params[k];
            format!(
                "{k}={}",
                if v.is_object() || v.is_array() || v.is_null() {
                    json::stringify(v, "")
                } else {
                    json::js_string(v)
                }
            )
        })
        .collect::<Vec<_>>()
        .join("&");
    let timestamp = chrono::Utc::now().timestamp_millis();
    let mut bytes = [0u8; 8];
    rand::rngs::OsRng.fill_bytes(&mut bytes);
    let alphabet = b"ABCDEFGHJKLMNPQRSTUVWXYZabcdefghijkmnopqrstuvwxyz23456789";
    let nonce: String = bytes
        .iter()
        .map(|b| alphabet[*b as usize % alphabet.len()] as char)
        .collect();
    let base = format!("{}{}", pairs, r.option("jsonBody").trim());
    let suffix = format!("timestamp={timestamp}&nonceStr={nonce}");
    let data = if base.is_empty() {
        suffix
    } else {
        format!("{base}&{suffix}")
    };
    let value = serde_json::json!({"signData":data,"signature":hex::encode(Sm3::digest(data.as_bytes())),"timestamp":timestamp.to_string(),"nonce":nonce});
    Ok(Output::text(json::stringify(&value, "  ")))
}
pub fn sm4(r: &Request, cancel: &AtomicBool) -> Result<Output> {
    let key = hex::decode(r.option("key").trim()).context("Key 必须是 32 位十六进制字符")?;
    ensure!(key.len() == 16, "Key 必须是 32 位十六进制字符");
    let cbc = r.option("mode") == "cbc";
    let mut previous = [0u8; 16];
    if cbc {
        let iv = hex::decode(r.option("iv").trim()).context("IV 必须是 32 位十六进制字符")?;
        ensure!(iv.len() == 16, "IV 必须是 32 位十六进制字符");
        previous.copy_from_slice(&iv);
    }
    let cipher = sm4::Sm4::new_from_slice(&key).map_err(|_| anyhow::anyhow!("SM4 密钥无效"))?;
    let encrypt = r.action == "encrypt";
    let mut bytes = if encrypt {
        ensure!(!r.input.is_empty(), "请输入待加密文本");
        let mut b = r.input.as_bytes().to_vec();
        let padding = 16 - b.len() % 16;
        b.resize(b.len() + padding, padding as u8);
        b
    } else {
        let b = hex::decode(r.secondary.trim()).context("密文必须是完整的十六进制分组")?;
        ensure!(
            !b.is_empty() && b.len() % 16 == 0,
            "密文必须是完整的十六进制分组"
        );
        b
    };
    for (i, chunk) in bytes.chunks_exact_mut(16).enumerate() {
        if i % 1024 == 0 {
            ensure!(!cancel.load(Ordering::Relaxed), "任务已取消");
        }
        let mut block = Block::<sm4::Sm4>::default();
        block.copy_from_slice(chunk);
        if encrypt {
            if cbc {
                for (i, b) in block.iter_mut().enumerate() {
                    *b ^= previous[i];
                }
            }
            cipher.encrypt_block(&mut block);
            previous.copy_from_slice(&block);
        } else {
            let mut saved = [0; 16];
            saved.copy_from_slice(chunk);
            cipher.decrypt_block(&mut block);
            if cbc {
                for (i, b) in block.iter_mut().enumerate() {
                    *b ^= previous[i];
                }
                previous = saved;
            }
        }
        chunk.copy_from_slice(&block);
    }
    if encrypt {
        Ok(Output::text(hex::encode(bytes)))
    } else {
        let padding = *bytes.last().unwrap() as usize;
        ensure!(
            (1..=16).contains(&padding)
                && bytes[bytes.len() - padding..]
                    .iter()
                    .all(|b| *b as usize == padding),
            "解密失败：PKCS#7 填充无效，请检查密钥、IV 与模式"
        );
        bytes.truncate(bytes.len() - padding);
        Ok(Output {
            text: String::from_utf8(bytes).context("解密结果不是有效的 UTF-8 文本")?,
            replace_input: true,
            ..Default::default()
        })
    }
}
