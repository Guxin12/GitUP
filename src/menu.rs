use std::env;
use std::path::Path;

use crate::config::{Config, REQUIRED_GIT_NAME};
use crate::git_ops::{
    change_to_configured_directory, check_and_create_branch, do_clone, do_commit,
    do_push, do_push_direct, do_reset, do_revert, do_update, init_config,
    merge_from_remote, setup_remote, view_log_interactive,
};
use crate::security::{apply_git_config, ensure_git_identity, export_ksu_certificate, generate_jks, git_signing_setup};
use crate::utils::{exe_dir, prompt};

fn report_result(label: &str, result: Result<(), String>) {
    if let Err(error) = result {
        eprintln!("❌ {}: {}", label, error);
    }
}

pub fn menu_loop(config_path: &Path) {
    loop {
        let mut config = Config::load(config_path);
        config.git_name = REQUIRED_GIT_NAME.to_string();

        if !config.dir.is_empty() {
            if let Err(error) = change_to_configured_directory(&config) {
                eprintln!("⚠️ 无法切换到配置目录: {}", error);
            }
        }

        println!("\n当前目录: {}", env::current_dir().unwrap_or_default().display());
        println!("====== GitUP 菜单 ======");
        println!("1) 提交并推送");
        println!("2) 创建 / 切换分支");
        println!("3) 克隆仓库");
        println!("4) 从远程仓库合并提交");
        println!("5) 更新源码");
        println!("6) 修改配置");
        println!("7) 撤销指定提交（安全）");
        println!("8) 删除本地提交（回退）");
        println!("9) 查看提交日志（交互式）");
        println!("10) 直接上传（无需提交信息）");
        println!("11) 🗝️ 生成 JKS 密钥库 & Base64（GitHub Actions）");
        println!("12) 📄 导出 JKS 证书 & KernelSU Kbuild 签名信息");
        println!("13) 🔒 Git 签名警戒模式配置（项目级）");
        println!("14) 退出");
        let choice = prompt("请选择", "14");

        match choice.as_str() {
            "1" => {
                if let Err(error) = apply_git_config(&config).and_then(|_| ensure_git_identity(&config)) {
                    eprintln!("❌ Git 身份配置失败: {}", error);
                    continue;
                }
                if let Err(error) = setup_remote(&config) {
                    eprintln!("❌ 远程仓库配置失败: {}", error);
                    continue;
                }
                match do_commit(&config) {
                    Ok(()) => report_result("推送失败", do_push("是否现在开始推送？", &config)),
                    Err(error) => eprintln!("❌ 提交失败: {}", error),
                }
            }
            "2" => {
                if config.git_branch.trim().is_empty() {
                    config.git_branch = prompt("请输入要创建或切换的分支名称", "main");
                    if let Err(error) = config.save(config_path) {
                        eprintln!("❌ 保存分支配置失败: {}", error);
                        continue;
                    }
                }
                report_result("分支操作失败", check_and_create_branch(&config));
            }
            "3" => report_result("克隆失败", do_clone(&mut config, config_path)),
            "4" => report_result("远程提交合并失败", merge_from_remote(&config)),
            "5" => report_result("更新失败", do_update(&config)),
            "6" => report_result("配置失败", init_config(&mut config, config_path)),
            "7" => report_result("撤销失败", do_revert(&config)),
            "8" => report_result("回退失败", do_reset(&config)),
            "9" => report_result("查看日志失败", view_log_interactive()),
            "10" => {
                if let Err(error) = apply_git_config(&config).and_then(|_| ensure_git_identity(&config)) {
                    eprintln!("❌ Git 身份配置失败: {}", error);
                    continue;
                }
                if let Err(error) = setup_remote(&config) {
                    eprintln!("❌ 远程仓库配置失败: {}", error);
                    continue;
                }
                report_result("直接上传失败", do_push_direct(&config));
            }
            "11" => report_result("JKS 生成失败", generate_jks(&exe_dir())),
            "12" => report_result("证书导出失败", export_ksu_certificate(&exe_dir())),
            "13" => report_result("Git 签名配置失败", git_signing_setup(&config)),
            "14" => {
                println!("👋 再见！");
                break;
            }
            _ => println!("❌ 无效选项，请输入 1-14。"),
        }
    }
}
