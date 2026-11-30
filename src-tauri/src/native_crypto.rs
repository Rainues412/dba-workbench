use crate::desktop_db::{CommandError, Result};
use aes_gcm::{
    aead::{Aead, Payload},
    Aes256Gcm, KeyInit, Nonce,
};
use argon2::{Algorithm, Argon2, Params, PasswordHash, PasswordHasher, PasswordVerifier, Version};
use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use rand::{rngs::OsRng, RngCore};
use rsa::{
    pkcs8::{DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, LineEnding},
    Oaep, RsaPrivateKey, RsaPublicKey,
};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{fs, io::Write, path::Path};
use zeroize::Zeroizing;

pub fn error(message: &str) -> CommandError {
    CommandError::new(422, message)
}
pub fn encoded(bytes: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(bytes)
}
pub fn decoded(value: &str) -> Result<Vec<u8>> {
    URL_SAFE_NO_PAD
        .decode(value.trim_end_matches('='))
        .map_err(|_| error("Invalid base64 envelope"))
}
pub fn digest(bytes: impl AsRef<[u8]>) -> String {
    hex::encode(Sha256::digest(bytes))
}
pub fn equal(left: &str, right: &str) -> bool {
    use subtle::ConstantTimeEq;
    left.as_bytes().ct_eq(right.as_bytes()).into()
}
pub fn random(size: usize) -> Vec<u8> {
    let mut bytes = vec![0; size];
    OsRng.fill_bytes(&mut bytes);
    bytes
}
pub fn text<'a>(body: &'a Value, name: &str) -> Result<&'a str> {
    body[name]
        .as_str()
        .ok_or_else(|| error(&format!("Missing or invalid {name}")))
}
pub fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map_err(|_| CommandError::storage())?;
    file.write_all(bytes)
        .and_then(|_| file.sync_all())
        .map_err(|_| CommandError::storage())
}
pub fn public_key(root: &Path) -> Result<Value> {
    let private = root.join(".vault_recovery_private.pem");
    let public = root.join(".vault_recovery_public.pem");
    if private.exists() != public.exists() {
        return Err(CommandError::new(409, "恢复密钥不完整，请从备份恢复。"));
    }
    if !private.exists() {
        let key = RsaPrivateKey::new(&mut OsRng, 3072).map_err(|_| CommandError::storage())?;
        let private_pem = key
            .to_pkcs8_pem(LineEnding::LF)
            .map_err(|_| CommandError::storage())?;
        let public_pem = key
            .to_public_key()
            .to_public_key_pem(LineEnding::LF)
            .map_err(|_| CommandError::storage())?;
        crate::native_windows::private_file(&private, private_pem.as_bytes())?;
        write_new(&public, public_pem.as_bytes())?;
    }
    let pem = fs::read_to_string(&public).map_err(|_| CommandError::storage())?;
    let key = RsaPublicKey::from_public_key_pem(&pem)
        .map_err(|_| CommandError::new(409, "恢复公钥无法读取。"))?;
    let der = key
        .to_public_key_der()
        .map_err(|_| CommandError::storage())?;
    Ok(
        json!({"algorithm":"RSA-OAEP-3072-SHA256","key_id":&digest(der.as_ref())[..24],"public_key_pem":pem}),
    )
}
pub fn recover(root: &Path, envelope: &str) -> Result<Zeroizing<Vec<u8>>> {
    let pem = Zeroizing::new(
        fs::read_to_string(root.join(".vault_recovery_private.pem")).map_err(|_| {
            CommandError::new(409, "找不到匹配的本机恢复密钥，请使用备份进行离线恢复。")
        })?,
    );
    let key = RsaPrivateKey::from_pkcs8_pem(&pem)
        .map_err(|_| CommandError::new(409, "恢复密钥无法读取。"))?;
    let value = key
        .decrypt(
            Oaep::new_with_label::<crypto_sha2::Sha256, _>("dba-vault-recovery-v1"),
            &decoded(envelope)?,
        )
        .map_err(|_| CommandError::new(409, "恢复密钥与当前保险箱不匹配。"))?;
    if value.len() != 32 {
        return Err(error("Invalid data key"));
    }
    Ok(Zeroizing::new(value))
}
pub fn decrypt_profile(profile: &Value, key: &[u8], user: i64) -> Result<Zeroizing<Vec<u8>>> {
    let value = decrypt(
        key,
        &decoded(text(profile, "wrapped_dek_nonce")?)?,
        &decoded(text(profile, "wrapped_dek")?)?,
        format!("dba-vault:profile:{user}:v1").as_bytes(),
    )?;
    if value.len() != 32 {
        return Err(error("Invalid data key"));
    }
    Ok(value)
}
pub fn decrypt(key: &[u8], nonce: &[u8], bytes: &[u8], aad: &[u8]) -> Result<Zeroizing<Vec<u8>>> {
    if nonce.len() != 12 {
        return Err(error("Invalid nonce"));
    }
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| error("Invalid encryption key"))?
        .decrypt(Nonce::from_slice(nonce), Payload { msg: bytes, aad })
        .map(Zeroizing::new)
        .map_err(|_| CommandError::new(401, "保险箱主密码不正确或密钥信封已损坏。"))
}
pub fn encrypt(key: &[u8], nonce: &[u8], bytes: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
    if nonce.len() != 12 {
        return Err(error("Invalid nonce"));
    }
    Aes256Gcm::new_from_slice(key)
        .map_err(|_| error("Invalid encryption key"))?
        .encrypt(Nonce::from_slice(nonce), Payload { msg: bytes, aad })
        .map_err(|_| CommandError::storage())
}
pub fn derive(password: &str, profile: &Value) -> Result<Zeroizing<Vec<u8>>> {
    let memory = profile["kdf_memory_kib"].as_u64().unwrap_or(0);
    let iterations = profile["kdf_iterations"].as_u64().unwrap_or(0);
    let parallel = profile["kdf_parallelism"].as_u64().unwrap_or(0);
    if !(65536..=1048576).contains(&memory)
        || !(3..=20).contains(&iterations)
        || !(1..=4).contains(&parallel)
    {
        return Err(error("Invalid Argon2id parameters"));
    }
    let params = Params::new(memory as u32, iterations as u32, parallel as u32, Some(32))
        .map_err(|_| error("Invalid Argon2id parameters"))?;
    let mut key = Zeroizing::new(vec![0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(
            password.as_bytes(),
            &decoded(text(profile, "kdf_salt")?)?,
            &mut key,
        )
        .map_err(|_| error("Invalid KDF salt"))?;
    Ok(key)
}
pub fn rewrap(profile: &Value, dek: &[u8], password: &str, user: i64) -> Result<Value> {
    if !(6..=256).contains(&password.chars().count()) {
        return Err(error("主密码长度须为 6 至 256 位。"));
    }
    let mut next = profile.clone();
    let salt = encoded(&random(16));
    let nonce = random(12);
    next["kdf_salt"] = json!(salt);
    let key = derive(password, &next)?;
    next["wrapped_dek"] = json!(encoded(&encrypt(
        &key,
        &nonce,
        dek,
        format!("dba-vault:profile:{user}:v1").as_bytes()
    )?));
    next["wrapped_dek_nonce"] = json!(encoded(&nonce));
    Ok(next)
}
pub fn hash_answer(answer: &str) -> Result<String> {
    let salt = argon2::password_hash::SaltString::generate(&mut OsRng);
    let params = Params::new(65536, 3, 4, Some(32)).map_err(|_| CommandError::storage())?;
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password(answer.as_bytes(), &salt)
        .map(|value| value.to_string())
        .map_err(|_| CommandError::storage())
}
pub fn verify_answer(answer: &str, hashed: &str) -> bool {
    PasswordHash::new(hashed).ok().is_some_and(|hash| {
        Argon2::default()
            .verify_password(answer.as_bytes(), &hash)
            .is_ok()
    })
}
pub fn standard(bytes: &[u8]) -> String {
    STANDARD.encode(bytes)
}
