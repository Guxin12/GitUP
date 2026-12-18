mod config;
mod git_ops;
mod menu;
mod security;
mod utils;

use std::env;
use config::{Config, REQUIRED_GIT_NAME};
use git_ops::{change_to_configured_directory, do_clone, init_config, setup_remote, check_and_create_branch};
use menu::menu_loop;
use security::apply_git_config;
use utils::{exe_dir, is_git_repo, prompt};

fn main() {
    let program_dir = exe_dir();
    let config_path = program_dir.join("git保存内容.ini");
    println!("程序目录: {}", program_dir.display());

    let mut config = Config::load(&config_path);
    config.git_name = REQUIRED_GIT_NAME.to_string();
    let project_dir = if config.dir.is_empty() {
        None
    } else {
        let path = std::path::Path::new(&config.dir);
        Some(if path.is_absolute() { path.to_path_buf() } else { program_dir.join(path) })
    };

    if !config.is_complete() || !project_dir.as_ref().map(|path| path.is_dir()).unwrap_or(false) {
        println!("⚠️ 尚未配置有效的项目源码目录。\n1) 初始化配置（使用现有目录）\n2) 克隆仓库\n3) 退出");
        let choice = prompt("请选择 (1/2/3)", "1");
        let result = match choice.as_str() {
            "1" => init_config(&mut config, &config_path),
            "2" => do_clone(&mut config, &config_path),
            _ => {
                println!("已退出。");
                return;
            }
        };
        if let Err(error) = result {
            eprintln!("❌ 初始化失败: {}", error);
            return;
        }
        config = Config::load(&config_path);
        if !config.is_complete() {
            eprintln!("❌ 配置仍不完整，请重新运行程序配置。");
            return;
        }
    }

    if let Err(error) = change_to_configured_directory(&config) {
        eprintln!("❌ 无法进入配置的项目目录: {}", error);
        return;
    }
    println!("当前工作目录: {}", env::current_dir().unwrap_or_default().display());

    if is_git_repo() {
        if let Err(error) = apply_git_config(&config) {
            eprintln!("⚠️ 应用 Git 身份配置失败: {}", error);
        }
        if !config.git_remote_name.is_empty() && !config.git_remote_repo.is_empty() {
            if let Err(error) = setup_remote(&config) {
                eprintln!("⚠️ 设置远程仓库失败: {}", error);
            }
        }
        if !config.git_branch.is_empty() {
            if let Err(error) = check_and_create_branch(&config) {
                eprintln!("⚠️ 启动时分支检查失败: {}", error);
            }
        }
    } else {
        eprintln!("⚠️ 当前项目目录尚未初始化为 Git 仓库。可在菜单 6 中初始化。");
    }

    menu_loop(&config_path);
}
