use std::env;
use std::io::{self, Write};
use std::path::PathBuf;
use std::process::{Command, Output};

pub fn exe_dir() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(PathBuf::from))
        .or_else(|| env::current_dir().ok())
        .unwrap_or_else(|| PathBuf::from("."))
}

pub fn prompt(message: &str, default: &str) -> String {
    loop {
        if default.is_empty() {
            print!("{}: ", message);
        } else {
            print!("{} [{}]: ", message, default);
        }
        let _ = io::stdout().flush();
        let mut input = String::new();
        match io::stdin().read_line(&mut input) {
            Ok(0) => return default.to_string(),
            Ok(_) => {
                let value = input.trim().to_string();
                return if value.is_empty() { default.to_string() } else { value };
            }
            Err(error) => {
                eprintln!("读取输入失败: {}", error);
                return default.to_string();
            }
        }
    }
}

/// Only y/Y and n/N are accepted. Empty input uses the supplied default.
pub fn ask_yes_no(message: &str, default: bool) -> bool {
    let hint = if default { "Y/n" } else { "y/N" };
    loop {
        print!("{} [{}]: ", message, hint);
        let _ = io::stdout().flush();
        let mut input = String::new();
        match io::stdin().read_line(&mut input) {
            Ok(0) => return default,
            Ok(_) => match input.trim() {
                "" => return default,
                "y" | "Y" => return true,
                "n" | "N" => return false,
                _ => println!("请输入 y/Y 或 n/N。"),
            },
            Err(error) => {
                eprintln!("读取输入失败: {}", error);
                return default;
            }
        }
    }
}

pub fn run_git(args: &[&str]) -> Result<(), String> {
    let status = Command::new("git")
        .env("GIT_PAGER", "cat")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .args(args)
        .status()
        .map_err(|error| format!("无法执行 git 命令: {}", error))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("git {} 执行失败（退出码 {:?}）", args.join(" "), status.code()))
    }
}

pub fn run_git_owned(args: &[String]) -> Result<(), String> {
    let status = Command::new("git")
        .env("GIT_PAGER", "cat")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .args(args)
        .status()
        .map_err(|error| format!("无法执行 git 命令: {}", error))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("git {} 执行失败（退出码 {:?}）", args.join(" "), status.code()))
    }
}

pub fn run_git_output(args: &[&str]) -> Result<String, String> {
    let output = Command::new("git")
        .env("GIT_PAGER", "cat")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .args(args)
        .output()
        .map_err(|error| format!("无法执行 git 命令: {}", error))?;
    output_to_string(output, &format!("git {}", args.join(" ")))
}

pub fn run_git_output_owned(args: &[String]) -> Result<String, String> {
    let output = Command::new("git")
        .env("GIT_PAGER", "cat")
        .env("GIT_MERGE_AUTOEDIT", "no")
        .args(args)
        .output()
        .map_err(|error| format!("无法执行 git 命令: {}", error))?;
    output_to_string(output, &format!("git {}", args.join(" ")))
}

fn output_to_string(output: Output, command: &str) -> Result<String, String> {
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let stdout = String::from_utf8_lossy(&output.stdout).trim().to_string();
        let detail = if !stderr.is_empty() { stderr } else { stdout };
        return Err(if detail.is_empty() {
            format!("{} 执行失败（退出码 {:?}）", command, output.status.code())
        } else {
            format!("{} 执行失败: {}", command, detail)
        });
    }
    String::from_utf8(output.stdout).map_err(|error| format!("{} 输出不是有效 UTF-8: {}", command, error))
}

pub fn run_program(program: &str, args: &[String]) -> Result<(), String> {
    let status = Command::new(program)
        .args(args)
        .status()
        .map_err(|error| format!("无法执行 {}: {}", program, error))?;
    if status.success() {
        Ok(())
    } else {
        Err(format!("{} 执行失败（退出码 {:?}）", program, status.code()))
    }
}

pub fn run_program_output(program: &str, args: &[String]) -> Result<Vec<u8>, String> {
    let output = Command::new(program)
        .args(args)
        .output()
        .map_err(|error| format!("无法执行 {}: {}", program, error))?;
    if output.status.success() {
        Ok(output.stdout)
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        Err(if stderr.is_empty() {
            format!("{} 执行失败（退出码 {:?}）", program, output.status.code())
        } else {
            format!("{} 执行失败: {}", program, stderr)
        })
    }
}

pub fn command_exists(name: &str) -> bool {
    let executable = PathBuf::from(name);
    if executable.components().count() > 1 || executable.is_absolute() {
        return executable.is_file() && is_executable(&executable);
    }
    let Some(path_value) = env::var_os("PATH") else { return false };
    env::split_paths(&path_value).any(|directory| {
        let candidate = directory.join(name);
        candidate.is_file() && is_executable(&candidate)
    })
}

#[cfg(unix)]
fn is_executable(path: &std::path::Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(path)
        .map(|metadata| metadata.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable(path: &std::path::Path) -> bool {
    path.is_file()
}

pub fn is_git_repo() -> bool {
    Command::new("git")
        .args(["rev-parse", "--is-inside-work-tree"])
        .output()
        .map(|output| output.status.success())
        .unwrap_or(false)
}

pub fn get_default_branch() -> String {
    run_git_output(&["symbolic-ref", "--short", "HEAD"])
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|_| "main".to_string())
}

pub fn local_git_config(key: &str) -> Option<String> {
    run_git_output(&["config", "--local", "--get", key])
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

pub fn is_valid_branch_name(branch: &str) -> bool {
    !branch.trim().is_empty()
        && Command::new("git")
            .args(["check-ref-format", "--branch", branch])
            .output()
            .map(|output| output.status.success())
            .unwrap_or(false)
}
