use std::io;
use std::process::ExitCode;

fn main() -> io::Result<ExitCode> {
    #[cfg(target_os = "macos")]
    return_freed_memory();
    php_taso_lsp::server::run()
}

/// 手放したメモリを OS に返すように、自分自身を起動し直す。
///
/// macOS の malloc は、手放した大きな領域を、使い回すために抱え続ける。構文木はソースの約 30 倍あるので、
/// TCPDF のフォントのような大きなファイルを並列に読むと、数百 MB が残る。止める方法は、プロセスを
/// 始めるときの環境変数しかない（`malloc_zone_pressure_relief` では返らない）。
#[cfg(target_os = "macos")]
fn return_freed_memory() {
    use std::env;
    use std::os::unix::process::CommandExt;
    use std::process::Command;

    const LARGE_CACHE: &str = "MallocLargeCache";

    if env::var_os(LARGE_CACHE).is_some() {
        return;
    }
    if let Ok(program) = env::current_exe() {
        // プロセスの番号も標準入出力も変わらない。戻ってくるのは失敗したときだけで、そのまま続ける。
        let _ = Command::new(program)
            .args(env::args_os().skip(1))
            .env(LARGE_CACHE, "0")
            .exec();
    }
}
