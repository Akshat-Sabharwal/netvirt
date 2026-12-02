use std::{env, io, process::Command};

pub fn is_root() -> bool {
    // get euid without relying on shell variables or sudo's environment
    unsafe { libc::geteuid() == 0 }
}

pub fn sudo() -> io::Result<Command> {
    let mut command = Command::new("sudo");
    command.args(["-u", "root", "--"]).arg(env::current_exe()?);
    Ok(command)
}
