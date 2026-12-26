use crate::config::ScheduleConfig;
use anyhow::{bail, Context, Result};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const LAUNCHD_LABEL: &str = "com.autoskills.run";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ParsedSchedule {
    IntervalSeconds(u64),
    CalendarEntries(Vec<CalendarEntry>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CalendarEntry {
    pub minute: Option<u32>,
    pub hour: Option<u32>,
    pub day: Option<u32>,
    pub month: Option<u32>,
    pub weekday: Option<u32>,
}

pub fn parse_schedule(cfg: &ScheduleConfig) -> Result<ParsedSchedule> {
    if let Some(ref cron_raw) = cfg.cron {
        let cron = cron_raw.trim();
        if !cron.is_empty() {
            return parse_cron_expr(cron);
        }
    }
    if let Some(mins) = cfg.interval_minutes {
        if mins == 0 {
            bail!("schedule.interval_minutes must be greater than 0");
        }
        return Ok(ParsedSchedule::IntervalSeconds(mins * 60));
    }
    bail!(
        "No schedule configured. Set `cron` (e.g. \"0 21 * * *\") or `interval_minutes` (e.g. 60) under [schedule] in config.toml."
    )
}

pub fn describe_schedule(cfg: &ScheduleConfig) -> String {
    if let Some(ref cron) = cfg.cron {
        let trimmed = cron.trim();
        if !trimmed.is_empty() {
            return format!("cron \"{}\"", trimmed);
        }
    }
    if let Some(mins) = cfg.interval_minutes {
        return format!("every {} minute(s)", mins);
    }
    "not configured".to_string()
}

/// Parses standard 5-field cron: `minute hour day-of-month month day-of-week`.
/// Supports `*`, single numbers, comma-separated lists, and `*/N` steps.
pub fn parse_cron_expr(expr: &str) -> Result<ParsedSchedule> {
    let fields: Vec<&str> = expr.split_whitespace().collect();
    if fields.len() != 5 {
        bail!(
            "Invalid cron expression `{}`: expected 5 fields (minute hour day month weekday)",
            expr
        );
    }

    // Fast-path for simple periodic expressions like `*/30 * * * *`
    if let Some(step_str) = fields[0].strip_prefix("*/") {
        if fields[1] == "*" && fields[2] == "*" && fields[3] == "*" && fields[4] == "*" {
            let step: u64 = step_str
                .parse()
                .with_context(|| format!("Invalid step in cron field `{}`", fields[0]))?;
            if step == 0 || step > 59 {
                bail!("Invalid minute step `{}` in cron expression", step);
            }
            return Ok(ParsedSchedule::IntervalSeconds(step * 60));
        }
    }

    let minutes = parse_cron_field(fields[0], 0, 59)?;
    let hours = parse_cron_field(fields[1], 0, 23)?;
    let days = parse_cron_field(fields[2], 1, 31)?;
    let months = parse_cron_field(fields[3], 1, 12)?;
    let weekdays = parse_cron_field(fields[4], 0, 7)?
        .into_iter()
        .map(|w| w.map(|v| if v == 7 { 0 } else { v }))
        .collect::<Vec<_>>();

    let mut entries = Vec::new();
    for &m in &minutes {
        for &h in &hours {
            for &d in &days {
                for &mo in &months {
                    for &wd in &weekdays {
                        entries.push(CalendarEntry {
                            minute: m,
                            hour: h,
                            day: d,
                            month: mo,
                            weekday: wd,
                        });
                    }
                }
            }
        }
    }

    if entries.is_empty() {
        bail!("Cron expression `{}` produced no schedule entries", expr);
    }
    Ok(ParsedSchedule::CalendarEntries(entries))
}

fn parse_cron_field(field: &str, min: u32, max: u32) -> Result<Vec<Option<u32>>> {
    if field == "*" {
        return Ok(vec![None]);
    }
    if let Some(step_str) = field.strip_prefix("*/") {
        let step: u32 = step_str
            .parse()
            .with_context(|| format!("Invalid step in cron field `{}`", field))?;
        if step == 0 {
            bail!("Cron step cannot be 0 in `{}`", field);
        }
        let mut vals = Vec::new();
        let mut cur = min;
        while cur <= max {
            vals.push(Some(cur));
            cur += step;
        }
        return Ok(vals);
    }

    let mut vals = Vec::new();
    for part in field.split(',') {
        let v: u32 = part
            .trim()
            .parse()
            .with_context(|| format!("Invalid value `{}` in cron field `{}`", part, field))?;
        if v < min || v > max {
            bail!(
                "Value {} out of range ({}..={}) in cron field `{}`",
                v,
                min,
                max,
                field
            );
        }
        vals.push(Some(v));
    }
    Ok(vals)
}

pub fn install(home_dir: &Path, cfg: &ScheduleConfig) -> Result<String> {
    let parsed = parse_schedule(cfg)?;
    let exe = env::current_exe().context("Failed to locate current autoskills executable")?;

    #[cfg(target_os = "macos")]
    {
        install_launchd(home_dir, &exe, &parsed, cfg)
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        install_crontab(home_dir, &exe, cfg)
    }

    #[cfg(not(unix))]
    {
        let _ = (home_dir, exe, parsed);
        bail!("Automatic schedule installation is currently supported on macOS and Linux.")
    }
}

pub fn uninstall() -> Result<String> {
    #[cfg(target_os = "macos")]
    {
        uninstall_launchd()
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        uninstall_crontab()
    }

    #[cfg(not(unix))]
    {
        bail!("Automatic schedule uninstallation is currently supported on macOS and Linux.")
    }
}

pub fn status(cfg: &ScheduleConfig) -> Result<String> {
    let configured = describe_schedule(cfg);

    #[cfg(target_os = "macos")]
    {
        let plist_path = launchd_plist_path()?;
        let installed = plist_path.exists();
        let loaded = Command::new("launchctl")
            .args(["list", LAUNCHD_LABEL])
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        Ok(format!(
            "Schedule config: {}\nBackend: macOS launchd ({})\nInstalled: {}\nLoaded: {}",
            configured,
            plist_path.display(),
            installed,
            loaded
        ))
    }

    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let out = Command::new("crontab").arg("-l").output();
        let installed = out
            .ok()
            .filter(|o| o.status.success())
            .map(|o| String::from_utf8_lossy(&o.stdout).contains("# autoskills-schedule"))
            .unwrap_or(false);
        Ok(format!(
            "Schedule config: {}\nBackend: crontab\nInstalled: {}",
            configured, installed
        ))
    }

    #[cfg(not(unix))]
    {
        Ok(format!(
            "Schedule config: {}\nBackend: unsupported",
            configured
        ))
    }
}

#[cfg(target_os = "macos")]
fn launchd_plist_path() -> Result<PathBuf> {
    let home = env::var("HOME").context("HOME environment variable is not set")?;
    Ok(PathBuf::from(home)
        .join("Library")
        .join("LaunchAgents")
        .join(format!("{}.plist", LAUNCHD_LABEL)))
}

#[cfg(target_os = "macos")]
fn render_launchd_plist(
    home_dir: &Path,
    exe: &Path,
    schedule: &ParsedSchedule,
    log_path: &Path,
) -> String {
    let current_path = env::var("PATH").unwrap_or_else(|_| {
        "/opt/homebrew/bin:/usr/local/bin:/usr/bin:/bin:/usr/sbin:/sbin".to_string()
    });
    let schedule_xml = match schedule {
        ParsedSchedule::IntervalSeconds(secs) => {
            format!(
                "    <key>StartInterval</key>\n    <integer>{}</integer>",
                secs
            )
        }
        ParsedSchedule::CalendarEntries(entries) => {
            if entries.len() == 1 {
                format!(
                    "    <key>StartCalendarInterval</key>\n{}",
                    render_calendar_dict(&entries[0], "    ")
                )
            } else {
                let mut arr = String::from("    <key>StartCalendarInterval</key>\n    <array>\n");
                for entry in entries {
                    arr.push_str(&render_calendar_dict(entry, "        "));
                    arr.push('\n');
                }
                arr.push_str("    </array>");
                arr
            }
        }
    };

    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
    <key>Label</key>
    <string>{label}</string>
    <key>ProgramArguments</key>
    <array>
        <string>{exe}</string>
        <string>run</string>
    </array>
    <key>EnvironmentVariables</key>
    <dict>
        <key>PATH</key>
        <string>{path}</string>
        <key>AUTOSKILLS_HOME</key>
        <string>{home}</string>
    </dict>
{schedule_xml}
    <key>StandardOutPath</key>
    <string>{log}</string>
    <key>StandardErrorPath</key>
    <string>{log}</string>
</dict>
</plist>
"#,
        label = LAUNCHD_LABEL,
        exe = xml_escape(&exe.to_string_lossy()),
        path = xml_escape(&current_path),
        home = xml_escape(&home_dir.to_string_lossy()),
        schedule_xml = schedule_xml,
        log = xml_escape(&log_path.to_string_lossy()),
    )
}

#[cfg(target_os = "macos")]
fn render_calendar_dict(entry: &CalendarEntry, indent: &str) -> String {
    let mut s = format!("{}<dict>\n", indent);
    if let Some(m) = entry.minute {
        s.push_str(&format!(
            "{}    <key>Minute</key>\n{}    <integer>{}</integer>\n",
            indent, indent, m
        ));
    }
    if let Some(h) = entry.hour {
        s.push_str(&format!(
            "{}    <key>Hour</key>\n{}    <integer>{}</integer>\n",
            indent, indent, h
        ));
    }
    if let Some(d) = entry.day {
        s.push_str(&format!(
            "{}    <key>Day</key>\n{}    <integer>{}</integer>\n",
            indent, indent, d
        ));
    }
    if let Some(mo) = entry.month {
        s.push_str(&format!(
            "{}    <key>Month</key>\n{}    <integer>{}</integer>\n",
            indent, indent, mo
        ));
    }
    if let Some(wd) = entry.weekday {
        s.push_str(&format!(
            "{}    <key>Weekday</key>\n{}    <integer>{}</integer>\n",
            indent, indent, wd
        ));
    }
    s.push_str(&format!("{}</dict>", indent));
    s
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

#[cfg(target_os = "macos")]
fn install_launchd(
    home_dir: &Path,
    exe: &Path,
    schedule: &ParsedSchedule,
    cfg: &ScheduleConfig,
) -> Result<String> {
    let plist_path = launchd_plist_path()?;
    if let Some(parent) = plist_path.parent() {
        fs::create_dir_all(parent)?;
    }
    let log_dir = home_dir.join("logs");
    fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("schedule.log");

    // Unload previous agent if present
    let _ = Command::new("launchctl")
        .args(["unload", &plist_path.to_string_lossy()])
        .output();

    let plist = render_launchd_plist(home_dir, exe, schedule, &log_path);
    fs::write(&plist_path, plist)
        .with_context(|| format!("Failed to write {}", plist_path.display()))?;

    let load_out = Command::new("launchctl")
        .args(["load", "-w", &plist_path.to_string_lossy()])
        .output()
        .context("Failed to execute `launchctl load`")?;

    if !load_out.status.success() {
        let stderr = String::from_utf8_lossy(&load_out.stderr);
        bail!("`launchctl load` failed: {}", stderr.trim());
    }

    Ok(format!(
        "Installed macOS launchd schedule ({})\nPlist: {}\nLog: {}",
        describe_schedule(cfg),
        plist_path.display(),
        log_path.display()
    ))
}

#[cfg(target_os = "macos")]
fn uninstall_launchd() -> Result<String> {
    let plist_path = launchd_plist_path()?;
    if !plist_path.exists() {
        return Ok("No launchd schedule installed.".to_string());
    }
    let _ = Command::new("launchctl")
        .args(["unload", "-w", &plist_path.to_string_lossy()])
        .output();
    fs::remove_file(&plist_path)
        .with_context(|| format!("Failed to remove {}", plist_path.display()))?;
    Ok(format!(
        "Uninstalled launchd schedule ({})",
        plist_path.display()
    ))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn install_crontab(home_dir: &Path, exe: &Path, cfg: &ScheduleConfig) -> Result<String> {
    let cron_expr = if let Some(ref c) = cfg.cron {
        let t = c.trim();
        if !t.is_empty() {
            t.to_string()
        } else {
            interval_to_cron(cfg.interval_minutes.unwrap_or(60))
        }
    } else {
        interval_to_cron(cfg.interval_minutes.unwrap_or(60))
    };

    let log_dir = home_dir.join("logs");
    fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("schedule.log");

    let existing = Command::new("crontab")
        .arg("-l")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    let mut lines: Vec<String> = existing
        .lines()
        .filter(|l| !l.contains("# autoskills-schedule"))
        .map(|l| l.to_string())
        .collect();

    lines.push(format!(
        "{} AUTOSKILLS_HOME=\"{}\" \"{}\" run >> \"{}\" 2>&1 # autoskills-schedule",
        cron_expr,
        home_dir.display(),
        exe.display(),
        log_path.display()
    ));

    let mut child = Command::new("crontab")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("Failed to spawn `crontab -`")?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        writeln!(stdin, "{}", lines.join("\n"))?;
    }
    let status = child.wait()?;
    if !status.success() {
        bail!("`crontab -` exited with {}", status);
    }
    Ok(format!("Installed crontab schedule ({})", cron_expr))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn uninstall_crontab() -> Result<String> {
    let existing = Command::new("crontab")
        .arg("-l")
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).into_owned())
        .unwrap_or_default();

    let lines: Vec<&str> = existing
        .lines()
        .filter(|l| !l.contains("# autoskills-schedule"))
        .collect();

    let mut child = Command::new("crontab")
        .arg("-")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .context("Failed to spawn `crontab -`")?;
    if let Some(mut stdin) = child.stdin.take() {
        use std::io::Write;
        if !lines.is_empty() {
            writeln!(stdin, "{}", lines.join("\n"))?;
        }
    }
    let _ = child.wait();
    Ok("Uninstalled crontab schedule.".to_string())
}

#[cfg(all(unix, not(target_os = "macos")))]
fn interval_to_cron(mins: u64) -> String {
    if mins < 60 {
        format!("*/{} * * * *", mins.max(1))
    } else {
        let hours = (mins / 60).max(1);
        format!("0 */{} * * *", hours)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_cron_expressions_and_intervals() {
        assert_eq!(
            parse_cron_expr("*/30 * * * *").unwrap(),
            ParsedSchedule::IntervalSeconds(1800)
        );
        let daily = parse_cron_expr("0 21 * * *").unwrap();
        assert_eq!(
            daily,
            ParsedSchedule::CalendarEntries(vec![CalendarEntry {
                minute: Some(0),
                hour: Some(21),
                day: None,
                month: None,
                weekday: None,
            }])
        );
        let twice = parse_cron_expr("15 9,21 * * 1").unwrap();
        if let ParsedSchedule::CalendarEntries(entries) = twice {
            assert_eq!(entries.len(), 2);
            assert_eq!(entries[0].hour, Some(9));
            assert_eq!(entries[1].hour, Some(21));
            assert_eq!(entries[0].weekday, Some(1));
        } else {
            panic!("expected CalendarEntries");
        }
    }
}
