//! `mailx-engine` command line entry.

use std::path::PathBuf;
use std::process::ExitCode;

use mailx_engine::{EngineConfig, run};

const USAGE: &str = "\
用法: mailx-engine [--data-dir <目录>] [--socket <路径>]

无头 MailX 引擎：独占一个数据目录，通过本地 Unix 域套接字提供
mailx-host-rpc 共享命令，并向订阅方推送新邮件事件。

  --data-dir <目录>   引擎自己的 MailX 数据目录（默认 $MAILX_ENGINE_DATA_DIR，
                      否则 macOS: ~/Library/Application Support/MailXEngine，
                      Linux: ~/.local/share/mailx-engine）
  --socket <路径>     套接字路径（默认 <数据目录>/engine.sock）
  --version           打印版本
  -h, --help          打印本帮助

退出码: 0 正常退出, 2 参数错误, 3 数据目录被占用或已有引擎在监听, 1 其他错误";

fn main() -> ExitCode {
    match parse_args(std::env::args().skip(1)) {
        Ok(Some(config)) => run_blocking(config),
        Ok(None) => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        Err(message) => {
            eprintln!("mailx-engine: {message}");
            eprintln!("{USAGE}");
            ExitCode::from(2)
        }
    }
}

fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Option<EngineConfig>, String> {
    let mut data_dir: Option<PathBuf> = None;
    let mut socket: Option<PathBuf> = None;
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        match arg.as_str() {
            "-h" | "--help" => return Ok(None),
            "--version" => {
                println!("mailx-engine {}", env!("CARGO_PKG_VERSION"));
                return Ok(None);
            }
            "--data-dir" => {
                let value = iter.next().ok_or("--data-dir 需要一个目录参数")?;
                data_dir = Some(PathBuf::from(value));
            }
            "--socket" => {
                let value = iter.next().ok_or("--socket 需要一个路径参数")?;
                socket = Some(PathBuf::from(value));
            }
            other => return Err(format!("未知参数: {other}")),
        }
    }
    Ok(Some(EngineConfig {
        data_dir: data_dir.unwrap_or_else(default_data_dir),
        socket,
    }))
}

fn default_data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("MAILX_ENGINE_DATA_DIR")
        && !dir.trim().is_empty()
    {
        return PathBuf::from(dir);
    }
    let home = std::env::var_os("HOME").map(PathBuf::from);
    if cfg!(target_os = "macos") {
        if let Some(home) = home {
            return home.join("Library/Application Support/MailXEngine");
        }
    } else if cfg!(windows) {
        if let Some(appdata) = std::env::var_os("APPDATA") {
            return PathBuf::from(appdata).join("MailXEngine");
        }
    } else {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from) {
            return xdg.join("mailx-engine");
        }
        if let Some(home) = home {
            return home.join(".local/share/mailx-engine");
        }
    }
    PathBuf::from("mailx-engine-data")
}

fn run_blocking(config: EngineConfig) -> ExitCode {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("mailx-engine: failed to start runtime: {error}");
            return ExitCode::from(1);
        }
    };
    match runtime.block_on(run(config)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("mailx-engine: {error}");
            ExitCode::from(error.exit_code())
        }
    }
}
