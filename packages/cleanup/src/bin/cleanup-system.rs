// /usr/lib/yggdrasil/cleanup, through pkexec: the system's part of Settings > General > Storage > Free up space (src/system.rs)
fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    std::process::exit(yggdrasil_cleanup::system::main(&args, &yggdrasil_cleanup::system::Machine::here()));
}
