// yggdrasil-install-system: installs the operating system from its live medium (see src/lib.rs and docs/INSTALLER.md)
fn main() {
    let args: Vec<String> = std::env::args_os().skip(1).map(|a| a.to_string_lossy().into_owned()).collect();
    if args.first().map(String::as_str) == Some("--prefetch") {
        std::process::exit(install_system::prefetch_main(
            Box::new(std::io::BufReader::new(std::io::stdin())),
            &install_system::Env::from_process(),
            install_system::install::Host::real(),
            &mut install_system::sys::Real,
        ));
    }
    if args.first().map(String::as_str) == Some("--updates") {
        std::process::exit(install_system::updates_main(
            Box::new(std::io::BufReader::new(std::io::stdin())),
            &install_system::Env::from_process(),
            install_system::install::Host::real(),
            &mut install_system::sys::Real,
        ));
    }
    if args.first().map(String::as_str) == Some("--check-medium") {
        std::process::exit(install_system::medium_main(
            Box::new(std::io::stdin()),
            &install_system::Env::from_process(),
            install_system::install::Host::real(),
            &mut install_system::sys::Real,
        ));
    }
    if args.first().map(String::as_str) == Some("--secure-boot-enroll") {
        std::process::exit(install_system::secure_boot_enroll_main(&install_system::install::Host::real(), &mut install_system::sys::Real));
    }
    if args.first().map(String::as_str) == Some("--unattended") {
        std::process::exit(install_system::unattended::main(
            &install_system::Env::from_process(),
            install_system::install::Host::real(),
            &mut install_system::sys::Real,
        ));
    }
    let code = install_system::main_with(
        &args,
        Box::new(std::io::stdin()),
        &install_system::Env::from_process(),
        install_system::install::Host::real(),
        &mut install_system::sys::Real,
    );
    std::process::exit(code);
}
