use clap::{Parser, Subcommand};

mod diff;
mod frame;
mod http;
mod load;
mod mirror;
mod replay;

/// CAT 后端的压测、流量镜像、重放和报表对比工具。
#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// 模拟客户端发送 NT1 帧，并等服务端全部收到
    Load(load::Args),
    /// 把客户端流量转发给主后端，同时复制给副后端和录制文件
    Mirror(mirror::Args),
    /// 重放 mirror 录制的帧
    Replay(replay::Args),
    /// 对比两个后端同一小时的报表和 Logview，有预期之外的差异时退出码为 1
    Diff(diff::Args),
}

fn main() -> anyhow::Result<()> {
    match Cli::parse().command {
        Command::Load(args) => load::run(&args),
        Command::Mirror(args) => mirror::run(args),
        Command::Replay(args) => replay::run(&args),
        Command::Diff(args) => diff::run(&args),
    }
}
