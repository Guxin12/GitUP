use std::fs;
use std::path::Path;

pub const REQUIRED_GIT_NAME: &str = "初春在鹿野";

#[derive(Debug, Default, Clone)]
pub struct Config {
    pub dir: String,
    pub git_name: String,
    pub git_email: String,
    pub git_remote_name: String,
    pub git_remote_repo: String,
    pub git_branch: String,
}

impl Config {
    pub fn load(path: &Path) -> Self {
        let content = fs::read_to_string(path).unwrap_or_default();
        let mut config = Self::default();
        let mut legacy_dir = String::new();
        let mut kernel_dir = String::new();

        for raw_line in content.lines() {
            let line = raw_line.trim();
            if line.is_empty() || line.starts_with(';') || line.starts_with('#') {
                continue;
            }
            let Some((key, raw_value)) = line.split_once('=') else { continue };
            let value = unquote(raw_value.trim());
            match key.trim() {
                "DIR" => legacy_dir = value,
                "KERNEL_DIR" => kernel_dir = value,
                // user.name is intentionally fixed for all commits made by GitUP.
                "GIT_NAME" => config.git_name = REQUIRED_GIT_NAME.to_string(),
                "GIT_EMAIL" => config.git_email = value,
                "GIT_REMOTE_NAME" => config.git_remote_name = value,
                "GIT_REMOTE_REPO" => config.git_remote_repo = value,
                "GIT_BRANCH" => config.git_branch = value,
                _ => {}
            }
        }

        config.dir = if !kernel_dir.is_empty() { kernel_dir } else { legacy_dir };
        config.git_name = REQUIRED_GIT_NAME.to_string();
        config
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let dir = shell_quote(&self.dir);
        let email = shell_quote(&self.git_email);
        let remote_name = shell_quote(&self.git_remote_name);
        let remote_repo = shell_quote(&self.git_remote_repo);
        let branch = shell_quote(&self.git_branch);
        let content = format!(
            "# GitUP configuration. Compatible with gitupd.sh.\nDIR=\"{dir}\"\nKERNEL_DIR=\"{dir}\"\nGIT_NAME=\"{name}\"\nGIT_EMAIL=\"{email}\"\nGIT_REMOTE_NAME=\"{remote_name}\"\nGIT_REMOTE_REPO=\"{remote_repo}\"\nGIT_BRANCH=\"{branch}\"\n",
            name = REQUIRED_GIT_NAME,
        );

        let parent = path.parent().unwrap_or_else(|| Path::new("."));
        fs::create_dir_all(parent).map_err(|error| format!("创建配置目录失败: {}", error))?;
        let temporary = path.with_extension(format!("ini.{}.tmp", std::process::id()));
        fs::write(&temporary, content).map_err(|error| format!("写入临时配置失败: {}", error))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&temporary, fs::Permissions::from_mode(0o600))
                .map_err(|error| format!("设置配置文件权限失败: {}", error))?;
        }
        fs::rename(&temporary, path).map_err(|error| {
            let _ = fs::remove_file(&temporary);
            format!("保存配置文件失败: {}", error)
        })?;
        Ok(())
    }

    pub fn is_complete(&self) -> bool {
        !self.dir.trim().is_empty()
    }
}

fn unquote(value: &str) -> String {
    if value.starts_with("$'") && value.ends_with('\'') && value.len() >= 3 {
        return unquote_ansi_c(&value[2..value.len() - 1]);
    }

    let (inner, double_quoted) = if value.len() >= 2 && value.starts_with('"') && value.ends_with('"') {
        (&value[1..value.len() - 1], true)
    } else {
        (value, false)
    };

    let mut result = String::with_capacity(inner.len());
    let mut chars = inner.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            result.push(ch);
            continue;
        }
        match chars.next() {
            Some(next) if !double_quoted || matches!(next, '\\' | '"' | '$' | '`') => result.push(next),
            Some(next) => {
                result.push('\\');
                result.push(next);
            }
            None => result.push('\\'),
        }
    }
    result
}

fn unquote_ansi_c(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(ch) = chars.next() {
        if ch != '\\' {
            result.push(ch);
            continue;
        }
        match chars.next() {
            Some('n') => result.push('\n'),
            Some('r') => result.push('\r'),
            Some('t') => result.push('\t'),
            Some('b') => result.push('\u{0008}'),
            Some('f') => result.push('\u{000c}'),
            Some('v') => result.push('\u{000b}'),
            Some('a') => result.push('\u{0007}'),
            Some('\\') => result.push('\\'),
            Some('\'') => result.push('\''),
            Some('"') => result.push('"'),
            Some(other) => {
                result.push('\\');
                result.push(other);
            }
            None => result.push('\\'),
        }
    }
    result
}

fn shell_quote(value: &str) -> String {
    let mut result = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '\\' | '"' | '$' | '`' => {
                result.push('\\');
                result.push(ch);
            }
            '\n' | '\r' => result.push(' '),
            _ => result.push(ch),
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::{shell_quote, unquote, REQUIRED_GIT_NAME};

    #[test]
    fn supports_shell_quoted_config_values() {
        let value = "a path/with $dollar and \\\"quote\\\"";
        assert_eq!(unquote(&format!("\"{}\"", shell_quote(value))), value);
    }

    #[test]
    fn parses_legacy_bash_percent_q_values() {
        assert_eq!(unquote(r"/work/My\ Repo"), "/work/My Repo");
        assert_eq!(unquote(r"$'line1\nline2'"), "line1\nline2");
    }

    #[test]
    fn identity_is_fixed() {
        assert_eq!(REQUIRED_GIT_NAME, "初春在鹿野");
    }
}
