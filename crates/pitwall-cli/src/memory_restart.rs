use std::env;
use std::os::unix::process::CommandExt;
use std::process::Command;

const SPARE_MEMORY: &str = "MallocSpaceEfficient";
const RESTARTED: &str = "PITWALL_RESTARTED";

pub fn restart_with_spare_memory() {
    if env::var_os(RESTARTED).is_some() {
        for name in [SPARE_MEMORY, RESTARTED] {
            unsafe { env::remove_var(name) };
        }
        return;
    }
    if env::var_os(SPARE_MEMORY).is_some() {
        return;
    }
    let Ok(program) = env::current_exe() else {
        return;
    };
    let mut args = env::args_os();
    let mut command = Command::new(program);
    if let Some(name) = args.next() {
        command.arg0(name);
    }
    command
        .args(args)
        .env(SPARE_MEMORY, "1")
        .env(RESTARTED, "1");
    let _ = command.exec();
    unsafe { libc::signal(libc::SIGPIPE, libc::SIG_IGN) };
}
