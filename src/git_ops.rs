use std::collections::BTreeSet;
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::config::{Config, REQUIRED_GIT_NAME};
use crate::security::{apply_git_config, ensure_git_identity, is_alert_mode_enabled};
use crate::utils::{
    ask_yes_no, exe_dir, get_default_branch, is_git_repo, is_valid_branch_name,
    prompt, run_git, run_git_output, run_git_output_owned, run_git_owned,
};

#[derive(Debug, Clone)]
struct CommitInfo {
    sha: String,
    subject: String,
}

struct TemporaryRemote(String);

impl Drop for TemporaryRemote {
    fn drop(&mut self) {
        let _ = run_git(&["remote", "remove", &self.0]);
    }
}

fn configured_dir(config: &Config) -> PathBuf {
    let path = Path::new(&config.dir);
    if path.is_absolute() { path.to_path_buf() } else { exe_dir().join(path) }
}

fn valid_github_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let Some(owner) = parts.next() else { return false };
    let Some(name) = parts.next() else { return false };
    parts.next().is_none()
        && !owner.is_empty()
        && !name.is_empty()
        && owner.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
        && name.chars().all(|c| c.is_ascii_alphanumeric() || "_.-".contains(c))
}

fn remote_ref(remote: &str, branch: &str) -> String {
    format!("{}/{}", remote, branch)
}

fn command_succeeded(program: &str, args: &[&str]) -> bool {
    Command::new(program).args(args).status().map(|s| s.success()).unwrap_or(false)
}

fn stash_current_changes() -> Result<Option<String>, String> {
    let status = run_git_output(&["status", "--porcelain"])?;
    if status.trim().is_empty() { return Ok(None); }
    run_git(&["stash", "push", "--include-untracked", "-m", &format!("gitup-auto-stash-{}", timestamp())])?;
    let stash_sha = run_git_output(&["rev-parse", "--verify", "refs/stash"])
        .map(|value| value.trim().to_string())
        .map_err(|_| "暂存命令已执行，但无法读取新 stash 的提交哈希。".to_string())?;
    Ok(Some(stash_sha))
}

fn restore_stash(stash_sha: &str) -> Result<(), String> {
    run_git(&["stash", "pop", stash_sha])
}

fn timestamp() -> String {
    // Date is only used as a readable stash label; the PID makes the label unique enough.
    let output = Command::new("date").arg("+%Y%m%d-%H%M%S").output();
    let date = output.ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "unknown-time".to_string());
    format!("{}-{}", date, std::process::id())
}

fn load_remote_commits(remote_ref: &str) -> Result<Vec<CommitInfo>, String> {
    let output = run_git_output(&["log", remote_ref, "--format=%H%x1f%s", "--reverse"])?;
    let mut commits = Vec::new();
    for line in output.lines() {
        let mut fields = line.splitn(2, '\u{1f}');
        if let (Some(sha), Some(subject)) = (fields.next(), fields.next()) {
            if !sha.trim().is_empty() {
                commits.push(CommitInfo { sha: sha.to_string(), subject: subject.to_string() });
            }
        }
    }
    Ok(commits)
}

fn display_selected(commits: &[CommitInfo], selected: &[usize], limit: usize) {
    println!("=== 已选择提交（共 {} 个，按远程时间顺序）===", selected.len());
    for index in selected.iter().take(limit) {
        if let Some(commit) = commits.get(*index) {
            println!("{}. {} - {}", *index + 1, &commit.sha[..commit.sha.len().min(8)], commit.subject);
        }
    }
    if selected.len() > limit {
        println!("... 还有 {} 个提交", selected.len() - limit);
    }
}

fn parse_numeric_selection(input: &str, total: usize) -> Result<Vec<usize>, String> {
    let mut result = BTreeSet::new();
    for part in input.replace(' ', "").split(',').filter(|p| !p.is_empty()) {
        if let Some((start, end)) = part.split_once('-') {
            let first = start.parse::<usize>().map_err(|_| format!("无效范围: {}", part))?;
            let last = end.parse::<usize>().map_err(|_| format!("无效范围: {}", part))?;
            if first == 0 || last == 0 || first > last || last > total {
                return Err(format!("范围 {} 无效，有效范围为 1-{}", part, total));
            }
            for value in first..=last { result.insert(value - 1); }
        } else {
            let value = part.parse::<usize>().map_err(|_| format!("无效序号: {}", part))?;
            if value == 0 || value > total {
                return Err(format!("序号 {} 无效，有效范围为 1-{}", value, total));
            }
            result.insert(value - 1);
        }
    }
    Ok(result.into_iter().collect())
}

fn select_commits_interactive(commits: &[CommitInfo]) -> Option<Vec<usize>> {
    if commits.is_empty() { return None; }
    let page_size = 100usize;
    let total_pages = (commits.len() + page_size - 1) / page_size;
    let mut current_page = 1usize;
    let mut selected = BTreeSet::<usize>::new();

    loop {
        let start = (current_page - 1) * page_size;
        let end = (start + page_size).min(commits.len());
        println!("\n=== 提交列表（第 {}/{} 页，共 {} 个提交）===", current_page, total_pages, commits.len());
        println!("时间顺序：1（最早） → {}（最新）", commits.len());
        println!("当前已选择 {} 个提交", selected.len());
        for index in start..end {
            let commit = &commits[index];
            let mark = if selected.contains(&index) { " [已选]" } else { "" };
            println!("{}. {} - {}{}", index + 1, &commit.sha[..commit.sha.len().min(8)], commit.subject, mark);
        }
        println!("\n输入序号（如 1,3,5 或 1-5 或 1,3-5,7）切换选择");
        println!("s) 显示已选  c) 确认合并  a) 选择本页  d) 取消本页");
        println!("all) 选择全部  none) 清空  n) 下一页  p) 上一页  g) 跳页  q) 退出");
        let input = prompt("请选择", "");
        match input.to_ascii_lowercase().as_str() {
            "q" => return None,
            "n" => {
                if current_page < total_pages { current_page += 1; } else { println!("已是最后一页"); }
            }
            "p" => {
                if current_page > 1 { current_page -= 1; } else { println!("已是第一页"); }
            }
            "g" => {
                let page = prompt(&format!("请输入要跳转的页码 (1-{})", total_pages), "1");
                match page.parse::<usize>() {
                    Ok(value) if (1..=total_pages).contains(&value) => current_page = value,
                    _ => println!("❌ 页码无效"),
                }
            }
            "s" => {
                let values: Vec<usize> = selected.iter().copied().collect();
                if values.is_empty() { println!("尚未选择任何提交"); }
                else { display_selected(commits, &values, 20); }
            }
            "a" => {
                for index in start..end { selected.insert(index); }
                println!("已选择当前页 {} 个提交", end - start);
            }
            "d" => {
                for index in start..end { selected.remove(&index); }
                println!("已取消选择当前页提交");
            }
            "all" => {
                selected = (0..commits.len()).collect();
                println!("已选择全部 {} 个提交", commits.len());
            }
            "none" => {
                selected.clear();
                println!("已清空选择");
            }
            "c" => {
                if selected.is_empty() { println!("❌ 尚未选择任何提交"); continue; }
                let values: Vec<usize> = selected.iter().copied().collect();
                display_selected(commits, &values, 10);
                if ask_yes_no("是否合并这些提交到本地？", false) { return Some(values); }
                println!("已取消合并");
            }
            _ => match parse_numeric_selection(&input, commits.len()) {
                Ok(values) if !values.is_empty() => {
                    for index in values {
                        if !selected.insert(index) { selected.remove(&index); }
                    }
                }
                Ok(_) => println!("❌ 请输入有效的序号或操作命令"),
                Err(error) => println!("❌ {}", error),
            },
        }
    }
}

fn resolve_sha_prefix(commits: &[CommitInfo], prefix: &str) -> Result<usize, String> {
    let prefix = prefix.to_ascii_lowercase();
    if prefix.len() < 4 || !prefix.chars().all(|c| c.is_ascii_hexdigit()) {
        return Err(format!("SHA 前缀无效: {}", prefix));
    }
    let matches: Vec<usize> = commits.iter().enumerate()
        .filter(|(_, commit)| commit.sha.to_ascii_lowercase().starts_with(&prefix))
        .map(|(index, _)| index)
        .collect();
    match matches.as_slice() {
        [only] => Ok(*only),
        [] => Err(format!("未找到 SHA: {}", prefix)),
        _ => Err(format!("SHA 前缀 {} 匹配到多个提交，请输入更长的 SHA。", prefix)),
    }
}

fn select_sha_range(commits: &[CommitInfo]) -> Option<Vec<usize>> {
    loop {
        let input = prompt("请输入 SHA 范围（start_sha-end_sha），输入 q 返回", "");
        if input.eq_ignore_ascii_case("q") { return None; }
        let Some((start, end)) = input.split_once('-') else {
            println!("❌ 格式错误，应为 start_sha-end_sha");
            continue;
        };
        let start_index = match resolve_sha_prefix(commits, start) {
            Ok(index) => index,
            Err(error) => { println!("❌ {}", error); continue; }
        };
        let end_index = match resolve_sha_prefix(commits, end) {
            Ok(index) => index,
            Err(error) => { println!("❌ {}", error); continue; }
        };
        let (first, last) = if start_index <= end_index {
            (start_index, end_index)
        } else {
            println!("开始 SHA 在结束 SHA 之后，已自动交换顺序。");
            (end_index, start_index)
        };
        let selected: Vec<usize> = (first..=last).collect();
        display_selected(commits, &selected, 10);
        if ask_yes_no("是否确认选择这个范围内的提交？", false) { return Some(selected); }
    }
}

fn merge_one_commit(config: &Config, commit: &CommitInfo) -> Result<(), String> {
    ensure_git_identity(config)?;
    let dirty = run_git_output(&["status", "--porcelain"])?;
    if !dirty.trim().is_empty() {
        return Err("工作区存在未提交更改。为防止 Cherry-pick 冲突覆盖文件，请先提交或暂存更改。".to_string());
    }
    let before = run_git_output(&["rev-parse", "HEAD"])?;
    let mut args = vec!["cherry-pick".to_string(), "-s".to_string()];
    if is_alert_mode_enabled() { args.push("-S".to_string()); }
    args.push(commit.sha.clone());
    if let Err(error) = run_git_owned(&args) {
        println!("❌ Cherry-pick 冲突: {}", error);
        println!("请选择处理方式:");
        println!("1) 我已解决冲突并暂存文件，继续当前提交");
        println!("2) 跳过当前提交");
        println!("3) 中止 Cherry-pick 并返回");
        loop {
            match prompt("请选择 (1/2/3)", "3").as_str() {
                "1" => {
                    let conflicts = run_git_output(&["diff", "--name-only", "--diff-filter=U"])?;
                    if !conflicts.trim().is_empty() {
                        println!("仍有冲突文件，请解决后 git add 对应文件。");
                        continue;
                    }
                    run_git(&["-c", "core.editor=true", "cherry-pick", "--continue"])?;
                    break;
                }
                "2" => {
                    run_git(&["cherry-pick", "--skip"])?;
                    return Ok(());
                }
                "3" => {
                    let _ = run_git(&["cherry-pick", "--abort"]);
                    return Ok(());
                }
                _ => println!("❌ 无效选项，请输入 1、2 或 3。"),
            }
        }
    }

    println!("✔ 提交合并成功: {}", commit.sha);
    println!("1) 仅保存本地提交，不上传");
    println!("2) 保存本地提交并上传");
    println!("3) 取消合并（恢复到合并前 HEAD）");
    match prompt("请选择 (1/2/3)", "1").as_str() {
        "2" => do_push("是否现在推送合并的提交？", config)?,
        "3" => {
            if ask_yes_no("确认撤销刚才的 Cherry-pick？", false) {
                run_git(&["reset", "--hard", before.trim()])?;
                println!("✔ 已恢复到 Cherry-pick 前的提交。\n");
            }
        }
        _ => println!("✔ 合并的提交已保存在本地。\n"),
    }
    Ok(())
}

fn merge_selected_commits(config: &Config, commits: &[CommitInfo], indices: &[usize]) -> Result<(), String> {
    if indices.is_empty() { return Err("未选择任何提交。".to_string()); }
    ensure_git_identity(config)?;
    let dirty = run_git_output(&["status", "--porcelain"])?;
    if !dirty.trim().is_empty() {
        return Err("工作区存在未提交更改。请先提交或暂存更改，再进行批量 Cherry-pick。".to_string());
    }

    let mut success_count = 0usize;
    let mut skipped_count = 0usize;
    let mut aborted = false;
    println!("开始逐个合并 {} 个提交（逐个处理以准确定位冲突）...", indices.len());

    for index in indices {
        let commit = commits.get(*index).ok_or_else(|| "选中的提交索引无效。".to_string())?;
        println!("\n正在合并提交 {}: {} - {}", *index + 1, &commit.sha[..commit.sha.len().min(8)], commit.subject);
        let mut args = vec!["cherry-pick".to_string(), "-s".to_string()];
        if is_alert_mode_enabled() { args.push("-S".to_string()); }
        args.push(commit.sha.clone());
        if run_git_owned(&args).is_ok() {
            success_count += 1;
            println!("✔ 合并成功（Signed-off-by: {}）", REQUIRED_GIT_NAME);
            continue;
        }

        println!("❌ 合并 {} 时发生冲突。", &commit.sha[..commit.sha.len().min(8)]);
        loop {
            println!("1) 我已手动解决并暂存冲突文件，继续当前提交");
            println!("2) 跳过当前提交");
            println!("3) 中止剩余合并（保留此前成功的提交）");
            println!("4) 中止当前 Cherry-pick 并返回");
            match prompt("请选择 (1/2/3/4)", "4").as_str() {
                "1" => {
                    let conflicts = run_git_output(&["diff", "--name-only", "--diff-filter=U"])?;
                    if !conflicts.trim().is_empty() {
                        println!("❌ 仍有未解决的冲突文件，请解决并 git add 对应文件。\n{}", conflicts);
                        continue;
                    }
                    match run_git(&["-c", "core.editor=true", "cherry-pick", "--continue"]) {
                        Ok(()) => { success_count += 1; println!("✔ 冲突解决，提交已合并。"); break; }
                        Err(error) => println!("❌ 继续合并失败: {}", error),
                    }
                }
                "2" => match run_git(&["cherry-pick", "--skip"]) {
                    Ok(()) => { skipped_count += 1; println!("⚠️ 已跳过提交 {}。", &commit.sha[..commit.sha.len().min(8)]); break; }
                    Err(error) => println!("❌ 跳过失败: {}", error),
                },
                "3" => {
                    let _ = run_git(&["cherry-pick", "--abort"]);
                    aborted = true;
                    break;
                }
                "4" => {
                    let _ = run_git(&["cherry-pick", "--abort"]);
                    println!("已中止当前 Cherry-pick，返回菜单。\n");
                    return Err("用户中止 Cherry-pick。".to_string());
                }
                _ => println!("❌ 无效选项，请输入 1、2、3 或 4。"),
            }
        }
        if aborted { break; }
    }

    println!("\n合并统计：成功 {} 个，跳过 {} 个。", success_count, skipped_count);
    if aborted { println!("已中止剩余合并；此前成功的提交仍保留。\n"); }
    if success_count > 0 {
        println!("1) 仅保存本地提交，不上传");
        println!("2) 保存本地提交并上传");
        println!("3) 返回主菜单");
        match prompt("请选择 (1/2/3)", "1").as_str() {
            "2" => do_push("是否现在推送合并的提交？", config)?,
            _ => println!("本地提交已保留。\n"),
        }
    }
    Ok(())
}

// ---------- 配置初始化（兼容 DIR / KERNEL_DIR） ----------
pub fn init_config(config: &mut Config, config_path: &Path) -> Result<(), String> {
    println!("=== 初始化 Git 配置 ===");
    let base_dir = exe_dir();
    println!("当前目录结构（{}）:", base_dir.display());
    if let Ok(entries) = fs::read_dir(&base_dir) {
        for entry in entries.filter_map(Result::ok) {
            if entry.path().is_dir() {
                if let Some(name) = entry.file_name().to_str() { println!("  {}", name); }
            }
        }
    }

    loop {
        let input = prompt("请输入项目源码目录（相对于程序目录，也可输入绝对路径；输入 exit 取消）", &config.dir);
        if input == "exit" { return Err("用户取消配置".to_string()); }
        if input.trim().is_empty() { println!("目录不能为空。"); continue; }
        let candidate = Path::new(&input);
        let target = if candidate.is_absolute() { candidate.to_path_buf() } else { base_dir.join(candidate) };
        if target.exists() {
            if !target.is_dir() { println!("❌ 路径不是目录: {}", target.display()); continue; }
            config.dir = if candidate.is_absolute() { target.to_string_lossy().to_string() } else { input.clone() };
            env::set_current_dir(&target).map_err(|error| format!("切换到目录失败: {}", error))?;
            break;
        }
        println!("⚠️ 目录不存在: {}", target.display());
        if ask_yes_no("是否创建此目录？", false) {
            fs::create_dir_all(&target).map_err(|error| format!("创建目录失败: {}", error))?;
            config.dir = if candidate.is_absolute() { target.to_string_lossy().to_string() } else { input };
            env::set_current_dir(&target).map_err(|error| format!("切换到目录失败: {}", error))?;
            break;
        }
    }

    println!("已切换到项目目录: {}", env::current_dir().unwrap_or_default().display());
    if !is_git_repo() {
        if ask_yes_no("当前目录未初始化 Git 仓库，是否初始化？", false) {
            run_git(&["init"])?;
            println!("✔ Git 仓库已初始化");
        } else {
            println!("⚠️ 未初始化 Git 仓库，后续操作可能失败");
        }
    }

    config.git_name = REQUIRED_GIT_NAME.to_string();
    println!("Git user.name 固定为：{}", REQUIRED_GIT_NAME);
    config.git_email = prompt("Git user.email", &config.git_email);
    config.git_remote_name = prompt("远程仓库名（如 github / upstream）", &config.git_remote_name);
    config.git_remote_repo = prompt("GitHub 仓库（username/repository-name）", &config.git_remote_repo);
    config.git_branch = prompt("默认分支名", &config.git_branch);

    config.save(config_path)?;
    println!("✔ 配置已保存到 {}", config_path.display());
    if is_git_repo() { apply_git_config(config)?; }
    Ok(())
}

// ---------- 克隆仓库 ----------
pub fn do_clone(config: &mut Config, config_path: &Path) -> Result<(), String> {
    println!("=== 克隆远程仓库 ===");
    let base_dir = exe_dir();
    let clone_in_program_dir = ask_yes_no("是否在程序所在目录下克隆？", true);
    let clone_base = if clone_in_program_dir {
        base_dir.clone()
    } else {
        let input = prompt("请输入克隆目录的完整路径", "");
        if input.is_empty() { return Err("克隆目录不能为空。".to_string()); }
        let path = PathBuf::from(input);
        if !path.exists() && !ask_yes_no("目录不存在，是否创建？", false) {
            return Err("目录不存在且用户选择不创建。".to_string());
        }
        fs::create_dir_all(&path).map_err(|error| format!("创建克隆目录失败: {}", error))?;
        path
    };
    // Keep the destination absolute: the process changes directory while cloning,
    // then restores the previous directory before checking and saving the result.
    let clone_base = fs::canonicalize(&clone_base)
        .map_err(|error| format!("解析克隆目录失败: {}", error))?;

    let repo = prompt("请输入 GitHub 仓库（username/repository-name）", "");
    if !valid_github_repo(&repo) { return Err("仓库格式错误，应为 username/repository-name。".to_string()); }
    let branch = prompt("请输入分支名称（留空则使用默认分支）", "");
    if !branch.is_empty() && !is_valid_branch_name(&branch) { return Err(format!("分支名称无效: {}", branch)); }
    println!("请选择克隆方式:\n1) 完全克隆（完整历史）\n2) 浅克隆（depth=1）");
    let clone_type = prompt("请选择 (1/2)", "1");
    if clone_type != "1" && clone_type != "2" { return Err("无效的克隆方式。".to_string()); }

    let repo_name = repo.rsplit('/').next().unwrap_or("repo");
    let clone_url = format!("git@github.com:{}.git", repo);
    let target = clone_base.join(repo_name);
    println!("\n=== 克隆信息 ===");
    println!("仓库地址: {}", clone_url);
    println!("分支: {}", if branch.is_empty() { "默认分支" } else { branch.as_str() });
    println!("克隆方式: {}", if clone_type == "1" { "完全拉取" } else { "只拉取最新提交" });
    println!("目标目录: {}", target.display());
    if target.exists() { return Err(format!("目标目录已存在，拒绝覆盖: {}", target.display())); }
    if !ask_yes_no("确认开始克隆？", false) { println!("取消克隆操作。\n"); return Ok(()); }

    let mut args = vec!["clone".to_string()];
    if !branch.is_empty() { args.push("-b".to_string()); args.push(branch.clone()); }
    if clone_type == "2" { args.push("--depth".to_string()); args.push("1".to_string()); }
    args.push(clone_url);
    let previous_dir = env::current_dir().map_err(|error| format!("获取当前目录失败: {}", error))?;
    env::set_current_dir(&clone_base).map_err(|error| format!("切换克隆目录失败: {}", error))?;
    let clone_result = run_git_owned(&args);
    let _ = env::set_current_dir(&previous_dir);
    clone_result?;
    if !target.is_dir() { return Err(format!("克隆成功但未找到预期目录: {}", target.display())); }
    println!("✔ 仓库克隆成功: {}", target.display());

    if ask_yes_no("是否切换到新克隆的仓库并更新配置？", true) {
        let stored_dir = target.strip_prefix(&base_dir)
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_else(|_| target.to_string_lossy().to_string());
        config.dir = stored_dir;
        config.git_remote_repo = repo;
        if !branch.is_empty() { config.git_branch = branch; }
        env::set_current_dir(&target).map_err(|error| format!("切换到克隆仓库失败: {}", error))?;
        if config.git_branch.is_empty() { config.git_branch = get_default_branch(); }
        config.git_name = REQUIRED_GIT_NAME.to_string();
        config.save(config_path)?;
        apply_git_config(config)?;
        println!("配置已更新：\n  项目目录: {}\n  远程仓库: {}\n  分支: {}", config.dir, config.git_remote_repo, config.git_branch);
    } else {
        println!("仓库已克隆，但未切换目录。\n");
    }
    Ok(())
}

// ---------- 配置应用与远程设置 ----------
pub fn setup_remote(config: &Config) -> Result<(), String> {
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    if config.git_remote_name.trim().is_empty() || config.git_remote_repo.trim().is_empty() {
        return Err("远程仓库名或仓库路径未配置，请在菜单 6 中设置。".to_string());
    }
    if !config.git_remote_name.chars().all(|c| c.is_ascii_alphanumeric() || "._-".contains(c)) {
        return Err("远程仓库别名格式无效。".to_string());
    }
    if !valid_github_repo(&config.git_remote_repo) {
        return Err("GitHub 仓库格式无效，应为 username/repository-name。".to_string());
    }
    let url = format!("git@github.com:{}.git", config.git_remote_repo);
    if run_git_output(&["remote", "get-url", &config.git_remote_name]).is_ok() {
        run_git(&["remote", "set-url", &config.git_remote_name, &url])?;
    } else {
        run_git(&["remote", "add", &config.git_remote_name, &url])?;
    }
    Ok(())
}

// ---------- 分支处理 ----------
pub fn checkout_branch(branch: &str) -> Result<(), String> {
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    if !is_valid_branch_name(branch) { return Err(format!("分支名称无效: {}", branch)); }
    let exists = run_git(&["show-ref", "--verify", "--quiet", &format!("refs/heads/{}", branch)]).is_ok();
    if exists {
        run_git(&["checkout", branch])?;
    } else {
        println!("⚠️ 分支 '{}' 不存在，正在创建...", branch);
        run_git(&["checkout", "-b", branch])?;
        println!("✔ 分支 '{}' 已创建", branch);
    }
    Ok(())
}

// ---------- 提交 ----------
pub fn do_commit(config: &Config) -> Result<(), String> {
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    ensure_git_identity(config)?;
    let subject = prompt("Commit 标题（subject，不能为空）", "");
    if subject.trim().is_empty() { return Err("Commit 标题不能为空。".to_string()); }
    let body_raw = prompt("Commit 内容（使用 \\ 表示换行，可留空）", "");
    let body = body_raw.replace('\\', "\n");

    run_git(&["add", "-A", "--", "."])?;
    if command_succeeded("git", &["diff", "--cached", "--quiet"]) {
        return Err("暂存区没有可提交的变更。".to_string());
    }

    let mut args = vec!["commit".to_string(), "-s".to_string()];
    if is_alert_mode_enabled() { args.push("-S".to_string()); }
    args.push("-m".to_string());
    args.push(subject);
    if !body.is_empty() { args.push("-m".to_string()); args.push(body); }
    run_git_owned(&args)
}

// ---------- 推送 ----------
pub fn do_push(push_message: &str, config: &Config) -> Result<(), String> {
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    if config.git_remote_name.is_empty() || config.git_branch.is_empty() {
        return Err("远程仓库名或目标分支未配置。".to_string());
    }
    let force = ask_yes_no("是否启用强制推送？", false);
    if !ask_yes_no(push_message, false) {
        println!("跳过推送。\n");
        return Ok(());
    }
    let mut args = vec!["push".to_string(), config.git_remote_name.clone(), config.git_branch.clone()];
    if force {
        println!("⚠️ 强制推送模式（--force-with-lease）");
        if !ask_yes_no("确认继续？", false) { println!("已取消强制推送。\n"); return Ok(()); }
        args.push("--force-with-lease".to_string());
    }
    run_git_owned(&args)
}

// ---------- 直接上传 ----------
pub fn do_push_direct(config: &Config) -> Result<(), String> {
    println!("=== 直接上传本地提交 ===");
    let status = run_git_output(&["status", "--porcelain"])?;
    if !status.trim().is_empty() {
        println!("⚠️ 检测到未提交的更改:\n{}", status);
        if ask_yes_no("是否现在提交更改？", false) {
            do_commit(config)?;
        } else {
            return Err("存在未提交更改，无法直接上传。".to_string());
        }
    }

    let remote = remote_ref(&config.git_remote_name, &config.git_branch);
    if run_git(&["rev-parse", "--verify", &remote]).is_err() {
        run_git(&["fetch", &config.git_remote_name, &config.git_branch])?;
    }
    let count_text = run_git_output(&["rev-list", "--count", &format!("{}..HEAD", remote)])?;
    let count = count_text.trim().parse::<usize>().unwrap_or(0);
    if count == 0 {
        println!("没有需要上传的本地提交。\n");
        return Ok(());
    }
    println!("有 {} 个本地提交需要上传。", count);
    do_push("确认直接上传？", config)
}

// ---------- 更新源码 ----------
pub fn do_update(config: &Config) -> Result<(), String> {
    println!("=== 更新源码 ===");
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    if config.git_remote_name.is_empty() || config.git_branch.is_empty() {
        return Err("远程仓库名或目标分支未配置。".to_string());
    }
    if !is_valid_branch_name(&config.git_branch) { return Err(format!("远程分支名称无效: {}", config.git_branch)); }
    let current_branch = run_git_output(&["symbolic-ref", "--short", "HEAD"])
        .map_err(|_| "当前处于 detached HEAD，无法执行常规更新。".to_string())?;
    let current_branch = current_branch.trim().to_string();
    println!("当前分支: {}\n远程仓库: {}\n远程分支: {}", current_branch, config.git_remote_name, config.git_branch);

    println!("\n=== 更新前状态 ===\n本地最近 5 个提交:");
    println!("{}", run_git_output(&["log", "--oneline", "-5"]).unwrap_or_else(|_| "（暂无提交）".to_string()));

    let current_status = run_git_output(&["status", "--porcelain"])?;
    let mut stashed = None;
    if !current_status.trim().is_empty() {
        println!("⚠️ 检测到未提交的更改:\n{}", current_status);
        println!("请选择处理方式:\n1) 暂存更改后更新（推荐）\n2) 丢弃已跟踪文件的更改后更新（危险）\n3) 取消更新");
        match prompt("请选择 (1/2/3)", "1").as_str() {
            "1" => {
                stashed = stash_current_changes()?;
                if stashed.is_some() { println!("工作区更改和未跟踪文件已暂存。\n"); }
            }
            "2" => {
                if !ask_yes_no("确认丢弃所有已跟踪文件的未提交修改？", false) {
                    return Ok(());
                }
                run_git(&["reset", "--hard", "HEAD"])?;
                println!("已丢弃已跟踪文件的未提交修改（未跟踪文件未删除）。");
            }
            "3" => { println!("已取消更新。\n"); return Ok(()); }
            _ => return Err("无效选项，已取消更新。".to_string()),
        }
    }

    println!("请选择更新方式:\n1) 拉取并合并（git pull）\n2) 仅获取远程更新（git fetch，不自动合并）\n3) 变基方式拉取（git pull --rebase）");
    let update_type = prompt("请选择 (1/2/3)", "1");
    if !["1", "2", "3"].contains(&update_type.as_str()) {
        if let Some(sha) = stashed.take() { let _ = restore_stash(&sha); }
        return Err("无效的更新方式，已取消。".to_string());
    }

    if let Err(error) = run_git(&["fetch", &config.git_remote_name]) {
        if let Some(sha) = stashed.take() { let _ = restore_stash(&sha); }
        return Err(format!("获取远程更新失败: {}", error));
    }
    let remote = remote_ref(&config.git_remote_name, &config.git_branch);
    if run_git(&["rev-parse", "--verify", &remote]).is_err() {
        if let Some(sha) = stashed.take() { let _ = restore_stash(&sha); }
        return Err(format!("远程分支不存在或尚未获取: {}", remote));
    }

    let range = format!("{}..{}", current_branch, remote);
    let new_log = run_git_output(&["log", "--oneline", &range]).unwrap_or_default();
    let new_count = run_git_output(&["rev-list", "--count", &range])
        .ok().and_then(|value| value.trim().parse::<usize>().ok()).unwrap_or(0);
    println!("\n远程分支 {} 的新提交:", remote);
    println!("----------------------------------------");
    if new_log.trim().is_empty() { println!("（无新提交）"); } else { println!("{}", new_log.lines().take(30).collect::<Vec<_>>().join("\n")); }
    println!("----------------------------------------\n共有 {} 个新提交", new_count);

    if !ask_yes_no("是否继续更新？", false) {
        if let Some(sha) = stashed.take() {
            if let Err(error) = restore_stash(&sha) { return Err(format!("已取消更新，但恢复 stash 失败: {}。stash 仍然保留。", error)); }
        }
        return Ok(());
    }

    let update_result = match update_type.as_str() {
        "1" => {
            println!("执行 git pull...");
            run_git(&["pull", &config.git_remote_name, &config.git_branch])
        }
        "2" => {
            println!("远程更新已获取但未合并。可手动执行:");
            println!("  git merge {}", remote);
            println!("或");
            println!("  git rebase {}", remote);
            Ok(())
        }
        "3" => {
            println!("执行 git pull --rebase...");
            run_git(&["pull", "--rebase", &config.git_remote_name, &config.git_branch])
        }
        _ => unreachable!(),
    };

    if let Err(error) = update_result {
        println!("❌ 更新过程中发生冲突或 Git 操作失败。");
        if update_type == "3" {
            println!("解决冲突后执行 git add <文件>、git rebase --continue；取消执行 git rebase --abort。");
        } else {
            println!("解决冲突后执行 git add <文件>、git commit；取消合并可执行 git merge --abort。");
        }
        if let Some(sha) = stashed {
            println!("自动暂存的更改仍保存在 stash（{}），请在解决冲突后手动恢复。", sha);
        }
        return Err(error);
    }

    if let Some(sha) = stashed.take() {
        if update_type == "2" {
            println!("仅 fetch 模式：更改仍保存在 stash（{}），请在合适时机手动恢复。", sha);
        } else if ask_yes_no("是否恢复之前暂存的更改？", true) {
            if let Err(error) = restore_stash(&sha) {
                println!("❌ 恢复暂存更改时出现冲突；stash 仍然保留。请手动解决。\n");
                return Err(error);
            }
            println!("✔ 已恢复暂存的更改");
        } else {
            println!("暂存的更改仍保存在 stash（{}）中。", sha);
        }
    }

    println!("\n=== 更新后状态 ===\n最新提交记录:");
    println!("{}", run_git_output(&["log", "--oneline", "-5"]).unwrap_or_default());
    if update_type != "2" {
        let ahead = run_git_output(&["rev-list", "--count", &format!("{}..HEAD", remote)])
            .ok().and_then(|value| value.trim().parse::<usize>().ok()).unwrap_or(0);
        if ahead > 0 {
            println!("有 {} 个本地提交未推送到远程。", ahead);
            if ask_yes_no("是否现在推送本地提交？", false) { do_push("是否现在推送本地提交？", config)?; }
        } else {
            println!("本地分支与远程分支一致。");
        }
    }
    println!("更新完成。\n");
    Ok(())
}

// ---------- 从远程仓库合并提交 ----------
pub fn merge_from_remote(config: &Config) -> Result<(), String> {
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    println!("=== 从其他仓库分支合并提交 ===\n1) GitHub 仓库\n2) 外部链接仓库（HTTP/HTTPS/Git）");
    let remote_type = prompt("请选择 (1/2)，按 Enter 返回菜单", "");
    if remote_type.is_empty() { return Ok(()); }
    let remote_url = match remote_type.as_str() {
        "1" => {
            let repo = prompt("请输入 GitHub 仓库（username/repository-name）", "");
            if repo.is_empty() { return Ok(()); }
            if !valid_github_repo(&repo) { return Err("仓库格式错误，应为 username/repository-name。".to_string()); }
            format!("git@github.com:{}.git", repo)
        }
        "2" => {
            let url = prompt("请输入外部仓库链接（http://、https:// 或 git://）", "");
            if url.is_empty() { return Ok(()); }
            if !(url.starts_with("http://") || url.starts_with("https://") || url.starts_with("git://")) {
                return Err("链接格式错误，必须以 http://、https:// 或 git:// 开头。".to_string());
            }
            url
        }
        _ => return Err("无效的远程仓库类型。".to_string()),
    };
    let branch = prompt("请输入远程分支名称", "");
    if branch.is_empty() { return Ok(()); }
    if !is_valid_branch_name(&branch) { return Err(format!("远程分支名称无效: {}", branch)); }

    let temp_name = format!("gitup_merge_{}", std::process::id());
    let _ = run_git(&["remote", "remove", &temp_name]);
    run_git(&["remote", "add", &temp_name, &remote_url])?;
    let _remote_guard = TemporaryRemote(temp_name.clone());

    println!("\n请选择拉取深度:\n1) 完整拉取该分支历史\n2) 浅拉取最新 N 个提交");
    let fetch_mode = prompt("请选择 (1/2)", "1");
    let depth = if fetch_mode == "2" {
        let input = prompt("请输入拉取深度（正整数）", "50");
        let value = input.parse::<usize>().map_err(|_| "拉取深度必须是正整数。".to_string())?;
        if value == 0 { return Err("拉取深度必须大于 0。".to_string()); }
        Some(value.to_string())
    } else if fetch_mode == "1" {
        None
    } else {
        return Err("无效的拉取方式。".to_string());
    };

    let remote_branch_ref = format!("refs/remotes/{}/{}", temp_name, branch);
    let refspec = format!("+refs/heads/{}:{}", branch, remote_branch_ref);
    let mut fetch_args = vec!["fetch".to_string(), "--no-tags".to_string()];
    if let Some(depth_value) = &depth {
        fetch_args.push("--depth".to_string());
        fetch_args.push(depth_value.clone());
    }
    fetch_args.push(temp_name.clone());
    fetch_args.push(refspec);
    println!("正在获取远程分支 {} ...", branch);
    run_git_owned(&fetch_args)?;
    run_git(&["rev-parse", "--verify", &remote_branch_ref])?;
    println!("✔ 远程分支获取成功。\n");

    println!("请选择合并方式:\n1) 单个提交合并（通过 SHA）\n2) 多个提交合并（分页多选或 SHA 范围）");
    match prompt("请选择 (1/2)", "1").as_str() {
        "1" => {
            let sha = prompt("请输入要合并的提交 SHA", "");
            if sha.is_empty() { return Ok(()); }
            let commit_sha = run_git_output(&["rev-parse", "--verify", &format!("{}^{{commit}}", sha)])
                .map_err(|_| format!("提交不存在或 SHA 无效: {}", sha))?;
            let commit_sha = commit_sha.trim().to_string();
            let is_ancestor = Command::new("git").args(["merge-base", "--is-ancestor", &commit_sha, &remote_branch_ref]).status()
                .map(|status| status.success()).unwrap_or(false);
            if !is_ancestor { return Err(format!("提交 {} 不属于远程分支 {}。", sha, branch)); }
            if !ask_yes_no(&format!("确认合并提交 {}？", &commit_sha[..commit_sha.len().min(8)]), false) { return Ok(()); }
            let subject = run_git_output(&["show", "-s", "--format=%s", &commit_sha]).unwrap_or_default().trim().to_string();
            merge_one_commit(config, &CommitInfo { sha: commit_sha, subject })?;
        }
        "2" => {
            let commits = load_remote_commits(&remote_branch_ref)?;
            if commits.is_empty() { println!("该分支没有提交。\n"); return Ok(()); }
            println!("共找到 {} 个提交。", commits.len());
            println!("请选择提交选择方式:\n1) 分页手动选择（支持多选/全选/取消）\n2) SHA 范围选择（start_sha-end_sha）");
            let method = prompt("请选择 (1/2)", "1");
            let selected = match method.as_str() {
                "1" => select_commits_interactive(&commits),
                "2" => select_sha_range(&commits),
                _ => return Err("无效的提交选择方式。".to_string()),
            };
            if let Some(indices) = selected { merge_selected_commits(config, &commits, &indices)?; }
            else { println!("退出选择，未执行合并。\n"); }
        }
        _ => return Err("无效的合并方式。".to_string()),
    }
    Ok(())
}

// ---------- 交互式查看提交日志 ----------
pub fn view_log_interactive() -> Result<(), String> {
    println!("=== 交互式提交日志查看 ===");
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    let log = run_git_output(&["log", "--format=%H%x1f%s%x1f%an%x1f%ad%x1f%b%x1e", "--date=short"])?;
    let mut commits: Vec<(String, String, String, String, String)> = Vec::new();
    for record in log.split('\u{1e}') {
        let record = record.trim_matches(|ch| ch == '\n' || ch == '\r');
        if record.is_empty() { continue; }
        let fields: Vec<&str> = record.splitn(5, '\u{1f}').collect();
        if fields.len() == 5 {
            commits.push((fields[0].to_string(), fields[1].to_string(), fields[2].to_string(), fields[3].to_string(), fields[4].trim().to_string()));
        }
    }
    if commits.is_empty() { println!("仓库中没有提交记录。\n"); return Ok(()); }

    let mut page_size = 10usize;
    let mut current_page = 1usize;
    loop {
        let total_pages = (commits.len() + page_size - 1) / page_size;
        current_page = current_page.clamp(1, total_pages);
        let start = (current_page - 1) * page_size;
        let end = (start + page_size).min(commits.len());
        println!("\n=== 提交日志（第 {}/{} 页，共 {} 个提交，每页 {} 条）===", current_page, total_pages, commits.len(), page_size);
        println!("序号 | SHA       | 作者            | 日期       | 提交信息");
        println!("--------------------------------------------------------------------------------");
        for (index, (sha, subject, author, date, _)) in commits.iter().enumerate().skip(start).take(end - start) {
            println!("{:>4} | {:<8} | {:<15} | {:<10} | {}", index + 1, &sha[..sha.len().min(8)], truncate_chars(author, 15), date, truncate_chars(subject, 48));
        }
        println!("\nn) 下一页  p) 上一页  g) 跳页  s) 设置每页条数  v) 查看提交详情  q) 退出");
        match prompt("请选择", "q").to_ascii_lowercase().as_str() {
            "n" => if current_page < total_pages { current_page += 1; } else { println!("已是最后一页"); },
            "p" => if current_page > 1 { current_page -= 1; } else { println!("已是第一页"); },
            "g" => {
                let input = prompt(&format!("请输入页码 (1-{})", total_pages), "1");
                match input.parse::<usize>() { Ok(value) if (1..=total_pages).contains(&value) => current_page = value, _ => println!("❌ 页码无效") }
            }
            "s" => {
                let input = prompt("请输入每页显示条数（正整数）", &page_size.to_string());
                match input.parse::<usize>() { Ok(value) if value > 0 => { page_size = value; current_page = 1; }, _ => println!("❌ 条数必须是正整数") }
            }
            "v" => {
                let input = prompt(&format!("请输入提交序号 (1-{})", commits.len()), "");
                match input.parse::<usize>() {
                    Ok(index) if (1..=commits.len()).contains(&index) => {
                        let (sha, subject, author, date, body) = &commits[index - 1];
                        println!("\n=== 提交 {} 详细信息 ===", index);
                        println!("提交哈希: {}\n作者: {}\n日期: {}\n标题: {}\n正文:\n{}", sha, author, date, subject, if body.is_empty() { "（无正文）" } else { body });
                        println!("\n文件变更统计:");
                        println!("{}", run_git_output(&["show", "--stat", "--format=", sha]).unwrap_or_else(|error| error));
                        let _ = prompt("按 Enter 继续", "");
                    }
                    _ => println!("❌ 序号无效"),
                }
            }
            "q" => break,
            _ => println!("❌ 无效选项"),
        }
    }
    Ok(())
}

fn truncate_chars(value: &str, limit: usize) -> String {
    let mut chars = value.chars();
    let mut result: String = chars.by_ref().take(limit).collect();
    if chars.next().is_some() { result.push_str("..."); }
    result
}

// ---------- 撤销指定提交 ----------
pub fn do_revert(config: &Config) -> Result<(), String> {
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    ensure_git_identity(config)?;
    println!("最近的提交记录:\n{}", run_git_output(&["log", "--oneline", "-10"])?);
    let sha = prompt("请输入要撤销的提交哈希（输入 cancel 取消）", "");
    if sha.eq_ignore_ascii_case("cancel") { println!("已取消撤销操作。\n"); return Ok(()); }
    if sha.is_empty() { return Err("提交哈希不能为空。".to_string()); }
    let resolved = run_git_output(&["rev-parse", "--verify", &format!("{}^{{commit}}", sha)])
        .map_err(|_| format!("提交不存在: {}", sha))?;
    let resolved = resolved.trim().to_string();
    if !ask_yes_no(&format!("确认撤销提交 {}？", &resolved[..resolved.len().min(8)]), false) { return Ok(()); }

    let mut args = vec!["revert".to_string(), "--no-edit".to_string(), "-s".to_string()];
    if is_alert_mode_enabled() { args.push("-S".to_string()); }
    args.push(resolved);
    match run_git_owned(&args) {
        Ok(()) => {
            println!("✔ 提交已成功撤销。");
            if ask_yes_no("是否现在推送撤销更改？", false) { do_push("是否现在推送撤销更改？", config)?; }
            Ok(())
        }
        Err(error) => {
            println!("❌ 撤销过程中发生冲突。解决冲突后执行 git revert --continue；取消执行 git revert --abort。\n");
            Err(error)
        }
    }
}

// ---------- 删除本地提交（回退） ----------
pub fn do_reset(config: &Config) -> Result<(), String> {
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    println!("最近的提交记录:\n{}", run_git_output(&["log", "--oneline", "-15"])?);
    let sha = prompt("请输入要回退到的提交哈希（输入 cancel 取消）", "");
    if sha.eq_ignore_ascii_case("cancel") { println!("已取消回退操作。\n"); return Ok(()); }
    if sha.is_empty() { return Err("提交哈希不能为空。".to_string()); }
    let resolved = run_git_output(&["rev-parse", "--verify", &format!("{}^{{commit}}", sha)])
        .map_err(|_| format!("提交不存在: {}", sha))?;
    let resolved = resolved.trim().to_string();
    let ancestor = Command::new("git").args(["merge-base", "--is-ancestor", &resolved, "HEAD"]).status()
        .map(|status| status.success()).unwrap_or(false);
    if !ancestor { return Err("目标提交不是当前 HEAD 的历史祖先，拒绝执行 reset。".to_string()); }

    println!("请选择回退方式:\n1) soft - 保留更改在暂存区\n2) mixed - 保留文件修改在工作区（默认）\n3) hard - 丢弃所有未提交更改（危险）");
    let mode = prompt("请选择 (1/2/3)", "2");
    let reset_mode = match mode.as_str() { "1" => "--soft", "3" => "--hard", "2" | "" => "--mixed", _ => return Err("无效的回退模式。".to_string()) };
    if reset_mode == "--hard" {
        let dirty = run_git_output(&["status", "--porcelain"])?;
        if !dirty.trim().is_empty() {
            return Err("工作区存在未提交更改。为防止永久丢失，拒绝执行 --hard reset；请先备份或清理。".to_string());
        }
        println!("⚠️ --hard 将丢弃目标提交之后的工作区状态。\n");
    }

    println!("将要移除的本地提交:\n{}", run_git_output(&["log", "--oneline", &format!("{}..HEAD", resolved)])?);
    if !ask_yes_no(&format!("确认回退到 {}？", &resolved[..resolved.len().min(8)]), false) { return Ok(()); }
    run_git(&["reset", reset_mode, &resolved])?;
    println!("✔ 已成功回退到提交 {}。", resolved);

    if ask_yes_no("是否要强制推送到远程仓库？（将覆盖远程历史）", false) {
        if !ask_yes_no("再次确认强制推送？", false) { println!("跳过强制推送。\n"); return Ok(()); }
        if config.git_remote_name.is_empty() || config.git_branch.is_empty() {
            return Err("已完成本地 reset，但远程名或目标分支未配置，无法推送。".to_string());
        }
        println!("⚠️ 使用 --force-with-lease 覆盖远程分支。 ");
        run_git(&["push", "--force-with-lease", &config.git_remote_name, &config.git_branch])?;
    } else {
        println!("本地历史已修改，但未推送到远程。\n");
    }
    Ok(())
}

// ---------- 启动时检查并创建分支 ----------
pub fn check_and_create_branch(config: &Config) -> Result<(), String> {
    if !is_git_repo() { return Err("当前目录不是 Git 仓库。".to_string()); }
    if config.git_branch.trim().is_empty() { return Ok(()); }
    checkout_branch(&config.git_branch)
}

pub fn change_to_configured_directory(config: &Config) -> Result<(), String> {
    let target = configured_dir(config);
    if !target.is_dir() { return Err(format!("配置的项目目录不存在: {}", target.display())); }
    env::set_current_dir(&target).map_err(|error| format!("切换到项目目录失败: {}", error))
}

#[cfg(test)]
mod tests {
    use super::{parse_numeric_selection, valid_github_repo};

    #[test]
    fn validates_github_repository_paths() {
        assert!(valid_github_repo("owner/repo"));
        assert!(!valid_github_repo("owner/repo/extra"));
        assert!(!valid_github_repo("../repo"));
        assert!(!valid_github_repo("owner/"));
    }

    #[test]
    fn parses_commit_multi_selection() {
        assert_eq!(parse_numeric_selection("1,3-5,7", 8).unwrap(), vec![0, 2, 3, 4, 6]);
        assert!(parse_numeric_selection("1-9", 8).is_err());
        assert!(parse_numeric_selection("0", 8).is_err());
    }
}
