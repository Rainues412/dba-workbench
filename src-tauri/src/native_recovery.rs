//! Explicit offline administration: never starts the desktop or a network service.
use crate::{
    desktop_db::{query_rows, CommandError, Result},
    native_backups, native_crypto as crypto, native_windows,
};
use rusqlite::{params, Connection};
use std::{
    env, fs,
    path::{Path, PathBuf},
};
use zeroize::Zeroizing;

pub fn recover(
    conn: &mut Connection,
    root: &Path,
    selected: Option<i64>,
    password: &str,
) -> Result<()> {
    let tx = conn.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
    let rows = query_rows(&tx, "SELECT vault_profiles.* FROM vault_profiles JOIN users ON users.id=vault_profiles.user_id WHERE users.is_active=1 AND (?1 IS NULL OR user_id=?1)", [selected])?;
    if rows.len() != 1 {
        return Err(crypto::error(
            "未找到唯一的保险箱；有多个本机档案时请使用 --profile-id。",
        ));
    }
    let profile = &rows[0];
    let user = profile["user_id"]
        .as_i64()
        .ok_or_else(CommandError::storage)?;
    let dek = crypto::recover(root, crypto::text(profile, "recovery_wrapped_dek")?)?;
    let next = crypto::rewrap(profile, &dek, password, user)?;
    tx.execute("UPDATE vault_profiles SET kdf_salt=?1,wrapped_dek=?2,wrapped_dek_nonce=?3,recovery_confirmed_at=NULL,updated_at=CURRENT_TIMESTAMP WHERE user_id=?4",params![crypto::text(&next,"kdf_salt")?,crypto::text(&next,"wrapped_dek")?,crypto::text(&next,"wrapped_dek_nonce")?,user])?;
    tx.execute("DELETE FROM sessions WHERE user_id=?1", [user])?;
    tx.execute("INSERT INTO audit_events(request_id,action,object_type,object_id,result,source,actor) VALUES(?1,'recover-vault','vault',?2,'success','offline-cli','offline-admin')",params![uuid::Uuid::new_v4().to_string(),user.to_string()])?;
    tx.commit()?;
    native_windows::delete_credential(&root.join("workspace.db"), user)?;
    Ok(())
}
fn execute(args: &[String]) -> Result<()> {
    let operation = args.first().map(String::as_str).unwrap_or("");
    let mut root = None;
    let mut selected = None;
    let mut output = None;
    let mut index = 1;
    while index < args.len() {
        let name = &args[index];
        let value = args
            .get(index + 1)
            .ok_or_else(|| crypto::error("命令参数缺少值。"))?;
        match name.as_str() {
            "--data-dir" => root = Some(PathBuf::from(value)),
            "--profile-id" => {
                selected = Some(
                    value
                        .parse::<i64>()
                        .map_err(|_| crypto::error("无效档案编号。"))?,
                )
            }
            "--output" => output = Some(PathBuf::from(value)),
            _ => return Err(crypto::error("未知命令参数。")),
        };
        index += 2;
    }
    let root =
        root.ok_or_else(|| crypto::error("请通过 --data-dir 指定 workspace.db 所在文件夹。"))?;
    if !root.is_absolute() || !root.join("workspace.db").is_file() {
        return Err(crypto::error("数据文件夹不存在 workspace.db。"));
    }
    let root = root.canonicalize().map_err(|_| CommandError::storage())?;
    crate::migrations::migrate(&root.join("workspace.db"))
        .map_err(|error| CommandError::new(409, error.to_string()))?;
    let mut conn = Connection::open(root.join("workspace.db"))?;
    match operation {
        "--recover-vault" => {
            println!("请确认已完全退出工作台。数据目录：{}", root.display());
            let first = Zeroizing::new(
                rpassword::prompt_password("New vault master password: ")
                    .map_err(|_| crypto::error("请在终端运行恢复命令。"))?,
            );
            let second = Zeroizing::new(
                rpassword::prompt_password("Confirm new vault master password: ")
                    .map_err(|_| CommandError::storage())?,
            );
            if !crypto::equal(&first, &second) {
                return Err(crypto::error("两次输入的密码不一致。"));
            }
            recover(&mut conn, &root, selected, &first)?;
            println!("主密码已重置。请重新打开工作台，使用新密码解锁。");
        }
        "--verify-recovery-key" => {
            let rows = query_rows(&conn, "SELECT recovery_wrapped_dek FROM vault_profiles", [])?;
            for row in &rows {
                crypto::recover(&root, crypto::text(row, "recovery_wrapped_dek")?)?;
            }
            println!("Recovery key verified for {} vault profile(s).", rows.len());
        }
        "--backup-recovery-key" => {
            let output = output
                .ok_or_else(|| crypto::error("请通过 --output 指定数据目录之外的备份文件夹。"))?;
            if !output.is_absolute() {
                return Err(crypto::error("备份路径必须为绝对路径。"));
            }
            native_backups::safe_dir(&output)?;
            fs::create_dir_all(&output).map_err(|_| CommandError::storage())?;
            let output = output.canonicalize().map_err(|_| CommandError::storage())?;
            if output.starts_with(&root) {
                return Err(crypto::error("恢复密钥备份必须位于数据目录之外。"));
            }
            for name in [".vault_recovery_private.pem", ".vault_recovery_public.pem"] {
                let bytes =
                    Zeroizing::new(fs::read(root.join(name)).map_err(|_| CommandError::storage())?);
                native_windows::private_file(&output.join(name), &bytes)?;
            }
            println!("Recovery keys copied to {}", output.display());
        }
        _ => return Err(crypto::error("未知离线命令。")),
    }
    Ok(())
}
pub fn run_cli() -> Option<i32> {
    let args: Vec<_> = env::args().skip(1).collect();
    if !args.first().is_some_and(|value| {
        matches!(
            value.as_str(),
            "--recover-vault" | "--verify-recovery-key" | "--backup-recovery-key"
        )
    }) {
        return None;
    }
    unsafe {
        windows_sys::Win32::System::Console::AttachConsole(
            windows_sys::Win32::System::Console::ATTACH_PARENT_PROCESS,
        );
    }
    Some(match execute(&args) {
        Ok(()) => 0,
        Err(error) => {
            eprintln!("{error}");
            1
        }
    })
}
