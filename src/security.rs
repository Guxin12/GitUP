use std::fs;
use std::io::{self, Write};
use std::path::Path;
use std::process::Command;

use crate::config::{Config, REQUIRED_GIT_NAME};
use crate::utils::{
    command_exists, local_git_config, prompt, run_git, run_git_output,
    run_program, run_program_output,
};

const KEYSTORE_ALIAS: &str = "nansu-release";
const KEYSTORE_FILE: &str = "nansu-release.jks";
const CERT_FILE: &str = "nansu-release.der";
const KEYSTORE_DNAME: &str = "C=zh, ST=Beijing, L=Beijing, O=Guxin12Nan, OU=Guxin12Nan, CN=Guxin12Nan";

fn prompt_secret(label: &str) -> String {
    print!("{}: ", label);
    let _ = io::stdout().flush();
    let echo_disabled = Command::new("stty").arg("-echo").status().map(|s| s.success()).unwrap_or(false);
    let mut value = String::new();
    let read_result = io::stdin().read_line(&mut value);
    if echo_disabled {
        let _ = Command::new("stty").arg("echo").status();
        println!();
    }
    match read_result {
        Ok(_) => value.trim_end_matches(|ch| ch == '\r' || ch == '\n').to_string(),
        Err(error) => {
            eprintln!("读取密码失败: {}", error);
            String::new()
        }
    }
}

fn confirm_password(label: &str) -> Result<String, String> {
    loop {
        let first = prompt_secret(label);
        if first.is_empty() {
            println!("密码不能为空。 ");
            continue;
        }
        let second = prompt_secret("再次输入密码确认");
        if first == second {
            return Ok(first);
        }
        println!("两次输入不一致，请重新输入。 ");
    }
}

fn base64_file(input: &Path, output: &Path) -> Result<(), String> {
    let input_text = input.to_string_lossy().to_string();
    let attempts: [(&str, Vec<String>); 3] = [
        ("base64", vec!["-w".into(), "0".into(), input_text.clone()]),
        ("base64", vec!["-b".into(), "0".into(), input_text.clone()]),
        ("base64", vec![input_text]),
    ];
    let mut last_error = String::from("未找到可用的 base64 命令");
    for (program, args) in attempts {
        match run_program_output(program, &args) {
            Ok(bytes) => {
                let encoded = String::from_utf8_lossy(&bytes).replace('\n', "").replace('\r', "");
                fs::write(output, encoded).map_err(|error| format!("写入 Base64 文件失败: {}", error))?;
                return Ok(());
            }
            Err(error) => last_error = error,
        }
    }
    Err(last_error)
}

pub fn generate_jks(script_dir: &Path) -> Result<(), String> {
    println!("\n=== [11] 生成 JKS 密钥库 & Base64 (GitHub Actions) ===");
    println!("工作目录: {}", script_dir.display());
    if !command_exists("keytool") {
        return Err("系统未找到 keytool，请安装 JDK 并确保 keytool 位于 PATH。".to_string());
    }

    let keystore = script_dir.join(KEYSTORE_FILE);
    let base64_path = script_dir.join(format!("{}.b64", KEYSTORE_FILE));
    let alias = prompt("Key alias", KEYSTORE_ALIAS);

    if keystore.exists() {
        println!("⚠️ 密钥库 {} 已存在，跳过生成。", keystore.display());
    } else {
        let store_password = confirm_password("请输入 JKS keystore 密码").map_err(|e| e.to_string())?;
        let key_password = confirm_password("请输入私钥密码").map_err(|e| e.to_string())?;
        let mut args = vec![
            "-genkeypair".to_string(), "-alias".to_string(), alias.clone(),
            "-storetype".to_string(), "JKS".to_string(),
            "-keyalg".to_string(), "RSA".to_string(), "-keysize".to_string(), "2048".to_string(),
            "-sigalg".to_string(), "SHA256withRSA".to_string(), "-validity".to_string(), "36500".to_string(),
            "-keystore".to_string(), keystore.to_string_lossy().to_string(),
            "-storepass".to_string(), store_password.clone(), "-keypass".to_string(), key_password.clone(),
            "-dname".to_string(), KEYSTORE_DNAME.to_string(),
        ];
        let result = run_program("keytool", &args);
        args.iter_mut().for_each(|arg| {
            if arg == &store_password || arg == &key_password { arg.clear(); }
        });
        result?;
        println!("✅ 密钥库已生成: {}", keystore.display());

        println!("\nGitHub Actions Secrets 配置摘要:");
        println!("KEY_ALIAS: {}", alias);
        println!("KEYSTORE_PASSWORD: {}", store_password);
        println!("KEY_PASSWORD: {}", key_password);
        println!("⚠️ 请将密码保存在安全位置，不要提交到 Git 仓库或公开日志。\n");
    }

    base64_file(&keystore, &base64_path)?;
    println!("✅ Base64 文件已生成: {}", base64_path.display());
    println!("请将 {} 的完整内容复制到 GitHub Secret: KEYSTORE", base64_path.file_name().unwrap_or_default().to_string_lossy());
    Ok(())
}

pub fn export_ksu_certificate(script_dir: &Path) -> Result<(), String> {
    println!("\n=== [12] 导出 JKS 证书 & KernelSU Kbuild 签名信息 ===");
    if !command_exists("keytool") {
        return Err("系统未找到 keytool，请安装 JDK 并确保 keytool 位于 PATH。".to_string());
    }
    let keystore = script_dir.join(KEYSTORE_FILE);
    if !keystore.is_file() {
        return Err(format!("密钥库不存在: {}。请先执行菜单选项 11。", keystore.display()));
    }

    let alias = prompt("Key alias", KEYSTORE_ALIAS);
    let password = prompt_secret("请输入 JKS keystore 密码");
    if password.is_empty() { return Err("密码不能为空".to_string()); }
    let certificate = script_dir.join(CERT_FILE);
    let args = vec![
        "-exportcert".to_string(), "-alias".to_string(), alias,
        "-storetype".to_string(), "JKS".to_string(),
        "-keystore".to_string(), keystore.to_string_lossy().to_string(),
        "-storepass".to_string(), password, "-file".to_string(), certificate.to_string_lossy().to_string(),
    ];
    run_program("keytool", &args)?;

    let size = fs::metadata(&certificate).map_err(|error| format!("读取证书大小失败: {}", error))?.len();
    let size_hex = format!("0x{:04x}", size);
    let cert_path = certificate.to_string_lossy().to_string();
    let hash = match run_program_output("sha256sum", &[cert_path.clone()]) {
        Ok(bytes) => String::from_utf8_lossy(&bytes).split_whitespace().next().unwrap_or("").to_string(),
        Err(_) => {
            let bytes = run_program_output("shasum", &["-a".into(), "256".into(), cert_path])?;
            String::from_utf8_lossy(&bytes).split_whitespace().next().unwrap_or("").to_string()
        }
    };
    if hash.is_empty() { return Err("无法计算证书 SHA-256 哈希，请安装 sha256sum 或 shasum。".to_string()); }

    println!("\nKernelSU Kbuild 签名信息:");
    println!("证书文件: {}", certificate.display());
    println!("证书大小: {} 字节 (十六进制: {})", size, size_hex);
    println!("\nKSU_EXPECTED_SIZE := {}", size_hex);
    println!("KSU_EXPECTED_HASH := {}", hash);
    println!("\n请将上述两行复制到 kernel/Kbuild 中。\n");
    Ok(())
}

fn find_secret_key_id() -> Option<String> {
    let output = Command::new("gpg")
        .args(["--list-secret-keys", "--keyid-format", "LONG"])
        .output()
        .ok()?;
    if !output.status.success() { return None; }
    let text = String::from_utf8_lossy(&output.stdout);
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("sec ") || trimmed.starts_with("sec\t") {
            let token = trimmed.split_whitespace().nth(1)?;
            let id = token.split('/').nth(1).unwrap_or(token).split_whitespace().next()?.to_string();
            if !id.is_empty() { return Some(id); }
        }
    }
    None
}

fn generate_gpg_key(email: &str) -> Result<String, String> {
    if email.chars().any(|ch| ch == '\n' || ch == '\r') {
        return Err("Git 邮箱不能包含换行符。".to_string());
    }
    let temp_path = std::env::temp_dir().join(format!("gitup-gpg-{}.conf", std::process::id()));
    let contents = format!(
        "%echo Generating a GitUP signing key\nKey-Type: RSA\nKey-Length: 4096\nSubkey-Type: RSA\nSubkey-Length: 4096\nName-Real: {}\nName-Email: {}\nExpire-Date: 0\n%no-protection\n%commit\n%echo done\n",
        REQUIRED_GIT_NAME, email
    );
    fs::write(&temp_path, contents).map_err(|error| format!("写入 GPG 临时配置失败: {}", error))?;
    let result = Command::new("gpg").args(["--batch", "--generate-key"]).arg(&temp_path).status();
    let _ = fs::remove_file(&temp_path);
    match result {
        Ok(status) if status.success() => find_secret_key_id().ok_or_else(|| "GPG 密钥生成成功，但无法读取密钥 ID。".to_string()),
        Ok(status) => Err(format!("GPG 密钥生成失败（退出码 {:?}）。", status.code())),
        Err(error) => Err(format!("无法执行 gpg: {}", error)),
    }
}

fn current_signing_key() -> Option<String> {
    local_git_config("user.signingkey").or_else(find_secret_key_id)
}

pub fn is_alert_mode_enabled() -> bool {
    run_git_output(&["config", "--local", "--bool", "--get", "commit.gpgsign"])
        .map(|value| value.trim().eq_ignore_ascii_case("true"))
        .unwrap_or(false)
}

pub fn ensure_git_identity(config: &Config) -> Result<(), String> {
    run_git(&["config", "user.name", REQUIRED_GIT_NAME])?;
    if !config.git_email.trim().is_empty() {
        run_git(&["config", "user.email", &config.git_email])?;
    }
    let email = run_git_output(&["config", "user.email"])
        .unwrap_or_default()
        .trim()
        .to_string();
    if email.is_empty() {
        return Err("未配置 Git user.email，无法生成有效的 Signed-off-by。请在菜单 6 中配置邮箱。".to_string());
    }
    Ok(())
}

pub fn apply_git_config(config: &Config) -> Result<(), String> {
    run_git(&["config", "user.name", REQUIRED_GIT_NAME])?;
    if !config.git_email.trim().is_empty() {
        run_git(&["config", "user.email", &config.git_email])?;
    }
    Ok(())
}

pub fn git_signing_setup(config: &Config) -> Result<(), String> {
    println!("\n=== [13] Git 签名警戒模式配置（项目级） ===");
    if !crate::utils::is_git_repo() {
        return Err("当前目录不是 Git 仓库，请先配置或克隆项目。".to_string());
    }

    loop {
        println!("\n当前工作目录: {}", std::env::current_dir().unwrap_or_default().display());
        println!("请选择操作:");
        println!("1) 开启项目级签名警戒（自动检测/生成 GPG 并强制签名）");
        println!("2) 取消项目级签名警戒（关闭本地强制签名）");
        println!("3) 查看当前项目签名配置状态");
        println!("4) 导出当前 GPG 公钥（用于 GitHub 绑定）");
        println!("5) 返回主菜单");
        match prompt("请选择 (1-5)", "5").as_str() {
            "1" => {
                ensure_git_identity(config)?;
                if !command_exists("gpg") {
                    println!("❌ 系统未找到 gpg 命令，请先安装 gnupg。\n");
                    continue;
                }
                println!("正在检测本地 GPG 密钥...");
                let key_id = match find_secret_key_id() {
                    Some(id) => id,
                    None => {
                        let email = run_git_output(&["config", "user.email"])?.trim().to_string();
                        println!("未检测到 GPG 密钥，正在生成 4096 位 RSA 密钥（不设置密钥口令）。");
                        match generate_gpg_key(&email) {
                            Ok(id) => id,
                            Err(error) => {
                                println!("❌ {}", error);
                                continue;
                            }
                        }
                    }
                };
                run_git(&["config", "--local", "user.name", REQUIRED_GIT_NAME])?;
                run_git(&["config", "--local", "user.signingkey", &key_id])?;
                run_git(&["config", "--local", "commit.gpgsign", "true"])?;
                run_git(&["config", "--local", "tag.gpgsign", "true"])?;
                run_git(&["config", "--local", "merge.gpgsign", "true"])?;
                println!("✅ 项目级签名警戒已开启。GPG Key ID: {}", key_id);
                println!("后续 GitUP 创建的提交、Cherry-pick 和 Revert 将同时添加 Signed-off-by 并使用 GPG 签名。");
                println!("注意：自动生成的密钥未设置口令，请妥善保护 ~/.gnupg。\n");
            }
            "2" => {
                for key in ["commit.gpgsign", "tag.gpgsign", "merge.gpgsign"] {
                    let _ = run_git(&["config", "--local", "--unset", key]);
                    let _ = run_git(&["config", "--local", key, "false"]);
                }
                println!("✅ 项目级签名警戒已取消。\n");
            }
            "3" => {
                println!("user.name       : {}", local_git_config("user.name").unwrap_or_else(|| "未设置".to_string()));
                println!("user.email      : {}", local_git_config("user.email").unwrap_or_else(|| "未设置".to_string()));
                println!("user.signingkey : {}", local_git_config("user.signingkey").unwrap_or_else(|| "未设置".to_string()));
                for key in ["commit.gpgsign", "tag.gpgsign", "merge.gpgsign"] {
                    println!("{:<16}: {}", key, local_git_config(key).unwrap_or_else(|| "未设置（默认 false）".to_string()));
                }
            }
            "4" => {
                if !command_exists("gpg") {
                    println!("❌ 系统未找到 gpg 命令。\n");
                    continue;
                }
                let Some(key_id) = current_signing_key() else {
                    println!("❌ 未检测到 GPG 密钥，请先执行选项 1。\n");
                    continue;
                };
                let output = Command::new("gpg").args(["--armor", "--export", &key_id]).output()
                    .map_err(|error| format!("执行 gpg 导出失败: {}", error))?;
                if !output.status.success() {
                    println!("❌ 公钥导出失败。\n");
                    continue;
                }
                println!("\n==================== 公钥信息 ====================");
                print!("{}", String::from_utf8_lossy(&output.stdout));
                println!("==================================================");
                println!("请前往 GitHub Settings → SSH and GPG keys → New GPG key 添加。\n");
            }
            "5" => break,
            _ => println!("❌ 无效选项，请输入 1-5。"),
        }
    }
    Ok(())
}

