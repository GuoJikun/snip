// 临时验证：复制 main.rs 的 init_logger 逻辑，确认日志写到 exe 同目录的 logs/snip.log。
use anyhow::Result;
use log::{error, info};

fn init_logger() -> Result<()> {
    let exe = std::env::current_exe().unwrap_or_else(|_| "snip.exe".into());
    let exe_dir = exe
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| std::path::PathBuf::from("."));
    let log_dir = exe_dir.join("logs");
    std::fs::create_dir_all(&log_dir)?;
    let log_path = log_dir.join("snip.log");
    let file = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(&log_path)?;
    simplelog::WriteLogger::init(
        simplelog::LevelFilter::Info,
        simplelog::ConfigBuilder::new()
            .set_time_format_rfc3339()
            .build(),
        file,
    )?;
    info!("exe_dir = {}", exe_dir.display());
    info!("log_path = {}", log_path.display());
    Ok(())
}

fn main() -> Result<()> {
    init_logger()?;
    info!("hello from logcheck");
    error!("sample error line");
    Ok(())
}
